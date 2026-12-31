#![allow(dead_code, clippy::unwrap_used)]

use pinhole::store::{Store, devices};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

/// The phone to which everything in the tests belongs, once it is activated with `my-phone`.
pub(crate) const BEARER: &str = "Bearer my-phone";

pub(crate) async fn store() -> (TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("data")).await.unwrap();
    (dir, store)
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
