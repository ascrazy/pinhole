//! What the mapper decides: which place a photo shows, and what to change about it. Each decision
//! returns the ticket's revision right afterwards.

use pinhole_api::{
    Action, Change, Decision, Location, ObjectId, ObjectType, PlaceAnswer, Tags, TicketState,
    address::Addresses, kinds,
};
use serde_json::json;

use crate::{
    app::{Error, Result, new_id},
    osm::Object,
    places::{self, Element, Point},
    rules::{edit, hours},
    store::{
        Store, Tx, commands, edits,
        jobs::{self, JobKind},
        places as stored, readings,
        sending::{self, ApprovedChange, Payload},
        tickets::{self, Actor, Placed, Ticket},
    },
};

/// Why a ticket is back: someone else has changed the place.
pub const CHANGED: &str = "changed";
/// The place cannot be deleted, because it is a corner of something else.
pub const IN_USE: &str = "in_use";

/// The longest value OpenStreetMap accepts.
const LONGEST: usize = 255;

/// What comes with every decision of the mapper.
#[derive(Debug, Clone, Copy)]
pub struct Command<'a> {
    /// The same each time the phone sends this decision. Older apps have none.
    pub id: Option<&'a str>,
    /// What the mapper saw when they decided.
    pub expected_revision: i64,
}

impl From<i64> for Command<'_> {
    fn from(expected_revision: i64) -> Self {
        Self {
            id: None,
            expected_revision,
        }
    }
}

enum Begun {
    /// The ticket, which nobody changed since the mapper last saw it.
    Now(Box<Ticket>),
    /// This was carried out before, which led to this revision. Only the answer got lost.
    Before(i64),
}

async fn begin(tx: &mut Tx, id: &str, command: Command<'_>) -> Result<Begun> {
    let ticket = tickets::get(tx, id).await?.ok_or(Error::NoTicket)?;
    if let Some(command_id) = command.id
        && let Some(revision) = commands::revision_after(tx, id, command_id).await?
    {
        return Ok(Begun::Before(revision));
    }
    if ticket.revision != command.expected_revision {
        return Err(Error::RevisionConflict {
            expected: command.expected_revision,
            current: ticket.revision,
        });
    }
    Ok(Begun::Now(Box::new(ticket)))
}

/// Commits a decision, together with the fact that it was carried out. Returns the new revision.
async fn finish(mut tx: Tx, id: &str, command: Command<'_>, now: i64) -> Result<i64> {
    let ticket = tickets::get(&mut tx, id).await?.ok_or(Error::NoTicket)?;
    if let Some(command_id) = command.id {
        commands::add(&mut tx, id, command_id, ticket.revision, now).await?;
    }
    tx.commit().await?;
    Ok(ticket.revision)
}

fn in_state(ticket: &Ticket, allowed: &[TicketState]) -> Result<()> {
    if allowed.contains(&ticket.state) {
        Ok(())
    } else {
        Err(Error::WrongState(ticket.state))
    }
}

/// Stores which place a ticket is about, and suggests changes to it. `object` is the current state
/// of the place, or of the one that a new place replaces.
pub async fn place(
    tx: &mut Tx,
    ticket_id: &str,
    placed: &Placed,
    object: Option<&Element>,
    now: i64,
) -> sqlx::Result<()> {
    let snapshot_id = object.map(|_| new_id());
    if let (Some(id), Some(object)) = (&snapshot_id, object) {
        stored::add_snapshot(tx, id, ticket_id, object, now).await?;
    }
    // Nothing of a replaced place is kept, so there is nothing to compare with.
    let is_same = placed.answer == PlaceAnswer::Same;
    let snapshot_id = snapshot_id.as_deref().filter(|_| is_same);
    tickets::set_place(tx, ticket_id, placed, snapshot_id, now).await?;
    let none = Tags::new();
    let tags = object
        .filter(|_| is_same)
        .map_or(&none, |object| &object.tags);
    build(tx, ticket_id, placed, tags, snapshot_id, now).await
}

