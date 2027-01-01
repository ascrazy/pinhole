//! A ticket with everything that is known about it, as one document. Every step from the photo to the
//! finished edit is a function in here, which either does all of it or changes nothing.

use crate::data::{
    Action, AnswerPlace, Change, Decide, Decision, Fact, Location, Match, NewFact, ObjectId,
    ObjectType, Owner, Photo, Place, PlaceAnswer, Places, ReadingState, Replaced, Suggestion, Tags,
    Ticket, TicketPlace, TicketState, Turn, address::Addresses, kinds,
};
use serde::{Deserialize, Serialize};

use crate::{
    edit::{ApprovedChange, Payload},
    places::{self, Element, Near, Point, REACH, matcher, overpass::Area},
    rules::{
        edit::{self, ByHand},
        hours::{self, Comparison},
        removal,
    },
    words::{explain, why_not_sent},
};

/// Why a ticket is back: someone else has changed the place.
pub const CHANGED: &str = "changed";
/// Why an edit from before phones published themselves is back: nobody can tell any more what became of it.
const UNKNOWN: &str = "unknown";
/// The walk of the example that is a part of the app. Its only photo is never published.
pub const EXAMPLE: &str = "example";
/// The walk of everything that began on the map and not with a photo.
pub const WITHOUT_PHOTO: &str = "map";
/// The longest value OpenStreetMap accepts.
const LONGEST: usize = 255;
/// How many places the mapper sees first.
const SHOWN: usize = 6;
/// Of so many decisions, a ticket knows that they were carried out. The app never repeats older ones.
const REMEMBERED: usize = 100;
/// How often something is started that never ends. Then it is probably the reason why the app stopped.
const MOST_STARTS: u32 = 10;

/// What can be wrong with a step. Then nothing has changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The mapper saw another state of the ticket.
    Outdated,
    AlreadySent,
    /// It is on its way to the map.
    Sending,
    NothingToRetry,
    WrongState(TicketState),
    Undecided,
    UnknownPlace,
    Invalid(&'static str),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let words = match self {
            Self::Outdated => "it has changed in the meantime",
            Self::AlreadySent => "this place is on its way to OpenStreetMap or there already",
            Self::Sending => "this place is on its way to OpenStreetMap",
            Self::NothingToRetry => "nothing has failed that could be tried again",
            Self::WrongState(state) => {
                return write!(f, "not possible while the ticket is {}", state.as_str());
            }
            Self::Undecided => "some changes still need a decision",
            Self::UnknownPlace => "the place is not near this walk; choose from the list",
            Self::Invalid(why) => why,
        };
        f.write_str(words)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Work {
    Read,
    Find,
}

/// What is left to do before the mapper can check a ticket, or what went wrong with it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub work: Work,
    /// The ID of the question for the AI. It stays the same until there is a result, or until an answer
    /// was of no use, so nothing is paid twice.
    pub question: String,
    /// How often it went wrong.
    #[serde(default)]
    pub failures: u32,
    /// Not before this time.
    #[serde(default)]
    pub again_at: i64,
    /// Why it did not work the last time.
    #[serde(default)]
    pub error: Option<String>,
    /// The app gave up.
    #[serde(default)]
    pub is_stuck: bool,
    /// How often it was started since something was last known about it.
    #[serde(default)]
    pub starts: u32,
    /// The mapper asked for it, although they entered something by hand.
    #[serde(default)]
    pub is_wanted: bool,
    /// When they did. Who asked first is served first.
    #[serde(default)]
    pub asked_at: i64,
}

/// What the AI can do that the mapper uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    /// There is no AI, so the mapper checks everything by hand.
    None,
    Ready,
    /// It reads no more photos for now, but the places of those that it has read are still looked for.
    UsedUp,
    /// Nothing goes on for now.
    Stopped,
}

impl Reader {
    /// Whether it cannot do this right now, although it is there.
    fn is_paused(self, work: Work) -> bool {
        self == Self::Stopped || self == Self::UsedUp && work == Work::Read
    }
}

impl Task {
    pub fn new(work: Work, question: String) -> Self {
        Self {
            work,
            question,
            failures: 0,
            again_at: 0,
            error: None,
            is_stuck: false,
            starts: 0,
            is_wanted: false,
            asked_at: 0,
        }
    }
}

/// The answer to which place a ticket is about.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Placed {
    pub answer: PlaceAnswer,
    pub by_app: bool,
    /// None for a new place.
    pub object: Option<ObjectId>,
    /// The point on the map that a new place replaces.
    pub replaces: Option<ObjectId>,
    /// Where a new place goes.
    pub location: Option<Point>,
    /// What a new business is.
    pub kind: Option<String>,
}

/// One change of the edit, and whether the mapper decided about it, and not the app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decided {
    pub change: Change,
    pub by_user: bool,
}

/// Who sends a finished edit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SentBy {
    /// From before phones did it themselves, so our server may have sent it. It cannot be asked any more, see
    /// [`Record::settle_from_before`].
    #[default]
    Server,
    Phone,
}

/// A finished edit on its way to the map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sending {
    /// Whoever sends it does so only once for each ID.
    pub id: String,
    pub payload: Payload,
    #[serde(default)]
    pub by: SentBy,
    /// Who published it, by their number on OpenStreetMap. It only ever goes there in their name. None if nobody
    /// has written it down, and then nobody may send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<i64>,
    /// The changeset into which this phone has uploaded it, or was about to, as long as nobody knows how that
    /// ended. Nothing else may be sent for this edit until then. See docs/publishing.md.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changeset: Option<i64>,
}

