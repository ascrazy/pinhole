//! What the screens say about a ticket: its result, and the steps in which the mapper checks it.

use std::cmp::Reverse;

use pinhole_core::data::{
    Action, Area, Change, Decision, HoursRule, ObjectId, Outcome, Place, PlaceAnswer, Tags, Ticket,
    TicketState, address::PinAddress, kinds,
};
use pinhole_design::{Alert, Hours};

use crate::{
    details::keys_of,
    facts::{self, Row, Value},
    viewer::around,
};

/// The lists of the home screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tab {
    /// What needs the mapper, or will soon.
    #[default]
    Inbox,
    Done,
    Skipped,
}

impl Tab {
    pub const ALL: [Self; 3] = [Self::Inbox, Self::Done, Self::Skipped];

    pub fn title(self) -> &'static str {
        match self {
            Self::Inbox => "Inbox",
            Self::Done => "Done",
            Self::Skipped => "Skipped",
        }
    }

    /// The list that a ticket is in. Each is in exactly one.
    pub fn of(ticket: &Ticket) -> Self {
        match ticket.outcome() {
            Outcome::Working | Outcome::NeedsChoice | Outcome::Changes | Outcome::StillCorrect => {
                Self::Inbox
            }
            Outcome::NotSent | Outcome::Sent => Self::Done,
            Outcome::Skipped => Self::Skipped,
        }
    }
}

/// The order of every list, by when a photo was taken: the newest comes first, also within a day.
/// Photos without a time come last.
pub fn rank(captured_local: Option<&str>) -> (bool, Reverse<&str>) {
    let time = captured_local.unwrap_or_default();
    (captured_local.is_none(), Reverse(time))
}

/// When the photo of a ticket was taken.
pub fn captured(ticket: &Ticket) -> Option<&str> {
    ticket.photos.first()?.captured_local.as_deref()
}

/// Sorts tickets of any walks by [`rank`].
pub fn sort_newest_first(tickets: &mut [&Ticket]) {
    // Photos of the same second never change places, not even when they get their tickets.
    fn place(ticket: &Ticket) -> impl Ord + '_ {
        let photo = ticket.photos.first();
        let sha256 = photo.map(|photo| photo.sha256.as_str());
        (rank(captured(ticket)), sha256, &ticket.id)
    }
    tickets.sort_by_cached_key(|ticket| place(ticket));
}

/// Whether the ticket waits for the mapper.
pub fn to_check(ticket: &Ticket) -> bool {
    matches!(
        ticket.state,
        TicketState::NeedsChoice | TicketState::NeedsReview
    )
}

/// Whether the mapper can remove the photo from its menu. What is on its way to the map stays until it is there.
pub fn can_remove(ticket: &Ticket) -> bool {
    to_check(ticket) || matches!(ticket.state, TicketState::Skipped | TicketState::Sent)
}

/// What the ID of a step starts with that is only there because the mapper writes a detail themselves.
pub const WRITE: &str = "write-";
/// What mappers write down first from a sign. The rest is in other editors.
const OFTEN: [&str; 5] = ["name", "opening_hours", "phone", "website", "email"];

/// Whether no AI has read the photo, so that the mapper says what is on the sign.
pub fn is_by_hand(ticket: &Ticket) -> bool {
    let is_unread = ticket.photos.iter().all(|photo| photo.read_by.is_none());
    is_unread && ticket.facts.is_empty() && to_check(ticket)
}

/// The details that are neither on the map nor written yet, and that a sign often has.
pub fn to_write(ticket: &Ticket) -> Vec<&'static str> {
    let Some(place) = ticket.place.as_ref().filter(|_| is_by_hand(ticket)) else {
        return Vec::new();
    };
    let is_there = |key: &str| {
        let is_changed = ticket.changes.iter().any(|change| change.key == key);
        let mut same = [key.to_owned(), format!("contact:{key}")].into_iter();
        is_changed || same.any(|key| place.tags.contains_key(&key))
    };
    OFTEN.into_iter().filter(|key| !is_there(key)).collect()
}

/// Publish only a real change to a place that still exists.
pub fn can_send_map_edit(ticket: &Ticket) -> bool {
    ticket.problem.as_deref() != Some(pinhole_core::words::PLACE_GONE)
        && ticket
            .changes
            .iter()
            .any(|change| change.decision == Decision::Accepted)
}

/// Whether the mapper can write another value for something that the map says. The type has a list of its own.
pub fn can_write(ticket: &Ticket, key: &str) -> bool {
    let is_kind = kinds::KEYS.contains(&key);
    to_check(ticket) && !is_kind && key != "Old place"
}

/// The step for a detail that nothing was suggested for, by its ID, or for another type.
pub fn by_hand(ticket: &Ticket, id: &str) -> Option<Step> {
    let place = ticket.place.as_ref().filter(|_| to_check(ticket))?;
    let is_changed = |of: &dyn Fn(&Change) -> bool| ticket.changes.iter().any(of);
    if id == "type" {
        if place.answer == PlaceAnswer::New {
            return None;
        }
        let kind = place.kind.as_deref();
        let is_known = is_changed(&|change| change.says_kind(kind));
        return (!is_known).then(|| Step::new("type", "Type", Ask::Kind, Progress::Open));
    }
    let key = id.strip_prefix(WRITE)?;
    let old = place.tags.get(key).cloned();
    let current = ticket
        .changes
        .iter()
        .find(|c| c.key == key && c.decision == Decision::Accepted);
    let change = Change {
        key: key.into(),
        action: Action::Set,
        value: current
            .and_then(|c| c.value.clone())
            .or_else(|| old.clone()),
        old,
        suggested: None,
        decision: Decision::Pending,
        source: "user".into(),
        fact_id: None,
        optional: false,
        issues: Vec::new(),
        old_hours: None,
        new_hours: None,
    };
    // Keep the relevant part of the sign in view even when its value matches the map.
    let rows = facts::rows(&ticket.facts);
    let shown: Vec<_> = rows
        .about
        .iter()
        .filter(|row| keys_of(&row.kind).contains(&key))
        .collect();
    let mut step = Step::new(id, key, Ask::Fact, Progress::Open).on_photo(&shown);
    step.changes = vec![change];
    Some(step)
}

/// The ticket to check after this one. The order stays as it was when the mapper started, although
/// tickets move to other lists on the way. After the last one, it continues with those that were
/// passed over, and then with those that got their result in the meantime.
pub fn next<'a>(
    tickets: &[&'a Ticket],
    order: &[String],
    current: Option<&str>,
) -> Option<&'a Ticket> {
    let at = current.and_then(|current| order.iter().position(|id| id == current));
    let (before, after) = order.split_at(at.map_or(0, |at| at + 1));
    let known = after.iter().chain(before);
    let known = known.filter_map(|id| tickets.iter().find(|ticket| ticket.id == *id));
    let new = tickets.iter().filter(|ticket| !order.contains(&ticket.id));
    let (known, new) = (known.copied(), new.copied());
    known
        .chain(new)
        .filter(|ticket| Some(ticket.id.as_str()) != current)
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
    name_of(&place.tags)
}

