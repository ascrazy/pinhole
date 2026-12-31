//! Finds what kind of place it is, by what the mapper types.
//!
//! First come the common kinds, which the AI chooses from as well, and then all others that the iD
//! editor knows. Whatever else is a tag can be used too, because OpenStreetMap has no fixed list.

use std::{collections::HashMap, sync::LazyLock};

use pinhole_core::data::kinds::{KINDS, is_kind, kind_label};

/// One kind per line: its tags, its name and other words for it, with tabs in between.
const PRESETS: &str = include_str!("presets.tsv");

static ALL: LazyLock<Vec<Kind>> = LazyLock::new(all);

struct Kind {
    /// Such as `shop=beauty beauty=nails`.
    tags: &'static str,
    /// Shown below the tags, if they do not say it all.
    meaning: &'static str,
    common: bool,
    /// The names, in lower case.
    names: Vec<String>,
    /// Everything else to find it by, in lower case.
    words: String,
}

fn all() -> Vec<Kind> {
    let presets = PRESETS.lines().filter(|line| !line.starts_with('#'));
    let presets = presets.filter_map(|line| {
        let (tags, rest) = line.split_once('\t')?;
        Some((tags, rest.split_once('\t')?))
    });
    let mut presets: Vec<_> = presets.collect();
    let known: HashMap<_, _> = presets.iter().copied().collect();
    presets.retain(|(tags, _)| KINDS.iter().all(|(common, _)| common != tags));

    let common = KINDS.iter().map(|(tags, meaning)| {
        let (name, others) = known.get(tags).copied().unwrap_or_default();
        Kind::new(tags, meaning, name, others, true)
    });
    let others = presets.into_iter().map(|(tags, (name, others))| {
        let says_more = name.to_lowercase() != kind_label(tags);
        Kind::new(tags, if says_more { name } else { "" }, name, others, false)
    });
    let mut all: Vec<_> = common.chain(others).collect();
    all.sort_by(|a, b| a.names.cmp(&b.names));
    all
}

impl Kind {
    fn new(
        tags: &'static str,
        meaning: &'static str,
        name: &str,
        others: &str,
        common: bool,
    ) -> Self {
        let mut names = vec![kind_label(tags), name.to_lowercase()];
        names.retain(|name| !name.is_empty());
        Self {
            tags,
            meaning,
            common,
            names,
            words: format!("{meaning}\n{others}").to_lowercase(),
        }
    }

    /// How well it fits, with 0 as the best. None if it does not.
    fn rank(&self, words: &str) -> Option<u8> {
        let any = |fits: &dyn Fn(&str) -> bool| self.names.iter().any(|name| fits(name));
        if self.tags == words || any(&|name| name == words) {
            Some(0)
        } else if any(&|name| name.starts_with(words)) {
            Some(1)
        } else if any(&|name| name.contains(words)) || self.tags.contains(words) {
            Some(2)
        } else {
            self.words.contains(words).then_some(3)
        }
    }
}

/// A kind to choose.
#[derive(Debug, PartialEq, Eq)]
pub struct Found {
    pub tags: String,
    pub meaning: &'static str,
}

/// The kinds that fit the words, best first. Without any words, the common ones.
pub fn find(words: &str) -> Vec<Found> {
    let words = words.trim().to_lowercase();
    let typed = typed(&words);
    let words = typed.as_deref().unwrap_or(&words);
    let mut found: Vec<_> = ALL
        .iter()
        .filter(|kind| kind.common || !words.is_empty())
        .filter_map(|kind| Some(((kind.rank(words)?, !kind.common), kind)))
        .collect();
    found.sort_by_key(|(rank, _)| *rank);
    let found = found.into_iter().map(|(_, kind)| Found {
        tags: kind.tags.to_owned(),
        meaning: kind.meaning,
    });
    found.collect()
}

/// What the mapper typed, if it is a tag that no list has. It may well be a typing error.
pub fn unknown(words: &str) -> Option<String> {
    typed(words).filter(|tags| ALL.iter().all(|kind| kind.tags != tags))
}

/// Tags as someone types them on a phone, such as `Amenity = community centre`.
fn typed(words: &str) -> Option<String> {
    let words = words.to_lowercase();
    let mut sides = words.split('=').map(str::split_whitespace);
    let mut tags = sides.next()?.collect::<Vec<_>>().join("_");
    let mut sides = sides.peekable();
    while let Some(side) = sides.next() {
        let mut side: Vec<_> = side.collect();
        // The last word in front of another "=" is the next key.
        let key = sides.peek().and_then(|_| side.pop());
        tags = format!("{tags}={}", side.join("_"));
        if let Some(key) = key {
            tags = format!("{tags} {key}");
        }
    }
    is_kind(&tags).then_some(tags)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn first(words: &str) -> String {
        find(words).swap_remove(0).tags
    }

    #[test]
    fn kinds_are_found_by_what_they_mean() {
        assert_eq!(first("cafe"), "amenity=cafe");
        assert_eq!(first("bubble tea"), "amenity=cafe cuisine=bubble_tea");
        assert_eq!(first("nail"), "shop=beauty beauty=nails");
        assert_eq!(first("manicure"), "shop=beauty beauty=nails");
        assert_eq!(first("community"), "amenity=community_centre");
        assert_eq!(first("Plumber"), "craft=plumber");
        assert!(find("zzz").is_empty());
        assert_eq!(find("").len(), KINDS.len());
    }

    #[test]
    fn kinds_are_found_by_their_tags() {
        for words in [
            "amenity=community_centre",
            " Amenity = community centre ",
            "community_centre",
        ] {
            assert_eq!(first(words), "amenity=community_centre", "{words}");
            assert_eq!(unknown(words), None, "{words}");
        }
        assert_eq!(
            first("shop = beauty beauty = nails"),
            "shop=beauty beauty=nails"
        );
    }

    #[test]
    fn other_tags_can_be_used_too() {
        assert_eq!(unknown("Shop=puppet").unwrap(), "shop=puppet");
        let two = unknown("shop=puppet theatre second_hand=yes").unwrap();
        assert_eq!(two, "shop=puppet_theatre second_hand=yes");
        for words in ["", "puppet", "shop", "shop=", "=puppet", "building=yes"] {
            assert_eq!(unknown(words), None, "{words}");
        }
    }

    #[test]
    fn every_kind_is_one_that_the_backend_takes() {
        assert!(ALL.len() > 500);
        let mut seen = std::collections::HashSet::new();
        for kind in ALL.iter() {
            assert!(is_kind(kind.tags), "{}", kind.tags);
            assert!(seen.insert(kind.tags), "{} appears twice", kind.tags);
        }
    }
}
