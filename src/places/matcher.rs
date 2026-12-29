//! Decides what follows from what a model says about a place.

use pinhole_api::{Fact, Match, Owner, PlaceAnswer, Tags};

use crate::rules::text::{self, Likeness};

/// From here on, the app settles an ordinary match by itself. In the comparison, no match at or
/// above this was wrong.
const SURE: f64 = 0.90;

/// What follows from a match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verdict {
    pub answer: PlaceAnswer,
    /// False if the mapper has to confirm it.
    pub settled: bool,
}

/// Whether the place's own details support a match, whatever the model says. None if there is
/// nothing to compare.
fn names_agree(facts: &[Fact], tags: &Tags) -> Option<bool> {
    let name = facts
        .iter()
        .find(|fact| fact.kind == "name" && fact.owner != Owner::SomeoneElse)?
        .text
        .as_deref()?;
    let known: Vec<_> = ["name", "alt_name", "short_name", "official_name", "brand"]
        .iter()
        .filter_map(|key| tags.get(*key))
        .collect();
    (!known.is_empty()).then(|| {
        known
            .iter()
            .any(|tag| text::likeness(name, tag) != Likeness::Different)
    })
}

fn contact_agrees(facts: &[Fact], tags: &Tags) -> bool {
    facts
        .iter()
        .filter(|fact| fact.owner == Owner::Business)
        .filter_map(|fact| Some((fact.kind.as_str(), fact.text.as_deref()?)))
        .any(|(kind, sign)| match kind {
            "phone" => text::phone(sign).is_some_and(|number| {
                ["phone", "contact:phone", "mobile", "contact:mobile"]
                    .iter()
                    .filter_map(|key| tags.get(*key))
                    .any(|tag| text::has_phone(tag, &number))
            }),
            "website" => text::website(sign).is_some_and(|address| {
                ["website", "contact:website", "url"]
                    .iter()
                    .filter_map(|key| tags.get(*key))
                    .any(|tag| text::same_website(tag, &address))
            }),
            _ => false,
        })
}

/// Decides what to suggest, and whether the mapper has to confirm it.
pub fn verdict(found: &Match, facts: &[Fact], best: Option<&Tags>) -> Verdict {
    let chance = found.places.first().map_or(0.0, |(_, chance)| *chance);
    let Some(tags) = best.filter(|_| chance >= found.none_chance) else {
        return Verdict {
            answer: PlaceAnswer::New,
            settled: false,
        };
    };
    match names_agree(facts, tags) {
        // It may have a new name, or another business may be there now.
        Some(false) => Verdict {
            answer: PlaceAnswer::Same,
            settled: false,
        },
        agree => Verdict {
            answer: PlaceAnswer::Same,
            settled: chance >= SURE
                && !found.renamed
                && (agree == Some(true) || contact_agrees(facts, tags)),
        },
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn fact(kind: &str, text: &str) -> Fact {
        Fact {
            id: kind.into(),
            photo_id: "p".into(),
            kind: kind.into(),
            text: Some(text.into()),
            hours: None,
            days_guessed: false,
            quote: None,
            owner: Owner::Business,
            certain: true,
            temporary: false,
            area: None,
        }
    }

    fn tags(all: &[(&str, &str)]) -> Tags {
        all.iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect()
    }

    fn found(chance: f64, renamed: bool) -> Match {
        Match {
            model: "m".into(),
            places: vec![("node/1".parse().unwrap(), chance)],
            none_chance: 1.0 - chance,
            renamed,
            kind: None,
        }
    }

    #[test]
    fn only_a_clear_match_with_the_same_name_is_settled() {
        let sign = [fact("name", "BUBBELLA"), fact("phone", "799 111 997")];
        let same = tags(&[("name", "Bubbella Tea")]);
        let settled = |answer| Verdict {
            answer,
            settled: true,
        };
        let asks = |answer| Verdict {
            answer,
            settled: false,
        };
        use PlaceAnswer::{New, Same};
        assert_eq!(
            verdict(&found(0.95, false), &sign, Some(&same)),
            settled(Same)
        );
        assert_eq!(verdict(&found(0.80, false), &sign, Some(&same)), asks(Same));
        assert_eq!(verdict(&found(0.95, true), &sign, Some(&same)), asks(Same));
        assert_eq!(verdict(&found(0.30, false), &sign, Some(&same)), asks(New));
        assert_eq!(verdict(&found(0.0, false), &sign, None), asks(New));
        // A former name, even if the model says that it is the same place.
        let other = tags(&[("name", "Tea House"), ("phone", "+48 799 111 997")]);
        assert_eq!(
            verdict(&found(0.99, false), &sign, Some(&other)),
            asks(Same)
        );
        // Without a name on the map, the phone number has to agree.
        let nameless = tags(&[("shop", "tea")]);
        assert_eq!(
            verdict(&found(0.99, false), &sign, Some(&nameless)),
            asks(Same)
        );
        let nameless = tags(&[("shop", "tea"), ("phone", "+48 799 111 997")]);
        assert_eq!(
            verdict(&found(0.99, false), &sign, Some(&nameless)),
            settled(Same)
        );
    }
}
