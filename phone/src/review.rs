//! What the screens say about a ticket: its result, its facts next to the map, and what is left
//! to decide.

use osm_companion_api::{
    Action, Area, Change, Decision, ObjectId, Outcome, Place, PlaceAnswer, Ticket, TicketState,
    kinds,
};

use crate::{
    facts::{self, Row, Value},
    labels::day,
};

/// The results in the order of the walk screen.
const GROUPS: [(Outcome, &str); 7] = [
    (Outcome::Working, "Not ready yet"),
    (Outcome::NeedsChoice, "Needs your choice"),
    (Outcome::Changes, "Changes"),
    (Outcome::StillCorrect, "Still correct"),
    (Outcome::Ready, "Done"),
    (Outcome::Sent, "Sent"),
    (Outcome::Skipped, "Skipped"),
];

pub struct Group<'a> {
    pub outcome: Outcome,
    pub title: &'static str,
    pub tickets: Vec<&'a Ticket>,
}

/// The tickets sorted by result. Within a result, they stay in the order of the walk.
pub fn groups(tickets: &[Ticket]) -> Vec<Group<'_>> {
    let group = |(outcome, title)| Group {
        outcome,
        title,
        tickets: tickets.iter().filter(|t| t.outcome() == outcome).collect(),
    };
    let mut groups: Vec<_> = GROUPS.into_iter().map(group).collect();
    groups.retain(|group| !group.tickets.is_empty());
    groups
}

/// Whether the ticket waits for the mapper.
pub fn to_check(ticket: &Ticket) -> bool {
    matches!(
        ticket.state,
        TicketState::NeedsChoice | TicketState::NeedsReview
    )
}

/// The order of the walk screen at this moment.
pub fn order(tickets: &[Ticket]) -> Vec<String> {
    let all = groups(tickets).into_iter().flat_map(|group| group.tickets);
    all.map(|ticket| ticket.id.clone()).collect()
}

/// The ticket to check after this one. The order stays as it was when the mapper started, although
/// tickets move to other groups on the way. After the last one, it continues with those that were
/// left out.
pub fn next<'a>(
    tickets: &'a [Ticket],
    order: &[String],
    current: Option<&str>,
) -> Option<&'a Ticket> {
    let at = current.and_then(|current| order.iter().position(|id| id == current));
    let (before, after) = order.split_at(at.map_or(0, |at| at + 1));
    after
        .iter()
        .chain(before)
        .filter(|id| Some(id.as_str()) != current)
        .filter_map(|id| tickets.iter().find(|ticket| ticket.id == *id))
        .find(|ticket| to_check(ticket))
}

/// The business's name as it will be on the map if that is known, and as on the sign otherwise.
pub fn title(ticket: &Ticket) -> String {
    let new = ticket
        .changes
        .iter()
        .filter(|change| change.key == "name" && change.decision != Decision::Rejected)
        .find_map(|change| change.value.as_deref());
    let mapped = ticket
        .place
        .as_ref()
        .filter(|place| place.answer == PlaceAnswer::Same)
        .and_then(|place| place.tags.get("name"))
        .map(String::as_str);
    let kind = || {
        let fact = ticket.facts.iter().find(|fact| fact.kind == "category")?;
        fact.text.as_deref()
    };
    new.or(mapped)
        .or_else(|| facts::name(&ticket.facts))
        .or_else(kind)
        .unwrap_or("No name")
        .to_owned()
}

pub fn place_name(place: &Place) -> String {
    place
        .tags
        .get("name")
        .cloned()
        .unwrap_or_else(|| "No name".into())
}