pub fn name_of(tags: &Tags) -> String {
    tags.get("name")
        .cloned()
        .unwrap_or_else(|| "No name".into())
}

/// What it is, its address if there is one, and how far it is from the photo's location.
pub fn place_details(place: &Place, address: Option<&PinAddress>, from: &str) -> String {
    let address = address.and_then(|found| address_words(found).ok());
    let far = format!("{:.0} m {from}", place.distance_m);
    [kinds::place_tag(&place.tags), address, Some(far)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// An address in one line, or why there is none.
pub fn address_words(found: &PinAddress) -> Result<String, &'static str> {
    match found {
        PinAddress::One(address) => Ok(address.clone()),
        PinAddress::Nearest(address, all) => Ok(format!("{address}, nearest of {all}")),
        PinAddress::NotOnBuilding => Err("No address on this building"),
        PinAddress::Outside => Err("No address: outside a building"),
    }
}

/// What speaks for or against a place, if the app knows.
pub fn place_hint(place: &Place) -> Option<&'static str> {
    Some(match place.same_hours? {
        true => "Same hours as on the sign",
        false => "Other hours than on the sign",
    })
}

/// A saved choice takes precedence over the best guess, including a saved new pin.
pub fn initial_object(ticket: &Ticket) -> Option<ObjectId> {
    if let Some(place) = &ticket.place {
        return place.object;
    }
    let suggestion = ticket.suggestion.as_ref()?;
    if suggestion.answer != Some(PlaceAnswer::Same) {
        return None;
    }
    Some(suggestion.places.first()?.object)
}

/// One line about what to expect.
pub fn reason(ticket: &Ticket) -> String {
    if let Some(problem) = ticket.problem.as_ref().filter(|_| to_check(ticket)) {
        return problem.clone();
    }
    match ticket.outcome() {
        Outcome::Working => match &ticket.problem {
            Some(problem) => problem.clone(),
            None => "Still working".into(),
        },
        // The list says already that it was skipped.
        Outcome::NeedsChoice | Outcome::Changes | Outcome::StillCorrect | Outcome::Skipped => {
            expect(ticket)
        }
        Outcome::Sent if ticket.state == TicketState::Ready => "Sending…".into(),
        Outcome::NotSent | Outcome::Sent => match ticket.place.as_ref() {
            Some(place) if place.replaces.is_some() => {
                new_place(place.replaces.as_ref().map(|old| &old.tags))
            }
            Some(place) if place.answer == PlaceAnswer::New => "New place".into(),
            _ if ticket.changes.iter().any(accepted_news) => "Changed".into(),
            _ => "Still correct".into(),
        },
    }
}

/// What there is to check about a photo.
fn expect(ticket: &Ticket) -> String {
    if ticket.place.is_none() {
        return why_choose(ticket);
    }
    let steps = sort(ticket).steps;
    let changed = steps.iter().filter(|step| !step.changes.is_empty());
    let changed: Vec<_> = changed.collect();
    if !changed.is_empty() {
        let titles = changed.iter().enumerate().map(|(n, step)| match step.ask {
            // Keys stay as they are. Words in the middle of a sentence are no title.
            Ask::Kind | Ask::Old if n > 0 => step.title.to_lowercase(),
            _ => step.title.clone(),
        });
        return join(titles);
    }
    let same = steps.iter().filter(|step| step.ask == Ask::Nothing);
    let same: Vec<_> = same.map(|step| step.short.clone()).collect();
    match same.as_slice() {
        [] => "Still correct".into(),
        [one] => format!("{one} matches"),
        _ => format!("{} match", join(same.into_iter())),
    }
}

fn accepted_news(change: &Change) -> bool {
    change.decision == Decision::Accepted && change.matters()
}

/// Why the app does not decide by itself.
fn why_choose(ticket: &Ticket) -> String {
    let Some(suggestion) = &ticket.suggestion else {
        return "Which place is this?".into();
    };
    let Some(best) = suggestion.places.first() else {
        return "Nothing on the map nearby".into();
    };
    if suggestion.no_budget {
        return "No AI budget left to suggest a place".into();
    }
    let likely = |place: &&Place| place.chance.is_some_and(|chance| chance >= 0.05);
    match suggestion.answer {
        Some(PlaceAnswer::New) => "Not on the map nearby".into(),
        Some(_) if suggestion.places.iter().filter(likely).count() > 1 => {
            "Several places nearby fit".into()
        }
        Some(_) if !best.tags.contains_key("name") => "A place without a name fits".into(),
        Some(_) => format!("Is it {}?", place_name(best)),
        None => "The sign says too little".into(),
    }
}

/// What a step asks the mapper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// Which place it is.
    Place,
    /// What kind of business it is.
    Kind,
    /// Whether the sign is right.
    Fact,
    /// Whether to remove what only the map says, under another name.
    Old,
    /// Nothing: the sign and the map agree.
    Nothing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// It has to wait until the place is known.
    Later,
    Open,
    /// With one word about how it was decided.
    Recorded(&'static str),
}

/// One question, or one fact for which the sign and the map agree. A question is about a single tag, unless
/// several make sense only together.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub id: String,
    pub title: String,
    /// The same for a line about several of them.
    pub short: String,
    pub ask: Ask,
    pub progress: Progress,
    /// What is recorded, in one line.
    pub value: String,
    /// What the sign says, and which kinds of facts that are.
    pub sign: Vec<Value>,
    pub kinds: Vec<String>,
    /// Its number on the photo, and where that is.
    pub number: Option<usize>,
    pub area: Option<Area>,
    pub changes: Vec<Change>,
}

