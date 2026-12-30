//! What can go wrong, the time, IDs, and the end of an account.

use std::time::Duration;

use uuid::Uuid;

use crate::store::{Store, users};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no such walk")]
    NoWalk,
    #[error("no such ticket")]
    NoTicket,
    #[error("{0}")]
    InvalidValue(&'static str),
    #[error("a place is on its way to the map; try again in a moment")]
    Sending,
    #[error("another phone of yours has published this photo already")]
    SentElsewhere,
    #[error("nothing was handed over with this ID")]
    NoHandover,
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
