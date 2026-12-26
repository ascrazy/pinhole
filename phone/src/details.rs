//! What an edit does to a place, detail by detail, and what it leaves as it is.

use osm_companion_api::{Action, Decision, Deed, HoursRule, PlaceAnswer, Ticket, kinds};

use crate::{
    facts::{self, Value},
    labels::full_date,
    review::{self, Ask, Step, key_title, one_line, plain},
};

/// What happens to a detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    Changed,
    Added,
    Removed,
    Stays,
}

impl Fate {
    pub const ALL: [Self; 4] = [Self::Changed, Self::Added, Self::Removed, Self::Stays];

    /// None if nothing happens.
    pub fn deed(self) -> Option<Deed> {
        match self {
            Self::Changed => Some(Deed::Changed),
            Self::Added => Some(Deed::Added),
            Self::Removed => Some(Deed::Deleted),
            Self::Stays => None,
        }
    }
}

/// One line of the summary.
#[derive(Debug, Clone, PartialEq)]
pub struct Detail {
    /// The tag, or the first of several that belong together.
    pub key: String,
    pub title: String,
    /// What the map says, if that goes away.
    pub old: Option<String>,
    /// What the map says after the edit.
    pub new: Option<String>,
    pub fate: Fate,
    /// Why it stays, if there is a reason.
    pub note: Option<&'static str>,
    /// The step that decides about it.
    pub step: Option<String>,
}

/// What a tag is about, in words if it is a common one.
pub fn title(key: &str) -> String {
    let title = match key {
        _ if kinds::KEYS.contains(&key) => "Type",
        "check_date" => "Last checked",
        "check_date:opening_hours" => "Opening hours last checked",
        "addr:street" => "Street",
        "addr:housenumber" => "House number",
        "addr:postcode" => "Postcode",
        "addr:city" => "City",
        "level" => "Floor",
        "wheelchair" => "Wheelchair access",
        _ => return key_title(key),
    };
    title.into()
}

/// The value of a tag, in words if it is a common one.
pub fn words(key: &str, value: &str) -> String {
    if kinds::KEYS.contains(&key) {
        return kinds::label(key, value);
    }
    if key.starts_with("check_date") {
        return full_date(value);
    }
    // The title says only that it is about paying.
    if let Some(way) = key.strip_prefix("payment:") {
        let way = way.replace('_', " ");
        let (first, rest) = way.split_at(way.chars().next().map_or(0, char::len_utf8));
        let way = format!("{}{rest}", first.to_uppercase());
        return if value == "yes" {
            way
        } else {
            format!("{way}: {value}")
        };
    }
    plain(value).to_owned()
}

fn hours_or(rules: Option<&Vec<HoursRule>>, key: &str, value: &str) -> String {
    rules.map_or_else(
        || words(key, value),
        |rules| one_line(&Value::Hours(facts::hours(rules))),
    )
}

/// Where a tag stands in the list. The same everywhere, so that mappers learn where to look.
fn rank(key: &str) -> usize {
    const ORDER: [&str; 11] = [
        "name",
        "type",
        "opening_hours",
        "phone",
        "mobile",
        "website",
        "url",
        "email",
        "addr",
        "level",
        "wheelchair",
    ];
    if kinds::KEYS.contains(&key) {
        return 1;
    }
    let first = key.trim_start_matches("contact:").split(':').next();
    match first {
        Some("payment") => ORDER.len() + 1,
        Some("check_date") => ORDER.len() + 2,
        first => ORDER
            .iter()
            .position(|known| Some(*known) == first)
            .unwrap_or(ORDER.len()),
    }
}

/// The keys under which the map can have what a sign says.
fn keys_of(kind: &str) -> &'static [&'static str] {
    match kind {
        "name" => &["name"],
        "hours" => &["opening_hours"],
        "phone" => &["phone", "contact:phone", "mobile", "contact:mobile"],
        "website" => &["website", "contact:website", "url"],
        "email" => &["email", "contact:email"],
        _ => &[],
    }
}