/// A decision that was carried out, and the ticket's revision right afterwards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handled {
    pub id: String,
    pub revision: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub walk_id: String,
    pub state: TicketState,
    /// Goes up with every decision, and when the map has changed. What an AI finds out does not count: a
    /// decision that the mapper makes at the same moment is still what they want.
    pub revision: i64,
    pub photos: Vec<Photo>,
    /// Where the photo was taken. Very old ones can lack it.
    pub location: Option<Point>,
    #[serde(default)]
    pub facts: Vec<Fact>,
    /// None once the ticket has a result.
    #[serde(default)]
    pub task: Option<Task>,
    /// Which place it might be.
    #[serde(default)]
    pub search: Option<Suggestion>,
    #[serde(default)]
    pub place: Option<Placed>,
    /// The place, or the one that a new place replaces, as it was when the mapper saw it.
    #[serde(default)]
    pub object: Option<Element>,
    #[serde(default)]
    pub changes: Vec<Decided>,
    #[serde(default)]
    pub by_hand: ByHand,
    /// The version of the rules that made the changes.
    #[serde(default)]
    pub rules: i64,
    /// Stays there once it is sent.
    #[serde(default)]
    pub sending: Option<Sending>,
    /// Why it is not sent yet, or why it has to be checked again.
    #[serde(default)]
    pub send_problem: Option<String>,
    /// The page on OpenStreetMap that shows it, once it was sent.
    #[serde(default)]
    pub map_url: Option<String>,
    #[serde(default)]
    pub handled: Vec<Handled>,
    /// The place is not there any more, so it is taken off the map. Such a ticket has no photo, and is only here
    /// while it is on its way: nothing of it would be lost that the mapper has entered.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removes: bool,
    pub updated_at: i64,
}

fn location((lat, lon): Point) -> Location {
    Location { lat, lon }
}

fn valid(point: Option<Point>) -> Result<Point> {
    point
        .filter(|(lat, lon)| (-90.0..=90.0).contains(lat) && (-180.0..=180.0).contains(lon))
        .ok_or(Error::Invalid("set a position on the map first"))
}

/// Whether a value can be sent.
pub fn check(key: &str, value: &str) -> Result<()> {
    if value.chars().count() > LONGEST {
        return Err(Error::Invalid(
            "OpenStreetMap accepts at most 255 characters",
        ));
    }
    if value.chars().any(char::is_control) {
        return Err(Error::Invalid("the value must be a single line"));
    }
    if key == "opening_hours" && !hours::is_valid(value) {
        return Err(Error::Invalid(
            "these are not valid opening hours, such as Mo-Fr 09:00-17:00",
        ));
    }
    Ok(())
}

/// Whether the mapper can write a value for a detail that nothing was suggested for. What kind of business
/// it is, they choose from a list.
fn can_be_written(key: &str) -> bool {
    !key.is_empty()
        && key.chars().count() <= LONGEST
        && !key.chars().any(char::is_control)
        && !kinds::KEYS.contains(&key)
}

/// Whether a place has the hours on the sign.
fn same_hours(facts: &[Fact], tags: &Tags) -> Option<bool> {
    let is_ours = |fact: &&Fact| fact.owner == Owner::Business && !fact.temporary;
    let sign = facts
        .iter()
        .filter(is_ours)
        .find(|fact| fact.hours.is_some())?;
    match hours::compare_fact(sign, Some(tags.get("opening_hours")?))? {
        Comparison::Same => Some(true),
        Comparison::Different(_) => Some(false),
        Comparison::Unclear(_) => None,
    }
}

fn compare_hours(place: &mut Place, facts: &[Fact]) {
    place.same_hours = same_hours(facts, &place.tags);
    let tag = place.tags.get("opening_hours");
    place.hours = tag.and_then(|tag| hours::as_on_sign(tag));
}

fn as_place(element: &Element, distance_m: f64, chance: Option<f64>) -> Place {
    Place {
        object: element.object,
        location: location((element.lat, element.lon)),
        tags: element.tags.clone(),
        distance_m,
        chance,
        same_hours: None,
        hours: None,
    }
}

impl Record {
    /// A new photo.
    pub fn new(
        id: String,
        walk_id: String,
        photo: Photo,
        at: Point,
        question: String,
        now: i64,
    ) -> Self {
        Self {
            id,
            walk_id,
            state: TicketState::Working,
            revision: 1,
            photos: vec![photo],
            location: Some(at),
            facts: Vec::new(),
            task: Some(Task::new(Work::Read, question)),
            search: None,
            place: None,
            object: None,
            changes: Vec::new(),
            by_hand: ByHand::default(),
            rules: 0,
            sending: None,
            send_problem: None,
            map_url: None,
            handled: Vec::new(),
            removes: false,
            updated_at: now,
        }
    }

    /// Takes a place off the map that is not there any more, as soon as the mapper is [`Self::done`]. Everything that
    /// goes away with it is accepted. An error if it cannot go without leaving something useless behind.
    pub fn removal(id: String, place: Element, now: i64) -> Result<Self> {
        let keys = removal::removed(place.object, &place.tags);
        let keys = keys.ok_or(Error::Invalid(
            "the place is an area of its own, which only a full editor can remove",
        ))?;
        let change = |key: String| Decided {
            change: Change {
                old: place.tags.get(&key).cloned(),
                key,
                action: Action::Remove,
                suggested: None,
                value: None,
                decision: Decision::Accepted,
                source: edit::Source::User.as_str().into(),
                fact_id: None,
                optional: false,
                issues: Vec::new(),
                old_hours: None,
                new_hours: None,
            },
            by_user: true,
        };
        let changes = keys.into_iter().map(change).collect();
        Ok(Self {
            changes,
            removes: true,
            ..Self::map_edit(id, place, now)
        })
    }

