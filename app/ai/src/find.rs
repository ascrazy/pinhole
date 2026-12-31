//! Finding a place: which business near a photo its sign belongs to.
//!
//! The model gets the text on the sign and public map data, but neither the photo nor its position.

use pinhole_core::data::{
    Fact, HoursRule, Nearby, Owner, Tags,
    kinds::{KINDS, business},
};
use serde_json::{Map, Value};

pub(crate) const PLACE: &str = "Which place in OpenStreetMap is the business on the sign?
- The photo's position can be wrong by up to 200 metres, so a longer distance alone does not rule out a place.
- The place may be listed without a name, under a former name, or with its name in another language. Then the same
  kind of business with the same opening hours is strong evidence.
- Opening hours change, so different hours alone do not rule out a place with the same name.
- If several branches of the same chain fit, choose the closest one.
- If no place is plausibly this business, choose \"none\". A similar kind of business is not enough.";
pub(crate) const NO_PLACE: &str = "None of these places is the business on the sign.";
pub(crate) const RELATION: &str = "How is the business on the sign listed in OpenStreetMap?";
pub(crate) const RELATIONS: [(&str, &str); 3] = [
    (
        "same",
        "Listed under this name, perhaps spelled or worded differently, or without any name.",
    ),
    (
        "renamed",
        "Listed under a former name: the same business, but the sign now has another name.",
    ),
    ("not_listed", "None of the places is this business."),
];
pub(crate) const KIND: &str = "What kind of business does the sign show? Choose the OpenStreetMap tag that \
                    fits best. Use the name, the category and everything else on the sign.";
/// The answer that no place, or no kind, fits.
pub(crate) const NONE: &str = "none";
pub(crate) const OTHER: &str = "other";

/// How the question calls a place, counted from 1. Of equal length, so that they sort by distance like the
/// places.
pub(crate) fn id(n: usize) -> String {
    format!("p{n:03}")
}

/// Every place by its ID, in one line of text.
pub(crate) fn listed(places: &[Nearby]) -> Map<String, Value> {
    let line = |place: &Nearby| describe(&place.tags, place.distance_m).into();
    let ids = (1..).map(id);
    ids.zip(places.iter().map(line)).collect()
}

/// All kinds of businesses to choose from, and what they mean.
pub(crate) fn kinds() -> impl Iterator<Item = (&'static str, &'static str)> {
    let kinds = KINDS.iter().map(|(tag, meaning)| {
        let value = tag.split_once('=').map_or(*tag, |(_, value)| value);
        (*tag, if meaning.is_empty() { value } else { meaning })
    });
    kinds.chain([(OTHER, "None of these kinds fits.")])
}

/// The tag that a model chose. None if it is not one of ours.
pub(crate) fn known_kind(kind: &str) -> Option<String> {
    let is_known = KINDS.iter().any(|(known, _)| *known == kind);
    is_known.then(|| kind.to_owned())
}

/// The sign's facts that help to recognise a business. Empty if there are none.
pub fn sign(facts: &[Fact]) -> Map<String, Value> {
    let mut sign = Map::new();
    for fact in facts {
        let useful = ["name", "category", "hours", "phone", "website"];
        if fact.owner == Owner::SomeoneElse || fact.temporary || !useful.contains(&&*fact.kind) {
            continue;
        }
        let hours = fact.hours.as_deref().map(hours);
        let Some(mut value) = hours.or_else(|| fact.text.clone()) else {
            continue;
        };
        if fact.days_guessed {
            value.push_str(" (days guessed)");
        }
        if !fact.certain {
            value.push_str(" (not sure)");
        }
        sign.insert(fact.kind.clone(), value.into());
    }
    sign
}

fn hours(rules: &[HoursRule]) -> String {
    let rule = |rule: &HoursRule| {
        let days: Vec<_> = rule.days.iter().map(|day| day.as_str()).collect();
        let times: Vec<_> = rule
            .intervals
            .iter()
            .map(|time| format!("{}-{}", time.open, time.close))
            .collect();
        let times = if times.is_empty() {
            "closed".into()
        } else {
            times.join(",")
        };
        format!("{} {times}", days.join(","))
    };
    rules.iter().map(rule).collect::<Vec<_>>().join("; ")
}

/// A place as one line of text.
pub fn describe(tags: &Tags, metres: f64) -> String {
    let name = tags.get("name");
    let what = business(tags).map(|(key, value)| format!("{value} {key}").replace('_', " "));
    let mut parts = vec![name.cloned().unwrap_or_else(|| "(no name)".into())];
    parts.extend(what);
    for key in ["alt_name", "old_name", "brand", "operator"] {
        if let Some(value) = tags.get(key).filter(|value| Some(*value) != name) {
            parts.push(format!("{} {value}", key.replace('_', " ")));
        }
    }
    parts.push(match tags.get("opening_hours") {
        Some(hours) => format!("hours {hours}"),
        None => "hours unknown".into(),
    });
    for key in ["phone", "contact:phone", "website", "contact:website"] {
        parts.extend(tags.get(key).cloned());
    }
    format!("{}; {metres:.0} m away", parts.join("; "))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use pinhole_core::data::{Day, Interval};
    use serde_json::json;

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

    #[test]
    fn the_model_gets_the_sign_in_words() {
        let hours = Fact {
            text: None,
            certain: false,
            hours: Some(vec![
                HoursRule {
                    days: vec![Day::Mo, Day::Tu],
                    closed: false,
                    intervals: vec![Interval {
                        open: "09:00".into(),
                        close: "17:00".into(),
                    }],
                },
                HoursRule {
                    days: vec![Day::Su],
                    closed: true,
                    intervals: vec![],
                },
            ]),
            ..fact("hours", "")
        };
        let foreign = Fact {
            owner: Owner::SomeoneElse,
            ..fact("phone", "1")
        };
        let sign = sign(&[
            fact("name", "Zielony Koszyk"),
            hours,
            foreign,
            fact("wifi", "yes"),
        ]);
        assert_eq!(
            Value::from(sign),
            json!({ "name": "Zielony Koszyk", "hours": "Mo,Tu 09:00-17:00; Su closed (not sure)" })
        );
    }

    #[test]
    fn the_model_gets_places_in_words() {
        let place = tags(&[
            ("name", "Café Nero"),
            ("brand", "Café Nero"),
            ("operator", "Green Coffee"),
            ("amenity", "fast_food"),
            ("contact:phone", "+48 1"),
        ]);
        assert_eq!(
            describe(&place, 12.4),
            "Café Nero; fast food amenity; operator Green Coffee; hours unknown; +48 1; 12 m away"
        );
        assert_eq!(
            describe(&tags(&[("shop", "yes"), ("opening_hours", "24/7")]), 3.0),
            "(no name); yes shop; hours 24/7; 3 m away"
        );
    }
}
