//! How the server took over edits from phones, before those sent them themselves. It still has to finish what it
//! got then, so the tests put it there in the same way.

use pinhole::{
    app::{Result, new_id},
    handover::fate_in,
    places::Element,
    rules::edit,
    store::{
        Store, edits, places,
        tickets::{self, Actor, Placed},
        walks,
    },
};
use pinhole_api::{PlaceAnswer, TicketState};
use pinhole_core::edit::{Fate, Payload};
use serde_json::json;

/// A finished edit.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Handover {
    pub(crate) walk_id: String,
    pub(crate) ticket_id: String,
    pub(crate) payload: Payload,
    /// The place, or the one that is replaced, as the mapper saw it.
    pub(crate) seen: Option<Element>,
}

/// Takes over a finished edit. Repeating that changes nothing.
pub(crate) async fn take(
    store: &Store,
    user_id: &str,
    id: &str,
    handover: &Handover,
    site: Option<&str>,
    now: i64,
) -> Result<Fate> {
    let mut tx = store.write().await?;
    if let Some(fate) = fate_in(&mut tx, id, site).await? {
        return Ok(fate);
    }
    let Handover {
        walk_id,
        ticket_id,
        payload,
        seen,
    } = handover;
    assert!(walks::put(&mut tx, user_id, walk_id, now).await?);
    match tickets::get(&mut tx, ticket_id).await? {
        None => tickets::insert_bare(&mut tx, ticket_id, walk_id, now).await?,
        Some(ticket) => assert!(
            !matches!(ticket.state, TicketState::Ready | TicketState::Sent),
            "it was on its way already"
        ),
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
    let edit_id = new_id();
    edits::insert(
        &mut tx,
        &edit_id,
        ticket_id,
        snapshot_id,
        edit::VERSION,
        now,
    )
    .await?;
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
    let fate = fate_in(&mut tx, id, site).await?;
    tx.commit().await?;
    Ok(fate.expect("it is there now"))
}
