//! Commands: load a ticket, ask the workflow rules, store the result in one transaction.

use serde_json::{Value, json};
use sqlx::SqliteConnection;
use uuid::Uuid;

use crate::{
    domain::ticket::{
        self, JobKind, Rejection, Resolution, State, Transition, Trigger, transition,
    },
    store::{
        Store, Tx,
        photos::{self, NewPhoto},
        tickets::{self, Actor, LocationSource, Ticket},
    },
};

pub const DEFAULT_RADIUS_M: u32 = 50;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no such ticket")]
    NotFound,
    #[error("expected revision {expected}, found {current}")]
    RevisionConflict { expected: i64, current: i64 },
    #[error(transparent)]
    Rejected(#[from] Rejection),
    #[error("{0}")]
    InvalidValue(String),
    #[error("the ticket has approvals, so it is kept")]
    HasApprovals,
    #[error("database error")]
    Database(#[from] sqlx::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Current time in Unix milliseconds.
pub fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn new_id() -> String {
    Uuid::now_v7().to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Imported {
    pub ticket_id: String,
    pub duplicate: bool,
}

/// Stores a photo and its ticket, or finds the ticket of an identical photo.
pub async fn import(store: &Store, photo: &NewPhoto, now: i64) -> Result<Imported> {
    // Writes run one at a time, so two identical uploads cannot both find nothing here.
    let mut tx = store.write().await?;
    let known = photos::find_by_hash(&mut tx, &photo.sha256).await?;
    if let Some((id, purged)) = &known {
        if *purged {
            photos::restore_images(&mut tx, id, photo).await?;
        }
        if let Some(ticket_id) = tickets::latest_with_photo(&mut tx, id).await? {
            tx.commit().await?;
            return Ok(Imported {
                ticket_id,
                duplicate: true,
            });
        }
    }
    let photo_id = match known {
        Some((id, _)) => id,
        None => {
            let id = new_id();
            photos::insert(&mut tx, &id, photo, now).await?;
            id
        }
    };
    let ticket_id = create_ticket(&mut tx, &photo_id, photo.exif_location, now).await?;
    tx.commit().await?;
    Ok(Imported {
        ticket_id,
        duplicate: false,
    })
}

async fn create_ticket(
    tx: &mut Tx,
    photo_id: &str,
    location: Option<(f64, f64)>,
    now: i64,
) -> Result<String> {
    let start = ticket::initial(location.is_some());
    let ticket = Ticket {
        id: new_id(),
        state: start.to,
        resolution: None,
        generation: 1,
        revision: 1,
        lat: location.map(|(lat, _)| lat),
        lon: location.map(|(_, lon)| lon),
        location_source: location.map(|_| LocationSource::Exif),
        target_type: None,
        target_id: None,
        current_search_id: None,
        current_snapshot_id: None,
        created_at: now,
        updated_at: now,
        closed_at: None,
    };
    tickets::insert(tx, &ticket, photo_id).await?;
    enqueue(tx, &ticket, start.enqueue, now).await?;
    let detail = json!({ "to": start.to });
    tickets::add_event(tx, &ticket.id, Actor::User, "import", &detail, now).await?;
    Ok(ticket.id)
}

/// Sets or corrects where the photo was taken, and searches there.
pub async fn set_location(
    store: &Store,
    id: &str,
    expected_revision: i64,
    lat: f64,
    lon: f64,
    now: i64,
) -> Result<()> {
    if !((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)) {
        return Err(Error::InvalidValue(
            "lat must be from -90 to 90 and lon from -180 to 180".into(),
        ));
    }
    let detail = json!({ "lat": lat, "lon": lon });
    command(
        store,
        id,
        expected_revision,
        Trigger::SetLocation,
        detail,
        now,
        |ticket| {
            ticket.lat = Some(lat);
            ticket.lon = Some(lon);
            ticket.location_source = Some(LocationSource::User);
        },
    )
    .await
}

pub async fn close(
    store: &Store,
    id: &str,
    expected_revision: i64,
    resolution: Resolution,
    now: i64,
) -> Result<()> {
    let detail = json!({ "resolution": resolution });
    command(
        store,
        id,
        expected_revision,
        Trigger::Close(resolution),
        detail,
        now,
        |ticket| {
            ticket.resolution = Some(resolution);
            ticket.closed_at = Some(now);
        },
    )
    .await
}

pub async fn reopen(store: &Store, id: &str, expected_revision: i64, now: i64) -> Result<()> {
    command(
        store,
        id,
        expected_revision,
        Trigger::Reopen,
        json!({}),
        now,
        |ticket| {
            ticket.resolution = None;
            ticket.closed_at = None;
        },
    )
    .await
}

/// Deletes a ticket and any photo that only it used.
pub async fn delete(store: &Store, id: &str, expected_revision: i64) -> Result<()> {
    let mut tx = store.write().await?;
    let ticket = load(&mut tx, id, expected_revision).await?;
    if tickets::has_approvals(&mut tx, &ticket.id).await? {
        return Err(Error::HasApprovals);
    }
    let photo_ids: Vec<_> = photos::of_ticket(&mut tx, &ticket.id)
        .await?
        .into_iter()
        .map(|photo| photo.id)
        .collect();
    tickets::delete(&mut tx, &ticket.id).await?;
    photos::delete_unused(&mut tx, &photo_ids).await?;
    tx.commit().await?;
    Ok(())
}

async fn load(db: &mut SqliteConnection, id: &str, expected_revision: i64) -> Result<Ticket> {
    let ticket = tickets::get(db, id).await?.ok_or(Error::NotFound)?;
    if ticket.revision != expected_revision {
        return Err(Error::RevisionConflict {
            expected: expected_revision,
            current: ticket.revision,
        });
    }
    Ok(ticket)
}

/// Runs one user action from start to finish.
async fn command(
    store: &Store,
    id: &str,
    expected_revision: i64,
    trigger: Trigger,
    mut detail: Value,
    now: i64,
    edit: impl FnOnce(&mut Ticket),
) -> Result<()> {
    let mut tx = store.write().await?;
    let mut ticket = load(&mut tx, id, expected_revision).await?;
    let job = tickets::latest_job(&mut tx, id).await?;
    let facts = tickets::facts(&mut tx, &ticket, job.as_ref()).await?;
    let change = transition(&facts, trigger)?;
    let from = ticket.state;
    apply(&mut tx, &mut ticket, &change, now, edit).await?;
    detail["from"] = json!(from);
    detail["to"] = json!(ticket.state);
    tickets::add_event(&mut tx, id, Actor::User, trigger.name(), &detail, now).await?;
    tx.commit().await?;
    Ok(())
}

async fn apply(
    tx: &mut Tx,
    ticket: &mut Ticket,
    change: &Transition,
    now: i64,
    edit: impl FnOnce(&mut Ticket),
) -> Result<()> {
    if change.new_generation {
        tickets::cancel_live_jobs(tx, &ticket.id, now).await?;
        ticket.generation += 1;
    }
    if change.supersede_proposal {
        tickets::supersede_proposal(tx, &ticket.id, now).await?;
    }
    if change.forget_search {
        ticket.current_search_id = None;
    }
    if change.forget_target {
        ticket.target_type = None;
        ticket.target_id = None;
    }
    if change.forget_snapshot {
        ticket.current_snapshot_id = None;
    }
    ticket.state = change.to;
    ticket.revision += 1;
    ticket.updated_at = now;
    edit(ticket);
    tickets::update(tx, ticket).await?;
    enqueue(tx, ticket, change.enqueue, now).await
}

async fn enqueue(tx: &mut Tx, ticket: &Ticket, kind: Option<JobKind>, now: i64) -> Result<()> {
    let Some(kind) = kind else { return Ok(()) };
    // The input is fixed when the job is queued, so a retry repeats exactly the same work.
    let input = match kind {
        JobKind::SearchNearby => {
            json!({ "lat": ticket.lat, "lon": ticket.lon, "radius_m": DEFAULT_RADIUS_M })
        }
        JobKind::FetchObject => {
            json!({ "osm_type": ticket.target_type, "osm_id": ticket.target_id })
        }
        JobKind::Extract => json!({ "snapshot_id": ticket.current_snapshot_id }),
    };
    tickets::enqueue(tx, &new_id(), ticket, kind, &input, now).await?;
    Ok(())
}

/// The states shown in the inbox. The history has the others.
pub fn inbox_states() -> Vec<State> {
    let finished = [State::Approved, State::Closed];
    State::ALL
        .iter()
        .copied()
        .filter(|state| !finished.contains(state))
        .collect()
}
