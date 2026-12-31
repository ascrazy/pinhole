//! The facts of a ticket as the photo screen lists them.

use pinhole_core::data::{Area, Day, Fact, HoursRule, Owner};
use pinhole_design::Hours;

use crate::viewer::around;

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// As in [`Fact`].
    pub kind: String,
    /// The facts that it stands for.
    pub ids: Vec<String>,
    pub label: &'static str,
    pub value: Value,
    /// Hours that the app can compare with the map.
    pub is_hours: bool,
    pub certain: bool,
    /// Where it is on the photo.
    pub area: Option<Area>,
    /// The number on the photo, from 1, if it has a place there.
    pub number: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Text(String),
    /// Days and times.
    Hours(Vec<(String, String)>),
}

/// Facts about the business, and text on the photo that is not used.
#[derive(Debug, Default, PartialEq)]
pub struct Rows {
    pub about: Vec<Row>,
    pub unused: Vec<Row>,
}

/// In the order the screen shows them. What has a tag of its own is called by its key.
const LABELS: [(&str, &str); 13] = [
    ("name", "name"),
    ("category", "Type"),
    ("hours", "opening_hours"),
    ("phone", "phone"),
    ("website", "website"),
    ("email", "email"),
    ("wifi", "internet_access"),
    ("payment", "payment"),
    ("dogs", "dog"),
    ("parcels", "Parcels"),
    ("appointment", "reservation"),
    ("accessibility", "Accessibility"),
    ("notice", "Notice"),
];

pub fn rows(facts: &[Fact]) -> Rows {
    let mut rows = Rows::default();
    let place = |fact: &&Fact| {
        LABELS
            .iter()
            .position(|(kind, _)| *kind == fact.kind)
            .unwrap_or(LABELS.len())
    };
    let mut sorted: Vec<_> = facts.iter().collect();
    sorted.sort_by_key(place);
    for fact in sorted {
        let label = LABELS
            .iter()
            .find(|(kind, _)| *kind == fact.kind)
            .map_or("Other", |(_, label)| label);
        let value = match (&fact.hours, &fact.text) {
            // The days are not on the sign.
            (Some(_), Some(text)) if fact.days_guessed => Value::Text(text.clone()),
            (Some(rules), _) => Value::Hours(hours(rules)),
            (None, Some(text)) => Value::Text(text.clone()),
            (None, None) => continue,
        };
        let row = Row {
            kind: fact.kind.clone(),
            ids: vec![fact.id.clone()],
            label,
            value,
            is_hours: fact.hours.is_some(),
            certain: fact.certain,
            area: fact.area,
            number: None,
        };
        let list = if fact.owner == Owner::SomeoneElse || fact.temporary {
            &mut rows.unused
        } else {
            &mut rows.about
        };
        // Cards, coins and banknotes are one fact to the mapper.
        match list.last_mut() {
            Some(last) if fact.kind == "payment" && last.label == label => join(last, row),
            _ => list.push(row),
        }
    }
    let on_photo = rows.about.iter_mut().filter(|row| row.area.is_some());
    for (n, row) in on_photo.enumerate() {
        row.number = Some(n + 1);
    }
    rows
}

fn join(last: &mut Row, row: Row) {
    if let (Value::Text(all), Value::Text(more)) = (&mut last.value, &row.value) {
        *all += &format!(", {more}");
    }
    last.ids.extend(row.ids);
    last.certain &= row.certain;
    last.area = around(last.area.into_iter().chain(row.area));
}

/// The business's name, if the photo shows it.
pub fn name(facts: &[Fact]) -> Option<&str> {
    facts
        .iter()
        .find(|fact| fact.kind == "name")?
        .text
        .as_deref()
}

/// Days and times, line by line.
pub fn hours(rules: &[HoursRule]) -> Vec<(String, String)> {
    rules.iter().map(line).collect()
}

/// Hours that nothing happens to.
pub fn as_they_are(lines: &[(String, String)]) -> Vec<Hours> {
    let all = lines.iter().cloned();
    all.map(|(days, times)| Hours::same(days, times)).collect()
}

/// Like "Mon–Fri" and "9:00–20:00".
fn line(rule: &HoursRule) -> (String, String) {
    let time = |time: &str| time.strip_prefix('0').unwrap_or(time).to_owned();
    let times: Vec<_> = rule
        .intervals
        .iter()
        .map(|i| format!("{}–{}", time(&i.open), time(&i.close)))
        .collect();
    let times = if rule.closed {
        "closed".into()
    } else {
        times.join(", ")
    };
    (days(&rule.days), times)
}