impl Step {
    fn new(id: &str, title: &str, ask: Ask, progress: Progress) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            short: title.into(),
            ask,
            progress,
            value: String::new(),
            sign: Vec::new(),
            kinds: Vec::new(),
            number: None,
            area: None,
            changes: Vec::new(),
        }
    }

    pub fn is_recorded(&self) -> bool {
        matches!(self.progress, Progress::Recorded(_))
    }

    pub fn keys(&self) -> Vec<String> {
        self.changes
            .iter()
            .map(|change| change.key.clone())
            .collect()
    }

    /// Whether it can be accepted as it is. Otherwise, the mapper has to choose or write something first.
    pub fn can_accept(&self) -> bool {
        let has_value = |change: &Change| change.value.is_some() || change.action == Action::Remove;
        !self.changes.is_empty() && self.changes.iter().all(has_value)
    }

    /// Whether the mapper accepted it.
    pub fn is_accepted(&self) -> bool {
        let accepted = |change: &Change| change.decision == Decision::Accepted;
        self.is_recorded() && self.changes.iter().any(accepted)
    }

    /// Whether the map says something else, or nothing at all.
    pub fn replaces(&self) -> bool {
        self.changes.iter().any(|change| change.old.is_some())
    }

    fn on_photo(mut self, rows: &[&Row]) -> Self {
        self.sign = rows.iter().map(|row| row.value.clone()).collect();
        self.kinds = rows.iter().map(|row| row.kind.clone()).collect();
        self.number = rows.iter().find_map(|row| row.number);
        self.area = around(rows.iter().filter_map(|row| row.area));
        self
    }

    /// Records what was decided about the changes, if everything is decided.
    fn decided(mut self, changes: Vec<Change>) -> Self {
        let (mut accepted, mut edited) = (false, false);
        for change in &changes {
            accepted |= change.decision == Decision::Accepted;
            edited |= change.decision == Decision::Accepted && change.value != change.suggested;
        }
        let pending = |change: &Change| change.decision == Decision::Pending;
        self.changes = changes;
        self.progress = if self.changes.iter().any(pending) {
            Progress::Open
        } else {
            Progress::Recorded(match (self.ask, accepted) {
                (Ask::Old, true) => "removed",
                (_, true) if edited => "edited",
                (_, true) if self.replaces() => "changed",
                (_, true) => "new",
                (_, false) if self.replaces() => "kept",
                (_, false) => "left out",
            })
        };
        self
    }
}

/// An extra on the sign, which is left out unless the mapper adds it.
#[derive(Debug, Clone, PartialEq)]
pub struct Extra {
    pub title: String,
    pub value: String,
    /// Its place in the list of facts, if it is on the photo.
    pub fact: Option<usize>,
    pub added: bool,
    pub keys: Vec<String>,
}

/// Everything about a ticket, sorted by what the mapper has to do.
#[derive(Debug, Default, PartialEq)]
pub struct Sorted {
    pub steps: Vec<Step>,
    pub extras: Vec<Extra>,
    /// What the app does not use.
    pub unused: Vec<String>,
}

const CONTACT: [&str; 3] = ["phone", "website", "email"];

pub fn sort(ticket: &Ticket) -> Sorted {
    let mut sorted = Sorted::default();
    let place = ticket.place.as_ref();
    let is_listed = place.is_some_and(|place| place.answer == PlaceAnswer::Same);
    let kind = place.and_then(|place| place.kind.as_deref());
    let keeps_name = ticket
        .changes
        .iter()
        .any(|change| change.key == "name" && change.decision == Decision::Rejected);
    let follows = |change: &Change| place.is_some_and(|place| change.follows_name(place.answer));
    let mut left: Vec<Change> = ticket
        .changes
        .iter()
        .filter(|change| change.source != "check_date" && !(keeps_name && follows(change)))
        .cloned()
        .collect();
    let mut take = |wanted: &dyn Fn(&Change) -> bool| -> Vec<Change> {
        let (taken, rest) = left.drain(..).partition(|change| wanted(change));
        left = rest;
        taken
    };
    let kinds = take(&|change| change.says_kind(kind));
    let old = take(&|change| follows(change));

    let rows = facts::rows(&ticket.facts);
    let mut other_contact = Vec::new();
    let mut same_contact = Vec::new();
    let mut others = Vec::new();
    for (n, row) in rows.about.iter().enumerate() {
        let is = |change: &Change| {
            let id = change.fact_id.as_ref();
            id.is_some_and(|id| row.ids.contains(id))
        };
        let (extras, changes): (Vec<_>, Vec<_>) =
            take(&is).into_iter().partition(|change| change.optional);
        let is_contact = CONTACT.contains(&row.kind.as_str());
        let compared = row.kind == "name" || is_contact || row.is_hours;
        if !extras.is_empty() {
            sorted.extras.push(Extra {
                title: join(extras.iter().map(|change| change.key.clone())),
                value: join(extras.iter().filter_map(|change| change.value.clone())),
                fact: row.area.map(|_| n),
                added: extras.iter().all(|c| c.decision == Decision::Accepted),
                keys: extras.into_iter().map(|change| change.key).collect(),
            });
        } else if !changes.is_empty() {
            // The map can have it as `contact:phone`.
            let title = if is_contact {
                other_contact.push(row);
                changes[0].key.as_str()
            } else {
                row.label
            };
            let step = Step::new(&row.kind, title, Ask::Fact, Progress::Open);
            others.push(step.on_photo(&[row]).decided(changes));
        } else if place.is_none() && compared {
            let id = &row.kind;
            if !sorted.steps.iter().any(|step| step.id == *id) {
                let step = Step::new(id, row.label, Ask::Fact, Progress::Later);
                sorted.steps.push(step.on_photo(&[row]));
            }
        } else if is_listed && is_contact {
            same_contact.push(row);
        } else if is_listed && compared {
            let same = Progress::Recorded("same");
            let mut step = Step::new(&row.kind, row.label, Ask::Nothing, same).on_photo(&[row]);
            // Signs are often in capitals. The map's spelling is what stays.
            let mapped = place.and_then(|place| place.tags.get("name"));
            if let Some(name) = mapped.filter(|_| row.kind == "name") {
                step.sign = vec![Value::Text(name.clone())];
            }
            sorted.steps.push(step);
        } else if row.kind != "category" {
            let line = format!("{}: {}", row.label, one_line(&row.value));
            sorted.unused.push(line);
        }
    }
    // A number that fits is no news next to one that does not.
    same_contact.retain(|row| {
        !other_contact
            .iter()
            .any(|other: &&Row| other.kind == row.kind)
    });
    if !same_contact.is_empty() {
        // The key that the map uses, such as `contact:phone`.
        let key = |row: &&Row| {
            let mut keys = keys_of(&row.kind).iter();
            let mapped = keys.find(|key| place.is_some_and(|p| p.tags.contains_key(**key)));
            mapped.copied().unwrap_or(row.label).to_owned()
        };
        let mut step = Step::new(
            "contact-same",
            &join(same_contact.iter().map(key)),
            Ask::Nothing,
            Progress::Recorded("same"),
        );
        step.short = key(&same_contact[0]);
        sorted.steps.push(step.on_photo(&same_contact));
    }
    // Here, everything is recorded or has to wait. What is open comes after it.
    let at = others
        .iter()
        .position(|step| step.id != "name")
        .unwrap_or(others.len());
    if !kinds.is_empty() || place.is_some_and(|place| place.answer == PlaceAnswer::New) {
        let sign: Vec<_> = rows.about.iter().filter(|r| r.kind == "category").collect();
        let step = Step::new("type", "Type", Ask::Kind, Progress::Open).on_photo(&sign);
        // Without a guess, the mapper has to choose one.
        let step = if kinds.is_empty() {
            step
        } else {
            step.decided(kinds)
        };
        others.insert(at, step);
    }
    sorted.steps.extend(others);
    for change in left {
        if change.optional {
            sorted.extras.push(Extra {
                title: change.key.clone(),
                value: change.value.clone().unwrap_or_default(),
                fact: None,
                added: change.decision == Decision::Accepted,
                keys: vec![change.key],
            });
        } else {
            let step = Step::new(&change.key, &change.key, Ask::Fact, Progress::Open);
            sorted.steps.push(step.decided(vec![change]));
        }
    }
    // When the hours were checked says nothing without them.
    let is_date = |change: &Change| change.key == "check_date:opening_hours";
    let has_hours = old.iter().any(|change| change.key == "opening_hours");
    let (mut date, old): (Vec<_>, Vec<_>) = old
        .into_iter()
        .partition(|change| has_hours && is_date(change));
    for change in old {
        let step = Step::new(
            &format!("old-{}", change.key),
            "Old details",
            Ask::Old,
            Progress::Open,
        );
        let mut changes = vec![change];
        if changes[0].key == "opening_hours" {
            changes.append(&mut date);
        }
        sorted.steps.push(step.decided(changes));
    }
    for step in &mut sorted.steps {
        step.value = recorded(step);
    }
    let foreign = rows.unused.iter();
    let foreign = foreign.map(|row| format!("{}: {}", row.label, one_line(&row.value)));
    sorted.unused.extend(foreign);
    sorted
}

