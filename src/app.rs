//! Commands: each does its work in one transaction.

use std::time::Duration;

use pinhole_api::{NO_LOCATION, TicketState};
use serde_json::json;
use uuid::Uuid;

use crate::store::{
    Store,
    jobs::{self, JobKind},
    photos::{self, NewPhoto},
    sending,
    tickets::{self, Actor},
    users, walks,
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no such walk")]
    NoWalk,
    #[error("no such ticket")]
    NoTicket,
    #[error("this task is over")]
    NoTask,
    #[error("expected revision {expected}, found {current}")]
    RevisionConflict { expected: i64, current: i64 },
    #[error("this place is on its way to OpenStreetMap or there already")]
    AlreadySent,
    #[error("nothing has failed that could be tried again")]
    NothingToRetry,
    #[error("not possible while the ticket is {}", .0.as_str())]
    WrongState(TicketState),
    #[error("some changes still need a decision")]
    Undecided,
    #[error("the place is not near this walk; choose from the list")]
    UnknownPlace,
    #[error("{NO_LOCATION}")]
    NoLocation,
    #[error("{0}")]
    InvalidValue(&'static str),
    #[error("a place is on its way to the map; try again in a moment")]
    Sending,
    #[error("database error")]
    Database(#[from] sqlx::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Current time in Unix milliseconds.
pub fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

pub fn new_id() -> String {
    Uuid::now_v7().to_string()
}

/// Creates a walk under an ID chosen by the phone, or changes its title. Safe to repeat.
pub async fn put_walk(
    store: &Store,
    user_id: &str,
    id: &str,
    title: Option<&str>,
    now: i64,
) -> Result<()> {
    // One spelling per ID, so the same walk cannot exist twice.
    if Uuid::parse_str(id).map(|uuid| uuid.to_string()).as_deref() != Ok(id) {
        return Err(Error::InvalidValue("the walk ID must be a lowercase UUID"));
    }
    let title = title.map(str::trim).filter(|title| !title.is_empty());
    if title.is_some_and(|title| title.chars().count() > 100) {
        return Err(Error::InvalidValue(
            "a title can have at most 100 characters",
        ));
    }
    let mut tx = store.write().await?;
    if !walks::put(&mut tx, user_id, id, title, now).await? {
        return Err(Error::NoWalk);
    }
    tx.commit().await?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Added {
    pub photo_id: String,
    pub ticket_id: String,
    pub walk_id: String,
    pub duplicate: bool,
}

/// Adds a photo to a walk as a new ticket, or finds the ticket of the same user that already has it.
/// If someone else added the same picture before, it is stored and read only once. Without a location,
/// nobody could find its place, so it is refused before anything is spent on reading it.
pub async fn add_photo(store: &Store, walk_id: &str, photo: &NewPhoto, now: i64) -> Result<Added> {
    // Writes run one at a time, so two identical uploads cannot both find nothing here.
    let mut tx = store.write().await?;
    let user_id = walks::owner(&mut tx, walk_id).await?.ok_or(Error::NoWalk)?;
    let known = photos::find_by_hash(&mut tx, &photo.sha256).await?;
    if let Some((id, purged)) = &known {
        if *purged {
            photos::restore_images(&mut tx, id, photo).await?;
        }
        // Also without a location: the mapper may have said it when that was possible.
        if let Some(ticket) = tickets::latest_with_photo(&mut tx, &user_id, id).await? {
            tx.commit().await?;
            return Ok(Added {
                photo_id: id.clone(),
                ticket_id: ticket.id,
                walk_id: ticket.walk_id,
                duplicate: true,
            });
        }
    }
    let Some(location) = photo.exif_location else {
        return Err(Error::NoLocation);
    };
    let photo_id = match known {
        Some((id, _)) => id,
        None => {
            let id = new_id();
            photos::insert(&mut tx, &id, photo, now).await?;
            id
        }
    };
    let ticket_id = new_id();
    tickets::insert(&mut tx, &ticket_id, walk_id, &photo_id, location, now).await?;
    jobs::enqueue(
        &mut tx,
        &new_id(),
        &ticket_id,
        JobKind::ReadPhotos,
        &json!({}),
        now,
    )
    .await?;
    tickets::add_event(
        &mut tx,
        &ticket_id,
        Actor::User,
        "add_photo",
        &json!({}),
        now,
    )
    .await?;
    tx.commit().await?;
    Ok(Added {
        photo_id,
        ticket_id,
        walk_id: walk_id.to_owned(),
        duplicate: false,
    })
}

/// Deletes a ticket and any photo that only it used, unless the mapper is done with it.
pub async fn delete_ticket(store: &Store, id: &str, expected_revision: i64) -> Result<()> {
    let mut tx = store.write().await?;
    let ticket = tickets::get(&mut tx, id).await?.ok_or(Error::NoTicket)?;
    if ticket.revision != expected_revision {
        return Err(Error::RevisionConflict {
            expected: expected_revision,
            current: ticket.revision,
        });
    }
    if matches!(ticket.state, TicketState::Ready | TicketState::Sent) {
        return Err(Error::AlreadySent);
    }
    let photo_ids = photos::ids_of_ticket(&mut tx, id).await?;
    sending::forget(&mut tx, id).await?;
    tickets::delete(&mut tx, id).await?;
    photos::delete_unused(&mut tx, &photo_ids).await?;
    tx.commit().await?;
    Ok(())
}

/// Deletes an account with its walks and photos, and signs it out everywhere.
pub async fn delete_account(store: &Store, user_id: &str) -> Result<()> {
    let mut tx = store.write().await?;
    // Otherwise, nobody would find out what became of it.
    if users::is_sending(&mut tx, user_id).await? {
        return Err(Error::Sending);
    }
    users::delete(&mut tx, user_id).await?;
    tx.commit().await?;
    Ok(())
}

/// Queues a ticket's failed work again.
pub async fn retry(store: &Store, id: &str, now: i64) -> Result<()> {
    let mut tx = store.write().await?;
    let ticket = tickets::get(&mut tx, id).await?.ok_or(Error::NoTicket)?;
    let kind = jobs::failed_kind(&mut tx, id)
        .await?
        .ok_or(Error::NothingToRetry)?;
    jobs::enqueue(&mut tx, &new_id(), id, kind, &json!({}), now).await?;
    tickets::set_state(&mut tx, id, ticket.state, now).await?;
    tickets::add_event(&mut tx, id, Actor::User, "retry", &json!({}), now).await?;
    tx.commit().await?;
    Ok(())
}