const fn day(day: Day) -> &'static str {
    match day {
        Day::Mo => "Mon",
        Day::Tu => "Tue",
        Day::We => "Wed",
        Day::Th => "Thu",
        Day::Fr => "Fri",
        Day::Sa => "Sat",
        Day::Su => "Sun",
        Day::TradingSu => "Trading Sundays",
        Day::Ph => "Public holidays",
    }
}

/// Like "Mon–Fri" or "Sat, Sun".
pub fn days(all: &[Day]) -> String {
    const WEEK: [Day; 7] = [
        Day::Mo,
        Day::Tu,
        Day::We,
        Day::Th,
        Day::Fr,
        Day::Sa,
        Day::Su,
    ];
    if all == WEEK {
        return "Every day".into();
    }
    let index = |day: &Day| WEEK.iter().position(|d| d == day);
    let mut runs: Vec<(Day, Day)> = Vec::new();
    for next in all {
        match runs.last_mut() {
            Some((_, last))
                if index(next).is_some() && index(next) == index(last).map(|i| i + 1) =>
            {
                *last = *next
            }
            _ => runs.push((*next, *next)),
        }
    }
    let run = |(first, last): &(Day, Day)| match index(last)
        .unwrap_or(0)
        .saturating_sub(index(first).unwrap_or(0))
    {
        0 => day(*first).to_owned(),
        1 => format!("{}, {}", day(*first), day(*last)),
        _ => format!("{}–{}", day(*first), day(*last)),
    };
    runs.iter().map(run).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use pinhole_core::data::Interval;

    use super::*;

    fn fact(kind: &str, text: &str) -> Fact {
        Fact {
            id: String::new(),
            photo_id: String::new(),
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

    #[test]
    fn hours_read_like_a_sign() {
        let rule = |days: &[Day], times: &[(&str, &str)]| HoursRule {
            days: days.to_vec(),
            closed: times.is_empty(),
            intervals: times
                .iter()
                .map(|(open, close)| Interval {
                    open: (*open).into(),
                    close: (*close).into(),
                })
                .collect(),
        };
        use Day::*;
        for (days, times, expected) in [
            (
                &[Mo, Tu, We, Th, Fr][..],
                &[("09:00", "20:00")][..],
                ("Mon–Fri", "9:00–20:00"),
            ),
            (
                &[Sa, Su],
                &[("10:00", "14:00"), ("15:00", "18:30")],
                ("Sat, Sun", "10:00–14:00, 15:00–18:30"),
            ),
            (
                &[Mo, We, Th, Fr],
                &[("08:00", "24:00")],
                ("Mon, Wed–Fri", "8:00–24:00"),
            ),
            (
                &[TradingSu],
                &[("10:00", "16:00")],
                ("Trading Sundays", "10:00–16:00"),
            ),
            (&[Su, Ph], &[], ("Sun, Public holidays", "closed")),
        ] {
            let (days, times) = line(&rule(days, times));
            assert_eq!((days.as_str(), times.as_str()), expected);
        }
    }

    #[test]
    fn rows_are_sorted_and_foreign_or_dated_text_is_set_apart() {
        let foreign = Fact {
            owner: Owner::SomeoneElse,
            ..fact("phone", "509 197 000")
        };
        let dated = Fact {
            temporary: true,
            ..fact("notice", "24.12 closed")
        };
        let unsure = Fact {
            certain: false,
            ..fact("payment", "BLIK")
        };
        let facts = [
            dated,
            fact("power", "power bank"),
            fact("payment", "VISA"),
            foreign,
            unsure,
            fact("name", "Żabka"),
        ];
        let rows = rows(&facts);
        let labels = |rows: &[Row]| rows.iter().map(|row| row.label).collect::<Vec<_>>();
        assert_eq!(labels(&rows.about), ["name", "payment", "Other"]);
        assert_eq!(
            (&rows.about[1].value, rows.about[1].certain),
            (&Value::Text("VISA, BLIK".into()), false)
        );
        assert_eq!(labels(&rows.unused), ["phone", "Notice"]);
        assert_eq!(name(&facts), Some("Żabka"));
    }

    #[test]
    fn numbers_skip_facts_without_a_place() {
        let area = Some(Area {
            x: 0.1,
            y: 0.1,
            w: 0.1,
            h: 0.1,
        });
        let facts = [
            Fact {
                area,
                ..fact("name", "Żabka")
            },
            fact("category", "shop"),
            Fact {
                area,
                ..fact("phone", "22 1")
            },
        ];
        let numbers: Vec<_> = rows(&facts).about.iter().map(|row| row.number).collect();
        assert_eq!(numbers, [Some(1), None, Some(2)]);
    }
}
