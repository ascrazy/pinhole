//! The database must refuse impossible data even if the code has a bug.
#![allow(clippy::unwrap_used)]

mod common;

use pinhole::store::{Store, Tx};
use sqlx::AssertSqlSafe;

async fn run(tx: &mut Tx, sql: &str) -> sqlx::Result<()> {
    sqlx::query(AssertSqlSafe(sql.to_owned()))
        .execute(&mut **tx)
        .await
        .map(|_| ())
}

async fn accepts(tx: &mut Tx, sql: &str) {
    if let Err(error) = run(tx, sql).await {
        panic!("rejected: {sql}\n{error}");
    }
}

async fn rejects(tx: &mut Tx, sql: &str, reason: &str) {
    let error = run(tx, sql).await.expect_err(sql).to_string();
    assert!(error.contains(reason), "{sql}\n{error}");
}

/// `place` is the answer, who gave it, the object, and the position of a new place.
fn ticket(id: &str, state: &str, location: &str, place: &str) -> String {
    format!(
        "INSERT INTO tickets (id, walk_id, state, lat, lon, location_source, place_answer,
             place_answered_by, target_type, target_id, new_lat, new_lon, created_at, updated_at)
         VALUES ('{id}', 'w', '{state}', {location}, {place}, 1, 1)"
    )
}

const HERE: &str = "1.0, 1.0, 'exif'";
const NOWHERE: &str = "NULL, NULL, NULL";
const SAME: &str = "'same', 'app', 'node', 1, NULL, NULL";
const NEW: &str = "'new', 'user', NULL, NULL, 1.0, 1.0";
const NONE: &str = "NULL, NULL, NULL, NULL, NULL, NULL";

/// Two tickets, the first with a photo, a reading, a fact, a snapshot and an edit.
async fn seeded(store: &Store) -> Tx {
    let mut tx = store.write().await.unwrap();
    accepts(
        &mut tx,
        "INSERT INTO walks (id, created_at) VALUES ('w', 1)",
    )
    .await;
    accepts(&mut tx, &ticket("t1", "needs_review", HERE, SAME)).await;
    accepts(&mut tx, &ticket("t2", "working", HERE, NONE)).await;
    for sql in [
        "INSERT INTO photos (id, sha256, mime_type, byte_size, width, height, imported_at)
         VALUES ('p1', printf('%064d', 1), 'image/jpeg', 1, 1, 1, 1)",
        "INSERT INTO ticket_photos VALUES ('t1', 'p1', 0)",
        "INSERT INTO readings (id, photo_id, status, model, prompt_version, schema_version,
             sent_sha256, sent_width, sent_height, started_at)
         VALUES ('r1', 'p1', 'succeeded', 'm', 1, 1, 'x', 1, 1, 1)",
        "INSERT INTO facts (id, reading_id, kind, value_json, owner, certainty)
         VALUES ('f1', 'r1', 'phone', '\"1\"', 'business', 'clear')",
        "INSERT INTO searches (id, ticket_id, lat, lon, radius_m, provider, query_version, fetched_at)
         VALUES ('s1', 't1', 1.0, 1.0, 50, 'overpass', 1, 1)",
        "INSERT INTO osm_snapshots (id, ticket_id, osm_type, osm_id, osm_version, tags_json,
             fetched_at) VALUES ('n1', 't1', 'node', 1, 3, '{}', 1)",
        "INSERT INTO edits VALUES ('e1', 't1', 'n1', 1, 'open', 1, 1)",
    ] {
        accepts(&mut tx, sql).await;
    }
    tx
}

#[tokio::test]
async fn settings_from_the_plan_are_active() {
    let (_dir, store) = common::store().await;
    for (mut tx, access) in [
        (store.write().await.unwrap(), 0),
        (store.read().await.unwrap(), 1),
    ] {
        for (pragma, expected) in [
            ("foreign_keys", 1),
            ("page_size", 8192),
            ("auto_vacuum", 2),
            ("synchronous", 2),
            ("secure_delete", 1),
            ("query_only", access),
        ] {
            let value: i64 = sqlx::query_scalar(AssertSqlSafe(format!("PRAGMA {pragma}")))
                .fetch_one(&mut *tx)
                .await
                .unwrap();
            assert_eq!(value, expected, "{pragma}");
        }
        let journal: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert_eq!(journal, "wal");
    }
}

