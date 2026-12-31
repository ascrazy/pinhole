//! What AI requests cost, and how much of that each phone can cause. Amounts are in millionths of a
//! dollar, so that they are whole numbers.

use anyhow::{Context, ensure};

use pinhole_ai::cloudflare::Tokens;
pub use pinhole_ai::cloudflare::Use;

use crate::remote::RemoteError;

/// Cloudflare adds this to every purchase of credits.
const FEE: f64 = 1.05;
/// Dollars per million tokens, which is the same as millionths of a dollar per token: for what the
/// model gets, and for what it answers. From developers.cloudflare.com/ai/models, 2026-12-29.
const PRICES: [(&str, f64, f64); 3] = [
    ("meta/muse-ember-1.1", 0.07, 0.35),
    ("anthropic/claude-haiku-5.5", 0.10, 0.50),
    ("typesafe/jev-1.14.0", 0.042, 0.0),
];
/// Tokens of an ordinary request. For photos, this is the average of 48 real ones from December 2026,
/// and for places it comes from experiments/match.
const PHOTO: (i64, i64) = (5_100, 1_250);
const PLACE: (i64, i64) = (9_000, 0);

#[derive(Debug, Clone, Copy)]
struct Price {
    input: f64,
    output: f64,
}

impl Price {
    fn of(model: &str) -> anyhow::Result<Self> {
        let known = PRICES.iter().find(|(name, ..)| *name == model);
        let (_, input, output) = *known.with_context(|| {
            format!("the price of {model} is not known, so nobody's budget would work: add it to src/budget.rs")
        })?;
        Ok(Self { input, output })
    }

    /// Rounded up, so that no request is free.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "far below the largest number"
    )]
    fn cost(self, (input, output): (i64, i64)) -> i64 {
        let cost = input as f64 * self.input + output as f64 * self.output;
        (cost * FEE).ceil() as i64
    }
}

/// The prices of the models in use, and what every phone gets.
#[derive(Debug, Clone, Copy)]
pub struct Budget {
    pub per_device: i64,
    /// For all phones together.
    pub per_day: i64,
    reading: Price,
    finding: Price,
}

/// Millionths of a dollar.
#[expect(clippy::cast_possible_truncation, reason = "checked")]
pub fn from_dollars(dollars: f64) -> anyhow::Result<i64> {
    ensure!(
        (0.0..=1_000_000.0).contains(&dollars),
        "{dollars} is no amount of dollars that someone can get"
    );
    Ok((dollars * 1e6).round() as i64)
}

impl Budget {
    pub fn new(
        per_device: f64,
        per_day: f64,
        vision_model: &str,
        decision_model: &str,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            per_device: from_dollars(per_device)?,
            per_day: from_dollars(per_day)?,
            reading: Price::of(vision_model)?,
            finding: Price::of(decision_model)?,
        })
    }

    /// What such a request costs on average.
    pub fn estimate(&self, kind: Use) -> i64 {
        match kind {
            Use::ReadPhoto => self.reading.cost(PHOTO),
            Use::FindPlace => self.finding.cost(PLACE),
        }
    }

    /// Reading a photo also sets aside what finding its place will cost.
    pub fn to_reserve(&self, kind: Use) -> i64 {
        match kind {
            Use::ReadPhoto => self.estimate(Use::ReadPhoto) + self.estimate(Use::FindPlace),
            Use::FindPlace => self.estimate(Use::FindPlace),
        }
    }

    /// How many photos an amount is enough for.
    pub fn photos(&self, amount: i64) -> u32 {
        u32::try_from(amount.max(0) / self.to_reserve(Use::ReadPhoto)).unwrap_or(u32::MAX)
    }

    /// What an answered request cost. Without numbers of tokens, that is the estimate.
    pub fn cost(&self, kind: Use, Tokens { input, output }: Tokens) -> i64 {
        let price = match kind {
            Use::ReadPhoto => self.reading,
            Use::FindPlace => self.finding,
        };
        // The answer of a model that takes nothing for it may not say how long it is.
        let output = output.or((price.output == 0.0).then_some(0));
        match input.zip(output) {
            Some(tokens) => price.cost(tokens),
            None => self.estimate(kind),
        }
    }

    /// What a request without a usable answer cost. Refusals are free. If it is not known what became
    /// of a request, it may have been paid for.
    pub fn cost_of_failure(&self, kind: Use, error: &RemoteError) -> i64 {
        if error.is_free {
            0
        } else {
            self.estimate(kind)
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{config::Config, remote::Retry};

    #[test]
    fn a_new_phone_can_read_about_ten_photos() {
        let budget = Config::default().budget().unwrap();
        assert_eq!(budget.photos(budget.per_device), 10);
        assert_eq!(budget.photos(1_000_000), 811);
        assert_eq!(budget.photos(-5), 0);
    }

    #[test]
    fn the_cost_comes_from_the_tokens() {
        let budget = Config::default().budget().unwrap();
        let read = |input, output| budget.cost(Use::ReadPhoto, Tokens { input, output });
        // (5000 × 0.07 + 1200 × 0.35) × 1.05
        assert_eq!(read(Some(5_000), Some(1_200)), 809);
        assert_eq!(read(Some(5_000), None), budget.estimate(Use::ReadPhoto));
        assert_eq!(read(None, None), budget.estimate(Use::ReadPhoto));
        let find = |input, output| budget.cost(Use::FindPlace, Tokens { input, output });
        assert_eq!((find(Some(9_000), None), find(Some(1), Some(20))), (397, 1));
        let lost = RemoteError::new("unavailable", Retry::Later(None), "timed out");
        assert_eq!(budget.cost_of_failure(Use::FindPlace, &lost), 397);
    }

    #[test]
    fn a_model_without_a_price_is_an_error() {
        assert!(Budget::new(0.01, 1.0, "meta/unknown", "typesafe/jev-1.14.0").is_err());
        assert!(from_dollars(-1.0).is_err() && from_dollars(f64::NAN).is_err());
    }
}
