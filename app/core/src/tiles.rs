//! How long a piece of the map can be used, by what the map server says about it. The usage policy of
//! OpenStreetMap's tile server asks for this: <https://operations.osmfoundation.org/policies/tiles/>

use chrono::DateTime;
use serde::{Deserialize, Serialize};

/// What the policy asks for if the server says nothing about it, in seconds.
const WEEK: u64 = 7 * 24 * 60 * 60;

/// What the server said about a tile. Times are in seconds since 1970.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notes {
    pub fresh_until: u64,
    /// Until then, it can be shown while a newer one is fetched.
    pub usable_until: u64,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

impl Notes {
    /// `header` gets the headers of the answer, by their names in lower case.
    pub fn new<'a>(header: impl Fn(&str) -> Option<&'a str>, now: u64) -> Self {
        let control = header("cache-control").unwrap_or_default().to_lowercase();
        let rules: Vec<&str> = control.split(',').map(str::trim).collect();
        let seconds = |name: &str| -> Option<u64> {
            let mut values = rules.iter().filter_map(|rule| rule.split_once('='));
            let (_, value) = values.find(|(known, _)| *known == name)?;
            value.trim_matches('"').parse().ok()
        };
        let date = |name| {
            let date = DateTime::parse_from_rfc2822(header(name)?).ok()?;
            u64::try_from(date.timestamp()).ok()
        };
        let age = header("age").and_then(|age| age.parse().ok()).unwrap_or(0);
        let expires = || {
            // An invalid date means that it is old already.
            header("expires").map(|_| {
                let sent = date("date").unwrap_or(now);
                date("expires").unwrap_or(0).saturating_sub(sent)
            })
        };
        let always_ask = rules.contains(&"no-cache") || rules.contains(&"no-store");
        let fresh_for = if always_ask {
            0
        } else {
            match seconds("s-maxage").or_else(|| seconds("max-age")) {
                Some(most) => most.saturating_sub(age),
                None => expires().unwrap_or(WEEK),
            }
        };
        let fresh_until = now.saturating_add(fresh_for);
        let usable_for = seconds("stale-while-revalidate").filter(|_| !always_ask);
        Self {
            fresh_until,
            usable_until: fresh_until.saturating_add(usable_for.unwrap_or(0)),
            etag: header("etag").map(str::to_owned),
            last_modified: header("last-modified").map(str::to_owned),
        }
    }

    /// The tile has not changed, and this came with that answer.
    pub fn after(self, before: Self) -> Self {
        Self {
            etag: self.etag.or(before.etag),
            last_modified: self.last_modified.or(before.last_modified),
            ..self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_headers_say_how_long_a_tile_is_fresh() {
        let notes = |all: &[(&str, &str)]| {
            let header = |name: &str| {
                all.iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, value)| *value)
            };
            let notes = Notes::new(header, 1_000);
            (notes.fresh_until - 1_000, notes.usable_until - 1_000)
        };
        // As tile.openstreetmap.org answered on 2026-12-25. The date is older than the answer.
        let real = [
            (
                "cache-control",
                "max-age=12513, stale-while-revalidate=604800, stale-if-error=604800",
            ),
            ("expires", "Thu, 24 Dec 2026 23:35:41 GMT"),
            ("date", "Fri, 25 Dec 2026 22:36:09 GMT"),
            ("age", "730"),
        ];
        assert_eq!(notes(&real), (11_783, 616_583));
        let dates = [
            ("expires", "Fri, 25 Dec 2026 23:36:09 GMT"),
            ("date", "Fri, 25 Dec 2026 22:36:09 GMT"),
        ];
        assert_eq!(notes(&dates), (3_600, 3_600));
        assert_eq!(notes(&[("expires", "0")]).0, 0);
        let ask = "no-cache, max-age=9, stale-while-revalidate=9";
        assert_eq!(notes(&[("cache-control", ask)]), (0, 0));
        assert_eq!(notes(&[]).0, WEEK);
    }
}
