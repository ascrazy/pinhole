//! Asks a decision model which nearby place a sign belongs to.
//!
//! It gets the text on the sign and public map data, but neither the photo nor its position.

use std::collections::BTreeMap;

use pinhole_api::{Fact, HoursRule, ObjectId, Owner, PlaceAnswer, Tags, kinds::KINDS};
use serde_json::{Map, Value, json};

use super::{Element, kind};
use crate::{
    gateway::Gateway,
    remote::RemoteError,
    rules::text::{self, Likeness},
};

/// From here on, the app settles an ordinary match by itself. In the comparison, no match at or
/// above this was wrong.
const SURE: f64 = 0.90;
const NONE: &str = "none";

const PLACE: &str = "Which place in OpenStreetMap is the business on the sign?
- The photo's position can be wrong by up to 200 metres, so a longer distance alone does not rule out a place.
- The place may be listed without a name, under a former name, or with its name in another language. Then the same
  kind of business with the same opening hours is strong evidence.
- Opening hours change, so different hours alone do not rule out a place with the same name.
- If several branches of the same chain fit, choose the closest one.
- If no place is plausibly this business, choose \"none\". A similar kind of business is not enough.";
const NO_PLACE: &str = "None of these places is the business on the sign.";
const RELATION: &str = "How is the business on the sign listed in OpenStreetMap?";
const RELATIONS: [(&str, &str); 3] = [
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
const KIND: &str = "What kind of business does the sign show? Choose the OpenStreetMap tag that \
                    fits best. Use the name, the category and everything else on the sign.";
const OTHER: &str = "other";

#[derive(Clone)]
pub struct Matcher {
    gateway: Gateway,
    model: String,
}

/// What the model thinks of the places.
#[derive(Debug, Clone, PartialEq)]
pub struct Match {
    /// Every place with its chance, likeliest first.
    pub places: Vec<(ObjectId, f64)>,
    pub none_chance: f64,
    pub renamed: bool,
    pub kind: Option<String>,
}

/// A complete answer. What it says about the places may still be unusable.
#[derive(Debug)]
pub struct Reply {
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub found: Result<Match, RemoteError>,
}

/// What follows from a match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verdict {
    pub answer: PlaceAnswer,
    /// False if the mapper has to confirm it.
    pub settled: bool,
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

fn describe(tags: &Tags, metres: f64) -> String {
    let name = tags.get("name");
    let what = kind(tags).map(|(key, value)| format!("{value} {key}").replace('_', " "));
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

/// Of equal length, so that they sort by distance like the places.
fn id(n: usize) -> String {
    format!("p{n:03}")
}

fn choice<'a>(instructions: &str, options: impl IntoIterator<Item = (&'a str, &'a str)>) -> Value {
    let criteria: Map<_, _> = options
        .into_iter()
        .map(|(value, text)| (value.to_owned(), text.into()))
        .collect();
    json!({ "type": "choice", "instructions": instructions, "criteria": criteria })
}

impl Matcher {
    pub fn new(gateway: Gateway, model: &str) -> Self {
        Self {
            gateway,
            model: model.to_owned(),
        }
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    fn body(&self, sign: &Map<String, Value>, places: &[(Element, f64)]) -> Value {
        let ids: Vec<_> = (1..=places.len()).map(id).collect();
        let listed: Map<_, _> = ids
            .iter()
            .zip(places)
            .map(|(id, (place, metres))| (id.clone(), describe(&place.tags, *metres).into()))
            .collect();
        let names = places
            .iter()
            .map(|(place, _)| place.tags.get("name").map_or("(no name)", String::as_str));
        let options = ids.iter().map(String::as_str).zip(names);
        let kinds = KINDS.iter().map(|(tag, meaning)| {
            let value = tag.split_once('=').map_or(*tag, |(_, value)| value);
            (*tag, if meaning.is_empty() { value } else { meaning })
        });
        let mut questions = json!({
            "kind": choice(KIND, kinds.chain([(OTHER, "None of these kinds fits.")])),
        });
        if !places.is_empty() {
            questions["place"] = choice(PLACE, options.chain([(NONE, NO_PLACE)]));
            questions["relation"] = choice(RELATION, RELATIONS);
        }
        json!({ "model": self.model, "input": {
            "state": { "sign": sign, "places": listed }, "questions": questions,
        }})
    }

    /// `places` come with their distance, and may be empty.
    pub async fn ask(
        &self,
        sign: &Map<String, Value>,
        places: &[(Element, f64)],
    ) -> Result<Reply, RemoteError> {
        let mut raw = self.gateway.post("run", &self.body(sign, places)).await?;
        // The answer comes wrapped once or twice.
        while raw["result"].is_object() {
            raw = raw["result"].take();
        }
        Ok(Reply {
            input_tokens: raw["usage"]["input_tokens"].as_i64(),
            output_tokens: raw["usage"]["output_tokens"].as_i64(),
            found: found(&raw["answers"], places),
        })
    }
}

fn found(answers: &Value, places: &[(Element, f64)]) -> Result<Match, RemoteError> {
    let chances: BTreeMap<String, f64> = if places.is_empty() {
        BTreeMap::from([(NONE.to_owned(), 1.0)])
    } else {
        serde_json::from_value(answers["place"]["probabilities"].clone())
            .map_err(|error| RemoteError::bad_answer(format!("no chances: {error}")))?
    };
    let mut found = Vec::new();
    for (n, (place, _)) in places.iter().enumerate() {
        let chance = chances.get(&id(n + 1)).copied().unwrap_or(0.0);
        found.push((place.object, chance.clamp(0.0, 1.0)));
    }
    // Stable, so equal chances stay sorted by distance.
    found.sort_by(|a, b| b.1.total_cmp(&a.1));
    let kind = answers["kind"]["choice"].as_str().unwrap_or(OTHER);
    Ok(Match {
        places: found,
        none_chance: chances.get(NONE).copied().unwrap_or(0.0).clamp(0.0, 1.0),
        renamed: answers["relation"]["choice"] == "renamed",
        kind: KINDS
            .iter()
            .any(|(known, _)| *known == kind)
            .then(|| kind.to_owned()),
    })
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
    use pinhole_api::{Day, Interval};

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
            places: vec![("node/1".parse().unwrap(), chance)],
            none_chance: 1.0 - chance,
            renamed,
            kind: None,
        }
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