/// Builds the ticket's edit from its facts. Decisions of the mapper about suggestions that stay
/// the same are kept.
async fn build(
    tx: &mut Tx,
    ticket_id: &str,
    placed: &Placed,
    tags: &Tags,
    snapshot_id: Option<&str>,
    now: i64,
) -> sqlx::Result<()> {
    let facts = readings::facts_of_ticket(tx, ticket_id).await?;
    let day = tickets::capture_day(tx, ticket_id).await?;
    let known = edits::changes_of_ticket(tx, ticket_id).await?;
    let changes = edit::changes(edit::Input {
        answer: placed.answer,
        tags,
        facts: &facts,
        kind: placed.kind.as_deref(),
        day,
    });
    let changes: Vec<_> = changes
        .into_iter()
        .map(|change| {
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
            let before = known.iter().find(|(before, by_user)| {
                *by_user
                    && (&before.key, before.action, &before.old, &before.suggested)
                        == (&change.key, change.action, &change.old, &change.suggested)
            });
            if let Some((before, _)) = before {
                change.decision = before.decision;
                change.value.clone_from(&before.value);
            }
            (change, before.is_some())
        })
        .collect();
    edits::supersede(tx, ticket_id, now).await?;
    edits::insert(tx, ticket_id, snapshot_id, edit::VERSION, &changes, now).await
}

#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub answer: PlaceAnswer,
    pub object: Option<ObjectId>,
    pub replaces: Option<ObjectId>,
    pub location: Option<Point>,
    pub kind: Option<String>,
}

/// Builds open edits that older rules made again. Decisions of the mapper are kept where they still
/// fit. Returns how many there were.
pub async fn refresh(store: &Store, now: i64) -> sqlx::Result<usize> {
    let mut tx = store.write().await?;
    let outdated = edits::outdated(&mut tx, edit::VERSION).await?;
    for id in &outdated {
        let Some(ticket) = tickets::get(&mut tx, id).await? else {
            continue;
        };
        let Some(placed) = &ticket.place else {
            continue;
        };
        let snapshot = stored::snapshot_of_ticket(&mut tx, id).await?;
        let tags = snapshot.map(|snapshot| snapshot.tags).unwrap_or_default();
        let snapshot_id = ticket.snapshot_id.as_deref();
        build(&mut tx, id, placed, &tags, snapshot_id, now).await?;
        tickets::set_state(&mut tx, id, ticket.state, now).await?;
    }
    tx.commit().await?;
    Ok(outdated.len())
}

/// The mapper says which place it is, or that it is not on the map yet.
pub async fn answer_place(
    store: &Store,
    id: &str,
    command: Command<'_>,
    answer: &Answer,
    now: i64,
) -> Result<i64> {
    let mut tx = store.write().await?;
    let ticket = match begin(&mut tx, id, command).await? {
        Begun::Now(ticket) => ticket,
        Begun::Before(revision) => return Ok(revision),
    };
    in_state(
        &ticket,
        &[TicketState::NeedsChoice, TicketState::NeedsReview],
    )?;
    let mut kind = answer.kind.clone();
    if kind.as_deref().is_some_and(|kind| !is_kind(kind)) {
        return Err(Error::InvalidValue("that is not a kind of business"));
    }
    if kind.is_none() {
        // What the mapper chose before stays, for example when a new place is moved.
        kind = ticket.place.as_ref().and_then(|place| place.kind.clone());
    }
    if kind.is_none() {
        kind = stored::suggested_kind(&mut tx, id).await?;
    }
    let mut placed = Placed {
        answer: answer.answer,
        by_app: false,
        object: None,
        replaces: None,
        new_location: None,
        kind,
    };
    let element = if answer.answer == PlaceAnswer::New {
        let old = match answer.replaces {
            Some(object) if object.kind != ObjectType::Node => {
                return Err(Error::InvalidValue("only a single pin can be replaced"));
            }
            Some(object) => Some(find(&mut tx, &ticket, object).await?),
            None => None,
        };
        placed.replaces = answer.replaces;
        let position = answer
            .location
            .or(old.as_ref().map(|old| (old.lat, old.lon)));
        placed.new_location = Some(valid(position)?);
        old
    } else {
        let object = answer
            .object
            .ok_or(Error::InvalidValue("choose a place first"))?;
        placed.object = Some(object);
        Some(find(&mut tx, &ticket, object).await?)
    };
    place(&mut tx, id, &placed, element.as_ref(), now).await?;
    if answer.kind.is_some() {
        accept_kind(&mut tx, id, answer.kind.as_deref(), now).await?;
    }
    let detail = json!({ "answer": answer.answer.as_str() });
    tickets::add_event(&mut tx, id, Actor::User, "answer_place", &detail, now).await?;
    finish(tx, id, command, now).await
}