/// Everything the map says about the place after the edit, and what it does not say any more.
pub fn details(ticket: &Ticket) -> Vec<Detail> {
    let Some(place) = &ticket.place else {
        return Vec::new();
    };
    let steps = review::sort(ticket).steps;
    let step_of = |key: &str| {
        let decides = |step: &&Step| step.changes.iter().any(|change| change.key == key);
        steps.iter().find(decides).map(|step| step.id.clone())
    };
    let mut all = Vec::new();
    for change in &ticket.changes {
        if change.decision != Decision::Accepted {
            continue;
        }
        let key = change.key.as_str();
        let old = change.old.as_deref();
        let new = change
            .value
            .as_deref()
            .filter(|_| change.action == Action::Set);
        let fate = match (old, new) {
            (None, None) => continue,
            (Some(old), Some(new)) if old == new => continue,
            (Some(_), Some(_)) => Fate::Changed,
            (None, _) => Fate::Added,
            (_, None) => Fate::Removed,
        };
        all.push(Detail {
            key: key.into(),
            title: title(key),
            old: old.map(|old| hours_or(change.old_hours.as_ref(), key, old)),
            new: new.map(|new| hours_or(change.new_hours.as_ref(), key, new)),
            fate,
            note: None,
            step: step_of(key),
        });
    }
    one_type(&mut all);

    let is_edited = |key: &str| {
        let mut changes = ticket.changes.iter();
        changes.any(|c| {
            c.key == key
                && c.decision == Decision::Accepted
                && (c.action == Action::Remove || c.value != c.old)
        })
    };
    let mut address = place.tags.clone();
    address.retain(|key, _| ADDRESS.contains(&key.as_str()) && !is_edited(key));
    for (key, value) in &place.tags {
        if is_edited(key) || address.contains_key(key) {
            continue;
        }
        let hours = place.hours.as_ref().filter(|_| key == "opening_hours");
        let same = steps.iter().find(|step| agrees(step, key, ticket));
        let step = step_of(key);
        all.push(Detail {
            key: key.clone(),
            title: title(key),
            old: None,
            new: Some(hours_or(hours, key, value)),
            fate: Fate::Stays,
            note: match (&step, same) {
                // The date of the hours is no decision of its own.
                (Some(_), _) if key.starts_with("check_date") => None,
                (Some(_), _) => Some("You kept this"),
                (None, Some(_)) => Some("✓ Matches the sign"),
                (None, None) => None,
            },
            step: step.or_else(|| same.map(|step| step.id.clone())),
        });
    }
    if !address.is_empty() {
        let part = |key: &str| address.get(key).map(String::as_str);
        let both = |a, b| [part(a), part(b)].into_iter().flatten().collect::<Vec<_>>();
        let lines = [
            both("addr:street", "addr:housenumber").join(" "),
            both("addr:postcode", "addr:city").join(" "),
        ];
        let lines: Vec<_> = lines.into_iter().filter(|line| !line.is_empty()).collect();
        all.push(Detail {
            key: "addr".into(),
            title: "Address".into(),
            old: None,
            new: Some(lines.join(", ")),
            fate: Fate::Stays,
            note: None,
            step: None,
        });
    }
    all.sort_by(|a, b| (rank(&a.key), &a.key).cmp(&(rank(&b.key), &b.key)));
    // The old place is deleted with everything the map says about it.
    if let Some(old) = &place.replaces {
        all.insert(
            0,
            Detail {
                key: "replaces".into(),
                title: "Old place".into(),
                old: Some(review::old_name(&old.tags)),
                new: None,
                fate: Fate::Removed,
                note: None,
                step: None,
            },
        );
    }
    all
}

/// The parts of an address that make one line.
const ADDRESS: [&str; 4] = [
    "addr:street",
    "addr:housenumber",
    "addr:postcode",
    "addr:city",
];

/// Another type can have another key, such as `amenity` instead of `shop`. To the mapper, that is
/// one change.
fn one_type(all: &mut Vec<Detail>) {
    let find = |all: &[Detail], fate| {
        let is_type = |detail: &Detail| kinds::KEYS.contains(&detail.key.as_str());
        all.iter().position(|d| is_type(d) && d.fate == fate)
    };
    let (Some(old), Some(new)) = (find(all, Fate::Removed), find(all, Fate::Added)) else {
        return;
    };
    all[new].old = all[old].old.take();
    all[new].fate = Fate::Changed;
    all.remove(old);
}

