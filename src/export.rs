//! Everything that an account has here, for a phone that keeps it from now on. Without pictures, and
//! without what is around the photos, which the phone gets itself.

use std::collections::HashMap;

use pinhole_ai::find;
use pinhole_api::{ReadingState, TicketState};
use pinhole_core::{
    edit::{Export, ExportedWalk},
    record::{Decided, Handled, Placed, Record, Sending, SentBy, Task, Work},
    rules::edit::{ByHand, VERSION},
};

use crate::{
    osm,
    places::Element,
    store::{
        Store, Tx, commands, edits,
        jobs::{self, JobKind},
        photos,
        places::{self, Snapshot},
        readings, sending,
        tickets::{self, Ticket},
        walks,
    },
};

pub async fn of_user(store: &Store, user_id: &str, site: Option<&str>) -> sqlx::Result<Export> {
    let mut tx = store.read().await?;
    let mut export = Export::default();
    for walk in walks::list(&mut tx, user_id).await? {
        export.walks.push(ExportedWalk {
            tickets: tickets_of(&mut tx, &walk.id, site).await?,
            id: walk.id,
            created_at: walk.created_at,
        });
    }
    Ok(export)
}

async fn tickets_of(tx: &mut Tx, walk_id: &str, site: Option<&str>) -> sqlx::Result<Vec<Record>> {
    let progress = jobs::progress_of_walk(tx, walk_id).await?;
    let mut tasks: HashMap<_, _> = progress
        .into_iter()
        .filter_map(|progress| Some((progress.ticket_id.clone(), task(progress)?)))
        .collect();
    let mut photos = photos::of_walk(tx, walk_id).await?;
    let suggestions = places::suggestions_of_walk(tx, walk_id).await?;
    let mut suggestions: HashMap<_, _> = suggestions.into_iter().collect();
    let sent: HashMap<_, _> = sending::objects_of_walk(tx, walk_id)
        .await?
        .into_iter()
        .collect();
    let mut all = Vec::new();
    for ticket in tickets::of_walk(tx, walk_id).await? {
        let id = ticket.id.as_str();
        let facts = readings::facts_of_ticket(tx, id).await?;
        let mut search = suggestions.remove(id);
        if let Some(search) = &mut search {
            search.no_budget = search.answer.is_none() && !find::sign(&facts).is_empty();
        }
        let changes = edits::changes_of_ticket(tx, id).await?.into_iter();
        let approval = sending::current(tx, id).await?;
        let handled = commands::of_ticket(tx, id).await?.into_iter();
        let own = photos.extract_if(.., |photo| photo.ticket_id == ticket.id);
        let page = sent
            .get(id)
            .zip(site)
            .map(|(object, site)| osm::page(site, *object));
        let mut record = Record {
            photos: own
                .map(|photo| pinhole_api::Photo {
                    id: photo.id,
                    sha256: photo.sha256,
                    width: photo.width,
                    height: photo.height,
                    captured_local: photo.captured_local,
                    captured_offset: photo.captured_offset,
                    read_by: photo.read_by,
                })
                .collect(),
            task: tasks.remove(id),
            object: seen(tx, &ticket).await?,
            changes: changes
                .map(|(change, by_user)| Decided { change, by_user })
                .collect(),
            sending: approval.map(|approval| Sending {
                id: approval.approval_id,
                payload: approval.payload,
                by: SentBy::Server,
                // The phone knows whose account this is.
                author: None,
                changeset: None,
            }),
            handled: handled
                .map(|(id, revision)| Handled { id, revision })
                .collect(),
            map_url: page,
            facts,
            search,
            place: ticket.place.map(|place| Placed {
                answer: place.answer,
                by_app: place.by_app,
                object: place.object,
                replaces: place.replaces,
                location: place.new_location,
                kind: place.kind,
            }),
            by_hand: ByHand::default(),
            rules: VERSION,
            state: ticket.state,
            revision: ticket.revision,
            location: ticket.location,
            send_problem: ticket.send_problem,
            id: ticket.id,
            walk_id: ticket.walk_id,
            updated_at: ticket.updated_at,
        };
        if let Some((why, now_there)) = sending::unseen(tx, &record.id).await? {
            // It came back after phones began to make the edits, and nobody has looked at it since.
            record.state = TicketState::Ready;
            record.check_again(now_there.as_ref(), &why, record.updated_at);
        }
        all.push(record);
    }
    // One without a photo was only handed over, by a phone that has it.
    all.retain(|record| !record.photos.is_empty());
    Ok(all)
}

/// What was left to do. The ID of the job is that of its question, so an answer that is paid for counts.
fn task(progress: jobs::Progress) -> Option<Task> {
    let is_stuck = progress.stuck();
    let is_read = progress.reading() == ReadingState::Done;
    if progress.status == "succeeded" || progress.kind == JobKind::FetchObject {
        return None;
    }
    let work = if is_read { Work::Find } else { Work::Read };
    Some(Task {
        is_stuck,
        failures: progress.attempts,
        error: progress
            .error_code
            .filter(|code| code != pinhole_api::OWN_AI_WAITS),
        ..Task::new(work, progress.id)
    })
}

/// The place, or the one that is replaced, as the mapper saw it.
async fn seen(tx: &mut Tx, ticket: &Ticket) -> sqlx::Result<Option<Element>> {
    let snapshot = match &ticket.place {
        None => None,
        Some(place) if place.replaces.is_some() => places::replaced_element(tx, &ticket.id).await?,
        Some(_) => places::snapshot_of_ticket(tx, &ticket.id).await?,
    };
    let at = ticket.location.unwrap_or_default();
    Ok(snapshot.map(|snapshot: Snapshot| {
        let (lat, lon) = snapshot.location.unwrap_or(at);
        Element {
            object: snapshot.object,
            version: snapshot.version,
            lat,
            lon,
            tags: snapshot.tags,
        }
    }))
}