/// What the mapper chose from the list is no question any more.
async fn accept_kind(
    tx: &mut Tx,
    ticket_id: &str,
    kind: Option<&str>,
    now: i64,
) -> sqlx::Result<()> {
    let Some(edit) = edits::current(tx, ticket_id).await? else {
        return Ok(());
    };
    for (change, _) in edits::changes_of_ticket(tx, ticket_id).await? {
        if change.says_kind(kind) {
            let value = change.value.as_deref();
            edits::decide(tx, &edit, &change.key, Decision::Accepted, value, now).await?;
        }
    }
    Ok(())
}

fn valid(point: Option<Point>) -> Result<Point> {
    point
        .filter(|(lat, lon)| (-90.0..=90.0).contains(lat) && (-180.0..=180.0).contains(lon))
        .ok_or(Error::InvalidValue("set a position on the map first"))
}

/// Tags like `shop=beauty beauty=nails`, of which the first says what the place is.
fn is_kind(kind: &str) -> bool {
    let plain = |text: &str| {
        !text.is_empty()
            && text.len() <= 60
            && text
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-;:".contains(c))
    };
    kind.split(' ').all(|tag| {
        tag.split_once('=')
            .is_some_and(|(key, value)| plain(key) && plain(value))
    }) && kinds::tags(kind)
        .next()
        .is_some_and(|(key, _)| kinds::KEYS.contains(&key))
}

/// The object from the walk's surroundings, or as the ticket knows it.
async fn find(tx: &mut Tx, ticket: &Ticket, object: ObjectId) -> Result<Element> {
    let area = stored::area(tx, &ticket.walk_id, 0).await?;
    let found = area.and_then(|area| area.places.into_iter().find(|place| place.object == object));
    if let Some(found) = found {
        return Ok(found);
    }
    let snapshot = stored::snapshot_of_ticket(tx, &ticket.id).await?;
    snapshot
        .filter(|snapshot| snapshot.object == object)
        .and_then(|snapshot| {
            let (lat, lon) = snapshot.location?;
            Some(Element {
                object,
                version: snapshot.version,
                lat,
                lon,
                tags: snapshot.tags,
            })
        })
        .ok_or(Error::UnknownPlace)
}

/// What is around a ticket's photo.
#[derive(Default)]
pub struct Around {
    /// Businesses, closest first.
    pub places: Vec<(Element, f64)>,
    /// None if they are not known.
    pub addresses: Option<Addresses>,
}

pub async fn around(store: &Store, id: &str, radius: f64) -> Result<Around> {
    let mut tx = store.read().await?;
    let ticket = tickets::get(&mut tx, id).await?.ok_or(Error::NoTicket)?;
    let area = stored::area(&mut tx, &ticket.walk_id, 0).await?;
    let Some((point, area)) = ticket.location.zip(area) else {
        return Ok(Around::default());
    };
    let (lat, lon) = point;
    let around = Location { lat, lon };
    let is_known = area.covers(point, radius);
    let houses = area.houses.as_ref().filter(|_| is_known);
    Ok(Around {
        places: places::near(&area.places, point, radius),
        addresses: houses.map(|houses| Addresses {
            around,
            radius_m: radius,
            houses: houses.near(around, radius),
        }),
    })
}

