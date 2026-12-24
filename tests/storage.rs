//! Imports, locking, backup and restore on real files.
#![allow(clippy::unwrap_used)]

mod common;

use std::{fs, os::unix::fs::PermissionsExt, path::Path, sync::Arc};

use common::{PLACE, import, photo};
use osm_companion::{
    app,
    store::{OpenError, Store, backup, database_path},
};

async fn count(store: &Store, table: &'static str) -> i64 {
    let mut tx = store.read().await.unwrap();
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(&mut *tx)
        .await
        .unwrap()
}

#[tokio::test]
async fn the_same_photo_uploaded_at_once_gives_one_ticket() {
    let (_dir, store) = common::store().await;
    let store = Arc::new(store);
    let uploads: Vec<_> = (0..8)
        .map(|_| {
            let store = Arc::clone(&store);
            tokio::spawn(async move { import(&store, 1, 1000).await })
        })
        .collect();
    let mut results = Vec::new();
    for upload in uploads {
        results.push(upload.await.unwrap());
    }
    assert_eq!(results.iter().filter(|r| !r.duplicate).count(), 1);
    assert!(results.iter().all(|r| r.ticket_id == results[0].ticket_id));
    assert_eq!(count(&store, "tickets").await, 1);
    assert_eq!(count(&store, "photo_blobs").await, 1);
}

#[tokio::test]
async fn importing_a_purged_photo_again_restores_its_images() {
    let (_dir, store) = common::store().await;
    let first = import(&store, 1, 1000).await;
    let mut tx = store.write().await.unwrap();
    sqlx::raw_sql("DELETE FROM photo_blobs; UPDATE photos SET purged_at = 5;")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let again = import(&store, 1, 2000).await;
    assert_eq!(again.ticket_id, first.ticket_id);
    assert!(again.duplicate);
    assert_eq!(count(&store, "photo_blobs").await, 1);
}

#[tokio::test]
async fn a_failed_import_leaves_nothing_behind() {
    let (_dir, store) = common::store().await;
    // The database rejects the location after the photo was already written.
    let bad = photo(1, Some((200.0, 0.0)));
    assert!(app::import(&store, &bad, 1000).await.is_err());
    for table in ["photos", "photo_blobs", "tickets", "jobs", "ticket_events"] {
        assert_eq!(count(&store, table).await, 0, "{table}");
    }
    assert!(!import(&store, 1, 1000).await.duplicate);
}

#[tokio::test]
async fn one_data_directory_has_one_service() {
    let (dir, store) = common::store().await;
    let path = dir.path().join("data");
    assert!(matches!(Store::open(&path).await, Err(OpenError::InUse(_))));
    store.close().await;
    Store::open(&path).await.unwrap();
}

#[tokio::test]
async fn files_are_private() {
    let (dir, store) = common::store().await;
    import(&store, 1, 1000).await;
    let data = dir.path().join("data");
    let copy = backup::run(&data, &dir.path().join("backups"), None)
        .await
        .unwrap();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&data), 0o700);
    assert_eq!(mode(&database_path(&data)), 0o600);
    assert_eq!(mode(&data.join("osm-companion.db-wal")), 0o600);
    assert_eq!(mode(&copy), 0o600);
    assert_eq!(mode(copy.parent().unwrap()), 0o700);
}

#[tokio::test(flavor = "multi_thread")]
async fn backups_taken_during_imports_restore_completely() {
    let (dir, store) = common::store().await;
    let store = Arc::new(store);
    let writer = {
        let store = Arc::clone(&store);
        tokio::spawn(async move {
            for n in 0..150 {
                app::import(&store, &photo(n, Some(PLACE)), 1000)
                    .await
                    .unwrap();
            }
        })
    };
    let (data, target) = (dir.path().join("data"), dir.path().join("backups"));
    let mut copies = Vec::new();
    while !writer.is_finished() || copies.is_empty() {
        copies.push(backup::run(&data, &target, None).await.unwrap());
    }
    writer.await.unwrap();
    assert!(backup::last_backup(&data).is_some());

    for (n, copy) in copies.iter().enumerate() {
        assert_eq!(backup::check(copy).await.unwrap(), Vec::<String>::new());
        // Restore the way the plan describes: put the file in place and start.
        let restored = dir.path().join(format!("restored-{n}"));
        fs::create_dir(&restored).unwrap();
        fs::copy(copy, database_path(&restored)).unwrap();
        let restored = Store::open(&restored).await.unwrap();
        let tickets = count(&restored, "tickets").await;
        for table in ["photos", "photo_blobs", "ticket_photos", "jobs"] {
            assert_eq!(count(&restored, table).await, tickets, "{table}");
        }
        assert!(import(&restored, 1000 + n, 1000).await.ticket_id.len() == 36);
    }
}

