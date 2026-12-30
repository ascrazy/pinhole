//! Deletes the pictures that older versions of the app uploaded. New ones never get here. What is known about
//! a photo stays, and so do its ticket and everything that was read, decided and sent.
//!
//! This is no migration, because that would first copy the database with all pictures, and then need as much
//! space again to delete them at once. The disk can be too small for both. Here, a stop in the middle is safe,
//! and the next start goes on.

use std::{sync::Arc, time::Duration};

use crate::{
    app::now,
    store::{Store, backup, photos},
};

/// Copies of the database from before an update of its schema have the pictures, too. They are kept for as long
/// as Fly.io keeps its copies of the disk.
const KEPT: Duration = Duration::from_secs(14 * 24 * 60 * 60);

/// Ends when nothing is left.
pub async fn run(store: Arc<Store>) {
    match all(&store).await {
        Ok(0) => {}
        Ok(pictures) => tracing::info!(pictures, "deleted pictures that are only for phones"),
        Err(error) => tracing::error!(%error, "cannot delete pictures; the next start goes on"),
    }
    match backup::remove_older(&store.dir().join("backups"), KEPT) {
        Ok(0) => {}
        Ok(copies) => tracing::info!(copies, "deleted old copies of the database"),
        Err(error) => tracing::error!(%error, "cannot delete old copies of the database"),
    }
}

/// Says how many there were. One at a time, so that nobody has to wait for it.
pub async fn all(store: &Store) -> sqlx::Result<usize> {
    let mut count = 0;
    loop {
        let mut tx = store.write().await?;
        let is_last = !photos::forget_one(&mut tx, now()).await?;
        tx.commit().await?;
        if is_last {
            break;
        }
        count += 1;
    }
    // Gives the space back to the disk.
    while store.shrink_a_bit().await? {}
    Ok(count)
}