/// The mapper accepts, changes or rejects one suggestion.
pub async fn decide(
    store: &Store,
    id: &str,
    command: Command<'_>,
    key: &str,
    decision: Decision,
    value: Option<&str>,
    now: i64,
) -> Result<i64> {
    let mut tx = store.write().await?;
    let ticket = match begin(&mut tx, id, command).await? {
        Begun::Now(ticket) => ticket,
        Begun::Before(revision) => return Ok(revision),
    };
    in_state(&ticket, &[TicketState::NeedsReview])?;
    let changes = edits::changes_of_ticket(&mut tx, id).await?;
    let edit = edits::current(&mut tx, id).await?;
    let found = changes.iter().find(|(change, _)| change.key == key);
    let (Some((change, _)), Some(edit)) = (found.cloned(), edit) else {
        return Err(Error::InvalidValue("there is no such change"));
    };
    let value = value.map(str::trim).filter(|value| !value.is_empty());
    let value = match (change.action, decision) {
        (Action::Remove, _) => None,
        // Starting over also takes back what the mapper wrote.
        (Action::Set, Decision::Pending) => value.map(str::to_owned).or(change.suggested),
        (Action::Set, _) => value.map(str::to_owned).or(change.value),
    };
    let mut decision = decision;
    if change.action == Action::Set && decision == Decision::Accepted {
        let Some(value) = &value else {
            return Err(Error::InvalidValue("write a value first"));
        };
        check(key, value)?;
        if Some(value) == change.old.as_ref() {
            // What the map already says is no change.
            decision = Decision::Rejected;
        }
    }
    edits::decide(&mut tx, &edit, key, decision, value.as_deref(), now).await?;
    if let Some(place) = ticket.place.as_ref().filter(|_| key == "name") {
        let followers = changes.iter().map(|(follower, _)| follower);
        for follower in followers.filter(|follower| follower.follows_name(place.answer)) {
            if let Some(decision) = follower.after_name(change.decision, decision) {
                let value = follower.value.as_deref();
                edits::decide(&mut tx, &edit, &follower.key, decision, value, now).await?;
            }
        }
    }
    tickets::set_state(&mut tx, id, ticket.state, now).await?;
    finish(tx, id, command, now).await
}

fn check(key: &str, value: &str) -> Result<()> {
    if value.chars().count() > LONGEST {
        return Err(Error::InvalidValue(
            "OpenStreetMap accepts at most 255 characters",
        ));
    }
    if value.chars().any(char::is_control) {
        return Err(Error::InvalidValue("the value must be a single line"));
    }
    if key == "opening_hours" && !hours::is_valid(value) {
        return Err(Error::InvalidValue(
            "these are not valid opening hours, such as Mo-Fr 09:00-17:00",
        ));
    }
    Ok(())
}