#[tokio::test]
async fn a_ticket_must_match_its_place_answer() {
    let (_dir, store) = common::store().await;
    let mut tx = store.write().await.unwrap();
    accepts(
        &mut tx,
        "INSERT INTO walks (id, created_at) VALUES ('w', 1)",
    )
    .await;
    accepts(&mut tx, &ticket("a", "needs_choice", NOWHERE, NONE)).await;
    accepts(&mut tx, &ticket("b", "needs_review", HERE, NEW)).await;
    for (state, location, place) in [
        ("invented", HERE, NONE),
        ("needs_review", HERE, NONE),
        ("ready", HERE, NONE),
        ("working", "91.0, 1.0, 'exif'", NONE),
        ("working", "1.0, NULL, 'exif'", NONE),
        ("working", "1.0, 1.0, NULL", NONE),
        // Only the mapper can say that a business changed.
        (
            "needs_review",
            HERE,
            "'renamed', 'app', 'node', 1, NULL, NULL",
        ),
        (
            "needs_review",
            HERE,
            "'renamed', NULL, 'node', 1, NULL, NULL",
        ),
        // Every answer but "new" needs an object, and "new" needs a position instead.
        (
            "needs_review",
            HERE,
            "'taken_over', 'user', NULL, NULL, NULL, NULL",
        ),
        (
            "needs_review",
            HERE,
            "'new', 'user', NULL, NULL, NULL, NULL",
        ),
        ("needs_review", HERE, "'new', 'user', 'node', 1, 1.0, 1.0"),
        ("needs_review", HERE, "'same', 'user', 'node', 1, 1.0, 1.0"),
        (
            "needs_review",
            HERE,
            "'same', 'user', 'node', 0, NULL, NULL",
        ),
    ] {
        rejects(&mut tx, &ticket("c", state, location, place), "CHECK").await;
    }
}

#[tokio::test]
async fn tickets_cannot_share_each_others_records() {
    let (_dir, store) = common::store().await;
    let mut tx = seeded(&store).await;
    for column in ["current_search_id = 's1'", "current_snapshot_id = 'n1'"] {
        accepts(
            &mut tx,
            &format!("UPDATE tickets SET {column} WHERE id = 't1'"),
        )
        .await;
        let other = format!("UPDATE tickets SET {column} WHERE id = 't2'");
        rejects(&mut tx, &other, "FOREIGN KEY").await;
    }
    for sql in [
        "INSERT INTO edits VALUES ('e2', 't2', 'n1', 1, 'open', 1, 1)",
        "INSERT INTO approvals (id, ticket_id, edit_id, payload_json, approved_at)
         VALUES ('a2', 't2', 'e1', '{}', 1)",
        "DELETE FROM walks",
    ] {
        rejects(&mut tx, sql, "FOREIGN KEY").await;
    }
}

#[tokio::test]
async fn only_one_edit_job_and_approval_can_be_live() {
    let (_dir, store) = common::store().await;
    let mut tx = seeded(&store).await;
    let edit = |id: &str, status: &str| {
        format!("INSERT INTO edits VALUES ('{id}', 't1', 'n1', 1, '{status}', 1, 1)")
    };
    accepts(&mut tx, &edit("e2", "superseded")).await;
    rejects(&mut tx, &edit("e3", "open"), "UNIQUE").await;
    rejects(&mut tx, &edit("e3", "approved"), "UNIQUE").await;

    let job = |id: &str, status: &str| {
        format!(
            "INSERT INTO jobs (id, ticket_id, kind, generation, input_json, status, run_after,
                 created_at) VALUES ('{id}', 't1', 'read_photos', 1, '{{}}', '{status}', 1, 1)"
        )
    };
    accepts(&mut tx, &job("j1", "cancelled")).await;
    accepts(&mut tx, &job("j2", "queued")).await;
    rejects(&mut tx, &job("j3", "running"), "UNIQUE").await;

    let approval = |id: &str| {
        format!(
            "INSERT INTO approvals (id, ticket_id, edit_id, payload_json, approved_at)
             VALUES ('{id}', 't1', 'e1', '{{}}', 1)"
        )
    };
    accepts(&mut tx, &approval("a1")).await;
    rejects(&mut tx, &approval("a2"), "UNIQUE").await;
    let change = "UPDATE approvals SET payload_json = '[]' WHERE id = 'a1'";
    rejects(&mut tx, change, "approvals are immutable").await;
    accepts(
        &mut tx,
        "UPDATE approvals SET withdrawn_at = 2 WHERE id = 'a1'",
    )
    .await;
    accepts(&mut tx, &approval("a2")).await;
    rejects(
        &mut tx,
        "DELETE FROM tickets WHERE id = 't1'",
        "FOREIGN KEY",
    )
    .await;
}

