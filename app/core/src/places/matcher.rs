//! Decides what follows from what a model says about a place.

use crate::data::{Fact, Match, Owner, PlaceAnswer, Tags};

use crate::rules::text::{self, Likeness};

/// From here on, the app settles an ordinary match of Jev by itself. In the comparison, no match at or
/// above this was wrong.
const SURE: f64 = 0.90;

/// Whether a model measures its chances. All others only state how sure they are, and one was 99% sure
/// of the wrong branch of a chain.
fn measures_chances(model: &str) -> bool {
    model.starts_with("typesafe/jev-")
}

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

/// Whether the sign can mean this place: the names agree or, without one on the map, the contacts.
fn agrees(facts: &[Fact], tags: &Tags) -> bool {
    names_agree(facts, tags).unwrap_or_else(|| contact_agrees(facts, tags))
}

/// Decides what to suggest, and whether the mapper has to confirm it. `others` are all other places
/// around the photo, also those that the model finds unlikely.
pub fn verdict<'a>(
    found: &Match,
    facts: &[Fact],
    best: Option<&Tags>,
    mut others: impl Iterator<Item = &'a Tags>,
) -> Verdict {
    let chance = found.places.first().map_or(0.0, |(_, chance)| *chance);
    let Some(tags) = best.filter(|_| chance >= found.none_chance) else {
        return Verdict {
            answer: PlaceAnswer::New,
            settled: false,
        };
    };
    // With another name on the map, it may have a new one, or another business may be there now.
    let settled = !found.renamed
        && agrees(facts, tags)
        && if measures_chances(&found.model) {
            chance >= SURE
        } else {
            // It may be another branch of the same chain.
            !others.any(|other| agrees(facts, other))
        };
    Verdict {
        answer: PlaceAnswer::Same,
        settled,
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
            model: "typesafe/jev-1.14.0".into(),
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
        // Another place with that name does not matter to a measured chance.
        let verdict = |found: &Match, facts: &[Fact], best: Option<&Tags>| {
            verdict(found, facts, best, [&same].into_iter())
        };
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

    #[test]
    fn a_stated_chance_settles_nothing() {
        let sign = [fact("name", "Żabka"), fact("phone", "799 111 997")];
        let gpt = |chance, renamed| Match {
            // `FINDS` in app/ai/src/chatgpt.rs
            model: "gpt-6-luna".into(),
            none_chance: 0.0,
            ..found(chance, renamed)
        };
        let settles = |found: &Match, best: &Tags, others: &[&Tags]| {
            let verdict = verdict(found, &sign, Some(best), others.iter().copied());
            assert_eq!(verdict.answer, PlaceAnswer::Same);
            verdict.settled
        };
        let shop = tags(&[("name", "Żabka"), ("shop", "convenience")]);
        let bakery = tags(&[("name", "Bakkerij"), ("shop", "bakery")]);
        let nameless = tags(&[("shop", "convenience")]);
        let by_phone = tags(&[("shop", "convenience"), ("phone", "+48 799 111 997")]);
        // However sure it is, only the names count.
        assert!(settles(&gpt(0.2, false), &shop, &[&bakery, &nameless]));
        assert!(!settles(&gpt(0.99, false), &shop, &[&bakery, &shop]));
        assert!(!settles(&gpt(0.99, false), &shop, &[&by_phone]));
        assert!(!settles(&gpt(0.99, true), &shop, &[]));
        assert!(!settles(&gpt(0.99, false), &bakery, &[]));
        assert!(!settles(&gpt(0.99, false), &nameless, &[]));
        assert!(settles(&gpt(0.99, false), &by_phone, &[&bakery]));
        // A model that nobody has tested is no exception.
        let unknown = Match {
            model: "m".into(),
            ..found(1.0, false)
        };
        assert!(!settles(&unknown, &shop, &[&shop]));
    }
}