/// What it is, its address if the map has one, and how far it is from the photo's location.
pub fn place_details(place: &Place) -> String {
    let street = place.tags.get("addr:street");
    let address = street.map(|street| match place.tags.get("addr:housenumber") {
        Some(number) => format!("{street} {number}"),
        None => street.clone(),
    });
    let far = format!("{:.0} m from the photo", place.distance_m);
    [kinds::place_label(&place.tags), address, Some(far)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// One line about what to expect.
pub fn reason(ticket: &Ticket) -> String {
    match ticket.outcome() {
        Outcome::Working => match &ticket.problem {
            Some(problem) => problem.clone(),
            None => "Still working".into(),
        },
        Outcome::NeedsChoice => why_choose(ticket),
        Outcome::Changes => {
            let mut titles: Vec<String> = Vec::new();
            for item in items(ticket) {
                if item.mark == Mark::Change && !titles.contains(&item.title) {
                    titles.push(item.title);
                }
            }
            match titles.split_first() {
                // A name in the middle of a sentence is not a title.
                Some((first, rest)) => rest.iter().fold(first.clone(), |line, title| {
                    format!("{line}, {}", title.to_lowercase())
                }),
                None => "Something changed".into(),
            }
        }
        Outcome::StillCorrect => "Still correct".into(),
        Outcome::Ready => match ticket.place.as_ref().map(|place| place.answer) {
            Some(PlaceAnswer::New) => "New place".into(),
            Some(PlaceAnswer::Gone) => "Closed".into(),
            _ if ticket.changes.iter().any(accepted_news) => "Changed".into(),
            _ => "Still correct".into(),
        },
        Outcome::Sent => "Sent".into(),
        Outcome::Skipped => "Left out".into(),
    }
}

fn accepted_news(change: &Change) -> bool {
    change.decision == Decision::Accepted && change.matters()
}

/// Why the app does not decide by itself.
fn why_choose(ticket: &Ticket) -> String {
    if ticket.location.is_none() {
        return "The photo has no location".into();
    }
    let Some(suggestion) = &ticket.suggestion else {
        return "Which place is this?".into();
    };
    let Some(best) = suggestion.places.first() else {
        return "Nothing on the map nearby".into();
    };
    let name = place_name(best);
    let likely = |place: &&Place| place.chance.is_some_and(|chance| chance >= 0.05);
    match suggestion.answer {
        Some(PlaceAnswer::Renamed) => format!("Was it {name}?"),
        Some(PlaceAnswer::New) => "Not on the map nearby".into(),
        Some(_) if suggestion.places.iter().filter(likely).count() > 1 => {
            "Several places nearby fit".into()
        }
        Some(_) if !best.tags.contains_key("name") => "A place without a name fits".into(),
        Some(_) => format!("Is it {name}?"),
        None => "The sign says too little".into(),
    }
}

/// What the app thinks, for the screen on which the mapper decides.
pub fn guess(ticket: &Ticket) -> Option<String> {
    let suggestion = ticket.suggestion.as_ref()?;
    let best = suggestion.places.first().map(place_name);
    Some(match (suggestion.answer?, best) {
        (PlaceAnswer::New, _) => "This looks like a new place.".into(),
        (PlaceAnswer::Renamed, Some(name)) => format!("This looks like {name} with a new name."),
        (_, Some(name)) => format!("This looks like {name}, but the app is not sure."),
        (_, None) => return None,
    })
}

/// Everything about a ticket that would change on the map, one line each.
pub fn summary(ticket: &Ticket) -> Vec<String> {
    let accepted = |change: &&Change| change.decision == Decision::Accepted;
    let mut lines: Vec<String> = ticket
        .changes
        .iter()
        .filter(accepted)
        .filter(|change| change.source != "check_date")
        .map(|change| match &change.value {
            Some(value) => format!("{}: {value}", key_title(&change.key)),
            None => format!("{}: removed", key_title(&change.key)),
        })
        .collect();
    if lines.is_empty() {
        lines.push("Still correct".into());
    }
    lines
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// The map says the same.
    Same,
    Change,
    /// Left out unless the mapper adds it.
    Extra,
    /// Cannot be put on the map by this app.
    Note,
}

/// How the mapper decides about an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Accept, edit or reject.
    Value,
    /// Remove or keep.
    Removal,
    /// Add or leave out.
    Extra,
    /// What kind of business it is: accept, or choose another.
    Kind,
    Nothing,
}

/// One card on the review screen: a fact, what the map says, or both.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub title: String,
    pub mark: Mark,
    pub choice: Choice,
    /// What the sign says.
    pub sign: Option<Value>,
    /// Whether the model was sure about it.
    pub certain: bool,
    /// Its place in the list of facts.
    pub fact: Option<usize>,
    /// Its number on the photo, and where that is.
    pub number: Option<usize>,
    pub area: Option<Area>,
    pub changes: Vec<Change>,
}

