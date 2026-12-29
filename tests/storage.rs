//! Adding photos, locking, backup and restore on real files.
#![allow(clippy::unwrap_used)]

mod common;

use std::{fs, os::unix::fs::PermissionsExt, path::Path, sync::Arc};

use common::{PLACE, WALK, add, photo};
use pinhole::{
    app, review,
    store::{MIGRATIONS, OpenError, Store, backup, database_path, jobs, tickets},
};
use pinhole_api::TicketState;
use sqlx::{ConnectOptions, Connection, migrate::Migrator, sqlite::SqliteConnectOptions};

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
            tokio::spawn(async move { add(&store, 1, 1000).await })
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
async fn adding_a_purged_photo_again_restores_its_images() {
    let (_dir, store) = common::store().await;
    let first = add(&store, 1, 1000).await;
    let mut tx = store.write().await.unwrap();
    sqlx::raw_sql("DELETE FROM photo_blobs; UPDATE photos SET purged_at = 5;")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let again = add(&store, 1, 2000).await;
    assert_eq!(again.ticket_id, first.ticket_id);
    assert!(again.duplicate);
    assert_eq!(count(&store, "photo_blobs").await, 1);
}

#[tokio::test]
async fn a_failed_upload_leaves_nothing_behind() {
    let (_dir, store) = common::store().await;
    // The database rejects the location after the photo was already written.
    let bad = photo(1, Some((200.0, 0.0)));
    app::put_walk(&store, common::ME, WALK, None, 1000)
        .await
        .unwrap();
    assert!(app::add_photo(&store, WALK, &bad, 1000).await.is_err());
    for table in ["photos", "photo_blobs", "tickets", "jobs", "ticket_events"] {
        assert_eq!(count(&store, table).await, 0, "{table}");
    }
    assert!(!add(&store, 1, 1000).await.duplicate);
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
async fn a_database_from_before_the_new_name_stays_in_use() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("osm-companion.db");
    let new = dir.path().join("pinhole.db");
    assert_eq!(database_path(dir.path()), new);
    Store::open(dir.path()).await.unwrap().close().await;
    fs::rename(&new, &old).unwrap();

    Store::open(dir.path()).await.unwrap().close().await;
    assert_eq!(database_path(dir.path()), old);
    assert!(!new.exists());
}

#[tokio::test]
async fn files_are_private() {
    let (dir, store) = common::store().await;
    add(&store, 1, 1000).await;
    let data = dir.path().join("data");
    let copy = backup::run(&data, &dir.path().join("backups"), None)
        .await
        .unwrap();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&data), 0o700);
    assert_eq!(mode(&database_path(&data)), 0o600);
    assert_eq!(mode(&data.join("pinhole.db-wal")), 0o600);
    assert_eq!(mode(&copy), 0o600);
    assert_eq!(mode(copy.parent().unwrap()), 0o700);
}

