//! What an edit does to a place, detail by detail, and what it leaves as it is.

use pinhole_core::data::{Action, Decision, Deed, EditedObject, PlaceAnswer, Ticket, kinds};
use pinhole_design::Hours;

use crate::review::{self, Ask, Progress, Step, Tagged, compare_hours};

const HOURS: &str = "opening_hours";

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
    /// The tag. Only the place that is replaced has words here.
    pub key: String,
    /// What the map says, if that goes away.
    pub old: Option<String>,
    /// What the map says after the edit.
    pub new: Option<String>,
    /// The same for opening hours, instead of both.
    pub hours: Vec<Hours>,
    pub fate: Fate,
    /// Why it stays, if there is a reason.
    pub note: Option<&'static str>,
    /// The step that decides about it.
    pub step: Option<String>,
}

/// A row of the page on which the mapper checks a place.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// Mostly one. Tags that are decided together, such as those of another type, share a row.
    pub details: Vec<Detail>,
    /// What decides about them. None if there is nothing to decide, not even that sign and map agree.
    pub step: Option<Step>,
}

impl Line {
    pub fn key(&self) -> String {
        format!("detail-{}", self.details[0].key)
    }

    /// Whether it has a button: it changes something, and the mapper has not refused that.
    pub fn is_question(&self) -> bool {
        let step = self.step.as_ref();
        step.is_some_and(|step| step.progress == Progress::Open || step.is_accepted())
    }
}

impl Detail {
    /// The same comparison for a proposed tag and a published one.
    fn change(key: &str, old: Tagged<'_>, new: Tagged<'_>) -> Option<Self> {
        let fate = match (old, new) {
            (None, None) => return None,
            (Some((a, _)), Some((b, _))) if a == b => return None,
            (Some(_), Some(_)) => Fate::Changed,
            (None, _) => Fate::Added,
            (_, None) => Fate::Removed,
        };
        let value = |side: Tagged<'_>| {
            side.filter(|_| key != HOURS)
                .map(|(value, _)| value.to_owned())
        };
        Some(Self {
            key: key.into(),
            old: value(old),
            new: value(new),
            hours: if key == HOURS {
                compare_hours(old, new)
            } else {
                Vec::new()
            },
            fate,
            note: None,
            step: None,
        })
    }

    fn order(&self) -> (usize, &str) {
        (rank(&self.key), &self.key)
    }
}

