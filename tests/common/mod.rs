#![allow(dead_code, clippy::unwrap_used)]

use std::io::Cursor;

use exif::{Field, In, Rational, Tag, Value, experimental::Writer};
use image::{DynamicImage, ImageEncoder, codecs::png::PngEncoder};
use pinhole::{
    app::{self, Added},
    store::{Store, users},
};
use pinhole_ai::photo::{describe, thumbnail};
use pinhole_api::{Location, MimeType, NewPhoto, Taken};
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

/// What a phone says about photo `n`.
pub(crate) fn photo(n: usize, (lat, lon): (f64, f64)) -> NewPhoto {
    NewPhoto {
        sha256: format!("{n:064x}"),
        mime_type: MimeType::Jpeg,
        byte_size: 4_000_000,
        width: 4000,
        height: 3000,
        location: Location { lat, lon },
        captured_local: Some("2026-12-20T14:03:11".into()),
        captured_offset: None,
    }
}

/// What a phone says about a file, as the body of a request.
pub(crate) fn described(file: &[u8]) -> String {
    let at = Taken::of_photo(file).location().unwrap();
    serde_json::to_string(&describe(file, at).unwrap()).unwrap()
}

/// Stores a picture as older versions of the app uploaded it.
pub(crate) async fn upload(store: &Store, photo_id: &str, original: &[u8]) {
    let small = thumbnail(original).unwrap_or_else(|_| vec![1; 9]);
    let mut tx = store.write().await.unwrap();
    sqlx::query("INSERT INTO photo_blobs (photo_id, original, thumbnail) VALUES (?1, ?2, ?3)")
        .bind(photo_id)
        .bind(original)
        .bind(small)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

/// Adds photo `n` to [`WALK`], creating the walk if needed.
pub(crate) async fn add(store: &Store, n: usize, now: i64) -> Added {
    app::put_walk(store, ME, WALK, None, now).await.unwrap();
    app::add_photo(store, WALK, &photo(n, PLACE), now)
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
