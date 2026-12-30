//! Edits that phones finished themselves, and how they get on. The server only sends them.
//!
//! Each becomes a ticket here with an approval, as if the mapper had decided on the server. So the
//! [`Courier`](crate::send::Courier) sends it like all others, and exactly once.

use pinhole_api::{ObjectType, PlaceAnswer, TicketState, kinds};
use pinhole_core::edit::{Fate, Handover, Payload};
use serde_json::json;
use uuid::Uuid;

use crate::{
    app::{Error, Result, new_id},
    osm,
    rules::{edit, hours},
    store::{
        Store, Tx, edits, places, sending,
        tickets::{self, Actor, Placed},
        users, walks,
    },
};

/// OpenStreetMap accepts no more tags, and no longer ones.
const MOST: usize = 200;
const LONGEST: usize = 255;

fn check(id: &str, handover: &Handover) -> Result<()> {
    let Handover {
        walk_id,
        ticket_id,
        payload,
        seen,
    } = handover;
    // One spelling per ID, so nothing can be handed over twice under the same one.
    let is_id = |id: &str| Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == id);
    if ![id, walk_id, ticket_id].into_iter().all(is_id) {
        return Err(Error::InvalidValue("an ID must be a lowercase UUID"));
    }
    let Payload {
        object,
        replaces,
        location,
        changes,
        ..
    } = payload;
    let is_right = |text: &String| {
        !text.is_empty() && text.chars().count() <= LONGEST && !text.chars().any(char::is_control)
    };
    for change in changes {
        if !is_right(&change.key) || !change.new.as_ref().is_none_or(is_right) {
            return Err(Error::InvalidValue(
                "OpenStreetMap does not accept this tag",
            ));
        }
        let new = change.new.as_deref();
        if change.key == "opening_hours" && !new.is_none_or(hours::is_valid) {
            return Err(Error::InvalidValue("these are not valid opening hours"));
        }
    }
    if changes.len() > MOST {
        return Err(Error::InvalidValue("too many changes"));
    }
    let says_what = |key: &str| kinds::KEYS.contains(&key);
    let place = match (object, location) {
        (Some(object), None) if replaces.is_none() => Some(*object),
        (None, Some(at)) => {
            if !(-90.0..=90.0).contains(&at.lat) || !(-180.0..=180.0).contains(&at.lon) {
                return Err(Error::InvalidValue("not a place on Earth"));
            }
            if !changes
                .iter()
                .any(|change| change.new.is_some() && says_what(&change.key))
            {
                return Err(Error::InvalidValue("choose what kind of business it is"));
            }
            replaces.as_ref().map(|old| old.object)
        }
        _ => {
            return Err(Error::InvalidValue(
                "either a place on the map or a new one",
            ));
        }
    };
    if replaces
        .as_ref()
        .is_some_and(|old| old.object.kind != ObjectType::Node)
    {
        return Err(Error::InvalidValue("only a single pin can be replaced"));
    }
    if seen.as_ref().map(|seen| seen.object) != place {
        return Err(Error::InvalidValue("not the place that the edit is about"));
    }
    Ok(())
}

/// Takes over a finished edit. Repeating that changes nothing.
pub async fn take(
    store: &Store,
    user_id: &str,
    id: &str,
    handover: &Handover,
    site: Option<&str>,
    now: i64,
) -> Result<Fate> {
    check(id, handover)?;
    let Handover {
        walk_id,
        ticket_id,
        payload,
        seen,
    } = handover;
    let mut tx = store.write().await?;
    if let Some(fate) = fate_in(&mut tx, user_id, id, site).await? {
        return Ok(fate);
    }
    if !walks::put(&mut tx, user_id, walk_id, None, now).await? {
        return Err(Error::NoWalk);
    }
    match tickets::get(&mut tx, ticket_id).await? {
        None => tickets::insert_bare(&mut tx, ticket_id, walk_id, now).await?,
        Some(ticket) if ticket.walk_id != *walk_id => return Err(Error::NoTicket),
        Some(ticket) if matches!(ticket.state, TicketState::Ready | TicketState::Sent) => {
            return Err(Error::SentElsewhere);
        }
        Some(_) => {}
    }
    let placed = Placed {
        answer: match payload.object {
            Some(_) => PlaceAnswer::Same,
            None => PlaceAnswer::New,
        },
        by_app: false,
        object: payload.object,
        replaces: payload.replaces.as_ref().map(|old| old.object),
        new_location: payload.location.map(|at| (at.lat, at.lon)),
        kind: None,
    };
    let snapshot_id = seen.as_ref().map(|_| new_id());
    if let (Some(snapshot_id), Some(seen)) = (&snapshot_id, seen) {
        places::add_snapshot(&mut tx, snapshot_id, ticket_id, seen, now).await?;
    }
    let snapshot_id = snapshot_id.as_deref().filter(|_| payload.object.is_some());
    tickets::set_place(&mut tx, ticket_id, &placed, snapshot_id, now).await?;
    edits::supersede(&mut tx, ticket_id, now).await?;
    edits::insert(&mut tx, ticket_id, snapshot_id, edit::VERSION, &[], now).await?;
    let edit_id = edits::current(&mut tx, ticket_id).await?;
    let edit_id = edit_id.ok_or(Error::NoTicket)?;
    edits::approve(&mut tx, id, ticket_id, &edit_id, payload, now).await?;
    tickets::set_send_problem(&mut tx, ticket_id, None).await?;
    tickets::set_state(&mut tx, ticket_id, TicketState::Ready, now).await?;
    tickets::add_event(
        &mut tx,
        ticket_id,
        Actor::User,
        "handed_over",
        &json!({}),
        now,
    )
    .await?;
    let fate = fate_in(&mut tx, user_id, id, site).await?;
    tx.commit().await?;
    fate.ok_or(Error::NoHandover)
}

/// How an edit gets on that was handed over before.
pub async fn fate(store: &Store, user_id: &str, id: &str, site: Option<&str>) -> Result<Fate> {
    let mut tx = store.read().await?;
    let fate = fate_in(&mut tx, user_id, id, site).await?;
    fate.ok_or(Error::NoHandover)
}

async fn fate_in(tx: &mut Tx, user_id: &str, id: &str, site: Option<&str>) -> Result<Option<Fate>> {
    let Some(progress) = sending::progress(tx, user_id, id).await? else {
        return Ok(None);
    };
    Ok(Some(if progress.is_sent {
        Fate::Sent {
            object: progress.object,
            url: progress
                .object
                .zip(site)
                .map(|(object, site)| osm::page(site, object)),
            now: progress.now,
        }
    } else if progress.is_withdrawn {
        Fate::Back {
            why: progress.problem.unwrap_or_else(|| "changed".into()),
            now: progress.now,
        }
    } else {
        let can_send = users::get(tx, user_id)
            .await?
            .is_some_and(|user| user.can_send);
        let problem = if can_send {
            progress.problem
        } else {
            Some("not_connected".into())
        };
        Fate::Waiting { problem }
    }))
}