#[tokio::test]
async fn an_accepted_change_must_change_something() {
    let (_dir, store) = common::store().await;
    let mut tx = seeded(&store).await;
    // Columns: action, optional, old value, final value, decision, decided by.
    let change = |id: &str, rest: &str| {
        format!(
            "INSERT INTO changes (id, edit_id, tag_key, source, fact_id, action, optional,
                 old_value, final_value, decision, decided_by)
             VALUES ('{id}', 'e1', 'key-{id}', 'fact', 'f1', {rest})"
        )
    };
    // OSM counts characters, not bytes.
    let longest = "é".repeat(255);
    for (id, rest) in [
        ("1", "'set', 0, NULL, '+31', 'accepted', 'app'".to_owned()),
        ("2", format!("'set', 0, NULL, '{longest}', 'pending', NULL")),
        ("3", "'remove', 0, 'A', NULL, 'accepted', 'app'".to_owned()),
        ("4", "'set', 1, NULL, 'wlan', 'rejected', 'app'".to_owned()),
        ("5", "'set', 1, NULL, 'wlan', 'accepted', 'user'".to_owned()),
    ] {
        accepts(&mut tx, &change(id, &rest)).await;
    }
    for rest in [
        "'set', 0, 'A', 'A', 'accepted', 'app'".to_owned(),
        "'set', 0, 'A', NULL, 'accepted', 'app'".to_owned(),
        "'set', 0, 'A', '', 'pending', NULL".to_owned(),
        format!("'set', 0, 'A', '{longest}é', 'pending', NULL"),
        "'set', 0, 'A', 'B', 'accepted', NULL".to_owned(),
        "'remove', 0, NULL, NULL, 'accepted', 'app'".to_owned(),
        "'remove', 0, 'A', 'B', 'accepted', 'app'".to_owned(),
        // The app never adds an extra by itself.
        "'set', 1, NULL, 'wlan', 'accepted', 'app'".to_owned(),
    ] {
        rejects(&mut tx, &change("6", &rest), "CHECK").await;
    }
}

#[tokio::test]
async fn deleting_a_ticket_removes_everything_about_it() {
    let (_dir, store) = common::store().await;
    let mut tx = seeded(&store).await;
    accepts(&mut tx, "DELETE FROM tickets WHERE id = 't1'").await;
    accepts(&mut tx, "DELETE FROM photos WHERE id = 'p1'").await;
    for table in ["searches", "osm_snapshots", "edits", "readings", "facts"] {
        let count: i64 = sqlx::query_scalar(AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert_eq!(count, 0, "{table}");
    }
}

#[tokio::test]
async fn readings_of_the_last_day_count_after_the_update() {
    let (_dir, store) = common::store().await;
    common::sign_in(&store, "anna", 42, "Anna", "hers").await;
    let mut tx = store.write().await.unwrap();
    let now = pinhole::app::now();
    let photo = |n: i64| {
        format!(
            "INSERT INTO photos (id, sha256, mime_type, byte_size, width, height, imported_at)
             VALUES ('p{n}', printf('%064d', {n}), 'image/jpeg', 1, 1, 1, 1)"
        )
    };
    let reading = |id: &str, photo: i64, hours: i64| {
        format!(
            "INSERT INTO readings (id, photo_id, status, model, prompt_version, schema_version,
                 sent_sha256, sent_width, sent_height, started_at)
             VALUES ('{id}', 'p{photo}', 'succeeded', 'm', 1, 1, 'x', 1, 1, {})",
            now - hours * 60 * 60 * 1000
        )
    };
    for sql in [
        "DROP TABLE ai_uses",
        "INSERT INTO walks (id, created_at, user_id) VALUES ('w', 1, 'me'), ('hers', 1, 'anna')",
        &photo(1),
        &photo(2),
        &ticket("t1", "working", HERE, NONE),
        &ticket("t2", "working", HERE, NONE),
        &ticket("t3", "working", HERE, NONE),
        // She has the first photo as well, but added it later.
        "UPDATE tickets SET walk_id = 'hers', created_at = 2 WHERE id IN ('t2', 't3')",
        "INSERT INTO ticket_photos VALUES ('t1', 'p1', 0), ('t2', 'p1', 0), ('t3', 'p2', 0)",
        &reading("r1", 1, 1),
        &reading("r2", 2, 2),
        &reading("old", 2, 25),
        include_str!("../migrations/20261228132154_record_ai_use.sql"),
    ] {
        // Unlike a prepared statement, this can be several.
        sqlx::raw_sql(AssertSqlSafe(sql.to_owned()))
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    let uses: Vec<(i64, String, i64)> =
        sqlx::query_as("SELECT osm_id, kind, at FROM ai_uses ORDER BY osm_id")
            .fetch_all(&mut *tx)
            .await
            .unwrap();
    let hours = |n: i64| now - n * 60 * 60 * 1000;
    let kind = || "read_photo".to_owned();
    assert_eq!(uses, [(7, kind(), hours(1)), (42, kind(), hours(2))]);
}
