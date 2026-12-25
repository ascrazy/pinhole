//! Saves space: replaces the originals of photos whose places are on the map by smaller copies.
//! The copy is the one that the phone shows on the full screen, so nothing looks different.

use std::{sync::Arc, time::Duration};

use anyhow::Context as _;
use tokio::time::sleep;

use crate::{
    app::now,
    images,
    store::{
        Store,
        photos::{self, Size},
    },
};

/// How often to look for photos. Nobody waits for this.
const LOOK: Duration = Duration::from_secs(60);

/// Runs until it is dropped. Dropping it in the middle is safe.
pub async fn run(store: Arc<Store>) {
    loop {
        match all(&store).await {
            Ok(0) => {}
            Ok(photos) => tracing::info!(photos, "originals were replaced by smaller copies"),
            Err(error) => tracing::error!("cannot make photos smaller: {error:#}"),
        }
        sleep(LOOK).await;
    }
}

/// Replaces every original that is no longer needed, and says how many.
pub async fn all(store: &Store) -> anyhow::Result<usize> {
    let ids = photos::to_shrink(&mut *store.read().await?).await?;
    for id in &ids {
        let original = photos::image(&mut *store.read().await?, id, Size::Original).await?;
        let original = original.and_then(|image| image.bytes);
        let original = original.with_context(|| format!("photo {id} has no image"))?;
        let copy = tokio::task::spawn_blocking(move || images::large(&original)).await??;
        let mut tx = store.write().await?;
        photos::shrink(&mut tx, id, &copy, now()).await?;
        tx.commit().await?;
    }
    Ok(ids.len())
}