#[tokio::test(flavor = "multi_thread")]
async fn backups_taken_during_uploads_restore_completely() {
    let (dir, store) = common::store().await;
    let store = Arc::new(store);
    let writer = {
        let store = Arc::clone(&store);
        tokio::spawn(async move {
            for n in 0..150 {
                add(&store, n, 1000).await;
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
        assert!(add(&restored, 1000 + n, 1000).await.ticket_id.len() == 36);
    }
}

#[tokio::test]
async fn old_backups_are_removed_but_other_files_are_not() {
    let (dir, store) = common::store().await;
    add(&store, 1, 1000).await;
    let target = dir.path().join("backups");
    fs::create_dir(&target).unwrap();
    for name in [
        "pinhole-notes.db",
        "photos.zip",
        "pinhole-20260101T000000000Z.db.txt",
    ] {
        fs::write(target.join(name), "keep me").unwrap();
    }
    fs::write(target.join("pinhole-20260101T000000000Z.db"), "old").unwrap();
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
    assert!(!target.join("pinhole-20260101T000000000Z.db").exists());
    assert_eq!(fs::read_dir(&target).unwrap().count(), 5);
}

#[tokio::test]
async fn check_finds_damage() {
    let (dir, store) = common::store().await;
    for n in 0..20 {
        add(&store, n, 1000).await;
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
async fn an_older_database_is_backed_up_and_updated() {
    let dir = tempfile::tempdir().unwrap();
    let options = SqliteConnectOptions::new()
        .filename(database_path(dir.path()))
        .create_if_missing(true);
    let mut old = options.connect().await.unwrap();
    let first: Vec<_> = MIGRATIONS.iter().take(1).cloned().collect();
    Migrator::with_migrations(first)
        .run(&mut old)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO walks VALUES ('w', NULL, 1);
         INSERT INTO tickets (id, walk_id, state, created_at, updated_at)
         VALUES ('t', 'w', 'needs_choice', 1, 1), ('s', 'w', 'skipped', 1, 1);
         INSERT INTO tickets (id, walk_id, state, lat, lon, location_source, created_at, updated_at)
         VALUES ('here', 'w', 'needs_choice', 1, 1, 'user', 1, 1);
         INSERT INTO jobs (id, ticket_id, kind, generation, input_json, status, run_after, created_at)
         VALUES ('j1', 't', 'read_photos', 1, '{}', 'failed', 1, 1),
                ('j2', 't', 'read_photos', 1, '{}', 'succeeded', 1, 2),
                ('j3', 's', 'read_photos', 1, '{}', 'succeeded', 1, 1),
                ('j4', 'here', 'find_place', 1, '{}', 'succeeded', 1, 1);
         INSERT INTO photos (id, sha256, mime_type, byte_size, width, height, imported_at)
         VALUES ('p', printf('%064d', 1), 'image/jpeg', 1, 1, 1, 1);
         INSERT INTO ticket_photos VALUES ('s', 'p', 0), ('here', 'p', 0);
         INSERT INTO readings (id, photo_id, status, model, prompt_version, schema_version,
             sent_sha256, sent_width, sent_height, started_at)
         VALUES ('r1', 'p', 'succeeded', 'm', 1, 1, 'x', 1, 1, 1),
                ('r2', 'p', 'succeeded', 'm', 1, 1, 'x', 1, 1, 2),
                ('r3', 'p', 'failed', 'm', 1, 1, 'x', 1, 1, 3);",
    )
    .execute(&mut old)
    .await
    .unwrap();
    old.close().await.unwrap();

    let store = Store::open(dir.path()).await.unwrap();
    let mut tx = store.read().await.unwrap();
    // Those without a location waited for the mapper to say it, which is not possible any more.
    for (id, state) in [
        ("t", TicketState::Working),
        ("s", TicketState::Skipped),
        ("here", TicketState::NeedsChoice),
    ] {
        let ticket = tickets::get(&mut tx, id).await.unwrap().unwrap();
        assert_eq!((ticket.state, ticket.revision), (state, 1), "{id}");
    }
    // What was read before stays for everyone who has the photo.
    let readings: Vec<String> = sqlx::query_scalar("SELECT reading_id FROM ticket_photos")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(readings, ["r2", "r2"]);
    let failed: Vec<String> =
        sqlx::query_scalar("SELECT id FROM jobs WHERE error_code = 'no_location' ORDER BY id")
            .fetch_all(&mut *tx)
            .await
            .unwrap();
    assert_eq!(failed, ["j2", "j3"]);
    drop(tx);
    let revision = review::reopen(&store, "s", 1.into(), 2).await.unwrap();
    let mut tx = store.read().await.unwrap();
    let ticket = tickets::get(&mut tx, "s").await.unwrap().unwrap();
    assert_eq!((ticket.state, revision), (TicketState::Working, 2));
    let progress = jobs::progress_of_walk(&mut tx, "w").await.unwrap();
    let stuck = progress.iter().filter(|progress| progress.stuck());
    assert_eq!(stuck.count(), 2);
    let backups: Vec<_> = fs::read_dir(dir.path().join("backups"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(backups.len(), 1);
    assert!(
        backups[0].starts_with("before-update-of-schema-1-"),
        "{backups:?}"
    );
}

/// Branches are merged in any order, so a migration can arrive after a later one has run.
#[tokio::test]
async fn a_migration_that_arrives_late_is_backed_up_and_run() {
    const LATE: i64 = 7;
    let dir = tempfile::tempdir().unwrap();
    let options = SqliteConnectOptions::new()
        .filename(database_path(dir.path()))
        .create_if_missing(true);
    let mut old = options.connect().await.unwrap();
    let others: Vec<_> = MIGRATIONS
        .iter()
        .filter(|migration| migration.version != LATE)
        .cloned()
        .collect();
    Migrator::with_migrations(others)
        .run(&mut old)
        .await
        .unwrap();
    old.close().await.unwrap();

    let updated = Store::open(dir.path()).await.unwrap();
    let (_fresh_dir, fresh) = common::store().await;
    assert_eq!(schema(&updated).await, schema(&fresh).await);
    updated.close().await;
    let backups = || fs::read_dir(dir.path().join("backups")).unwrap();
    assert_eq!(backups().count(), 1);
    // The copy is from before the update.
    let copy = backups().next().unwrap().unwrap().path();
    let mut copy = SqliteConnectOptions::new()
        .filename(copy)
        .connect()
        .await
        .unwrap();
    let ran: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM _sqlx_migrations WHERE version = ?1)")
            .bind(LATE)
            .fetch_one(&mut copy)
            .await
            .unwrap();
    assert!(!ran);

    // Nothing is left to do, so there is no other backup.
    Store::open(dir.path()).await.unwrap();
    assert_eq!(backups().count(), 1);
}

/// All migrations that ran, and what they made.
async fn schema(store: &Store) -> (Vec<i64>, Vec<(String, Option<String>)>) {
    let mut tx = store.read().await.unwrap();
    let versions = sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    let made = sqlx::query_as("SELECT name, sql FROM sqlite_schema ORDER BY type, name")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    (versions, made)
}

#[tokio::test]
async fn an_unknown_migration_is_found_even_if_it_is_not_the_last() {
    let (dir, store) = common::store().await;
    let path = database_path(&dir.path().join("data"));
    store.close().await;
    assert_eq!(backup::check(&path).await.unwrap(), Vec::<String>::new());
    let mut database = SqliteConnectOptions::new()
        .filename(&path)
        .connect()
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
         VALUES (0, 'from another branch', TRUE, x'00', 0)",
    )
    .execute(&mut database)
    .await
    .unwrap();
    database.close().await.unwrap();
    assert_eq!(
        backup::check(&path).await.unwrap(),
        ["this program does not know migration 0"]
    );
}

/// Run with: cargo test --release --test storage -- --ignored --nocapture
#[tokio::test]
#[ignore = "writes about 1 GB"]
async fn walks_with_a_thousand_real_sized_photos_list_quickly() {
    let (_dir, store) = common::store().await;
    app::put_walk(&store, common::ME, WALK, None, 1000)
        .await
        .unwrap();
    for n in 0..1000 {
        let mut large = photo(n, Some(PLACE));
        large.original = vec![n as u8; 1_000_000];
        app::add_photo(&store, WALK, &large, 1000).await.unwrap();
    }
    let started = std::time::Instant::now();
    let mut tx = store.read().await.unwrap();
    let walks = pinhole::store::walks::list(&mut tx, common::ME)
        .await
        .unwrap();
    let tickets = pinhole::store::tickets::of_walk(&mut tx, WALK)
        .await
        .unwrap();
    let elapsed = started.elapsed();
    println!("listed {} tickets in {elapsed:?}", tickets.len());
    assert_eq!((walks[0].photo_count, tickets.len()), (1000, 1000));
    assert!(elapsed.as_millis() < 100);
}