    /// The mapper chose this existing place on the map. No sign has been read or checked.
    pub fn map_edit(id: String, place: Element, now: i64) -> Self {
        Self {
            id,
            walk_id: WITHOUT_PHOTO.into(),
            state: TicketState::NeedsReview,
            revision: 1,
            photos: Vec::new(),
            location: Some((place.lat, place.lon)),
            facts: Vec::new(),
            task: None,
            search: None,
            place: Some(Placed {
                answer: PlaceAnswer::Same,
                by_app: false,
                object: Some(place.object),
                replaces: None,
                location: None,
                kind: None,
            }),
            changes: Vec::new(),
            object: Some(place),
            by_hand: ByHand::default(),
            rules: edit::VERSION,
            sending: None,
            send_problem: None,
            map_url: None,
            handled: Vec::new(),
            removes: false,
            updated_at: now,
        }
    }

    fn move_to(&mut self, state: TicketState, now: i64) {
        self.state = state;
        self.revision += 1;
        self.updated_at = now;
    }

    /// The app has done something, and not the mapper.
    fn go_on(&mut self, state: TicketState, now: i64) {
        self.state = state;
        self.updated_at = now;
    }

    /// Whether the mapper need not wait for the app.
    fn is_open(&self) -> Result<()> {
        if self.state == TicketState::Working && self.location.is_some() {
            return Ok(());
        }
        self.in_state(&[TicketState::NeedsChoice, TicketState::NeedsReview])
    }

    fn in_state(&self, allowed: &[TicketState]) -> Result<()> {
        if allowed.contains(&self.state) {
            Ok(())
        } else {
            Err(Error::WrongState(self.state))
        }
    }

    /// Whether it is the example, which must never be on the map.
    pub fn is_example(&self) -> bool {
        self.walk_id == EXAMPLE
    }

    /// Whether no AI has read the photo yet.
    pub fn is_unread(&self) -> bool {
        self.task
            .as_ref()
            .is_some_and(|task| task.work == Work::Read)
    }

    /// Whether the mapper has done something with it that must not be lost or overtaken.
    pub fn is_touched(&self) -> bool {
        self.place.as_ref().is_some_and(|place| !place.by_app)
            || self.changes.iter().any(|decided| decided.by_user)
            || !self.by_hand.values.is_empty()
    }

    /// Which of two tickets with the same photo stays, if a phone has both: the one that is further along,
    /// or the newer one. Of what is on its way, the one stays that may be on the map already.
    pub fn is_better_than(&self, other: &Self) -> bool {
        let rank = |record: &Self| {
            let sending = record.sending.as_ref();
            let progress = match record.state {
                TicketState::Sent => 6,
                TicketState::Ready if sending.is_some_and(|it| it.changeset.is_some()) => 5,
                TicketState::Ready if sending.is_some_and(|it| it.by == SentBy::Server) => 4,
                TicketState::Ready => 3,
                _ if record.is_touched() => 2,
                _ => i32::from(!record.is_unread()),
            };
            (progress, record.updated_at)
        };
        rank(self) > rank(other)
    }

    // What the mapper does.

    /// Whether this decision was carried out before, and the revision that it led to.
    pub fn was_handled(&self, id: &str) -> Option<i64> {
        let handled = self.handled.iter().find(|handled| handled.id == id);
        handled.map(|handled| handled.revision)
    }