impl Item {
    pub fn pending(&self) -> bool {
        self.changes.iter().any(|c| c.decision == Decision::Pending)
    }

    /// The decision about all changes of this item, if it is the same.
    pub fn decision(&self) -> Option<Decision> {
        let first = self.changes.first()?.decision;
        self.changes
            .iter()
            .all(|change| change.decision == first)
            .then_some(first)
    }

    pub fn keys(&self) -> Vec<String> {
        self.changes
            .iter()
            .map(|change| change.key.clone())
            .collect()
    }
}

fn key_title(key: &str) -> String {
    let title = match key.trim_start_matches("contact:") {
        "name" => "Name",
        "old_name" => "Former name",
        "opening_hours" => "Opening hours",
        "phone" | "mobile" => "Phone",
        "website" | "url" => "Website",
        "email" => "Email",
        "internet_access" => "Wi-Fi",
        "dog" => "Dogs",
        "reservation" => "Appointments",
        "brand" => "Brand",
        "operator" => "Operator",
        "cuisine" => "Cuisine",
        "description" => "Description",
        "facebook" => "Facebook",
        "instagram" => "Instagram",
        "check_date" => "Last checked",
        key if key.starts_with("payment:") => "Payment",
        // Mappers know the keys that have no title here.
        _ => return key.to_owned(),
    };
    title.to_owned()
}

/// Whether a change says what kind of business it is.
fn about_kind(ticket: &Ticket, change: &Change) -> bool {
    let chosen = ticket
        .place
        .as_ref()
        .and_then(|place| place.kind.as_deref());
    change.source == "place_answer"
        && (kinds::KEYS.contains(&change.key.as_str())
            || chosen.is_some_and(|kind| kinds::tags(kind).any(|(key, _)| key == change.key)))
}

/// Everything to look at: the facts on the photo with their changes, then changes that follow
/// from what happened to the place.
pub fn items(ticket: &Ticket) -> Vec<Item> {
    let mut left: Vec<Change> = ticket
        .changes
        .iter()
        .filter(|change| change.source != "check_date")
        .cloned()
        .collect();
    let answer = ticket.place.as_ref().map(|place| place.answer);
    if answer == Some(PlaceAnswer::Gone) {
        return vec![Item {
            title: "Closed".into(),
            mark: Mark::Change,
            choice: Choice::Nothing,
            sign: Some(Value::Text(
                "The map will show that this business has closed. Nothing else from the photo is \
                 used."
                    .into(),
            )),
            certain: true,
            fact: None,
            number: None,
            area: None,
            changes: left,
        }];
    }
    let mut take = |wanted: &dyn Fn(&Change) -> bool| -> Vec<Change> {
        let (taken, rest) = left.drain(..).partition(|change| wanted(change));
        left = rest;
        taken
    };
    let mut kind = take(&|change| about_kind(ticket, change));
    let mut items = Vec::new();
    for (n, row) in facts::rows(&ticket.facts).about.into_iter().enumerate() {
        let changes = if row.kind == "category" {
            if kind.is_empty() {
                // The map says what the place is, and nothing about that changes.
                continue;
            }
            std::mem::take(&mut kind)
        } else {
            take(&|change| {
                change
                    .fact_id
                    .as_ref()
                    .is_some_and(|id| row.ids.contains(id))
            })
        };
        items.push(item(n, row, changes, answer.is_some()));
    }
    if !kind.is_empty() {
        items.push(from_answer("Type".into(), Choice::Kind, kind));
    }
    for change in left {
        let optional = change.optional;
        let choice = match change.action {
            _ if optional => Choice::Extra,
            Action::Remove => Choice::Removal,
            Action::Set => Choice::Value,
        };
        let mut item = from_answer(key_title(&change.key), choice, vec![change]);
        if optional {
            item.mark = Mark::Extra;
        }
        items.push(item);
    }
    items
}