/// Only the tags that changed. For a new or deleted object the heading already
/// gives its name and first place tag.
pub fn published(object: &EditedObject) -> Vec<Detail> {
    let kind = kinds::KEYS
        .into_iter()
        .find(|key| object.tags.contains_key(*key));
    let mut all = Vec::new();
    for tag in &object.changes {
        if object.deed != Deed::Changed && (tag.key == "name" || kind == Some(tag.key.as_str())) {
            continue;
        }
        let old = tag
            .old
            .as_deref()
            .map(|value| (value, tag.old_hours.as_deref()));
        let new = tag
            .new
            .as_deref()
            .map(|value| (value, tag.new_hours.as_deref()));
        if let Some(detail) = Detail::change(&tag.key, old, new) {
            all.push(detail);
        }
    }
    all.sort_by(|a, b| a.order().cmp(&b.order()));
    all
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
    if kinds::KEYS.contains(&key) || key == "Type" {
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
pub fn keys_of(kind: &str) -> &'static [&'static str] {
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
        let old = change
            .old
            .as_deref()
            .map(|value| (value, change.old_hours.as_deref()));
        let new = change
            .value
            .as_deref()
            .filter(|_| change.action == Action::Set)
            .map(|value| (value, change.new_hours.as_deref()));
        if let Some(mut detail) = Detail::change(key, old, new) {
            detail.step = step_of(key);
            all.push(detail);
        }
    }

    let is_edited = |key: &str| {
        let mut changes = ticket.changes.iter();
        changes.any(|c| {
            c.key == key
                && c.decision == Decision::Accepted
                && (c.action == Action::Remove || c.value != c.old)
        })
    };
    for (key, value) in &place.tags {
        if is_edited(key) {
            continue;
        }
        let is_hours = key == HOURS;
        let hours = is_hours.then_some(Some((value.as_str(), place.hours.as_deref())));
        let same = steps.iter().find(|step| agrees(step, key, ticket));
        let step = step_of(key);
        all.push(Detail {
            key: key.clone(),
            old: None,
            new: (!is_hours).then(|| value.clone()),
            hours: hours.map_or_else(Vec::new, |hours| compare_hours(hours, hours)),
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
    all.sort_by(|a, b| a.order().cmp(&b.order()));
    // The old place is deleted with everything the map says about it.
    if let Some(old) = &place.replaces {
        all.insert(
            0,
            Detail {
                key: "Old place".into(),
                old: Some(review::old_name(&old.tags)),
                new: None,
                hours: Vec::new(),
                fate: Fate::Removed,
                note: None,
                step: None,
            },
        );
    }
    all
}

/// The same while the mapper still checks it: every question has a row from the start, which stays in
/// its place whatever the answer is.
pub fn lines(ticket: &Ticket) -> Vec<Line> {
    let steps = review::sort(ticket).steps;
    let open = |step: &Step| step.progress == Progress::Open;
    // What is open looks like what would happen.
    let mut after = ticket.clone();
    for change in &mut after.changes {
        if change.decision == Decision::Pending && !change.optional {
            change.decision = Decision::Accepted;
        }
    }
    let mut all = details(&after);
    for step in &steps {
        let of_step = |detail: &Detail| detail.step.as_ref() == Some(&step.id);
        for change in &step.changes {
            let is_left_out = change.decision == Decision::Rejected && change.old.is_none();
            let value = change.value.as_deref().filter(|_| is_left_out);
            let new = value.map(|value| (value, change.new_hours.as_deref()));
            if let Some(mut detail) = Detail::change(&change.key, None, new) {
                detail.fate = Fate::Stays;
                detail.note = Some("Left out");
                detail.step = Some(step.id.clone());
                all.push(detail);
            }
            let is_edited = change.decision != Decision::Rejected
                && change.action == Action::Set
                && change.value != change.suggested;
            let mut mine = all.iter_mut();
            if let Some(detail) = mine.find(|d| d.key == change.key && is_edited) {
                detail.note = Some("Edited");
            }
        }
        // Something is missing that the mapper has to choose or write.
        if open(step) && !all.iter().any(of_step) {
            let change = step.changes.first();
            let (key, wanted) = match (change, step.ask) {
                (Some(change), _) => (change.key.clone(), "Write a shorter value"),
                (None, _) => (step.title.clone(), "Choose what it is"),
            };
            let old = change.and_then(|change| change.old.clone());
            all.push(Detail {
                key,
                fate: if old.is_some() {
                    Fate::Changed
                } else {
                    Fate::Added
                },
                old,
                new: Some(wanted.into()),
                hours: Vec::new(),
                note: None,
                step: Some(step.id.clone()),
            });
        }
    }
    // The old place stays at the top.
    let first = usize::from(place_is_replaced(ticket));
    all[first..].sort_by(|a, b| a.order().cmp(&b.order()));

    let mut lines: Vec<Line> = Vec::new();
    for detail in all {
        let step = steps
            .iter()
            .find(|step| Some(&step.id) == detail.step.as_ref());
        // Those that only match belong to the map, each for itself.
        let together = step.filter(|step| step.changes.len() > 1);
        let line = together.and_then(|step| {
            let mut lines = lines.iter_mut();
            lines.find(|line| line.step.as_ref().is_some_and(|known| known.id == step.id))
        });
        match line {
            Some(line) => line.details.push(detail),
            None => lines.push(Line {
                details: vec![detail],
                step: step.cloned(),
            }),
        }
    }
    lines
}

fn place_is_replaced(ticket: &Ticket) -> bool {
    let place = ticket.place.as_ref();
    place.is_some_and(|place| place.replaces.is_some())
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
    use pinhole_core::data::{Change, Day, EditedTag, HoursRule, Interval, Replaced, Tags};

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

    fn edited(key: &str, old: Option<&str>, new: Option<&str>) -> EditedTag {
        EditedTag {
            key: key.into(),
            old: old.map(str::to_owned),
            new: new.map(str::to_owned),
            old_hours: None,
            new_hours: None,
        }
    }

    #[test]
    fn history_shows_only_changes_in_the_order_of_the_photo() {
        let mut object = crate::edits::tests::detail(1).objects.remove(0);
        object.tags.insert("shop".into(), "tea".into());
        object.changes.extend([
            edited("website", Some("tea.example"), None),
            edited("phone", None, Some("123")),
            edited(HOURS, Some("24/7"), Some("Mo-Fr 09:00-17:00")),
        ]);
        let list = published(&object);
        assert_eq!(
            short(&list),
            [
                ("name", Fate::Changed, Some("Tea & Co"), None),
                (HOURS, Fate::Changed, None, None),
                ("phone", Fate::Added, Some("123"), None),
                ("website", Fate::Removed, None, None),
            ]
        );
        assert_eq!(list[0].old.as_deref(), Some("Tea"));
        assert_eq!(list[3].old.as_deref(), Some("tea.example"));
        assert_eq!(list[1].hours[0].old.as_deref(), Some("24/7"));
        assert_eq!(list[1].hours[1].new.as_deref(), Some("Mo-Fr 09:00-17:00"));
        assert!(list.iter().all(|d| d.step.is_none()));
    }

    #[test]
    fn whole_objects_leave_the_name_and_kind_to_the_heading() {
        let mut object = crate::edits::tests::detail(1).objects.remove(0);
        object.tags = tags(&[("name", "Tea"), ("shop", "tea"), ("phone", "123")]);
        for deed in [Deed::Added, Deed::Deleted] {
            object.deed = deed;
            object.changes = object
                .tags
                .iter()
                .map(|(key, value)| {
                    let value = Some(value.as_str());
                    if deed == Deed::Added {
                        edited(key, None, value)
                    } else {
                        edited(key, value, None)
                    }
                })
                .collect();
            let list = published(&object);
            assert_eq!(list.len(), 1);
            assert_eq!(list[0].key, "phone");
            assert_eq!(list[0].fate.deed(), Some(deed));
        }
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
                ("addr:city", Fate::Stays, Some("Town"), None),
                ("addr:housenumber", Fate::Stays, Some("4"), None),
                ("addr:street", Fate::Stays, Some("Long Street"), None),
                ("ref:x", Fate::Stays, Some("7"), None),
                ("check_date", Fate::Changed, Some("2026-12-24"), None),
            ]
        );
        assert_eq!(all[3].old.as_deref(), Some("https://old.pl"));
        assert_eq!(all[0].step.as_deref(), Some("name"));
        assert_eq!(all[2].step.as_deref(), Some("phone"));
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
        let mut object = crate::edits::tests::detail(1).objects.remove(0);
        object.changes = vec![EditedTag {
            old_hours: new.old_hours.clone(),
            new_hours: new.new_hours.clone(),
            ..edited(HOURS, new.old.as_deref(), new.value.as_deref())
        }];
        let changed = details(&mapped(&hours, vec![new])).remove(0);
        assert_eq!(published(&object)[0].hours, changed.hours);
        assert_eq!((changed.old, changed.new), (None, None));
        let line = |days: &str, old: &str, new: &str| Hours {
            days: days.into(),
            old: Some(old.into()),
            new: Some(new.into()),
        };
        assert_eq!(
            changed.hours,
            [line("Mon, Tue", "10:00–17:00", "9:00–17:00")]
        );

        let mut same = mapped(&hours, vec![]);
        let hours = |ticket: &Ticket| details(ticket).remove(0).hours;
        let tag = "Mo-Tu 10:00-17:00";
        assert_eq!(hours(&same), [line("", tag, tag)]);
        same.place.as_mut().unwrap().hours = rules("10:00");
        let times = "10:00–17:00";
        assert_eq!(hours(&same), [line("Mon, Tue", times, times)]);
    }

    #[test]
    fn another_type_is_listed_tag_by_tag() {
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
        assert_eq!(
            short(&all)[1..],
            [
                ("amenity", Fate::Added, Some("cafe"), None),
                ("shop", Fate::Removed, None, None),
            ]
        );
        assert_eq!(all[2].old.as_deref(), Some("tea"));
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
        assert_eq!((all[0].fate, &*all[0].key), (Fate::Removed, "Old place"));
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
    fn every_question_has_a_row_that_stays_in_its_place() {
        let pending = Decision::Pending;
        let by_answer = |change: Change| Change {
            source: "place_answer".into(),
            ..change
        };
        let removed = |key: &str, old: &str| {
            by_answer(Change {
                old: Some(old.into()),
                ..change(key, None, pending)
            })
        };
        let mut ticket = mapped(
            &[
                ("name", "Tao"),
                ("shop", "massage"),
                ("phone", "+48 1"),
                ("level", "0"),
            ],
            vec![
                Change {
                    fact_id: Some("n".into()),
                    ..replace("name", "Tao", "Thaim", pending)
                },
                removed("shop", "massage"),
                by_answer(change("amenity", Some("cafe"), pending)),
                removed("phone", "+48 1"),
                change("website", Some("https://thaim.pl"), pending),
                change("check_date", Some("2026-12-24"), Accepted),
            ],
        );
        ticket.changes[5].source = "check_date".into();
        ticket.place.as_mut().unwrap().kind = Some("amenity=cafe".into());
        let short = |ticket: &Ticket| -> Vec<(String, bool)> {
            let all = lines(ticket).into_iter();
            all.map(|line| (line.key(), line.is_question())).collect()
        };
        let row = |key: &str, is: bool| (format!("detail-{key}"), is);
        let open = [
            row("name", true),
            row("amenity", true),
            row("phone", true),
            row("website", true),
            row("level", false),
            row("check_date", false),
        ];
        assert_eq!(short(&ticket), open);
        let kind = &lines(&ticket)[1];
        let keys: Vec<_> = kind.details.iter().map(|d| (&*d.key, d.fate)).collect();
        assert_eq!(keys, [("amenity", Fate::Added), ("shop", Fate::Removed)]);

        ticket.changes[4].decision = Accepted;
        ticket.changes[4].value = Some("https://thaim.eu".into());
        assert_eq!(short(&ticket), open);
        assert_eq!(lines(&ticket)[3].details[0].note, Some("Edited"));
        ticket.changes[4].decision = Rejected;
        let left_out = &lines(&ticket)[3];
        assert!(!left_out.is_question() && left_out.step.is_some());
        assert_eq!(left_out.details[0].note, Some("Left out"));

        // The map's name is right, so its details are in no doubt. The new type was only a question.
        for change in &mut ticket.changes[..4] {
            change.decision = Rejected;
        }
        let all = lines(&ticket);
        let keys: Vec<_> = all.iter().map(Line::key).collect();
        let expected = ["name", "shop", "phone", "website", "level", "check_date"];
        assert_eq!(keys, expected.map(|key| format!("detail-{key}")));
        assert_eq!(all[0].details[0].note, Some("You kept this"));
        assert!(!all.iter().any(Line::is_question));
    }

    #[test]
    fn what_the_mapper_has_to_fill_in_has_a_row_too() {
        let mut ticket = answered("t", PlaceAnswer::New, vec![]);
        let long = Change {
            suggested: None,
            value: None,
            issues: vec!["too_long".into()],
            ..change("phone", Some(""), Decision::Pending)
        };
        ticket.changes = vec![change("name", Some("Thaim"), Accepted), long];
        let all = lines(&ticket);
        let keys: Vec<_> = all.iter().map(Line::key).collect();
        assert_eq!(keys, ["detail-name", "detail-Type", "detail-phone"]);
        for line in &all[1..] {
            assert!(line.is_question() && !line.step.as_ref().unwrap().can_accept());
        }
    }
}
