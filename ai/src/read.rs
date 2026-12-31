//! Reading a photo: what every model is asked, the JSON schema of its answer, and the translation of that
//! into facts.

use pinhole_core::data::{Area, Day, HoursRule, Interval, NewFact, Owner};
use serde::Deserialize;
use serde_json::{Value, json};

/// Change the number with the prompt or the schema.
pub const PROMPT_VERSION: i64 = 3;
pub const SCHEMA_VERSION: i64 = 3;
pub const PROMPT: &str = include_str!("prompt-v3.md");
pub const QUESTION: &str = "Read this photo.";

#[derive(Deserialize)]
struct Answer {
    name: Option<Found>,
    category: Option<String>,
    hours: Option<Hours>,
    facts: Vec<Other>,
    notices: Vec<Notice>,
}

#[derive(Deserialize)]
struct Found {
    value: String,
    quote: String,
    certainty: Certainty,
    #[serde(rename = "box")]
    frame: Frame,
}

#[derive(Deserialize)]
struct Hours {
    quote: String,
    certainty: Certainty,
    #[serde(rename = "box")]
    frame: Frame,
    not_representable: Option<String>,
    #[serde(default)]
    days_guessed: bool,
    rules: Vec<HoursRule>,
}

#[derive(Deserialize)]
struct Other {
    kind: String,
    owner: Owner,
    #[serde(flatten)]
    found: Found,
}

#[derive(Deserialize)]
struct Notice {
    quote: String,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Certainty {
    Clear,
    Unsure,
}

/// Sides from 0 to 1000.
#[derive(Deserialize)]
struct Frame {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

const KINDS: [&str; 10] = [
    "phone",
    "website",
    "email",
    "wifi",
    "payment",
    "dogs",
    "parcels",
    "appointment",
    "accessibility",
    "other",
];

pub fn schema() -> Value {
    fn object(properties: Value) -> Value {
        let names: Vec<_> = properties
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, _)| k)
            .collect();
        json!({ "type": "object", "required": names, "properties": properties,
                "additionalProperties": false })
    }
    let or_null = |schema: Value| json!({ "anyOf": [schema, { "type": "null" }] });
    let list = |schema: Value| json!({ "type": "array", "items": schema });
    let one_of = |values: &[&str]| json!({ "type": "string", "enum": values });
    let (text, side) = (json!({ "type": "string" }), json!({ "type": "integer" }));
    let frame = object(json!({ "left": side, "top": side, "right": side, "bottom": side }));
    let certainty = one_of(&["clear", "unsure"]);
    let days = one_of(&["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su", "TradingSu", "PH"]);
    let interval = object(json!({ "open": text, "close": text }));
    let rule = object(json!({
        "days": list(days), "closed": { "type": "boolean" }, "intervals": list(interval)
    }));
    object(json!({
        "name": or_null(object(json!({
            "value": text, "quote": text, "certainty": certainty, "box": frame
        }))),
        "category": or_null(text.clone()),
        "hours": or_null(object(json!({
            "quote": text, "certainty": certainty, "box": frame,
            "not_representable": or_null(text.clone()),
            "days_guessed": { "type": "boolean" }, "rules": list(rule)
        }))),
        "facts": list(object(json!({
            "kind": one_of(&KINDS), "value": text, "quote": text,
            "owner": one_of(&["business", "someone_else", "unsure"]),
            "certainty": certainty, "box": frame
        }))),
        "notices": list(object(json!({
            "quote": text,
            "about": one_of(&["holiday", "temporary", "closure", "moved", "other"])
        }))),
    }))
}

