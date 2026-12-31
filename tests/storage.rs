//! Locking, backup and restore on real files.
#![allow(clippy::unwrap_used)]

mod common;

use std::{fs, os::unix::fs::PermissionsExt, path::Path, sync::Arc};

use common::activate;
use pinhole::store::{MIGRATIONS, OpenError, Store, backup, database_path};
use sqlx::{
    ConnectOptions, Connection, SqliteConnection,
    migrate::Migrator,
    sqlite::{SqliteAutoVacuum, SqliteConnectOptions},
};

/// The last migration before the one that deletes the tables from before the server was only Pinhole AI.
const BEFORE: i64 = 20_261_231_081_658;

async fn count(store: &Store, table: &'static str) -> i64 {
    let mut tx = store.read().await.unwrap();
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(&mut *tx)
        .await
        .unwrap()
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
    activate(&store, "phone").await;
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
async fn backups_taken_while_phones_arrive_restore_completely() {
    let (dir, store) = common::store().await;
    let store = Arc::new(store);
    let writer = {
        let store = Arc::clone(&store);
        tokio::spawn(async move {
            for n in 0..150 {
                let id = activate(&store, &format!("phone {n}")).await;
                let mut tx = store.write().await.unwrap();
                let sql = "INSERT INTO ai_reservations (device_id, amount, at) VALUES (?1, 1, 1)";
                sqlx::query(sql).bind(id).execute(&mut *tx).await.unwrap();
                tx.commit().await.unwrap();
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
        let phones = count(&restored, "devices").await;
        activate(&restored, "another").await;
        assert_eq!(count(&restored, "devices").await, phones + 1);
    }
}

#[tokio::test]
async fn old_backups_are_removed_but_other_files_are_not() {
    let (dir, store) = common::store().await;
    activate(&store, "phone").await;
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
        let id = activate(&store, &format!("phone {n}")).await;
        let mut tx = store.write().await.unwrap();
        // Several pages of the file.
        let sql = "INSERT INTO ai_questions (device_id, id, answer_json, asked_at)
                   VALUES (?1, printf('%036d', 1), ?2, 1)";
        let answer = format!("\"{}\"", "a".repeat(20_000));
        let question = sqlx::query(sql).bind(id).bind(answer);
        question.execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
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

/// Everything that production had when the server became only Pinhole AI. Its phones, and what they have spent, must
/// still be there afterwards, and nothing else.
#[tokio::test]
async fn an_older_database_is_backed_up_and_only_the_phones_stay() {
    let dir = tempfile::tempdir().unwrap();
    let options = SqliteConnectOptions::new()
        .filename(database_path(dir.path()))
        .create_if_missing(true)
        // As the service makes it.
        .auto_vacuum(SqliteAutoVacuum::Incremental);
    let mut old = options.connect().await.unwrap();
    let first = MIGRATIONS.iter().filter(|one| one.version <= BEFORE);
    Migrator::with_migrations(first.cloned().collect())
        .run(&mut old)
        .await
        .unwrap();
    let account = "INSERT INTO users (id, osm_id, name, osm_token, created_at, signed_in_at)
                       VALUES ('the-user', 7, 'Mapper', x'00', 1, 1);
                   INSERT INTO invites (name, osm_id, invited_at) VALUES ('Mapper', 7, 1);
                   INSERT INTO sessions VALUES ('s', 'the-user', 1, 1);";
    let phones = "INSERT INTO devices VALUES (3, printf('%064d', 3), 'token', 500, 12500, 9),
                                             (4, printf('%064d', 4), NULL, 0, 700, 8);
                  INSERT INTO ai_days VALUES (20818, 13200);
                  INSERT INTO ai_reservations VALUES (5, 3, 40, 9);
                  INSERT INTO ai_questions VALUES (3, printf('%036d', 1), '{\"a\":1}', 5, 6, 9);";
    let pictures = "INSERT INTO photo_blobs SELECT id, zeroblob(500000), zeroblob(9) FROM photos;";
    let rows = include_str!("data/before.sql");
    let sql = format!(
        "PRAGMA defer_foreign_keys = ON; BEGIN; {account} {rows}; {phones} {pictures} COMMIT;"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
        .execute(&mut old)
        .await
        .unwrap();
    let kept = async |db: &mut SqliteConnection| {
        let mut all = Vec::new();
        for sql in [
            "SELECT json_group_array(json_array(id, android_hash, token_sha256, extra, spent, activated_at))
             FROM devices",
            "SELECT json_group_array(json_array(day, spent)) FROM ai_days",
            "SELECT json_group_array(json_array(id, device_id, amount, at)) FROM ai_reservations",
            "SELECT json_group_array(json_array(device_id, id, answer_json, input_tokens, output_tokens,
                                                asked_at)) FROM ai_questions",
        ] {
            let rows: String = sqlx::query_scalar(sql).fetch_one(&mut *db).await.unwrap();
            assert_ne!(rows, "[]", "{sql}");
            all.push(rows);
        }
        all
    };
    let before = kept(&mut old).await;
    old.close().await.unwrap();
    let size = || fs::metadata(database_path(dir.path())).unwrap().len();
    assert!(size() > 3_000_000, "{}", size());

    let store = Store::open(dir.path()).await.unwrap();
    store.shrink().await.unwrap();
    let mut tx = store.read().await.unwrap();
    assert_eq!(kept(&mut tx).await, before);
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )
    .fetch_all(&mut *tx)
    .await
    .unwrap();
    let stay = [
        "_sqlx_migrations",
        "ai_days",
        "ai_questions",
        "ai_reservations",
        "devices",
    ];
    assert_eq!(tables, stay);
    drop(tx);
    let path = database_path(dir.path());
    assert_eq!(backup::check(&path).await.unwrap(), Vec::<String>::new());
    store.close().await;
    assert!(size() < 200_000, "the disk has the space back: {}", size());

    // The copy still has everything, for as long as it is kept.
    let copies: Vec<_> = fs::read_dir(dir.path().join("backups"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    let [copy] = &copies[..] else {
        panic!("{copies:?}")
    };
    let name = copy.file_name().unwrap().to_str().unwrap();
    let start = format!("before-update-of-schema-{BEFORE}-");
    assert!(name.starts_with(&start), "{name}");
    let mut copy = SqliteConnectOptions::new()
        .filename(copy)
        .connect()
        .await
        .unwrap();
    let tickets: i64 = sqlx::query_scalar("SELECT count(*) FROM tickets")
        .fetch_one(&mut copy)
        .await
        .unwrap();
    assert_eq!(tickets, 6);
    assert_eq!(kept(&mut copy).await, before);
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
        .filter(|migration| migration.version != LATE && migration.version <= BEFORE)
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