/// "phone, website", without repeating a word.
fn join(words: impl Iterator<Item = String>) -> String {
    let mut all: Vec<String> = Vec::new();
    for word in words {
        if !all.contains(&word) {
            all.push(word);
        }
    }
    all.join(", ")
}

pub fn one_line(value: &Value) -> String {
    match value {
        Value::Text(words) => words.clone(),
        Value::Hours(lines) => {
            let line = |(days, times): &(String, String)| format!("{days} {times}");
            lines.iter().map(line).collect::<Vec<_>>().join(", ")
        }
    }
}

fn hours_or(rules: Option<&Vec<HoursRule>>, tag: Option<&String>) -> Option<String> {
    let readable = rules.map(|rules| one_line(&Value::Hours(facts::hours(rules))));
    readable.or_else(|| tag.cloned())
}

/// What a step's tab and line say.
fn recorded(step: &Step) -> String {
    let sign = || {
        let lines: Vec<_> = step.sign.iter().map(one_line).collect();
        lines.join(", ")
    };
    let value = |change: &Change| match (step.ask, change.decision) {
        (Ask::Old, _) => change.old.clone(),
        (_, Decision::Rejected) => hours_or(change.old_hours.as_ref(), change.old.as_ref()),
        _ => hours_or(change.new_hours.as_ref(), change.value.as_ref()),
    };
    if step.ask == Ask::Kind {
        return match step.changes.first().map(|change| change.decision) {
            Some(Decision::Rejected) => kind_of(&step.changes, |change| change.old.as_ref()),
            _ => kind_of(&step.changes, |change| change.value.as_ref()),
        }
        .unwrap_or_default();
    }
    let shown = step.changes.iter();
    let shown = shown.filter(|change| !change.key.starts_with("check_date"));
    let values: Vec<_> = shown.filter_map(value).collect();
    if values.is_empty() {
        sign()
    } else {
        values.join(", ")
    }
}

/// What the changes say a place is, or was, such as `shop=beauty beauty=nails`.
pub fn kind_of(changes: &[Change], value: fn(&Change) -> Option<&String>) -> Option<String> {
    let tags = changes
        .iter()
        .filter_map(|change| Some(format!("{}={}", change.key, value(change)?)));
    let tags: Vec<_> = tags.collect();
    (!tags.is_empty()).then(|| tags.join(" "))
}

/// Opening hours as the map has them: the tag, and what it means if the app can read it.
pub type Tagged<'a> = Option<(&'a str, Option<&'a [HoursRule]>)>;

/// What changes about opening hours, with the days that change alike on one line.
pub fn compare_hours(old: Tagged, new: Tagged) -> Vec<Hours> {
    if let (Some((_, Some(old))), Some((_, Some(new)))) = (old, new) {
        return day_by_day(old, new);
    }
    if let (Some((old, None)), Some((new, None))) = (old, new)
        && old == new
    {
        return vec![Hours::same(String::new(), new.to_owned())];
    }
    let lines = |side: Tagged| match side {
        Some((_, Some(rules))) => facts::hours(rules),
        Some((tag, None)) => vec![(String::new(), tag.to_owned())],
        None => Vec::new(),
    };
    let old = lines(old).into_iter().map(|(days, times)| Hours {
        days,
        old: Some(times),
        new: None,
    });
    let new = lines(new).into_iter().map(|(days, times)| Hours {
        days,
        old: None,
        new: Some(times),
    });
    old.chain(new).collect()
}

fn day_by_day(old: &[HoursRule], new: &[HoursRule]) -> Vec<Hours> {
    use pinhole_core::data::Day::{Fr, Mo, Ph, Sa, Su, Th, TradingSu, Tu, We};
    let on = |rules: &[HoursRule], day| {
        let rule = rules.iter().find(|rule| rule.days.contains(&day))?;
        let line = facts::hours(std::slice::from_ref(rule)).pop();
        line.map(|line| line.1)
    };
    let mut all: Vec<(Vec<_>, Option<String>, Option<String>)> = Vec::new();
    for day in [Mo, Tu, We, Th, Fr, Sa, Su, TradingSu, Ph] {
        let (mut before, mut after) = (on(old, day), on(new, day));
        if before.is_none() && after.is_none() {
            continue;
        }
        // On a day of the week that is not mentioned, the place is closed. On the others, the hours of
        // that day of the week count, so they are news.
        if !matches!(day, TradingSu | Ph) {
            before.get_or_insert_with(|| "closed".into());
            after.get_or_insert_with(|| "closed".into());
        }
        match all
            .iter_mut()
            .find(|(_, old, new)| *old == before && *new == after)
        {
            Some((days, ..)) => days.push(day),
            None => all.push((vec![day], before, after)),
        }
    }
    let line = |(days, old, new): (Vec<_>, _, _)| Hours {
        days: facts::days(&days),
        old,
        new,
    };
    all.into_iter().map(line).collect()
}

