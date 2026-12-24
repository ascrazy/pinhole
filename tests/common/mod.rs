#![allow(dead_code, clippy::unwrap_used)]

use osm_companion::{
    app::{self, Added},
    store::{
        Store,
        photos::{MimeType, NewPhoto},
    },
};
use tempfile::TempDir;

pub const PLACE: (f64, f64) = (52.3702, 4.8952);
pub const WALK: &str = "0193f0c2-0000-7000-8000-000000000001";

pub async fn store() -> (TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("data")).await.unwrap();
    (dir, store)
}

/// A photo whose hash and content depend on `n`.
pub fn photo(n: usize, location: Option<(f64, f64)>) -> NewPhoto {
    NewPhoto {
        sha256: format!("{n:064x}"),
        mime_type: MimeType::Jpeg,
        width: 4000,
        height: 3000,
        original_filename: Some(format!("IMG_{n}.jpg")),
        exif_location: location,
        exif_accuracy_m: None,
        captured_local: Some("2026-12-20T14:03:11".into()),
        captured_offset: None,
        captured_at: None,
        original: vec![n as u8; 40_000],
        thumbnail: vec![n as u8; 2_000],
    }
}

/// Adds photo `n` to [`WALK`], creating the walk if needed.
pub async fn add(store: &Store, n: usize, now: i64) -> Added {
    app::put_walk(store, WALK, None, now).await.unwrap();
    app::add_photo(store, WALK, &photo(n, Some(PLACE)), now)
        .await
        .unwrap()
}
