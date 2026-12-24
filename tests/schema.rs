//! The database must refuse impossible data even if the code has a bug.
#![allow(clippy::unwrap_used)]

mod common;

use osm_companion::store::{Store, Tx};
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

fn ticket(id: &str, state: &str, location: &str, target: &str) -> String {
    format!(
        "INSERT INTO tickets (id, state, lat, lon, location_source, target_type, target_id,
             created_at, updated_at) VALUES ('{id}', '{state}', {location}, {target}, 1, 1)"
    )
}

const HERE: &str = "1.0, 1.0, 'exif'";
const NOWHERE: &str = "NULL, NULL, NULL";
const NODE: &str = "'node', 1";
const NONE: &str = "NULL, NULL";

/// Two tickets, the first with a search, a snapshot, an extraction and a proposal.
async fn seeded(store: &Store) -> Tx {
    let mut tx = store.write().await.unwrap();
    accepts(&mut tx, &ticket("t1", "needs_review", HERE, NODE)).await;
    accepts(&mut tx, &ticket("t2", "matching", HERE, NONE)).await;
    for sql in [
        "INSERT INTO searches (id, ticket_id, lat, lon, radius_m, provider, query_version, fetched_at)
         VALUES ('s1', 't1', 1.0, 1.0, 50, 'overpass', 1, 1)",
        "INSERT INTO osm_snapshots VALUES ('n1', 't1', 'node', 1, 3, '{}', 1)",
        "INSERT INTO extractions (id, ticket_id, snapshot_id, generation, status, model,
             prompt_version, schema_version, observations_json, started_at)
         VALUES ('e1', 't1', 'n1', 1, 'succeeded', 'm', 1, 1, '{}', 1)",
        "INSERT INTO proposals (id, ticket_id, snapshot_id, extraction_id, rules_version, status,
             identity, created_at, updated_at)
         VALUES ('p1', 't1', 'n1', 'e1', 1, 'active', 'ok', 1, 1)",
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
async fn ticket_state_must_match_its_data() {
    let (_dir, store) = common::store().await;
    let mut tx = store.write().await.unwrap();
    accepts(&mut tx, &ticket("a", "needs_location", NOWHERE, NONE)).await;
    for (state, location, target) in [
        ("needs_location", HERE, NONE),
        ("matching", NOWHERE, NONE),
        ("needs_selection", NOWHERE, NONE),
        ("preparing", HERE, NONE),
        ("needs_review", HERE, NONE),
        ("approved", HERE, NONE),
        ("closed", HERE, NONE), // no resolution
        ("invented", HERE, NONE),
        ("matching", "91.0, 1.0, 'exif'", NONE),
        ("matching", "1.0, NULL, 'exif'", NONE),
        ("matching", "1.0, 1.0, NULL", NONE),
        ("preparing", HERE, "'node', NULL"),
        ("preparing", HERE, "'node', 0"),
    ] {
        rejects(&mut tx, &ticket("b", state, location, target), "CHECK").await;
    }
}

#[tokio::test]
async fn tickets_cannot_share_each_others_records() {
    let (_dir, store) = common::store().await;
    let mut tx = seeded(&store).await;
    accepts(
        &mut tx,
        "UPDATE tickets SET current_search_id = 's1' WHERE id = 't1'",
    )
    .await;
    accepts(
        &mut tx,
        "UPDATE tickets SET current_snapshot_id = 'n1' WHERE id = 't1'",
    )
    .await;
    for sql in [
        "UPDATE tickets SET current_search_id = 's1' WHERE id = 't2'",
        "UPDATE tickets SET current_snapshot_id = 'n1' WHERE id = 't2'",
        "INSERT INTO extractions (id, ticket_id, snapshot_id, generation, status, model,
             prompt_version, schema_version, started_at)
         VALUES ('e2', 't2', 'n1', 1, 'running', 'm', 1, 1, 1)",
        "INSERT INTO approvals (id, ticket_id, proposal_id, payload_json, approved_at)
         VALUES ('a2', 't2', 'p1', '{}', 1)",
    ] {
        rejects(&mut tx, sql, "FOREIGN KEY").await;
    }
}

#[tokio::test]
async fn only_one_proposal_job_and_approval_can_be_live() {
    let (_dir, store) = common::store().await;
    let mut tx = seeded(&store).await;
    let proposal = |id: &str, status: &str| {
        format!(
            "INSERT INTO proposals (id, ticket_id, snapshot_id, rules_version, status, identity,
                 created_at, updated_at) VALUES ('{id}', 't1', 'n1', 1, '{status}', 'ok', 1, 1)"
        )
    };
    accepts(&mut tx, &proposal("p2", "superseded")).await;
    rejects(&mut tx, &proposal("p3", "active"), "UNIQUE").await;
    rejects(&mut tx, &proposal("p3", "approved"), "UNIQUE").await;

    let job = |id: &str, status: &str| {
        format!(
            "INSERT INTO jobs (id, ticket_id, kind, generation, input_json, status, run_after,
                 created_at) VALUES ('{id}', 't1', 'extract', 1, '{{}}', '{status}', 1, 1)"
        )
    };
    accepts(&mut tx, &job("j1", "cancelled")).await;
    accepts(&mut tx, &job("j2", "queued")).await;
    rejects(&mut tx, &job("j3", "running"), "UNIQUE").await;

    let approval = |id: &str| {
        format!(
            "INSERT INTO approvals (id, ticket_id, proposal_id, payload_json, approved_at)
             VALUES ('{id}', 't1', 'p1', '{{}}', 1)"
        )
    };
    accepts(&mut tx, &approval("a1")).await;
    rejects(&mut tx, &approval("a2"), "UNIQUE").await;
    let edit = "UPDATE approvals SET payload_json = '[]' WHERE id = 'a1'";
    rejects(&mut tx, edit, "approvals are immutable").await;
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
    let change = |id: &str, old: &str, new: &str, decision: &str, at: &str| {
        format!(
            "INSERT INTO changes (id, proposal_id, tag_key, old_value, final_value, decision,
                 decided_at) VALUES ('{id}', 'p1', 'key-{id}', {old}, {new}, '{decision}', {at})"
        )
    };
    let quoted = |text: String| format!("'{text}'");
    accepts(&mut tx, &change("1", "NULL", "'+31'", "accepted", "1")).await;
    // OSM counts characters, not bytes.
    let longest = quoted("é".repeat(255));
    accepts(&mut tx, &change("2", "NULL", &longest, "pending", "NULL")).await;
    let too_long = quoted("é".repeat(256));
    for sql in [
        change("3", "'A'", "'A'", "accepted", "1"),
        change("3", "'A'", "NULL", "accepted", "1"),
        change("3", "'A'", "''", "pending", "NULL"),
        change("3", "'A'", &too_long, "pending", "NULL"),
        change("3", "'A'", "'B'", "accepted", "NULL"),
    ] {
        rejects(&mut tx, &sql, "CHECK").await;
    }
}

#[tokio::test]
async fn deleting_a_ticket_removes_everything_about_it() {
    let (_dir, store) = common::store().await;
    let mut tx = seeded(&store).await;
    accepts(&mut tx, "DELETE FROM tickets WHERE id = 't1'").await;
    for table in ["searches", "osm_snapshots", "extractions", "proposals"] {
        let count: i64 = sqlx::query_scalar(AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert_eq!(count, 0, "{table}");
    }
}