/// Whether a step says that the sign shows this tag of the map.
fn agrees(step: &Step, key: &str, ticket: &Ticket) -> bool {
    let Some(place) = ticket.place.as_ref().filter(|_| step.ask == Ask::Nothing) else {
        return false;
    };
    // The app does not ask about another email address.
    let is_shown = |key: &str| {
        let mapped = place.tags.get(key).map(|email| email.trim().to_lowercase());
        let mut facts = ticket.facts.iter().filter(|fact| fact.kind == "email");
        facts.any(|fact| fact.text.as_ref().map(|email| email.trim().to_lowercase()) == mapped)
    };
    place.answer == PlaceAnswer::Same
        && step.kinds.iter().any(|kind| {
            let keys = keys_of(kind);
            let mapped = keys.iter().filter(|key| place.tags.contains_key(**key));
            // With two numbers on the map, the phone does not know which one the sign shows.
            keys.contains(&key) && mapped.count() == 1 && (kind != "email" || is_shown(key))
        })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use osm_companion_api::{Change, Day, Interval, Replaced, Tags};

    use super::*;
    use crate::review::tests::{answered, change, fact};
    use Decision::{Accepted, Rejected};

    fn tags(all: &[(&str, &str)]) -> Tags {
        let owned = all.iter().map(|(key, value)| (*key, *value));
        owned.map(|(k, v)| (k.to_owned(), v.to_owned())).collect()
    }

    fn mapped(all: &[(&str, &str)], changes: Vec<Change>) -> Ticket {
        let mut ticket = answered("t", PlaceAnswer::Same, changes);
        ticket.place.as_mut().unwrap().tags = tags(all);
        ticket
    }

    fn replace(key: &str, old: &str, new: &str, decision: Decision) -> Change {
        Change {
            old: Some(old.into()),
            ..change(key, Some(new), decision)
        }
    }

    fn short(all: &[Detail]) -> Vec<(&str, Fate, Option<&str>, Option<&str>)> {
        let line = |d: &Detail| (d.fate, d.note);
        all.iter()
            .map(|d| (d.key.as_str(), line(d).0, d.new.as_deref(), line(d).1))
            .collect()
    }

    #[test]
    fn everything_on_the_map_is_listed_with_what_happens_to_it() {
        let mut ticket = mapped(
            &[
                ("ref:x", "7"),
                ("addr:street", "Long Street"),
                ("addr:housenumber", "4"),
                ("addr:city", "Town"),
                ("shop", "tea"),
                ("name", "Thaim Massage"),
                ("phone", "+48 1"),
                ("website", "https://old.pl"),
                ("check_date", "2025-03-02"),
            ],
            vec![
                replace("phone", "+48 1", "+48 2", Rejected),
                change("website", None, Accepted),
                change("email", Some("a@b.pl"), Accepted),
                replace("check_date", "2025-03-02", "2026-12-24", Accepted),
                // An extra that was not added is not on the map, before or after.
                Change {
                    optional: true,
                    ..change("dog", Some("yes"), Rejected)
                },
            ],
        );
        ticket.changes[1].old = Some("https://old.pl".into());
        let all = details(&ticket);
        assert_eq!(
            short(&all),
            [
                (
                    "name",
                    Fate::Stays,
                    Some("Thaim Massage"),
                    Some("✓ Matches the sign")
                ),
                ("shop", Fate::Stays, Some("tea"), None),
                ("phone", Fate::Stays, Some("+48 1"), Some("You kept this")),
                ("website", Fate::Removed, None, None),
                ("email", Fate::Added, Some("a@b.pl"), None),
                ("addr", Fate::Stays, Some("Long Street 4, Town"), None),
                ("ref:x", Fate::Stays, Some("7"), None),
                ("check_date", Fate::Changed, Some("24 Dec 2026"), None),
            ]
        );
        assert_eq!(all[3].old.as_deref(), Some("old.pl"));
        assert_eq!(all[0].step.as_deref(), Some("name"));
        assert_eq!(all[2].step.as_deref(), Some("phone"));
        assert_eq!(all[6].title, "ref:x", "mappers know the others");
    }

    #[test]
    fn hours_are_in_words_before_and_after() {
        let rules = |open: &str| {
            Some(vec![HoursRule {
                days: vec![Day::Mo, Day::Tu],
                closed: false,
                intervals: vec![Interval {
                    open: open.into(),
                    close: "17:00".into(),
                }],
            }])
        };
        let new = Change {
            old_hours: rules("10:00"),
            new_hours: rules("09:00"),
            ..replace(
                "opening_hours",
                "Mo-Tu 10:00-17:00",
                "Mo-Tu 09:00-17:00",
                Accepted,
            )
        };
        let hours = [("opening_hours", "Mo-Tu 10:00-17:00")];
        let changed = details(&mapped(&hours, vec![new])).remove(0);
        assert_eq!(changed.old.as_deref(), Some("Mon, Tue 10:00–17:00"));
        assert_eq!(changed.new.as_deref(), Some("Mon, Tue 9:00–17:00"));

        let mut same = mapped(&hours, vec![]);
        let hours = |ticket: &Ticket| details(ticket).remove(0).new.unwrap();
        assert_eq!(hours(&same), "Mo-Tu 10:00-17:00");
        same.place.as_mut().unwrap().hours = rules("10:00");
        assert_eq!(hours(&same), "Mon, Tue 10:00–17:00");
    }

    #[test]
    fn another_type_is_one_change() {
        let by_answer = |change: Change| Change {
            source: "place_answer".into(),
            ..change
        };
        let changes = vec![
            replace("name", "Tao", "Thaim", Accepted),
            by_answer(Change {
                old: Some("tea".into()),
                ..change("shop", None, Accepted)
            }),
            by_answer(change("amenity", Some("cafe"), Accepted)),
        ];
        let mut ticket = mapped(&[("name", "Tao"), ("shop", "tea")], changes);
        ticket.place.as_mut().unwrap().kind = Some("amenity=cafe".into());
        let all = details(&ticket);
        assert_eq!(all.len(), 2);
        assert_eq!(
            (all[1].fate, all[1].old.as_deref(), all[1].new.as_deref()),
            (Fate::Changed, Some("tea"), Some("cafe"))
        );
        // If only the name was in doubt, nothing else was decided.
        for change in &mut ticket.changes {
            change.decision = Rejected;
        }
        let all = details(&ticket);
        assert_eq!(all[0].note, Some("You kept this"));
        assert_eq!((all[1].fate, all[1].note), (Fate::Stays, None));
    }

    #[test]
    fn a_note_only_says_what_is_certain() {
        let two = [("phone", "+48 1"), ("mobile", "+48 2"), ("email", "a@b.pl")];
        let mut ticket = mapped(&two, vec![]);
        ticket.facts.push(fact("p", "phone", "1"));
        ticket.facts.push(fact("e", "email", "c@b.pl"));
        assert!(details(&ticket).iter().all(|detail| detail.note.is_none()));
        ticket.place.as_mut().unwrap().tags.remove("mobile");
        ticket.facts[2].text = Some("A@b.pl".into());
        assert!(details(&ticket).iter().all(|detail| detail.note.is_some()));
    }

    #[test]
    fn a_new_place_can_take_the_place_of_an_old_one() {
        let name = change("name", Some("Thaim"), Accepted);
        let mut ticket = answered("t", PlaceAnswer::New, vec![name]);
        ticket.place.as_mut().unwrap().replaces = Some(Replaced {
            object: "node/7".parse().unwrap(),
            tags: tags(&[("name", "Clinic")]),
        });
        let all = details(&ticket);
        assert_eq!((all[0].fate, &*all[0].title), (Fate::Removed, "Old place"));
        assert_eq!(all[0].old.as_deref(), Some("Clinic"));
        assert_eq!(all[1].fate, Fate::Added);
        assert!(
            details(&Ticket {
                place: None,
                ..ticket
            })
            .is_empty()
        );
    }

    #[test]
    fn ways_to_pay_are_named() {
        assert_eq!(words("payment:american_express", "yes"), "American express");
        assert_eq!(words("payment:cash", "no"), "Cash: no");
    }
}