/// The mapper has checked everything. What was accepted is frozen, and will be sent right away.
pub async fn done(store: &Store, id: &str, command: Command<'_>, now: i64) -> Result<i64> {
    let mut tx = store.write().await?;
    let ticket = match begin(&mut tx, id, command).await? {
        Begun::Now(ticket) => ticket,
        Begun::Before(revision) => return Ok(revision),
    };
    in_state(&ticket, &[TicketState::NeedsReview])?;
    let edit = edits::current(&mut tx, id).await?;
    let (Some(edit), Some(place)) = (edit, &ticket.place) else {
        return Err(Error::InvalidValue("choose a place first"));
    };
    let changes = edits::changes_of_ticket(&mut tx, id).await?;
    if changes
        .iter()
        .any(|(change, _)| change.decision == Decision::Pending)
    {
        return Err(Error::Undecided);
    }
    let changes: Vec<_> = changes
        .into_iter()
        .filter(|(change, _)| change.decision == Decision::Accepted)
        .map(|(change, _)| ApprovedChange {
            key: change.key,
            old: change.old,
            new: change.value,
        })
        .collect();
    let says_what = |change: &ApprovedChange| kinds::KEYS.contains(&change.key.as_str());
    if place.answer == PlaceAnswer::New && !changes.iter().any(says_what) {
        return Err(Error::InvalidValue("choose what kind of business it is"));
    }
    if place.answer == PlaceAnswer::New && is_added_already(&mut tx, &ticket, &changes).await? {
        return Err(Error::InvalidValue(
            "another photo of this walk already adds this place; skip this one",
        ));
    }
    let snapshot = stored::snapshot_of_ticket(&mut tx, id).await?;
    let payload = Payload {
        format: 1,
        object: place.object,
        version: snapshot.map(|snapshot| snapshot.version),
        replaces: stored::replaced_of_ticket(&mut tx, id).await?,
        location: place.new_location.map(|(lat, lon)| Location { lat, lon }),
        changes,
    };
    edits::approve(&mut tx, id, &edit, &payload, now).await?;
    tickets::set_send_problem(&mut tx, id, None).await?;
    tickets::set_state(&mut tx, id, TicketState::Ready, now).await?;
    tickets::add_event(&mut tx, id, Actor::User, "done", &json!({}), now).await?;
    finish(tx, id, command, now).await
}

/// Whether another ticket of the walk adds a new place with the same name nearby, or has done so.
/// Otherwise, both would appear on the map.
async fn is_added_already(
    tx: &mut Tx,
    ticket: &Ticket,
    changes: &[ApprovedChange],
) -> sqlx::Result<bool> {
    const NEAR: f64 = 150.0;
    let name = |changes: &[ApprovedChange]| {
        let name = changes.iter().find(|change| change.key == "name")?;
        name.new.as_ref().map(|name| name.to_lowercase())
    };
    let position = ticket.place.as_ref().and_then(|place| place.new_location);
    let (Some(wanted), Some(position)) = (name(changes), position) else {
        return Ok(false);
    };
    let others = sending::of_walk(tx, &ticket.walk_id).await?;
    Ok(others.iter().any(|other| {
        let is_near = other.payload.location.is_some_and(|location| {
            places::distance(position, (location.lat, location.lon)) < NEAR
        });
        other.payload.object.is_none()
            && is_near
            && name(&other.payload.changes).as_ref() == Some(&wanted)
    }))
}

/// Something changed on the map after the mapper was done, or it cannot be changed this way, which
/// `why` says. Decisions about details that are still the same are kept. If the object is gone, or
/// if a new place was to replace it, the mapper has to choose again.
pub async fn check_again(
    tx: &mut Tx,
    ticket_id: &str,
    object: Option<&Object>,
    why: &'static str,
    now: i64,
) -> sqlx::Result<()> {
    let Some(ticket) = tickets::get(tx, ticket_id).await? else {
        return Ok(());
    };
    edits::withdraw(tx, ticket_id, now).await?;
    let position = stored::snapshot_of_ticket(tx, ticket_id)
        .await?
        .and_then(|snapshot| snapshot.location);
    let position = position.or(ticket.location).unwrap_or_default();
    let element = object.map(|object| object.element(position));
    let place_before = ticket.place.as_ref();
    let was = place_before.and_then(|place| place.object.or(place.replaces));
    let gone = was.filter(|_| object.is_none() && why == CHANGED);
    stored::update_areas(tx, gone, element.as_ref()).await?;
    match (&element, place_before) {
        (Some(element), Some(placed)) if placed.object.is_some() => {
            place(tx, ticket_id, placed, Some(element), now).await?;
        }
        _ => {
            edits::supersede(tx, ticket_id, now).await?;
            tickets::forget_place(tx, ticket_id, now).await?;
        }
    }
    tickets::set_send_problem(tx, ticket_id, Some(why)).await?;
    let detail = json!({ "why": why });
    tickets::add_event(tx, ticket_id, Actor::Worker, "check_again", &detail, now).await
}