fn from_answer(title: String, choice: Choice, changes: Vec<Change>) -> Item {
    Item {
        title,
        mark: Mark::Change,
        choice,
        sign: None,
        certain: true,
        fact: None,
        number: None,
        area: None,
        changes,
    }
}

fn item(fact: usize, row: Row, changes: Vec<Change>, answered: bool) -> Item {
    let compared = match row.kind.as_str() {
        "name" | "phone" | "website" | "email" => true,
        "hours" => matches!(row.value, Value::Hours(_)),
        _ => false,
    };
    let (mark, choice) = if row.kind == "category" && !changes.is_empty() {
        (Mark::Change, Choice::Kind)
    } else if changes.is_empty() {
        let mark = if compared && answered {
            Mark::Same
        } else {
            Mark::Note
        };
        (mark, Choice::Nothing)
    } else if changes.iter().all(|change| change.optional) {
        (Mark::Extra, Choice::Extra)
    } else {
        (Mark::Change, Choice::Value)
    };
    Item {
        title: row.label.into(),
        mark,
        choice,
        sign: Some(row.value),
        certain: row.certain,
        fact: Some(fact),
        number: row.number,
        area: row.area,
        changes,
    }
}

/// "Also notes that you checked this place on 24 Dec."
pub fn check_note(ticket: &Ticket) -> Option<String> {
    let date = ticket
        .changes
        .iter()
        .find(|change| change.source == "check_date")?;
    Some(format!(
        "Also notes on the map that you checked this place on {}.",
        day(date.value.as_deref()?)
    ))
}

/// Why the mapper should look twice, in words.
pub fn explain(issue: &str) -> Option<&'static str> {
    Some(match issue {
        "unsure" => "The sign was hard to read.",
        "from_capitals" => "The sign is in capitals, so check upper and lower case.",
        "spelling" => "The map spells it differently.",
        "replaces" => "This replaces what the map has.",
        "unusual_notation" => "The map's hours are written in a way that this app can't compare.",
        "kind_guess" => "Guessed from the sign.",
        "too_long" => "Too long for OpenStreetMap. Shorten it.",
        _ => return None,
    })
}

/// What the mapper is about to answer on the "which place" screen.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Draft {
    pub ticket_id: String,
    pub answer: Option<PlaceAnswer>,
    pub object: Option<ObjectId>,
    pub kind: Option<String>,
    /// Whether every place nearby is listed, and not just the likely ones.
    pub all_places: bool,
    /// Whether the list of kinds is open.
    pub all_kinds: bool,
}

impl Draft {
    /// Starts with the current answer, or with the app's suggestion.
    pub fn new(ticket: &Ticket) -> Self {
        let suggestion = ticket.suggestion.as_ref();
        let likeliest = suggestion.and_then(|s| Some(s.places.first()?.object));
        let suggested = suggestion.and_then(|s| s.answer);
        let place = ticket.place.as_ref();
        let answer = place.map(|place| place.answer).or(suggested);
        let object = match place {
            Some(place) => place.object,
            None => likeliest.filter(|_| suggested.is_some_and(|a| a != PlaceAnswer::New)),
        };
        Self {
            ticket_id: ticket.id.clone(),
            answer,
            object,
            kind: place
                .and_then(|place| place.kind.clone())
                .or_else(|| suggestion?.kind.clone()),
            all_places: false,
            all_kinds: false,
        }
    }

    /// Choosing a place also answers that it is not new.
    pub fn choose(&mut self, object: ObjectId) {
        self.object = Some(object);
        if self.answer == Some(PlaceAnswer::New) {
            self.answer = Some(PlaceAnswer::Same);
        }
    }

    pub fn needs_kind(&self) -> bool {
        matches!(self.answer, Some(PlaceAnswer::New | PlaceAnswer::TakenOver))
    }