/// Translates an answer. Anything the app could not use safely becomes an error or is unsure.
pub fn facts(answer: &str) -> Result<Vec<NewFact>, serde_json::Error> {
    let answer: Answer = serde_json::from_str(answer)?;
    let mut all = Vec::new();
    if let Some(name) = answer.name {
        all.extend(found("name", Owner::Business, name));
    }
    if let Some(category) = filled(answer.category) {
        all.push(NewFact {
            kind: "category".into(),
            text: Some(category),
            hours: None,
            days_guessed: false,
            quote: None,
            owner: Owner::Business,
            certain: true,
            temporary: false,
            area: None,
        });
    }
    all.extend(answer.hours.and_then(hours));
    for other in answer.facts {
        let kind = if KINDS.contains(&other.kind.as_str()) {
            &other.kind
        } else {
            "other"
        };
        all.extend(found(kind, other.owner, other.found));
    }
    for notice in answer.notices {
        if let Some(quote) = filled(Some(notice.quote)) {
            all.push(NewFact {
                kind: "notice".into(),
                text: Some(quote.clone()),
                hours: None,
                days_guessed: false,
                quote: Some(quote),
                owner: Owner::Business,
                certain: true,
                temporary: true,
                area: None,
            });
        }
    }
    Ok(all)
}

/// More than any sign has.
const MOST_FACTS: usize = 100;
const LONGEST_TEXT: usize = 4000;

/// Whether facts that someone else read look like those of [`facts`]. If not, says why.
pub fn check(facts: &[NewFact]) -> Result<(), &'static str> {
    if facts.len() > MOST_FACTS {
        return Err("too many facts");
    }
    for fact in facts {
        let kind = fact.kind.as_str();
        if !KINDS.contains(&kind) && !["name", "category", "hours", "notice"].contains(&kind) {
            return Err("an unknown kind of fact");
        }
        let texts = [&fact.text, &fact.quote];
        if texts.into_iter().flatten().any(|t| t.len() > LONGEST_TEXT) {
            return Err("a text is too long");
        }
        if let Some(rules) = &fact.hours
            && (kind != "hours" || usable(rules.clone()).as_ref() != Some(rules))
        {
            return Err("impossible opening hours");
        }
        let is_part = |area: &Area| {
            let inside = |start: f64, length: f64| {
                start >= 0.0 && length > 0.0 && start + length <= 1.0 + 1e-6
            };
            inside(area.x, area.w) && inside(area.y, area.h)
        };
        if !fact.area.as_ref().is_none_or(is_part) {
            return Err("an area outside of the photo");
        }
    }
    Ok(())
}