/// OpenStreetMap does not accept what the mapper approved. All decisions are kept.
pub async fn refused(tx: &mut Tx, ticket_id: &str, now: i64) -> sqlx::Result<()> {
    edits::withdraw(tx, ticket_id, now).await?;
    tickets::set_send_problem(tx, ticket_id, Some("rejected")).await?;
    tickets::set_state(tx, ticket_id, TicketState::NeedsReview, now).await?;
    tickets::add_event(tx, ticket_id, Actor::Worker, "refused", &json!({}), now).await
}

/// The mapper skips a photo.
pub async fn skip(store: &Store, id: &str, command: Command<'_>, now: i64) -> Result<i64> {
    let mut tx = store.write().await?;
    let ticket = match begin(&mut tx, id, command).await? {
        Begun::Now(ticket) => ticket,
        Begun::Before(revision) => return Ok(revision),
    };
    in_state(
        &ticket,
        &[TicketState::NeedsChoice, TicketState::NeedsReview],
    )?;
    tickets::set_send_problem(&mut tx, id, None).await?;
    tickets::set_state(&mut tx, id, TicketState::Skipped, now).await?;
    tickets::add_event(&mut tx, id, Actor::User, "skip", &json!({}), now).await?;
    finish(tx, id, command, now).await
}

/// Takes back "skip". What is done is on its way to the map, so it stays as it is.
pub async fn reopen(store: &Store, id: &str, command: Command<'_>, now: i64) -> Result<i64> {
    let mut tx = store.write().await?;
    let ticket = match begin(&mut tx, id, command).await? {
        Begun::Now(ticket) => ticket,
        Begun::Before(revision) => return Ok(revision),
    };
    if matches!(ticket.state, TicketState::Ready | TicketState::Sent) {
        return Err(Error::AlreadySent);
    }
    in_state(&ticket, &[TicketState::Skipped])?;
    let state = if ticket.place.is_some() {
        TicketState::NeedsReview
    } else {
        TicketState::NeedsChoice
    };
    tickets::set_state(&mut tx, id, state, now).await?;
    tickets::add_event(&mut tx, id, Actor::User, "reopen", &json!({}), now).await?;
    finish(tx, id, command, now).await
}

/// The mapper says where the photo was taken, which starts a new search.
pub async fn set_location(
    store: &Store,
    id: &str,
    command: Command<'_>,
    location: Point,
    now: i64,
) -> Result<i64> {
    let location = valid(Some(location))?;
    let mut tx = store.write().await?;
    let ticket = match begin(&mut tx, id, command).await? {
        Begun::Now(ticket) => ticket,
        Begun::Before(revision) => return Ok(revision),
    };
    in_state(
        &ticket,
        &[TicketState::NeedsChoice, TicketState::NeedsReview],
    )?;
    edits::supersede(&mut tx, id, now).await?;
    tickets::set_location(&mut tx, id, location, now).await?;
    jobs::enqueue(&mut tx, &new_id(), id, JobKind::FindPlace, &json!({}), now).await?;
    tickets::add_event(&mut tx, id, Actor::User, "set_location", &json!({}), now).await?;
    finish(tx, id, command, now).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_are_tags_that_say_what_a_place_is() {
        for good in [
            "shop=massage",
            "shop=beauty beauty=nails",
            "shop=e-cigarette",
        ] {
            assert!(is_kind(good), "{good}");
        }
        for bad in [
            "",
            "shop",
            "shop=",
            "name=Bakery",
            "shop=Bakery",
            "shop=a  b=c",
            "building=yes",
        ] {
            assert!(!is_kind(bad), "{bad}");
        }
    }
}
