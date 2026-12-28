//! Saves space: replaces the originals of photos whose places are on the map by smaller copies.
//! The copy is the one that the phone shows on the full screen, so nothing looks different.

use std::{collections::HashSet, sync::Arc, time::Duration};

use anyhow::Context as _;
use tokio::time::sleep;

use crate::{
    app::now,
    images::{self, Turn},
    store::{
        Store,
        photos::{self, Size},
    },
};

/// How often to look for photos. Nobody waits for this.
const LOOK: Duration = Duration::from_secs(60);

/// Runs until it is dropped. Dropping it in the middle is safe.
pub async fn run(store: Arc<Store>) {
    let mut kept = HashSet::new();
    loop {
        match all(&store, &mut kept).await {
            Ok(0) => {}
            Ok(photos) => tracing::info!(photos, "originals were replaced by smaller copies"),
            Err(error) => tracing::error!("cannot make photos smaller: {error:#}"),
        }
        sleep(LOOK).await;
    }
}

/// Replaces every original that is no longer needed, and says how many. Photos that cannot be made
/// smaller stay as they are, and are added to `kept`, so that they are not tried again.
pub async fn all(store: &Store, kept: &mut HashSet<String>) -> anyhow::Result<usize> {
    let mut count = 0;
    let ids = photos::to_shrink(&mut *store.read().await?).await?;
    for id in &ids {
        if kept.contains(id) {
            continue;
        }
        // Before loading it, so that no more than one is in memory.
        let turn = Turn::wait().await;
        let original = photos::image(&mut *store.read().await?, id, Size::Original).await?;
        let original = original.and_then(|image| image.bytes);
        let original = original.with_context(|| format!("photo {id} has no image"))?;
        let (copy, _turn) = turn.run(move || images::large(&original)).await?;
        let copy = match copy {
            Ok(copy) => copy,
            Err(error) => {
                tracing::warn!(photo = id, %error, "an original stays, because it has no smaller copy");
                kept.insert(id.clone());
                continue;
            }
        };
        let mut tx = store.write().await?;
        photos::shrink(&mut tx, id, &copy, now()).await?;
        tx.commit().await?;
        count += 1;
    }
    Ok(count)
}