    /// What is still missing, or None if the answer is complete.
    pub fn missing(&self) -> Option<&'static str> {
        match self.answer {
            None => Some("Choose what happened"),
            Some(PlaceAnswer::New) if self.kind.is_none() => Some("Choose what it is"),
            Some(PlaceAnswer::New) => None,
            Some(_) if self.object.is_none() => Some("Choose a place first"),
            Some(PlaceAnswer::TakenOver) if self.kind.is_none() => Some("Choose what it is"),
            Some(_) => None,
        }
    }

    /// What the answer will do.
    pub fn effect(&self, sign: &str, place: Option<&str>) -> Option<String> {
        let place = place.unwrap_or("The place");
        Some(match self.answer? {
            PlaceAnswer::Same => format!("{place} stays, and its details are compared next."),
            PlaceAnswer::Renamed => format!(
                "The name becomes {sign}, and {place} is kept as the former name. Phone, website \
                 and hours stay."
            ),
            PlaceAnswer::TakenOver => format!(
                "The same spot gets the new name and type. The phone, website and hours of \
                 {place} are removed."
            ),
            PlaceAnswer::New => "A new place is added. You set its position next.".into(),
            PlaceAnswer::Gone => {
                format!("{place} is marked as closed. Nothing else from this photo is used.")
            }
        })
    }
}

pub const ANSWERS: [(PlaceAnswer, &str); 5] = [
    (PlaceAnswer::Same, "Same place"),
    (PlaceAnswer::Renamed, "Same business, new name"),
    (PlaceAnswer::TakenOver, "A different business took over"),
    (PlaceAnswer::New, "This is a new place"),
    (PlaceAnswer::Gone, "It's closed or gone"),
];

