#![allow(dead_code, clippy::unwrap_used)]

use osm_companion::{
    app::{self, Imported},
    store::{
        Store,
        photos::{MimeType, NewPhoto},
    },
};
use tempfile::TempDir;

pub const PLACE: (f64, f64) = (52.3702, 4.8952);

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

pub async fn import(store: &Store, n: usize, now: i64) -> Imported {
    app::import(store, &photo(n, Some(PLACE)), now)
        .await
        .unwrap()
}
