#![allow(dead_code, clippy::unwrap_used)]

pub(crate) mod handover;

use handover::Handover;
use pinhole::{
    app,
    store::{Store, devices, users},
};
use pinhole_api::Location;
use pinhole_core::edit::{ApprovedChange, Payload};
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

/// Turns Pinhole AI on for a phone with this token, and says which number it has here.
pub(crate) async fn activate(store: &Store, token: &str) -> i64 {
    let hash = |text: &str| -> String {
        let digest = Sha256::digest(text);
        digest.iter().map(|byte| format!("{byte:02x}")).collect()
    };
    let mut tx = store.write().await.unwrap();
    let android = hash(&format!("phone of {token}"));
    devices::activate(&mut tx, &android, &hash(token), 1)
        .await
        .unwrap();
    let phone = devices::of_token(&mut tx, &hash(token)).await.unwrap();
    tx.commit().await.unwrap();
    phone.unwrap().id
}

/// What the server had for a mapper before phones kept everything themselves. See `tests/data/before.sql`.
pub(crate) async fn before(store: &Store, user_id: &str) {
    let rows = include_str!("../data/before.sql").replace("the-user", user_id);
    let mut tx = store.write().await.unwrap();
    let sql = format!("PRAGMA defer_foreign_keys = ON;\n{rows}");
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

/// A ticket in there, such as 103.
pub(crate) fn ticket(n: u32) -> String {
    format!("0193f0c2-0000-7000-8000-000000000{n}")
}

/// The edit of a new place with this number, as a phone hands it over.
pub(crate) fn new_place(walk_id: &str, n: usize) -> Handover {
    let change = |key: &str, value: String| ApprovedChange {
        key: key.into(),
        old: None,
        new: Some(value),
    };
    Handover {
        walk_id: walk_id.into(),
        ticket_id: format!("0193f0c2-0000-7000-8001-{n:012}"),
        payload: Payload {
            format: 1,
            object: None,
            version: None,
            replaces: None,
            location: Some(Location {
                lat: PLACE.0,
                lon: PLACE.1,
            }),
            changes: vec![
                change("shop", "tea".into()),
                change("name", format!("Tea {n}")),
            ],
        },
        seen: None,
    }
}

/// Hands that over to be sent. Returns its ID.
pub(crate) async fn hand_over(store: &Store, user_id: &str, walk_id: &str, n: usize) -> String {
    let id = format!("0193f0c2-0000-7000-8002-{n:012}");
    let edit = new_place(walk_id, n);
    handover::take(store, user_id, &id, &edit, None, 1)
        .await
        .unwrap();
    id
}

/// Stores pictures as older versions of the app uploaded them, one for each photo that is known.
pub(crate) async fn upload_all(store: &Store, picture: &[u8]) {
    let mut tx = store.write().await.unwrap();
    sqlx::query(
        "INSERT INTO photo_blobs (photo_id, original, thumbnail) SELECT id, ?1, ?1 FROM photos",
    )
    .bind(picture)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
}