    /// Carries out a decision once. `seen` is what the mapper saw. Returns the revision afterwards.
    pub fn handle(
        &mut self,
        id: &str,
        seen: i64,
        step: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<i64> {
        if let Some(revision) = self.was_handled(id) {
            return Ok(revision);
        }
        if self.revision != seen {
            return Err(Error::Outdated);
        }
        // An error in the middle must not leave half of it behind.
        let mut next = self.clone();
        step(&mut next)?;
        next.handled.push(Handled {
            id: id.to_owned(),
            revision: next.revision,
        });
        let old = next.handled.len().saturating_sub(REMEMBERED);
        next.handled.drain(..old);
        *self = next;
        Ok(self.revision)
    }

    /// The mapper says which place it is, or that it is not on the map yet. `area` is what is around the
    /// walk. They need not wait until the photo is read.
    pub fn answer_place(
        &mut self,
        answer: &AnswerPlace,
        area: Option<&Area>,
        now: i64,
    ) -> Result<()> {
        self.is_open()?;
        if answer
            .kind
            .as_deref()
            .is_some_and(|kind| !kinds::is_kind(kind))
        {
            return Err(Error::Invalid("that is not a kind of business"));
        }
        // What the mapper chose before stays, for example when a new place is moved.
        let before = self.place.as_ref();
        let kind = answer.kind.clone();
        let kind = kind.or_else(|| before.and_then(|place| place.kind.clone()));
        let kind = kind.or_else(|| self.search.as_ref()?.kind.clone());
        let mut placed = Placed {
            answer: answer.answer,
            by_app: false,
            object: None,
            replaces: None,
            location: None,
            kind,
        };
        let element = if answer.answer == PlaceAnswer::New {
            let old = match answer.replaces {
                Some(object) if object.kind != ObjectType::Node => {
                    return Err(Error::Invalid("only a single pin can be replaced"));
                }
                Some(object) => Some(self.find(object, area)?),
                None => None,
            };
            placed.replaces = answer.replaces;
            let wanted = answer.location.map(|at| (at.lat, at.lon));
            let position = wanted.or(old.as_ref().map(|old| (old.lat, old.lon)));
            placed.location = Some(valid(position)?);
            old
        } else {
            let object = answer
                .object
                .ok_or(Error::Invalid("choose a place first"))?;
            placed.object = Some(object);
            Some(self.find(object, area)?)
        };
        let is_same = before.is_some_and(|before| before.object == placed.object);
        self.by_hand.kind = answer.kind.is_some() || self.by_hand.kind && is_same;
        self.set_place(placed, element, now);
        self.revision += 1;
        // Nobody has to look for it any more.
        self.task.take_if(|task| task.work == Work::Find);
        if answer.kind.is_some() {
            // What the mapper chose from the list is no question any more.
            for decided in &mut self.changes {
                if decided.change.says_kind(answer.kind.as_deref()) {
                    decided.change.decision = Decision::Accepted;
                    decided.by_user = true;
                }
            }
        }
        Ok(())
    }

    /// The object from what is around the walk, or as the ticket knows it.
    fn find(&self, object: ObjectId, area: Option<&Area>) -> Result<Element> {
        let around = area.into_iter().flat_map(|area| &area.places);
        let mut all = around.chain(&self.object);
        let found = all.find(|place| place.object == object);
        found.cloned().ok_or(Error::UnknownPlace)
    }

    /// Stores which place it is, and suggests changes to it. `object` is the current state of the place,
    /// or of the one that a new place replaces.
    fn set_place(&mut self, placed: Placed, object: Option<Element>, now: i64) {
        self.place = Some(placed);
        self.object = object;
        self.build();
        self.go_on(TicketState::NeedsReview, now);
    }

    /// The place, unless it is a new one.
    fn mapped(&self) -> Option<&Element> {
        let is_same = |place: &Placed| place.answer == PlaceAnswer::Same;
        let is_mapped = self.place.as_ref().is_some_and(is_same);
        // Nothing of a replaced place is kept, so there is nothing to compare with.
        self.object.as_ref().filter(|_| is_mapped)
    }

    /// Builds the edit from the facts. Decisions of the mapper about suggestions that stay the same are
    /// kept, and so is what they wrote.
    fn build(&mut self) {
        let Some(placed) = &self.place else {
            self.changes.clear();
            return;
        };
        let none = Tags::new();
        let first = self
            .photos
            .iter()
            .filter_map(|photo| photo.captured_local.as_deref());
        let day = first.min().and_then(|time| time.get(..10)?.parse().ok());
        let changes = edit::changes(edit::Input {
            from_map: self.walk_id == WITHOUT_PHOTO,
            answer: placed.answer,
            tags: self.mapped().map_or(&none, |object| &object.tags),
            facts: &self.facts,
            kind: placed.kind.as_deref(),
            day,
            by_hand: &self.by_hand,
        });
        let known = std::mem::take(&mut self.changes);
        let with_decision = |change: edit::NewChange| {
            let is_written = change.source == edit::Source::User;
            let mut change = Change {
                key: change.key,
                action: change.action,
                old: change.old,
                value: change.new.clone(),
                suggested: change.new,
                decision: change.decision,
                source: change.source.as_str().into(),
                fact_id: change.fact_id,
                optional: change.optional,
                issues: change.issues.into_iter().map(str::to_owned).collect(),
                old_hours: None,
                new_hours: None,
            };
            if change
                .value
                .as_ref()
                .is_some_and(|value| value.chars().count() > LONGEST)
            {
                change.value = None;
                change.decision = Decision::Pending;
                change.issues.push("too_long".into());
            }
            let before = known.iter().find(
                |Decided {
                     change: before,
                     by_user,
                 }| {
                    *by_user
                        && (&before.key, before.action, &before.old, &before.suggested)
                            == (&change.key, change.action, &change.old, &change.suggested)
                },
            );
            if let Some(Decided { change: before, .. }) = before {
                change.decision = before.decision;
                change.value.clone_from(&before.value);
            }
            let by_user = is_written || before.is_some();
            Decided {
                by_user: by_user && change.decision != Decision::Pending,
                change,
            }
        };
        self.changes = changes.into_iter().map(with_decision).collect();
        self.rules = edit::VERSION;
    }

    /// Builds the edit again if older rules made it. Returns whether something may have changed.
    pub fn refresh(&mut self, now: i64) -> bool {
        let is_old = self.state == TicketState::NeedsReview && self.rules < edit::VERSION;
        if is_old {
            self.build();
            self.move_to(self.state, now);
        }
        is_old
    }

    /// The mapper accepts, changes or rejects one suggestion, or writes a detail that nothing was
    /// suggested for.
    pub fn decide(&mut self, wanted: &Decide, now: i64) -> Result<()> {
        self.in_state(&[TicketState::NeedsReview])?;
        let key = wanted.key.as_str();
        let value = wanted.value.as_deref().map(str::trim);
        let value = value.filter(|value| !value.is_empty());
        let known = self.changes.iter().position(|one| one.change.key == key);
        let is_written = known.is_none_or(|n| {
            matches!(
                self.changes[n].change.source.as_str(),
                "user" | "check_date"
            )
        });
        if is_written {
            return self.write(key, value, wanted.decision, now);
        }
        let Some(n) = known else {
            return Err(Error::Invalid("there is no such change"));
        };
        let change = self.changes[n].change.clone();
        let value = match (change.action, wanted.decision) {
            (Action::Remove, _) => None,
            // Starting over also takes back what the mapper wrote.
            (Action::Set, Decision::Pending) => value.map(str::to_owned).or(change.suggested),
            (Action::Set, _) => value.map(str::to_owned).or(change.value),
        };
        let mut decision = wanted.decision;
        if change.action == Action::Set && decision == Decision::Accepted {
            let Some(value) = &value else {
                return Err(Error::Invalid("write a value first"));
            };
            check(key, value)?;
            if Some(value) == change.old.as_ref() {
                // What the map already says is no change.
                decision = Decision::Rejected;
            }
        }
        self.settle(n, decision, value);
        if let Some(answer) = self.place.as_ref().map(|place| place.answer)
            && key == "name"
        {
            for n in 0..self.changes.len() {
                let follower = &self.changes[n].change;
                if follower.follows_name(answer)
                    && let Some(after) = follower.after_name(change.decision, decision)
                {
                    let value = follower.value.clone();
                    self.settle(n, after, value);
                }
            }
        }
        self.move_to(self.state, now);
        Ok(())
    }

    fn settle(&mut self, n: usize, decision: Decision, value: Option<String>) {
        let decided = &mut self.changes[n];
        decided.change.decision = decision;
        decided.change.value = value;
        decided.by_user = decision != Decision::Pending;
    }

    /// Takes in what the mapper wrote about a detail, or takes it back.
    fn write(
        &mut self,
        key: &str,
        value: Option<&str>,
        decision: Decision,
        now: i64,
    ) -> Result<()> {
        if !can_be_written(key) {
            return Err(Error::Invalid("there is no such change"));
        }
        let mapped = self.mapped().and_then(|object| object.tags.get(key));
        let value = value.filter(|_| decision == Decision::Accepted);
        match value {
            // Even confirming the original date overrides the date of the photo.
            Some(value)
                if mapped.is_none_or(|mapped| mapped != value) || key.starts_with("check_date") =>
            {
                check(key, value)?;
                self.by_hand.values.insert(key.into(), value.into());
            }
            _ => {
                self.by_hand.values.remove(key);
            }
        }
        self.build();
        self.move_to(self.state, now);
        Ok(())
    }

    /// The place, once nothing is left to decide.
    fn decided(&self) -> Result<&Placed> {
        self.in_state(&[TicketState::NeedsReview])?;
        let place = self.place.as_ref();
        let place = place.ok_or(Error::Invalid("choose a place first"))?;
        let mut changes = self.changes.iter().map(|decided| &decided.change);
        if changes.any(|change| change.decision == Decision::Pending) {
            return Err(Error::Undecided);
        }
        Ok(place)
    }

    /// The same for the example. There is nothing to send, so it is over at once.
    pub fn finish_example(&mut self, now: i64) -> Result<()> {
        if !self.is_example() {
            return Err(Error::Invalid(
                "only the example ends without being published",
            ));
        }
        self.decided()?;
        self.move_to(TicketState::Sent, now);
        Ok(())
    }

    /// The mapper has checked everything. What was accepted is frozen, and can be sent as `id` in the name of
    /// `author`. `others` are the tickets of the same walk.
    pub fn done<'a>(
        &mut self,
        id: String,
        author: i64,
        others: impl IntoIterator<Item = &'a Self>,
        now: i64,
    ) -> Result<()> {
        if self.is_example() {
            return Err(Error::Invalid("the example cannot be published"));
        }
        let place = self.decided()?;
        let changes = self.changes.iter().map(|decided| &decided.change);
        let accepted = changes.filter(|change| change.decision == Decision::Accepted);
        let changes: Vec<_> = accepted
            .map(|change| ApprovedChange {
                key: change.key.clone(),
                old: change.old.clone(),
                new: change.value.clone(),
                manual_date: change.source == "user" && change.key.starts_with("check_date"),
            })
            .collect();
        if self.walk_id == WITHOUT_PHOTO
            && (changes.is_empty() || self.send_problem.as_deref() == Some("gone"))
        {
            return Err(Error::Undecided);
        }
        let says_what = |change: &ApprovedChange| kinds::KEYS.contains(&change.key.as_str());
        if place.answer == PlaceAnswer::New {
            if !changes.iter().any(says_what) {
                return Err(Error::Invalid("choose what kind of business it is"));
            }
            if self.is_added_by(others, &changes) {
                return Err(Error::Invalid(
                    "another photo of this walk already adds this place; skip this one",
                ));
            }
        }
        let payload = Payload {
            format: 1,
            object: place.object,
            version: self.mapped().map(|object| object.version),
            replaces: self.replaced(),
            location: place.location.map(location),
            changes,
            removes: self.removes,
            from_map: self.walk_id == WITHOUT_PHOTO,
        };
        self.sending = Some(Sending {
            id,
            payload,
            by: SentBy::Phone,
            author: Some(author),
            changeset: None,
        });
        self.send_problem = None;
        self.move_to(TicketState::Ready, now);
        Ok(())
    }

