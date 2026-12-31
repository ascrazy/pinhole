//! The database must refuse impossible data even if the code has a bug.
#![allow(clippy::unwrap_used)]

mod common;

use pinhole::store::Tx;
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

const PHONE: &str = "INSERT INTO devices (id, android_hash, token_sha256, activated_at)
                     VALUES (1, printf('%064d', 1), 't', 1)";

#[tokio::test]
async fn each_phone_is_there_once_and_spends_no_less_than_nothing() {
    let (_dir, store) = common::store().await;
    let mut tx = store.write().await.unwrap();
    accepts(&mut tx, PHONE).await;
    rejects(&mut tx, &PHONE.replace("(1, ", "(2, "), "UNIQUE").await;
    let other = |id: i64, hash: &str, token: &str| {
        format!(
            "INSERT INTO devices (id, android_hash, token_sha256, activated_at)
             VALUES ({id}, {hash}, {token}, 1)"
        )
    };
    let hash = "printf('%064d', 2)";
    rejects(&mut tx, &other(2, hash, "'t'"), "UNIQUE").await;
    rejects(&mut tx, &other(2, "'short'", "'u'"), "CHECK").await;
    // Several can be turned off.
    accepts(&mut tx, &other(2, hash, "NULL")).await;
    accepts(&mut tx, &other(3, "printf('%064d', 3)", "NULL")).await;
    for column in ["spent", "extra"] {
        let sql = format!("UPDATE devices SET {column} = -1 WHERE id = 1");
        rejects(&mut tx, &sql, "CHECK").await;
    }
}

#[tokio::test]
async fn what_a_phone_asked_goes_with_it() {
    let (_dir, store) = common::store().await;
    let mut tx = store.write().await.unwrap();
    accepts(&mut tx, PHONE).await;
    let id = "'0193f0c2-0000-7000-8000-0000000000aa'";
    for (sql, orphan) in [
        (
            "INSERT INTO ai_reservations (device_id, amount, at) VALUES (1, 5, 1)".to_owned(),
            "ai_reservations (device_id, amount, at) VALUES (9, 5, 1)",
        ),
        (
            format!(
                "INSERT INTO ai_questions (device_id, id, answer_json, asked_at) VALUES (1, {id}, '{{}}', 1)"
            ),
            "ai_questions (device_id, id, answer_json, asked_at)
             VALUES (9, '0193f0c2-0000-7000-8000-0000000000aa', '{}', 1)",
        ),
    ] {
        accepts(&mut tx, &sql).await;
        rejects(&mut tx, &format!("INSERT INTO {orphan}"), "FOREIGN KEY").await;
    }
    let broken = "UPDATE ai_questions SET answer_json = '{'";
    rejects(&mut tx, broken, "CHECK").await;
    accepts(&mut tx, "DELETE FROM devices WHERE id = 1").await;
    for table in ["ai_reservations", "ai_questions"] {
        let count: i64 = sqlx::query_scalar(AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert_eq!(count, 0, "{table}");
    }
}