/// Kinds whose tag or meaning contains the words, best first.
pub fn find_kinds(words: &str) -> Vec<(&'static str, String, &'static str)> {
    let words = words.trim().to_lowercase();
    let mut found: Vec<_> = kinds::KINDS
        .iter()
        .map(|(kind, meaning)| (*kind, kinds::kind_label(kind), *meaning))
        .filter(|(kind, label, meaning)| {
            label.contains(&words) || meaning.contains(&words) || kind.contains(&words)
        })
        .collect();
    found.sort_by_key(|(_, label, _)| (!label.starts_with(&words), label.clone()));
    found
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub mod tests {
    use std::collections::BTreeMap;

    use osm_companion_api::{
        Day, Fact, HoursRule, Interval, Location, Owner, ReadingState, Suggestion, TicketPlace,
    };

    use super::*;

    pub fn fact(id: &str, kind: &str, text: &str) -> Fact {
        Fact {
            id: id.into(),
            photo_id: String::new(),
            kind: kind.into(),
            text: Some(text.into()),
            hours: None,
            quote: None,
            owner: Owner::Business,
            certain: true,
            temporary: false,
            area: None,
        }
    }

    pub fn change(key: &str, value: Option<&str>, decision: Decision) -> Change {
        Change {
            key: key.into(),
            action: if value.is_some() {
                Action::Set
            } else {
                Action::Remove
            },
            old: value.is_none().then(|| "old".into()),
            suggested: value.map(str::to_owned),
            value: value.map(str::to_owned),
            decision,
            source: "fact".into(),
            fact_id: None,
            optional: false,
            issues: vec![],
        }
    }

    pub fn place(id: i64, name: &str, chance: f64) -> Place {
        Place {
            object: format!("node/{id}").parse().unwrap(),
            location: Location {
                lat: 52.0,
                lon: 21.0,
            },
            tags: BTreeMap::from([("name".into(), name.into()), ("shop".into(), "tea".into())]),
            distance_m: 10.0,
            chance: Some(chance),
        }
    }

    pub fn ticket(id: &str, state: TicketState) -> Ticket {
        Ticket {
            id: id.into(),
            state,
            revision: 1,
            location: Some(Location {
                lat: 52.0,
                lon: 21.0,
            }),
            photos: vec![],
            reading: ReadingState::Done,
            problem: None,
            facts: vec![fact("n", "name", "THAIM")],
            stuck: false,
            suggestion: None,
            place: None,
            changes: vec![],
        }
    }

    pub fn answered(id: &str, answer: PlaceAnswer, changes: Vec<Change>) -> Ticket {
        Ticket {
            place: Some(TicketPlace {
                answer,
                by_app: true,
                object: Some("node/1".parse().unwrap()),
                location: None,
                tags: BTreeMap::from([("name".into(), "Thaim Massage".into())]),
                kind: None,
            }),
            changes,
            ..ticket(id, TicketState::NeedsReview)
        }
    }

    use Decision::{Accepted, Pending, Rejected};

    #[test]
    fn a_walk_is_checked_in_the_order_of_its_results() {
        let news = || vec![change("phone", Some("1"), Accepted)];
        let mut all = vec![
            answered("correct", PlaceAnswer::Same, vec![]),
            ticket("done", TicketState::Ready),
            answered("changed-1", PlaceAnswer::Same, news()),
            ticket("choose", TicketState::NeedsChoice),
            answered("changed-2", PlaceAnswer::Same, news()),
        ];
        let titles: Vec<_> = groups(&all)
            .iter()
            .map(|g| (g.title, g.tickets.len()))
            .collect();
        assert_eq!(
            titles,
            [
                ("Needs your choice", 1),
                ("Changes", 2),
                ("Still correct", 1),
                ("Done", 1)
            ]
        );
        let order = order(&all);
        let after =
            |all: &[Ticket], current| next(all, &order, current).map(|ticket| ticket.id.clone());
        assert_eq!(after(&all, None).as_deref(), Some("choose"));
        // Its place in the order stays, although it belongs to another group now.
        all[3].state = TicketState::Ready;
        assert_eq!(after(&all, Some("choose")).as_deref(), Some("changed-1"));
        assert_eq!(after(&all, Some("changed-1")).as_deref(), Some("changed-2"));
        assert_eq!(after(&all, Some("correct")).as_deref(), Some("changed-1"));
        for ticket in &mut all {
            if ticket.id != "correct" {
                ticket.state = TicketState::Ready;
            }
        }
        assert_eq!(
            after(&all, Some("correct")),
            None,
            "it is not its own successor"
        );
    }

    #[test]
    fn a_line_says_what_to_expect() {
        let suggest = |answer, places| Ticket {
            suggestion: Some(Suggestion {
                answer,
                kind: None,
                places,
            }),
            ..ticket("t", TicketState::NeedsChoice)
        };
        let (tea, lira) = (place(1, "Tea", 0.6), place(2, "Lira", 0.3));
        use PlaceAnswer::{New, Renamed, Same};
        for (answer, places, line) in [
            (Some(Renamed), vec![tea.clone()], "Was it Tea?"),
            (Some(New), vec![tea.clone()], "Not on the map nearby"),
            (Some(New), vec![], "Nothing on the map nearby"),
            (Some(Same), vec![tea.clone()], "Is it Tea?"),
            (
                Some(Same),
                vec![tea.clone(), lira],
                "Several places nearby fit",
            ),
            (None, vec![tea], "The sign says too little"),
        ] {
            assert_eq!(reason(&suggest(answer, places)), line);
        }
        let changes = vec![
            change("opening_hours", Some("24/7"), Accepted),
            change("phone", Some("1"), Pending),
            Change {
                optional: true,
                ..change("dog", Some("yes"), Rejected)
            },
        ];
        let changed = answered("t", PlaceAnswer::Same, changes);
        assert_eq!(reason(&changed), "Opening hours, phone");
        assert_eq!(
            (title(&changed).as_str(), changed.pending()),
            ("Thaim Massage", 1)
        );
    }

    #[test]
    fn facts_stand_next_to_what_they_change() {
        let hours = Fact {
            text: None,
            hours: Some(vec![HoursRule {
                days: vec![Day::Mo],
                closed: false,
                intervals: vec![Interval {
                    open: "09:00".into(),
                    close: "17:00".into(),
                }],
            }]),
            ..fact("h", "hours", "")
        };
        let linked = |id: &str, change: Change| Change {
            fact_id: Some(id.into()),
            ..change
        };
        let extra = |id, key| Change {
            optional: true,
            ..linked(id, change(key, Some("yes"), Rejected))
        };
        let mut ticket = answered(
            "t",
            PlaceAnswer::Same,
            vec![
                linked(
                    "h",
                    change("opening_hours", Some("Mo 09:00-17:00"), Accepted),
                ),
                extra("v", "payment:visa"),
                extra("b", "payment:blik"),
                Change {
                    source: "check_date".into(),
                    ..change("check_date", Some("2026-12-24"), Accepted)
                },
            ],
        );
        ticket.facts.extend([
            hours,
            fact("v", "payment", "VISA"),
            fact("b", "payment", "BLIK"),
            fact("x", "parcels", "DHL"),
        ]);
        let items = items(&ticket);
        let short: Vec<_> = items
            .iter()
            .map(|i| (i.title.as_str(), i.mark, i.choice, i.changes.len()))
            .collect();
        assert_eq!(
            short,
            [
                ("Name", Mark::Same, Choice::Nothing, 0),
                ("Opening hours", Mark::Change, Choice::Value, 1),
                ("Payment", Mark::Extra, Choice::Extra, 2),
                ("Parcels", Mark::Note, Choice::Nothing, 0),
            ]
        );
        assert_eq!(items[2].decision(), Some(Rejected));
        let note = check_note(&ticket).unwrap();
        assert!(note.ends_with("on 24 Dec."), "{note}");
    }

    #[test]
    fn another_business_shows_its_kind_and_what_is_removed() {
        let answer = |change: Change| Change {
            source: "place_answer".into(),
            ..change
        };
        let mut ticket = answered(
            "t",
            PlaceAnswer::TakenOver,
            vec![
                answer(change("contact:phone", None, Accepted)),
                answer(change("shop", None, Accepted)),
                answer(change("amenity", Some("cafe"), Pending)),
            ],
        );
        ticket.facts.push(fact("c", "category", "bubble tea shop"));
        ticket.place.as_mut().unwrap().kind = Some("amenity=cafe".into());
        let items = items(&ticket);
        let short: Vec<_> = items
            .iter()
            .map(|i| (i.title.as_str(), i.choice, i.pending()))
            .collect();
        assert_eq!(
            short,
            [
                ("Name", Choice::Nothing, false),
                ("Type", Choice::Kind, true),
                ("Phone", Choice::Removal, false),
            ]
        );
        assert_eq!(items[1].keys(), ["shop", "amenity"]);
    }

    #[test]
    fn a_draft_starts_with_the_suggestion() {
        let mut ticket = ticket("t", TicketState::NeedsChoice);
        ticket.suggestion = Some(Suggestion {
            answer: Some(PlaceAnswer::New),
            kind: Some("shop=massage".into()),
            places: vec![place(1, "Tea", 0.2)],
        });
        let mut draft = Draft::new(&ticket);
        assert_eq!((draft.answer, draft.object), (Some(PlaceAnswer::New), None));
        assert_eq!((draft.missing(), draft.needs_kind()), (None, true));
        draft.answer = Some(PlaceAnswer::Gone);
        assert_eq!(draft.missing(), Some("Choose a place first"));
        draft.answer = Some(PlaceAnswer::New);
        draft.choose("node/1".parse().unwrap());
        assert_eq!(
            (draft.answer, draft.missing()),
            (Some(PlaceAnswer::Same), None)
        );

        ticket.suggestion.as_mut().unwrap().answer = Some(PlaceAnswer::Renamed);
        let draft = Draft::new(&ticket);
        assert_eq!(draft.object.unwrap().id, 1);
        let effect = draft.effect("THAIM", Some("Tea")).unwrap();
        assert!(effect.starts_with("The name becomes THAIM, and Tea is kept"));
    }

    #[test]
    fn kinds_are_found_by_what_they_mean() {
        let first = |words| find_kinds(words)[0].0;
        assert_eq!(first("cafe"), "amenity=cafe");
        assert_eq!(first("bubble tea"), "amenity=cafe");
        assert_eq!(first("nail"), "shop=beauty beauty=nails");
        assert!(find_kinds("zzz").is_empty());
        assert_eq!(find_kinds("").len(), kinds::KINDS.len());
    }
}