fn filled(text: Option<String>) -> Option<String> {
    text.map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

fn found(kind: &str, owner: Owner, found: Found) -> Option<NewFact> {
    Some(NewFact {
        kind: kind.into(),
        text: Some(filled(Some(found.value))?),
        hours: None,
        days_guessed: false,
        quote: filled(Some(found.quote)),
        owner,
        certain: found.certainty == Certainty::Clear,
        temporary: false,
        area: area(&found.frame),
    })
}

fn hours(found: Hours) -> Option<NewFact> {
    let rules = usable(found.rules);
    let quote = filled(Some(found.quote));
    let days_guessed = found.days_guessed && rules.is_some();
    // Times that make no sense are shown as text, for the mapper to sort out. With guessed days, only
    // the text is what the sign says.
    let text = filled(found.not_representable).or_else(|| match &rules {
        Some(_) if !days_guessed => None,
        _ => quote.clone(),
    });
    if rules.is_none() && text.is_none() {
        return None;
    }
    Some(NewFact {
        kind: "hours".into(),
        certain: found.certainty == Certainty::Clear && rules.is_some(),
        text,
        hours: rules,
        days_guessed,
        quote,
        owner: Owner::Business,
        temporary: false,
        area: area(&found.frame),
    })
}

/// Checks and tidies the rules. None if there are none, or if any of them is impossible.
fn usable(rules: Vec<HoursRule>) -> Option<Vec<HoursRule>> {
    let mut seen = Vec::<Day>::new();
    let mut tidy = Vec::new();
    for mut rule in rules {
        rule.days.sort_unstable();
        rule.days.dedup();
        if rule.days.is_empty() || rule.days.iter().any(|day| seen.contains(day)) {
            return None;
        }
        seen.extend(&rule.days);
        if rule.closed != rule.intervals.is_empty() {
            return None;
        }
        for interval in &mut rule.intervals {
            *interval = Interval {
                open: time(&interval.open)?,
                close: time(&interval.close)?,
            };
        }
        tidy.push(rule);
    }
    tidy.sort_by(|a, b| a.days.cmp(&b.days));
    (!tidy.is_empty()).then_some(tidy)
}

/// `9:00` and `09:00` both become `09:00`.
fn time(text: &str) -> Option<String> {
    let (hours, minutes) = text.trim().split_once(':')?;
    if minutes.len() != 2 || !text.is_ascii() {
        return None;
    }
    let (hours, minutes): (u8, u8) = (hours.parse().ok()?, minutes.parse().ok()?);
    let possible = minutes < 60 && (hours < 24 || (hours == 24 && minutes == 0));
    possible.then(|| format!("{hours:02}:{minutes:02}"))
}

fn area(frame: &Frame) -> Option<Area> {
    let side = |value: f64| (value / 1000.0).clamp(0.0, 1.0);
    let (x, y) = (side(frame.left), side(frame.top));
    let (w, h) = (side(frame.right) - x, side(frame.bottom) - y);
    (w > 0.0 && h > 0.0).then_some(Area { x, y, w, h })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn read(answer: Value) -> Vec<NewFact> {
        facts(&answer.to_string()).unwrap()
    }

    fn with_hours(rules: Value) -> NewFact {
        let hours = json!({ "quote": "pon-pt 9-17", "certainty": "clear", "not_representable": null,
            "box": { "left": 100, "top": 200, "right": 300, "bottom": 400 }, "rules": rules });
        let answer =
            json!({ "name": null, "category": " ", "hours": hours, "facts": [], "notices": [] });
        read(answer).remove(0)
    }

    #[test]
    fn hours_are_checked_and_tidied() {
        let fact = with_hours(json!([
            { "days": ["TradingSu"], "closed": false, "intervals": [{ "open": "10:00", "close": "16:00" }] },
            { "days": ["Tu", "Mo", "Mo"], "closed": false, "intervals": [{ "open": "9:00", "close": "24:00" }] },
        ]));
        let rules = fact.hours.unwrap();
        assert_eq!(rules[0].days, [Day::Mo, Day::Tu]);
        assert_eq!(
            (
                rules[0].intervals[0].open.as_str(),
                rules[0].intervals[0].close.as_str()
            ),
            ("09:00", "24:00")
        );
        assert_eq!(rules[1].days, [Day::TradingSu]);
        assert!(fact.certain);
        assert_eq!(
            fact.area.unwrap(),
            Area {
                x: 0.1,
                y: 0.2,
                w: 0.3 - 0.1,
                h: 0.4 - 0.2
            }
        );
        for impossible in [
            json!([]),
            json!([{ "days": [], "closed": false, "intervals": [{ "open": "9:00", "close": "17:00" }] }]),
            json!([{ "days": ["Mo"], "closed": false, "intervals": [] }]),
            json!([{ "days": ["Mo"], "closed": false, "intervals": [{ "open": "9", "close": "17" }] }]),
            json!([{ "days": ["Mo"], "closed": false, "intervals": [{ "open": "09:00", "close": "25:00" }] }]),
            json!([{ "days": ["Mo"], "closed": true, "intervals": [] },
                   { "days": ["Mo"], "closed": true, "intervals": [] }]),
        ] {
            let fact = with_hours(impossible);
            assert_eq!((fact.hours, fact.certain), (None, false));
            assert_eq!(
                fact.text.as_deref(),
                Some("pon-pt 9-17"),
                "the sign's text remains"
            );
        }
    }

    #[test]
    fn guessed_days_keep_the_text_on_the_sign() {
        let hours = |rules: Value| {
            let hours = json!({ "quote": "7:30 - 18:00", "certainty": "clear",
                "not_representable": null, "days_guessed": true, "rules": rules,
                "box": { "left": 0, "top": 0, "right": 9, "bottom": 9 } });
            read(
                json!({ "name": null, "category": null, "hours": hours, "facts": [],
                "notices": [] }),
            )
            .remove(0)
        };
        let fact = hours(json!([{ "days": ["Mo", "Tu"], "closed": false,
            "intervals": [{ "open": "7:30", "close": "18:00" }] }]));
        assert!(fact.days_guessed && fact.certain && fact.hours.is_some());
        assert_eq!(fact.text.as_deref(), Some("7:30 - 18:00"));
        assert!(!hours(json!([])).days_guessed, "there are no days");
    }

    #[test]
    fn facts_keep_their_owner_and_place() {
        let phone = |owner: &str, right: i32| {
            json!({ "kind": "phone", "value": "509 197 000",
            "quote": "509 197 000", "owner": owner, "certainty": "unsure",
            "box": { "left": 500, "top": 0, "right": right, "bottom": 1200 } })
        };
        let all = read(json!({
            "name": { "value": "Żabka", "quote": "żabka", "certainty": "clear",
                      "box": { "left": 0, "top": 0, "right": 1000, "bottom": 1000 } },
            "category": "convenience store", "hours": null,
            "facts": [phone("someone_else", 700), phone("business", 500)],
            "notices": [{ "quote": "24.12 nieczynne", "about": "holiday" }, { "quote": "", "about": "other" }],
        }));
        let kinds: Vec<_> = all.iter().map(|fact| fact.kind.as_str()).collect();
        assert_eq!(kinds, ["name", "category", "phone", "phone", "notice"]);
        assert_eq!((all[2].owner, all[2].certain), (Owner::SomeoneElse, false));
        assert_eq!(all[2].area.unwrap().h, 1.0, "sides stay inside the photo");
        assert_eq!(all[3].area, None, "an empty box is no place");
        assert!(all[4].temporary && !all[0].temporary);
    }

    #[test]
    fn what_the_phone_reports_is_checked() {
        let hours = with_hours(json!([
            { "days": ["Tu", "Mo"], "closed": false, "intervals": [{ "open": "9:00", "close": "17:00" }] },
        ]));
        assert_eq!(check(std::slice::from_ref(&hours)), Ok(()));
        let wrong = |change: fn(&mut NewFact)| {
            let mut fact = hours.clone();
            change(&mut fact);
            check(&[fact]).is_err()
        };
        assert!(wrong(|fact| fact.kind = "tags".into()));
        assert!(
            wrong(|fact| fact.kind = "name".into()),
            "a name has no hours"
        );
        assert!(wrong(|fact| fact.quote = Some("a".repeat(5000))));
        assert!(wrong(|fact| fact.hours = Some(Vec::new())));
        assert!(wrong(|fact| {
            for rule in fact.hours.iter_mut().flatten() {
                rule.intervals[0].open = "9".into();
            }
        }));
        assert!(wrong(|fact| fact.area = Some(Area {
            x: 0.9,
            y: 0.0,
            w: 0.5,
            h: 0.5
        })));
        assert!(wrong(|fact| fact.area = Some(Area {
            x: f64::NAN,
            y: 0.0,
            w: 0.5,
            h: 0.5
        })));
        assert!(check(&vec![hours.clone(); 101]).is_err());
    }

    #[test]
    fn every_property_is_required_as_strict_mode_wants() {
        fn check(schema: &Value) {
            if let Some(properties) = schema["properties"].as_object() {
                assert_eq!(
                    schema["required"].as_array().unwrap().len(),
                    properties.len()
                );
                assert_eq!(schema["additionalProperties"], false);
            }
            match schema {
                Value::Object(map) => map.values().for_each(check),
                Value::Array(list) => list.iter().for_each(check),
                _ => {}
            }
        }
        check(&schema());
    }
}