#[tokio::test]
async fn old_backups_are_removed_but_other_files_are_not() {
    let (dir, store) = common::store().await;
    import(&store, 1, 1000).await;
    let target = dir.path().join("backups");
    fs::create_dir(&target).unwrap();
    for name in [
        "osm-companion-notes.db",
        "photos.zip",
        "osm-companion-20260101T000000000Z.db.txt",
    ] {
        fs::write(target.join(name), "keep me").unwrap();
    }
    fs::write(target.join("osm-companion-20260101T000000000Z.db"), "old").unwrap();
    let mut newest = Vec::new();
    for _ in 0..3 {
        newest.push(
            backup::run(&dir.path().join("data"), &target, Some(2))
                .await
                .unwrap(),
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert!(!newest[0].exists());
    assert!(newest[1].exists() && newest[2].exists());
    assert!(!target.join("osm-companion-20260101T000000000Z.db").exists());
    assert_eq!(fs::read_dir(&target).unwrap().count(), 5);
}

#[tokio::test]
async fn check_finds_damage() {
    let (dir, store) = common::store().await;
    for n in 0..20 {
        import(&store, n, 1000).await;
    }
    let copy = backup::run(&dir.path().join("data"), &dir.path().join("b"), None)
        .await
        .unwrap();
    let mut bytes = fs::read(&copy).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle..middle + 40_000].fill(0xAA);
    fs::write(&copy, bytes).unwrap();
    // Depending on what was hit, SQLite reports problems or cannot read the file at all.
    assert!(
        backup::check(&copy)
            .await
            .map_or(true, |problems| !problems.is_empty())
    );

    let unrelated = dir.path().join("empty.db");
    fs::write(&unrelated, "").unwrap();
    assert!(!backup::check(&unrelated).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_schema_update_starts_with_a_backup() {
    let (dir, store) = common::store().await;
    import(&store, 1, 1000).await;
    // Pretend this database was made by an older version.
    let mut tx = store.write().await.unwrap();
    sqlx::raw_sql("UPDATE _sqlx_migrations SET version = 0")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    store.close().await;

    let data = dir.path().join("data");
    // The pretend version cannot really be updated; the backup must exist regardless.
    assert!(matches!(
        Store::open(&data).await,
        Err(OpenError::Migrate(_))
    ));
    let backups: Vec<_> = fs::read_dir(data.join("backups"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(backups.len(), 1);
    assert!(
        backups[0].starts_with("before-update-of-schema-0-"),
        "{backups:?}"
    );
}

/// Run with: cargo test --release --test storage -- --ignored --nocapture
#[tokio::test]
#[ignore = "writes about 1 GB"]
async fn a_thousand_tickets_with_real_sized_photos_list_quickly() {
    let (_dir, store) = common::store().await;
    for n in 0..1000 {
        let mut large = photo(n, Some(PLACE));
        large.original = vec![n as u8; 1_000_000];
        app::import(&store, &large, 1000 + n as i64).await.unwrap();
    }
    let started = std::time::Instant::now();
    let mut tx = store.read().await.unwrap();
    let rows = osm_companion::store::tickets::list(&mut tx, &app::inbox_states(), None, 1001)
        .await
        .unwrap();
    let elapsed = started.elapsed();
    println!("listed {} tickets in {elapsed:?}", rows.len());
    assert_eq!(rows.len(), 1000);
    assert!(elapsed.as_millis() < 100);
}
