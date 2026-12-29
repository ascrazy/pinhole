#![allow(dead_code, clippy::unwrap_used)]

use std::io::Cursor;

use exif::{Field, In, Rational, Tag, Value, experimental::Writer};
use image::{DynamicImage, ImageEncoder, codecs::png::PngEncoder};
use pinhole::{
    app::{self, Added},
    store::{
        Store,
        photos::{MimeType, NewPhoto},
        users,
    },
};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

pub(crate) const PLACE: (f64, f64) = (52.3702, 4.8952);
/// The mapper to whom everything in the tests belongs, and their session.
pub(crate) const ME: &str = "me";
pub(crate) const BEARER: &str = "Bearer my-session";
pub(crate) const WALK: &str = "0193f0c2-0000-7000-8000-000000000001";

pub(crate) async fn store() -> (TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("data")).await.unwrap();
    sign_in(&store, ME, 7, "Mapper", "my-session").await;
    (dir, store)
}

/// Creates an account without a token for OpenStreetMap, and a session for it.
pub(crate) async fn sign_in(store: &Store, id: &str, osm_id: i64, name: &str, session: &str) {
    let mut tx = store.write().await.unwrap();
    users::invite(&mut tx, name, 1).await.unwrap();
    assert!(users::use_invite(&mut tx, osm_id, name).await.unwrap());
    users::put(&mut tx, id, osm_id, name, 1).await.unwrap();
    let digest = Sha256::digest(session);
    let hash: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    users::add_session(&mut tx, &hash, id, app::now())
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

/// A photo whose hash and content depend on `n`.
pub(crate) fn photo(n: usize, location: Option<(f64, f64)>) -> NewPhoto {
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

/// The start of a JPEG that says it has this size. The rest is of a smaller one.
pub(crate) fn jpeg_of_size(jpeg: &[u8], width: u16, height: u16) -> Vec<u8> {
    let mut jpeg = jpeg.to_vec();
    // The frame header of a baseline JPEG, with three components. The first can be of a thumbnail.
    let at = jpeg
        .windows(5)
        .rposition(|part| part == [0xff, 0xc0, 0, 17, 8])
        .unwrap();
    jpeg[at + 5..at + 7].copy_from_slice(&height.to_be_bytes());
    jpeg[at + 7..at + 9].copy_from_slice(&width.to_be_bytes());
    jpeg
}

/// Adds photo `n` to [`WALK`], creating the walk if needed.
pub(crate) async fn add(store: &Store, n: usize, now: i64) -> Added {
    app::put_walk(store, ME, WALK, None, now).await.unwrap();
    app::add_photo(store, WALK, &photo(n, Some(PLACE)), now)
        .await
        .unwrap()
}

/// A picture that says that it was taken at [`PLACE`], more or less.
pub(crate) fn png(picture: &DynamicImage) -> Vec<u8> {
    let field = |tag, value| Field {
        tag,
        ifd_num: In::PRIMARY,
        value,
    };
    let degrees = |degrees: f64| {
        let part = |num, denom| Rational { num, denom };
        let all = [
            part((degrees * 1e6) as u32, 1_000_000),
            part(0, 1),
            part(0, 1),
        ];
        Value::Rational(all.to_vec())
    };
    let letter = |letter: &[u8]| Value::Ascii(vec![letter.to_vec()]);
    let fields = [
        field(Tag::GPSLatitudeRef, letter(b"N")),
        field(Tag::GPSLatitude, degrees(PLACE.0)),
        field(Tag::GPSLongitudeRef, letter(b"E")),
        field(Tag::GPSLongitude, degrees(PLACE.1)),
    ];
    let mut writer = Writer::new();
    for field in &fields {
        writer.push_field(field);
    }
    let mut exif = Cursor::new(Vec::new());
    writer.write(&mut exif, false).unwrap();
    let mut png = Vec::new();
    let mut encoder = PngEncoder::new(&mut png);
    encoder.set_exif_metadata(exif.into_inner()).unwrap();
    picture.write_with_encoder(encoder).unwrap();
    png
}