    /// Takes back "Publish", as long as nothing of it can be on the map. Whoever calls this makes sure that nobody
    /// is sending it.
    pub fn take_back(&mut self, now: i64) -> Result<()> {
        self.in_state(&[TicketState::Ready])?;
        let is_here =
            |sending: &Sending| sending.by == SentBy::Phone && sending.changeset.is_none();
        if !self.sending.as_ref().is_some_and(is_here) {
            return Err(Error::Sending);
        }
        self.sending = None;
        self.send_problem = None;
        self.move_to(TicketState::NeedsReview, now);
        Ok(())
    }

    /// Writes down who published it, if that is not known yet. Older apps kept that only in the name of a folder.
    pub fn is_by(&mut self, author: i64) {
        if let Some(sending) = &mut self.sending {
            sending.author.get_or_insert(author);
        }
    }

    fn replaced(&self) -> Option<Replaced> {
        let object = self.place.as_ref()?.replaces?;
        let old = self.object.as_ref().filter(|old| old.object == object)?;
        let tags = old.tags.clone();
        Some(Replaced { object, tags })
    }

    /// Whether another ticket adds a new place with the same name nearby, or has done so. Otherwise, both
    /// would appear on the map.
    fn is_added_by<'a>(
        &self,
        others: impl IntoIterator<Item = &'a Self>,
        changes: &[ApprovedChange],
    ) -> bool {
        const NEAR: f64 = 150.0;
        let name = |changes: &[ApprovedChange]| {
            let name = changes.iter().find(|change| change.key == "name")?;
            name.new.as_ref().map(|name| name.to_lowercase())
        };
        let position = self.place.as_ref().and_then(|place| place.location);
        let (Some(wanted), Some(position)) = (name(changes), position) else {
            return false;
        };
        let is_sent = |other: &&Self| {
            other.id != self.id && matches!(other.state, TicketState::Ready | TicketState::Sent)
        };
        let sent = others.into_iter().filter(is_sent);
        sent.filter_map(|other| other.sending.as_ref())
            .any(|other| {
                let is_near = other
                    .payload
                    .location
                    .is_some_and(|at| places::distance(position, (at.lat, at.lon)) < NEAR);
                other.payload.object.is_none()
                    && is_near
                    && name(&other.payload.changes).as_ref() == Some(&wanted)
            })
    }

    pub fn skip(&mut self, now: i64) -> Result<()> {
        self.is_open()?;
        self.send_problem = None;
        self.move_to(TicketState::Skipped, now);
        Ok(())
    }

    /// Takes back "skip". What is done is on its way to the map, so it stays as it is.
    pub fn reopen(&mut self, now: i64) -> Result<()> {
        if matches!(self.state, TicketState::Ready | TicketState::Sent) {
            return Err(Error::AlreadySent);
        }
        self.in_state(&[TicketState::Skipped])?;
        let state = if self.place.is_some() {
            TicketState::NeedsReview
        } else if self.location.is_none() || self.task.is_some() {
            // As if it had never been skipped.
            TicketState::Working
        } else {
            TicketState::NeedsChoice
        };
        self.move_to(state, now);
        Ok(())
    }

    /// Whether the mapper can delete it. What is on its way to the map stays until it is there.
    pub fn check_removable(&self) -> Result<()> {
        if self.state == TicketState::Ready {
            return Err(Error::Sending);
        }
        Ok(())
    }

    // What the app does with an AI.

    /// The task that can be done now, if there is one.
    pub fn due(&self, now: i64) -> Option<&Task> {
        let task = self.task.as_ref()?;
        let is_open = match self.state {
            TicketState::Working => true,
            TicketState::NeedsChoice | TicketState::NeedsReview => task.is_wanted,
            _ => false,
        };
        (is_open && !task.is_stuck && self.location.is_some() && task.again_at <= now)
            .then_some(task)
    }

    /// Whether the app still has something to do with it some day.
    pub fn is_waiting(&self) -> bool {
        self.due(i64::MAX).is_some()
    }

    /// Counts that a task begins. False if it was begun too often without an end.
    pub fn start(&mut self) -> bool {
        let Some(task) = &mut self.task else {
            return false;
        };
        task.starts += 1;
        if task.starts > MOST_STARTS {
            task.is_stuck = true;
            task.error = Some("crashed".into());
            return false;
        }
        true
    }

    /// Takes in what an AI read. `ids` makes an ID for each fact and for the next question. If the mapper has
    /// chosen the place in the meantime, that stays, and the facts are compared with it.
    pub fn read(
        &mut self,
        model: &str,
        facts: Vec<NewFact>,
        mut ids: impl FnMut() -> String,
        now: i64,
    ) {
        if !self.is_unread() {
            return;
        }
        let Some(photo) = self.photos.first_mut() else {
            return;
        };
        photo.read_by = Some(model.to_owned());
        let photo_id = photo.id.clone();
        let fact = |fact: NewFact| Fact {
            id: ids(),
            photo_id: photo_id.clone(),
            kind: fact.kind,
            text: fact.text,
            hours: fact.hours,
            days_guessed: fact.days_guessed,
            quote: fact.quote,
            owner: fact.owner,
            certain: fact.certain,
            temporary: fact.temporary,
            area: fact.area,
        };
        self.facts = facts.into_iter().map(fact).collect();
        if self.place.is_some() {
            self.task = None;
            if self.state == TicketState::NeedsReview {
                self.build();
            }
            self.go_on(self.state, now);
        } else {
            // Whoever asked for it still waits for it.
            let asked_at = self.task.as_ref().map_or(0, |task| task.asked_at);
            self.task = Some(Task {
                asked_at,
                ..Task::new(Work::Find, ids())
            });
            let state = match self.state {
                TicketState::Skipped => TicketState::Skipped,
                _ => TicketState::Working,
            };
            self.go_on(state, now);
        }
    }

    /// Settles which place it is, or leaves it to the mapper. None if no AI was asked, which can be because
    /// there is `no_budget`.
    pub fn found(&mut self, found: Option<&Match>, no_budget: bool, area: &Area, now: i64) {
        let is_asked = self
            .task
            .as_ref()
            .is_some_and(|task| task.work == Work::Find);
        let Some(point) = self.location.filter(|_| is_asked) else {
            return;
        };
        self.task = None;
        if self.place.is_some() {
            // The mapper was faster.
            return self.go_on(self.state, now);
        }
        let near = Near::of(area, point);
        let get = |object| {
            let mut places = near.places.iter();
            places.find(|(place, _)| place.object == object)
        };
        let mut candidates: Vec<(&Element, f64, Option<f64>)> = match found {
            Some(found) => {
                let mut chances = found.places.clone();
                // Stable, so equal chances stay sorted by distance.
                chances.sort_by(|a, b| b.1.total_cmp(&a.1));
                chances.dedup_by_key(|(object, _)| *object);
                let known = chances.into_iter().filter_map(|(object, chance)| {
                    let (place, distance) = get(object)?;
                    Some((place, *distance, Some(chance)))
                });
                known.collect()
            }
            None => {
                let all = near.places.iter();
                all.map(|(place, distance)| (place, *distance, None))
                    .collect()
            }
        };
        candidates.truncate(SHOWN);
        let best = candidates.first().map(|(place, ..)| *place);
        let verdict = found.map(|found| {
            let is_other = |place: &&Element| best.is_none_or(|best| best.object != place.object);
            let around = near.places.iter().chain(&near.left_out);
            let others = around.map(|(place, _)| place).filter(is_other);
            let others = others.map(|place| &place.tags);
            matcher::verdict(found, &self.facts, best.map(|place| &place.tags), others)
        });
        self.search = Some(Suggestion {
            answer: verdict.map(|verdict| verdict.answer),
            no_budget,
            kind: found.and_then(|found| found.kind.clone()),
            places: candidates
                .iter()
                .map(|(place, distance, chance)| as_place(place, *distance, *chance))
                .collect(),
        });
        let settled = best.filter(|_| verdict.is_some_and(|verdict| verdict.settled));
        match settled.cloned() {
            Some(place) if self.state != TicketState::Skipped => {
                let placed = Placed {
                    answer: PlaceAnswer::Same,
                    by_app: true,
                    object: Some(place.object),
                    replaces: None,
                    location: None,
                    kind: None,
                };
                self.set_place(placed, Some(place), now);
            }
            _ if self.state == TicketState::Skipped => {}
            _ => self.go_on(TicketState::NeedsChoice, now),
        }
    }

    /// The task did not work. `again_at` is None to give up. With a new
    /// `question`, the next try asks anew, because the answer was of no use.
    pub fn failed(
        &mut self,
        code: &str,
        again_at: Option<i64>,
        counts: bool,
        question: Option<String>,
    ) {
        let Some(task) = &mut self.task else { return };
        task.starts = 0;
        task.failures += u32::from(counts);
        task.error = Some(code.to_owned());
        task.is_stuck = again_at.is_none();
        task.again_at = again_at.unwrap_or_default();
        if let Some(question) = question {
            task.question = question;
        }
    }

    /// It was interrupted, which is nobody's fault.
    pub fn interrupted(&mut self) {
        if let Some(task) = &mut self.task {
            task.starts = 0;
        }
    }

    /// The mapper wants it tried again after it failed, or wants a photo read that they began by hand.
    pub fn retry(&mut self, question: String, now: i64) -> Result<()> {
        if matches!(self.state, TicketState::Ready | TicketState::Sent) {
            return Err(Error::AlreadySent);
        }
        let task = self.task.as_ref().ok_or(Error::NothingToRetry)?;
        // A question that is on its way or answered already must not be paid twice.
        let question = if task.is_stuck {
            question
        } else {
            task.question.clone()
        };
        let asked_at = if task.is_wanted { task.asked_at } else { now };
        self.task = Some(Task {
            is_wanted: true,
            asked_at,
            ..Task::new(task.work, question)
        });
        self.updated_at = now;
        Ok(())
    }

    // What comes back from the map.

    /// Its finished edit, as long as it is on its way.
    pub fn on_its_way(&self) -> Option<&Sending> {
        let sending = self.sending.as_ref();
        sending.filter(|_| self.state == TicketState::Ready)
    }

    /// Lets the mapper check an edit that our server may have sent, before phones did that. Nobody knows whether it
    /// did, so nobody may send it by themselves. All decisions are kept. Returns whether it was one.
    pub fn settle_from_before(&mut self, now: i64) -> bool {
        let is_unknown = self
            .on_its_way()
            .is_some_and(|sending| sending.by == SentBy::Server);
        if is_unknown {
            self.refused(UNKNOWN, now);
        }
        is_unknown
    }

    /// The upload of this edit goes into a changeset now, or nothing of it has arrived. False if this edit is
    /// not on its way any more, and then nothing may be uploaded.
    pub fn goes_into(&mut self, id: &str, changeset: Option<i64>) -> bool {
        let is_ready = self.state == TicketState::Ready;
        let sending = self.sending.as_mut();
        let Some(sending) = sending.filter(|sending| is_ready && sending.id == id) else {
            return false;
        };
        sending.changeset = changeset;
        true
    }

    /// It is on the map, on this page.
    pub fn sent(&mut self, map_url: Option<String>, now: i64) {
        if self.state != TicketState::Ready {
            return;
        }
        self.map_url = map_url;
        self.send_problem = None;
        if let Some(sending) = &mut self.sending {
            sending.changeset = None;
        }
        self.move_to(TicketState::Sent, now);
    }

    /// It is not on the map yet, for example because there is no connection.
    pub fn waits(&mut self, code: Option<&str>) {
        if self.state == TicketState::Ready {
            self.send_problem = code.map(str::to_owned);
        }
    }

    /// Something changed on the map after the mapper was done, or it cannot be changed this way, which
    /// `why` says. Decisions about details that are still the same are kept. If the object is gone, or
    /// if a new place was to replace it, the mapper has to choose again. `object` is how it is now. Returns
    /// the place that is not there any more.
    pub fn check_again(
        &mut self,
        object: Option<&Element>,
        why: &str,
        now: i64,
    ) -> Option<ObjectId> {
        if self.state != TicketState::Ready {
            return None;
        }
        self.sending = None;
        let before = self.place.clone();
        let was = before
            .as_ref()
            .and_then(|place| place.object.or(place.replaces));
        let gone = was.filter(|_| object.is_none() && why == CHANGED);
        if self.walk_id == WITHOUT_PHOTO && object.is_none() {
            // Never offer to move a draft to another place. Keep the original and the mapper's work.
            self.move_to(TicketState::NeedsReview, now);
            self.send_problem = Some(if gone.is_some() { "gone" } else { why }.to_owned());
            return gone;
        }
        match (object, before) {
            (Some(object), Some(placed)) if placed.object.is_some() => {
                self.set_place(placed, Some(object.clone()), now);
                self.revision += 1;
            }
            _ => {
                self.place = None;
                self.object = None;
                self.changes.clear();
                self.move_to(TicketState::NeedsChoice, now);
            }
        }
        self.send_problem = Some(why.to_owned());
        gone
    }

    /// OpenStreetMap does not accept what the mapper approved, or it was not sent for another reason. All
    /// decisions are kept.
    pub fn refused(&mut self, why: &str, now: i64) {
        if self.state == TicketState::Ready {
            self.sending = None;
            self.send_problem = Some(why.to_owned());
            self.move_to(TicketState::NeedsReview, now);
        }
    }

    // What the mapper sees.

    /// How the app shows it. `is_running` says that it is being worked on right now. While no AI can go on
    /// with it, the mapper can check it by hand.
    pub fn view(&self, reader: Reader, is_running: bool) -> Ticket {
        let task = self.task.as_ref();
        let has_none = reader == Reader::None && self.is_unread();
        let is_paused = task.is_some_and(|task| reader.is_paused(task.work));
        let is_by_hand = (has_none || is_paused) && !is_running && self.location.is_some();
        let turn = match task.filter(|_| self.is_unread() && self.is_waiting()) {
            None => Turn::None,
            Some(_) if reader == Reader::None => Turn::None,
            Some(_) if is_paused => Turn::Paused,
            Some(task) if task.is_wanted => Turn::Next,
            Some(_) => Turn::InLine,
        };
        let state = match self.state {
            TicketState::Working if is_by_hand => TicketState::NeedsChoice,
            state => state,
        };
        let is_stuck = task.is_some_and(|task| task.is_stuck);
        let reading = match task {
            Some(task) if task.work == Work::Read && task.is_stuck => ReadingState::Failed,
            Some(task) if task.work == Work::Read && is_running => ReadingState::Reading,
            Some(task) if task.work == Work::Read => ReadingState::Waiting,
            _ => ReadingState::Done,
        };
        let problem = match (state, &self.send_problem) {
            (_, Some(code)) => Some(why_not_sent(code)),
            (TicketState::Working, None) => {
                let code = task.and_then(|task| task.error.as_deref());
                code.map(|code| (explain(code), is_stuck))
            }
            _ => None,
        };
        let mapped = self.mapped();
        let as_on_sign = |tag: Option<&String>| hours::as_on_sign(tag?);
        let changes = self.changes.iter().map(|decided| {
            let mut change = decided.change.clone();
            if change.key == "opening_hours" {
                change.old_hours = as_on_sign(change.old.as_ref());
                change.new_hours = as_on_sign(change.value.as_ref());
            }
            change
        });
        let mut suggestion = self.search.clone();
        for place in suggestion.iter_mut().flat_map(|all| &mut all.places) {
            compare_hours(place, &self.facts);
        }
        Ticket {
            id: self.id.clone(),
            state,
            revision: self.revision,
            location: self.location.map(location),
            photos: self.photos.clone(),
            reading,
            turn,
            problem: problem.map(|(words, _)| words.to_owned()),
            problem_is_error: problem.is_some_and(|(_, is_error)| is_error),
            facts: self.facts.clone(),
            stuck: is_stuck,
            suggestion,
            place: self.place.as_ref().map(|place| TicketPlace {
                answer: place.answer,
                by_app: place.by_app,
                object: place.object,
                location: place
                    .location
                    .or_else(|| mapped.map(|object| (object.lat, object.lon)))
                    .map(location),
                hours: as_on_sign(mapped.and_then(|object| object.tags.get("opening_hours"))),
                tags: mapped.map(|object| object.tags.clone()).unwrap_or_default(),
                kind: place.kind.clone(),
                replaces: self.replaced(),
            }),
            changes: changes.collect(),
            map_url: self.map_url.clone(),
            is_example: self.is_example(),
        }
    }

    /// Everything on the map around the photo.
    pub fn around(&self, area: Option<&Area>) -> Places {
        let Some((point, area)) = self.location.zip(area) else {
            return Places::default();
        };
        let around = location(point);
        let is_known = area.covers(point, REACH);
        let houses = area.houses.as_ref().filter(|_| is_known);
        let places = places::near(&area.places, point, REACH);
        let compared = |(place, distance): (Element, f64)| {
            let mut place = as_place(&place, distance, None);
            compare_hours(&mut place, &self.facts);
            place
        };
        Places {
            places: places.into_iter().map(compared).collect(),
            addresses: houses.map(|houses| Addresses {
                around,
                radius_m: REACH,
                houses: houses.near(around, REACH),
            }),
        }
    }
}
