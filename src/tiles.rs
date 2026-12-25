//! Pieces of the map for the phone, fetched once and then kept for a while.
//!
//! The usage policy of OpenStreetMap's tile server asks for a clear user agent, a cache of at
//! least seven days, and no fetching ahead: <https://operations.osmfoundation.org/policies/tiles/>

use std::{
    path::PathBuf,
    time::{Duration, SystemTime},
};

use tokio::sync::Semaphore;

use crate::remote::{self, RemoteError};

const KEEP: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// From the whole world, because an edit can be that large, to single doors.
const ZOOMS: std::ops::RangeInclusive<u8> = 0..=19;

pub struct Tiles {
    client: reqwest::Client,
    /// With `{z}`, `{x}` and `{y}`.
    url: String,
    folder: PathBuf,
    /// As many connections as a browser would use.
    turns: Semaphore,
}

impl Tiles {
    pub fn new(url: &str, folder: PathBuf) -> anyhow::Result<Self> {
        Ok(Self {
            client: remote::client(Duration::from_secs(20))?,
            url: url.to_owned(),
            folder,
            turns: Semaphore::new(4),
        })
    }

    /// None if there is no such tile.
    pub async fn get(&self, z: u8, x: u32, y: u32) -> Result<Option<Vec<u8>>, RemoteError> {
        if !ZOOMS.contains(&z) || x >= 1 << z || y >= 1 << z {
            return Ok(None);
        }
        let path = self.folder.join(format!("{z}-{x}-{y}.png"));
        let age = tokio::fs::metadata(&path)
            .await
            .and_then(|file| file.modified())
            .ok()
            .and_then(|time| SystemTime::now().duration_since(time).ok());
        let stored = tokio::fs::read(&path).await.ok();
        if age.is_some_and(|age| age < KEEP) && stored.is_some() {
            return Ok(stored);
        }
        let _turn = self.turns.acquire().await;
        let url = [("{z}", u32::from(z)), ("{x}", x), ("{y}", y)]
            .iter()
            .fold(self.url.clone(), |url, (name, n)| {
                url.replace(name, &n.to_string())
            });
        match remote::bytes(self.client.get(url)).await {
            Ok(bytes) => {
                self.store(&path, &bytes).await;
                Ok(Some(bytes))
            }
            // An old map is better than none.
            Err(error) => stored.map(Some).ok_or(error),
        }
    }

    /// Without a copy, the tile is fetched again the next time.
    async fn store(&self, path: &std::path::Path, bytes: &[u8]) {
        let partial = path.with_extension("partial");
        let stored = async {
            tokio::fs::create_dir_all(&self.folder).await?;
            tokio::fs::write(&partial, bytes).await?;
            tokio::fs::rename(&partial, path).await
        };
        if let Err(error) = stored.await {
            tracing::warn!(%error, "cannot keep a piece of the map");
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use axum::{Router, extract::Path, routing::get};

    use super::*;

    #[tokio::test]
    async fn a_tile_is_fetched_once() {
        let asked = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&asked);
        let answer = async move |Path((z, x, y)): Path<(u8, u32, String)>| {
            counter.fetch_add(1, Ordering::Relaxed);
            format!("{z} {x} {y}")
        };
        let routes = Router::new().route("/{z}/{x}/{y}", get(answer));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/{{z}}/{{x}}/{{y}}.png",
            listener.local_addr().unwrap()
        );
        tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let folder = tempfile::tempdir().unwrap();
        let tiles = Tiles::new(&url, folder.path().join("tiles")).unwrap();
        for _ in 0..2 {
            let tile = tiles.get(18, 5, 6).await.unwrap().unwrap();
            assert_eq!(tile, b"18 5 6.png");
        }
        assert_eq!(asked.load(Ordering::Relaxed), 1);
        for (z, x, y) in [(20, 1, 1), (0, 1, 0), (12, 4096, 1), (12, 1, 4096)] {
            assert_eq!(tiles.get(z, x, y).await.unwrap(), None);
        }
    }
}