/// What the mapper is doing with a ticket that the server does not know yet.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Draft {
    pub ticket_id: String,
    /// The mapper puts a new place on the map.
    pub placing: Option<Placing>,
    /// The place that was tapped on the map.
    pub object: Option<ObjectId>,
    /// Whether the list of all kinds of businesses is open.
    pub all_kinds: bool,
    /// Follows from what is on its way to the server.
    pub sent: Option<Sent>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Placing {
    /// The old place that the new one replaces, if the mapper only moves it.
    pub replaces: Option<ObjectId>,
}

/// An answer about the place that is on its way to the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sent {
    /// Another place, with its name and how it was chosen. Everything is compared again.
    Place(String, &'static str),
    /// The place stays the same.
    Detail,
}

pub const NEW_PLACE: &str = "Not on the map yet";

/// The new place in the words of the first step.
pub fn new_place(replaced: Option<&Tags>) -> String {
    match replaced {
        Some(tags) => format!("Replaces {}", old_name(tags)),
        None => NEW_PLACE.into(),
    }
}

pub fn old_name(tags: &Tags) -> String {
    let name = tags.get("name").cloned();
    name.or_else(|| kinds::place_tag(tags))
        .unwrap_or_else(|| "a place without a name".into())
}

/// Every step of a ticket, in order. Facts for which the sign and the map agree come first, as
/// nobody has to decide about them.
pub fn steps(ticket: &Ticket, draft: &Draft) -> Vec<Step> {
    let known = |value: &str, how| Step {
        value: value.into(),
        ..Step::new("place", "Place", Ask::Place, Progress::Recorded(how))
    };
    let is_new = |place: &pinhole_core::data::TicketPlace| place.answer == PlaceAnswer::New;
    let was_new = ticket.place.as_ref().is_some_and(is_new);
    let mut steps = match (&draft.sent, &ticket.place) {
        (Some(Sent::Place(name, how)), _) => vec![known(name, how)],
        (_, Some(place)) if was_new => {
            let replaced = place.replaces.as_ref().map(|old| &old.tags);
            vec![known(&new_place(replaced), "new")]
        }
        (_, Some(place)) => {
            let name = place.tags.get("name").map_or("No name", String::as_str);
            vec![known(name, if place.by_app { "same" } else { "chosen" })]
        }
        (_, None) => vec![Step::new("place", "Place", Ask::Place, Progress::Open)],
    };
    // Another answer about the place is on its way.
    let moves = matches!(draft.sent, Some(Sent::Place(..)));
    if was_new && !moves {
        // It is set on the map, not here.
        steps.push(Step {
            value: "On the map".into(),
            ..Step::new(
                "position",
                "Position",
                Ask::Place,
                Progress::Recorded("set"),
            )
        });
    }
    if moves && ticket.place.is_some() {
        let unanswered = Ticket {
            place: None,
            changes: Vec::new(),
            ..ticket.clone()
        };
        steps.extend(sort(&unanswered).steps);
    } else {
        steps.extend(sort(ticket).steps);
    }
    steps
}

/// What has to be done before publishing, if `open` changes are not accepted yet.
pub fn to_accept(open: usize) -> String {
    let changes = if open == 1 { "change" } else { "changes" };
    format!("Accept {open} {changes} before publishing")
}

/// How many changes are neither accepted nor refused yet.
pub fn open_steps(ticket: &Ticket, draft: &Draft) -> usize {
    let all = steps(ticket, draft).into_iter();
    all.filter(|step| step.progress == Progress::Open).count()
}

/// The kind of a ticket's problem. A server from before `problem_is_error` only says when the app gave
/// up. Everything else then counts as a warning.
pub fn problem_kind(ticket: &Ticket) -> Alert {
    let gave_up = ticket.stuck && ticket.state == TicketState::Working;
    if ticket.problem_is_error || gave_up {
        Alert::Error
    } else {
        Alert::Warning
    }
}

/// What is wrong with the suggestions of a step, and why the mapper should look twice at them: at
/// most one alert of each kind. What they wrote themselves needs no second look.
pub fn hints(step: &Step) -> Vec<(Alert, String)> {
    let suggested = step.changes.iter();
    let suggested =
        suggested.filter(|change| change.value.is_none() || change.value == change.suggested);
    let mut all = Vec::new();
    for hint in suggested
        .flat_map(|change| &change.issues)
        .filter_map(|issue| explain(issue))
    {
        if !all.contains(&hint) {
            all.push(hint);
        }
    }
    let of = |wanted| {
        let words = all.iter().filter(|(kind, _)| *kind == wanted);
        let words: Vec<_> = words.map(|(_, words)| *words).collect();
        (!words.is_empty()).then(|| (wanted, words.join(" ")))
    };
    [Alert::Error, Alert::Warning]
        .into_iter()
        .filter_map(of)
        .collect()
}

fn explain(issue: &str) -> Option<(Alert, &'static str)> {
    let warning = |words| (Alert::Warning, words);
    Some(match issue {
        "unsure" => warning("The sign was hard to read, so look twice."),
        "days_guessed" => warning("The sign gives no days, so check them."),
        "from_capitals" => warning("The sign is in capitals, so check upper and lower case."),
        "unusual_notation" => warning("The app can't compare the map's hours with the sign."),
        // It cannot be accepted like this.
        "too_long" => (Alert::Error, "Too long for OpenStreetMap. Shorten it."),
        // The old value stands next to the new one, and a guessed kind is nothing unusual.
        _ => return None,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub mod tests {
    use std::collections::BTreeMap;

    use pinhole_core::data::{
        Day, Fact, Interval, Location, Owner, ReadingState, Replaced, Suggestion, TicketPlace, Turn,
    };

    use super::*;

    pub fn fact(id: &str, kind: &str, text: &str) -> Fact {
        Fact {
            id: id.into(),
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

    fn open(days: &[Day], open: &str, close: &str) -> HoursRule {
        HoursRule {
            days: days.to_vec(),
            closed: false,
            intervals: vec![Interval {
                open: open.into(),
                close: close.into(),
            }],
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
            old_hours: None,
            new_hours: None,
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
            same_hours: None,
            hours: None,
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
            turn: Turn::None,
            problem: None,
            problem_is_error: false,
            facts: vec![fact("n", "name", "THAIM")],
            stuck: false,
            suggestion: None,
            place: None,
            changes: vec![],
            map_url: None,
            is_example: false,
        }
    }

    pub fn answered(id: &str, answer: PlaceAnswer, changes: Vec<Change>) -> Ticket {
        let is_listed = answer == PlaceAnswer::Same;
        let tags = [("name".to_owned(), "Thaim Massage".to_owned())];
        Ticket {
            place: Some(TicketPlace {
                answer,
                by_app: true,
                object: is_listed.then(|| "node/1".parse().unwrap()),
                location: None,
                tags: tags.into_iter().filter(|_| is_listed).collect(),
                hours: None,
                kind: None,
                replaces: None,
            }),
            changes,
            ..ticket(id, TicketState::NeedsReview)
        }
    }

    fn of(id: &str, change: Change) -> Change {
        Change {
            fact_id: Some(id.into()),
            ..change
        }
    }

    fn by_answer(change: Change) -> Change {
        Change {
            source: "place_answer".into(),
            ..change
        }
    }

    use Decision::{Accepted, Pending, Rejected};
    use Progress::{Later, Open, Recorded};

    fn short(steps: &[Step]) -> Vec<(&str, Progress)> {
        steps.iter().map(|s| (s.id.as_str(), s.progress)).collect()
    }

    fn taken(ticket: Ticket, time: Option<&str>) -> Ticket {
        let photo = pinhole_core::data::Photo {
            id: format!("id-{}", ticket.id),
            sha256: ticket.id.clone(),
            width: 3,
            height: 4,
            captured_local: time.map(str::to_owned),
            captured_offset: None,
            read_by: None,
        };
        Ticket {
            photos: vec![photo],
            ..ticket
        }
    }

    #[test]
    fn the_newest_photo_comes_first_also_within_a_day() {
        let photo = |id: &str, time| taken(ticket(id, TicketState::NeedsReview), time);
        let all = [
            photo("old", Some("2026-12-24T09:00:00")),
            photo("unknown", None),
            photo("morning", Some("2026-12-25T08:00:00")),
            photo("evening", Some("2026-12-25T19:00:00")),
        ];
        let mut sorted: Vec<_> = all.iter().collect();
        sort_newest_first(&mut sorted);
        let ids: Vec<_> = sorted.iter().map(|ticket| ticket.id.as_str()).collect();
        assert_eq!(ids, ["evening", "morning", "old", "unknown"]);
    }

    #[test]
    fn photos_are_checked_in_the_order_of_the_inbox() {
        let news = || vec![change("phone", Some("1"), Pending)];
        let mut all = vec![
            ticket("choose", TicketState::NeedsChoice),
            answered("changed-1", PlaceAnswer::Same, news()),
            ticket("done", TicketState::Ready),
            answered("changed-2", PlaceAnswer::Same, news()),
            answered("correct", PlaceAnswer::Same, vec![]),
        ];
        let order: Vec<_> = all.iter().map(|ticket| ticket.id.clone()).collect();
        let after = |all: &[Ticket], current| {
            let all: Vec<_> = all.iter().collect();
            next(&all, &order, current).map(|t| t.id.clone())
        };
        assert_eq!(after(&all, None).as_deref(), Some("choose"));
        assert_eq!(after(&all, Some("changed-1")).as_deref(), Some("changed-2"));
        // Its place in the order stays, although it is in another list now.
        all[0].state = TicketState::Ready;
        assert_eq!(after(&all, Some("choose")).as_deref(), Some("changed-1"));
        assert_eq!(after(&all, Some("changed-1")).as_deref(), Some("changed-2"));
        assert_eq!(after(&all, Some("correct")).as_deref(), Some("changed-1"));
        // One that got its result later comes at the end.
        all.push(answered("late", PlaceAnswer::Same, news()));
        assert_eq!(after(&all, Some("choose")).as_deref(), Some("changed-1"));
        for ticket in &mut all {
            if !["correct", "late"].contains(&ticket.id.as_str()) {
                ticket.state = TicketState::Ready;
            }
        }
        assert_eq!(after(&all, Some("correct")).as_deref(), Some("late"));
        all.pop();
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
                no_budget: false,
                kind: None,
                places,
            }),
            ..ticket("t", TicketState::NeedsChoice)
        };
        let (tea, lira) = (place(1, "Tea", 0.6), place(2, "Lira", 0.3));
        use PlaceAnswer::{New, Same};
        for (answer, places, line) in [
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
        let mut without_ai = suggest(None, vec![place(1, "Tea", 0.6)]);
        without_ai.suggestion.as_mut().unwrap().no_budget = true;
        assert_eq!(reason(&without_ai), "No AI budget left to suggest a place");
        let changes = vec![
            change("opening_hours", Some("24/7"), Pending),
            change("phone", Some("1"), Pending),
            Change {
                optional: true,
                ..change("dog", Some("yes"), Rejected)
            },
        ];
        let changed = answered("t", PlaceAnswer::Same, changes);
        assert_eq!(reason(&changed), "opening_hours, phone");
        assert_eq!(title(&changed), "Thaim Massage");
        let agrees = |kinds: &[&str]| {
            let facts = kinds.iter().map(|kind| fact(kind, kind, "Thaim Massage"));
            Ticket {
                facts: facts.collect(),
                ..answered("t", PlaceAnswer::Same, vec![])
            }
        };
        assert_eq!(reason(&agrees(&[])), "Still correct");
        assert_eq!(reason(&agrees(&["name"])), "name matches");
        let mut both = agrees(&["name", "phone"]);
        assert_eq!(reason(&both), "name, phone match");
        both.state = TicketState::Skipped;
        assert_eq!(reason(&both), "name, phone match");

        // Done means sent, unless something went wrong.
        let mut done = Ticket {
            state: TicketState::Ready,
            ..changed
        };
        assert_eq!(
            (done.outcome(), reason(&done).as_str()),
            (Outcome::Sent, "Sending…")
        );
        done.problem = Some("No answer.".into());
        assert_eq!(
            (done.outcome(), reason(&done).as_str()),
            (Outcome::NotSent, "Still correct")
        );
        done.state = TicketState::NeedsReview;
        assert_eq!(reason(&done), "No answer.");
    }

    #[test]
    fn hints_are_said_once_and_only_about_suggestions() {
        let of = |key: &str, value: Option<&str>, issues: &[&str]| Change {
            value: value.map(str::to_owned),
            suggested: Some("suggested".into()),
            issues: issues.iter().map(|issue| (*issue).to_owned()).collect(),
            ..change(key, Some("suggested"), Pending)
        };
        let words = |changes: Vec<Change>| {
            let mut step = Step::new("s", "S", Ask::Fact, Open);
            step.changes = changes;
            hints(&step)
        };
        let hard = "The sign was hard to read, so look twice.";
        let twice = vec![
            of("phone", Some("suggested"), &["replaces", "unsure"]),
            of("website", Some("suggested"), &["unsure"]),
        ];
        assert_eq!(words(twice), [(Alert::Warning, hard.to_owned())]);
        assert_eq!(words(vec![of("name", Some("mine"), &["unsure"])]), []);
        assert_eq!(
            words(vec![of("shop", Some("suggested"), &["kind_guess"])]),
            []
        );
        // What blocks the step is an alert of its own, above the others.
        let both = words(vec![of("name", None, &["unsure", "too_long"])]);
        let kinds: Vec<_> = both.iter().map(|(kind, _)| *kind).collect();
        assert_eq!(kinds, [Alert::Error, Alert::Warning]);
    }

    #[test]
    fn a_problem_is_an_error_if_nothing_goes_on_by_itself() {
        let mut late = ticket("a", TicketState::Ready);
        late.problem = Some("No answer.".into());
        assert_eq!(problem_kind(&late), Alert::Warning);
        late.problem_is_error = true;
        assert_eq!(problem_kind(&late), Alert::Error);

        // Older servers do not send the kind, and neither does what the phone kept from them.
        late.state = TicketState::Working;
        late.stuck = true;
        let mut old = serde_json::to_value(&late).unwrap();
        assert!(
            old.as_object_mut()
                .unwrap()
                .remove("problem_is_error")
                .is_some()
        );
        let old: Ticket = serde_json::from_value(old).unwrap();
        assert!(!old.problem_is_error);
        assert_eq!(problem_kind(&old), Alert::Error, "the app gave up");
    }

    #[test]
    fn hours_without_days_are_a_step() {
        let hours = Fact {
            hours: Some(vec![open(&[Day::Mo, Day::Tu], "07:30", "18:00")]),
            days_guessed: true,
            ..fact("h", "hours", "7:30 - 18:00")
        };
        // The map has them already.
        let mut ticket = answered("t", PlaceAnswer::Same, vec![]);
        ticket.facts.push(hours);
        let sorted = sort(&ticket);
        let step = sorted.steps.iter().find(|step| step.id == "hours").unwrap();
        assert_eq!(
            (step.progress, &*step.value),
            (Recorded("same"), "7:30 - 18:00")
        );
        assert!(sorted.unused.is_empty());
    }

    #[test]
    fn what_matches_is_recorded_and_the_rest_comes_up_one_by_one() {
        let week = [Day::Mo, Day::Tu];
        let hours = Fact {
            text: None,
            hours: Some(vec![open(&week, "09:00", "17:00")]),
            ..fact("h", "hours", "")
        };
        let extra = |id, key| Change {
            optional: true,
            ..of(id, change(key, Some("yes"), Rejected))
        };
        let new_hours = |decision| Change {
            old: Some("Mo-Tu 10:00-17:00".into()),
            old_hours: Some(vec![open(&week, "10:00", "17:00")]),
            new_hours: Some(vec![open(&week, "09:00", "17:00")]),
            ..of(
                "h",
                change("opening_hours", Some("Mo-Tu 09:00-17:00"), decision),
            )
        };
        let mut ticket = answered(
            "t",
            PlaceAnswer::Same,
            vec![
                new_hours(Pending),
                of("p", change("phone", Some("+48 1"), Pending)),
                of("w", change("website", Some("https://a.pl"), Pending)),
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
            fact("p", "phone", "1"),
            fact("w", "website", "a.pl"),
            fact("v", "payment", "VISA"),
            fact("b", "payment", "BLIK"),
            fact("x", "parcels", "DHL"),
        ]);
        let all = steps(&ticket, &Draft::default());
        assert_eq!(
            short(&all),
            [
                ("place", Recorded("same")),
                ("name", Recorded("same")),
                ("hours", Open),
                ("phone", Open),
                ("website", Open),
            ]
        );
        assert_eq!(all[1].value, "Thaim Massage", "as the map spells it");
        assert_eq!(all[3].keys(), ["phone"], "each tag has its own answer");
        let sorted = sort(&ticket);
        assert_eq!(sorted.extras.len(), 1);
        assert_eq!(sorted.extras[0].keys, ["payment:visa", "payment:blik"]);
        assert_eq!(sorted.unused, ["Parcels: DHL"]);

        // What is recorded says how, and stays in its place.
        for (decision, how, value) in [
            (Accepted, "changed", "Mon, Tue 9:00–17:00"),
            (Rejected, "kept", "Mon, Tue 10:00–17:00"),
        ] {
            ticket.changes[0] = new_hours(decision);
            let hours = steps(&ticket, &Draft::default()).remove(2);
            assert_eq!(
                (hours.progress, hours.value.as_str()),
                (Recorded(how), value)
            );
        }
        ticket.changes[1].decision = Rejected;
        ticket.changes[2].decision = Rejected;
        let contact = steps(&ticket, &Draft::default()).remove(3);
        assert_eq!(contact.progress, Recorded("left out"));
        ticket.changes[1].decision = Accepted;
        ticket.changes[1].value = Some("+48 2".into());
        let contact = steps(&ticket, &Draft::default()).remove(3);
        assert_eq!(contact.progress, Recorded("edited"));
    }

    #[test]
    fn a_number_that_fits_is_recorded_too() {
        let mut ticket = answered("t", PlaceAnswer::Same, vec![]);
        ticket.facts.push(fact("p", "phone", "1"));
        let all = steps(&ticket, &Draft::default());
        assert_eq!(all[2].title, "phone");
        assert_eq!(all[2].progress, Recorded("same"));
        // A second number says nothing next to one that differs.
        ticket.facts.push(fact("q", "phone", "2"));
        ticket.changes = vec![of("q", change("phone", Some("+48 2"), Pending))];
        let all = steps(&ticket, &Draft::default());
        assert_eq!(short(&all)[2..], [("phone", Open)]);
    }

    #[test]
    fn another_name_brings_up_the_type_and_the_old_details() {
        let name = |decision| Change {
            old: Some("Tao".into()),
            ..of("n", change("name", Some("Thaim"), decision))
        };
        let mut ticket = answered(
            "t",
            PlaceAnswer::Same,
            vec![
                name(Pending),
                by_answer(change("shop", None, Pending)),
                by_answer(change("amenity", Some("cafe"), Pending)),
                by_answer(change("contact:phone", None, Pending)),
                by_answer(change("website", None, Pending)),
                by_answer(change("check_date:opening_hours", None, Pending)),
            ],
        );
        ticket.facts.push(fact("c", "category", "bubble tea shop"));
        ticket.place.as_mut().unwrap().kind = Some("amenity=cafe".into());
        let all = steps(&ticket, &Draft::default());
        assert_eq!(
            short(&all)[1..],
            [
                ("name", Open),
                ("type", Open),
                ("old-contact:phone", Open),
                ("old-website", Open),
                ("old-check_date:opening_hours", Open)
            ]
        );
        assert_eq!(all[2].keys(), ["shop", "amenity"]);
        assert_eq!(
            (all[2].value.as_str(), all[2].ask),
            ("amenity=cafe", Ask::Kind)
        );
        assert_eq!((&*all[3].title, &*all[3].value), ("Old details", "old"));
        assert_eq!(reason(&ticket), "name, type, old details");
        // Without the old hours, it means nothing when they were checked.
        let mut hours = ticket.clone();
        hours
            .changes
            .push(by_answer(change("opening_hours", None, Pending)));
        let all = steps(&hours, &Draft::default());
        let step = all.iter().find(|step| step.id == "old-opening_hours");
        assert_eq!(
            step.unwrap().keys(),
            ["opening_hours", "check_date:opening_hours"]
        );
        assert_eq!(all.len(), 6);

        // If the map's name is right, nothing else is in doubt.
        ticket.changes[0] = name(Rejected);
        let all = steps(&ticket, &Draft::default());
        assert_eq!(short(&all)[1..], [("name", Recorded("kept"))]);
        assert_eq!(all[1].value, "Tao");
    }

    #[test]
    fn facts_wait_until_the_place_is_known() {
        let mut ticket = ticket("t", TicketState::NeedsChoice);
        ticket.facts.extend([
            fact("p", "phone", "1"),
            fact("w", "website", "a.pl"),
            fact("x", "wifi", "yes"),
        ]);
        let waiting = [("name", Later), ("phone", Later), ("website", Later)];
        let mut draft = Draft::default();
        let all = steps(&ticket, &draft);
        assert_eq!(all[0].progress, Open);
        assert_eq!(short(&all)[1..], waiting);

        draft.sent = Some(Sent::Place(NEW_PLACE.into(), "new"));
        let all = steps(&ticket, &draft);
        assert_eq!(all[0].progress, Recorded("new"));
        assert_eq!(
            short(&all)[1..],
            waiting,
            "nothing is open while it is on its way"
        );

        // Without a guess, the mapper chooses the type.
        let new = answered("t", PlaceAnswer::New, vec![]);
        let all = steps(&new, &Draft::default());
        assert_eq!(
            short(&all),
            [
                ("place", Recorded("new")),
                ("position", Recorded("set")),
                ("type", Open)
            ]
        );
        let mut other = new.clone();
        other.place.as_mut().unwrap().replaces = Some(Replaced {
            object: "node/7".parse().unwrap(),
            tags: Tags::from([("name".into(), "Clinic".into())]),
        });
        let all = steps(&other, &Draft::default());
        assert_eq!(all[0].value, "Replaces Clinic");
        other.state = TicketState::Sent;
        assert_eq!(reason(&other), "Replaces Clinic");
        // Changing one's mind starts with the place again.
        let other = Draft {
            sent: Some(Sent::Place("Tea".into(), "chosen")),
            ..Draft::default()
        };
        let all = steps(&new, &other);
        assert_eq!(all[0].value, "Tea");
        assert_eq!(short(&all)[1..], [("name", Later)]);
        let detail = Draft {
            sent: Some(Sent::Detail),
            ..Draft::default()
        };
        assert_eq!(steps(&new, &detail).len(), 3);
    }

    #[test]
    fn only_a_suggested_match_opens_a_pin() {
        let mut ticket = ticket("t", TicketState::NeedsChoice);
        let mut suggest = |answer, chances: &[f64]| {
            let places = (1..)
                .zip(chances)
                .map(|(id, chance)| place(id, "A", *chance));
            ticket.suggestion = Some(Suggestion {
                answer: Some(answer),
                no_budget: false,
                kind: None,
                places: places.collect(),
            });
            initial_object(&ticket).map(|object| object.id)
        };
        assert_eq!(suggest(PlaceAnswer::Same, &[0.7, 0.2]), Some(1));
        assert_eq!(suggest(PlaceAnswer::Same, &[]), None);
        assert_eq!(suggest(PlaceAnswer::New, &[0.2]), None);
    }

    /// Days, old and new times.
    fn in_short(all: &[Hours]) -> Vec<(&str, Option<&str>, Option<&str>)> {
        all.iter()
            .map(|line| (&*line.days, line.old.as_deref(), line.new.as_deref()))
            .collect()
    }

    #[test]
    fn hours_are_compared_day_by_day() {
        let closed = |days: &[Day]| HoursRule {
            days: days.to_vec(),
            closed: true,
            intervals: Vec::new(),
        };
        let old = [
            open(&[Day::Mo, Day::Tu, Day::We], "09:00", "17:00"),
            open(&[Day::Fr], "09:00", "17:00"),
            open(&[Day::Su], "10:00", "18:00"),
            closed(&[Day::Ph]),
        ];
        let new = [
            open(&[Day::Mo, Day::Tu, Day::Fr], "09:00", "17:00"),
            open(&[Day::We, Day::Sa], "09:00", "18:00"),
            closed(&[Day::Th]),
            open(&[Day::TradingSu], "10:00", "18:00"),
        ];
        let rows = compare_hours(Some(("a", Some(&old))), Some(("b", Some(&new))));
        assert_eq!(
            in_short(&rows),
            [
                // Days that are alike are together, as on signs.
                ("Mon, Tue, Fri", Some("9:00–17:00"), Some("9:00–17:00")),
                ("Wed", Some("9:00–17:00"), Some("9:00–18:00")),
                // On the sign, and what the map means without saying it.
                ("Thu", Some("closed"), Some("closed")),
                ("Sat", Some("closed"), Some("9:00–18:00")),
                ("Sun", Some("10:00–18:00"), Some("closed")),
                ("Trading Sundays", None, Some("10:00–18:00")),
                ("Public holidays", Some("closed"), None),
            ]
        );
        // On days that neither mentions, nothing is said.
        let short_week = [open(&[Day::Mo], "09:00", "17:00")];
        let side = Some(("Mo 09:00-17:00", Some(&short_week[..])));
        assert_eq!(compare_hours(side, side).len(), 1);
    }

    #[test]
    fn hours_that_cannot_be_compared_are_all_old_or_new() {
        let rules = [open(&[Day::Mo], "09:00", "17:00")];
        let new = Some(("Mo 09:00-17:00", Some(&rules[..])));
        let line = ("Mon", None, Some("9:00–17:00"));
        assert_eq!(in_short(&compare_hours(None, new)), [line]);
        let strange = Some(("sunrise-sunset", None));
        assert_eq!(
            in_short(&compare_hours(strange, new)),
            [("", Some("sunrise-sunset"), None), line]
        );
        assert_eq!(
            in_short(&compare_hours(new, None)),
            [("Mon", Some("9:00–17:00"), None)]
        );
        let same = Some("sunrise-sunset");
        assert_eq!(
            in_short(&compare_hours(strange, strange)),
            [("", same, same)]
        );
    }
}
