//! What would be sent to OpenStreetMap for a ticket, and what the mapper decided about it.

use osm_companion_api::{Action, Change, Decision};
use sqlx::{FromRow, SqliteConnection};

use super::{Text, from_json, sending::Payload, to_json};
use crate::app::new_id;

/// The ticket's edit that is open or approved.
pub async fn current(db: &mut SqliteConnection, ticket_id: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(
        "SELECT id FROM edits WHERE ticket_id = ?1 AND status IN ('open', 'approved')",
    )
    .bind(ticket_id)
    .fetch_optional(db)
    .await
}

/// Puts away the ticket's edit, for example because its place changed.
pub async fn supersede(db: &mut SqliteConnection, ticket_id: &str, now: i64) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE edits SET status = 'superseded', updated_at = ?2
         WHERE ticket_id = ?1 AND status IN ('open', 'approved')",
    )
    .bind(ticket_id)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

/// Tickets in review whose edit was made by rules before this version.
pub async fn outdated(db: &mut SqliteConnection, version: i64) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT t.id FROM tickets t
         JOIN edits e ON e.ticket_id = t.id AND e.status = 'open' AND e.rules_version < ?1
         WHERE t.state = 'needs_review'",
    )
    .bind(version)
    .fetch_all(db)
    .await
}

/// Stores a ticket's new edit with its changes, in this order.
pub async fn insert(
    db: &mut SqliteConnection,
    ticket_id: &str,
    snapshot_id: Option<&str>,
    rules_version: i64,
    changes: &[(Change, bool)],
    now: i64,
) -> sqlx::Result<()> {
    let edit_id = new_id();
    sqlx::query(
        "INSERT INTO edits (id, ticket_id, snapshot_id, rules_version, status, created_at,
             updated_at)
         VALUES (?1, ?2, ?3, ?4, 'open', ?5, ?5)",
    )
    .bind(&edit_id)
    .bind(ticket_id)
    .bind(snapshot_id)
    .bind(rules_version)
    .bind(now)
    .execute(&mut *db)
    .await?;
    for (change, by_user) in changes {
        let decided_by = match change.decision {
            Decision::Pending => None,
            _ if *by_user => Some("user"),
            _ => Some("app"),
        };
        sqlx::query(
            "INSERT INTO changes (id, edit_id, tag_key, action, source, fact_id, optional,
                 old_value, suggested_value, final_value, issues_json, decision, decided_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        )
        // Sorts by time, which keeps the order.
        .bind(new_id())
        .bind(&edit_id)
        .bind(&change.key)
        .bind(change.action.as_str())
        .bind(&change.source)
        .bind(&change.fact_id)
        .bind(change.optional)
        .bind(&change.old)
        .bind(&change.suggested)
        .bind(&change.value)
        .bind(to_json(&change.issues)?)
        .bind(change.decision.as_str())
        .bind(decided_by)
        .execute(&mut *db)
        .await?;
    }
    Ok(())
}

#[derive(FromRow)]
struct Row {
    ticket_id: String,
    tag_key: String,
    action: Text<Action>,
    source: String,
    fact_id: Option<String>,
    optional: bool,
    old_value: Option<String>,
    suggested_value: Option<String>,
    final_value: Option<String>,
    issues_json: String,
    decision: Text<Decision>,
    by_user: bool,
}

struct Stored {
    ticket_id: String,
    change: Change,
    by_user: bool,
}

async fn load(db: &mut SqliteConnection, column: &str, id: &str) -> sqlx::Result<Vec<Stored>> {
    let sql = format!(
        "SELECT t.id AS ticket_id, c.tag_key, c.action, c.source, c.fact_id, c.optional,
                c.old_value, c.suggested_value, c.final_value, c.issues_json, c.decision,
                c.decided_by IS 'user' AS by_user
         FROM tickets t
         JOIN edits e ON e.ticket_id = t.id AND e.status IN ('open', 'approved')
         JOIN changes c ON c.edit_id = e.id
         WHERE {column} = ?1 ORDER BY c.id"
    );
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_all(db)
        .await?;
    let stored = |row: Row| {
        Ok(Stored {
            ticket_id: row.ticket_id,
            by_user: row.by_user,
            change: Change {
                key: row.tag_key,
                action: row.action.0,
                old: row.old_value,
                suggested: row.suggested_value,
                value: row.final_value,
                decision: row.decision.0,
                source: row.source,
                fact_id: row.fact_id,
                optional: row.optional,
                issues: from_json(&row.issues_json)?,
                old_hours: None,
                new_hours: None,
            },
        })
    };
    rows.into_iter().map(stored).collect()
}

pub async fn changes_of_walk(
    db: &mut SqliteConnection,
    walk_id: &str,
) -> sqlx::Result<Vec<(String, Change)>> {
    let all = load(db, "t.walk_id", walk_id).await?;
    Ok(all.into_iter().map(|s| (s.ticket_id, s.change)).collect())
}

/// With whether the mapper decided, and not the app.
pub async fn changes_of_ticket(
    db: &mut SqliteConnection,
    ticket_id: &str,
) -> sqlx::Result<Vec<(Change, bool)>> {
    let all = load(db, "t.id", ticket_id).await?;
    Ok(all.into_iter().map(|s| (s.change, s.by_user)).collect())
}

/// Stores the mapper's decision about one change.
pub async fn decide(
    db: &mut SqliteConnection,
    edit_id: &str,
    key: &str,
    decision: Decision,
    value: Option<&str>,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE changes SET decision = ?3, final_value = ?4,
             decided_by = iif(?3 = 'pending', NULL, 'user')
         WHERE edit_id = ?1 AND tag_key = ?2",
    )
    .bind(edit_id)
    .bind(key)
    .bind(decision.as_str())
    .bind(value)
    .execute(&mut *db)
    .await?;
    sqlx::query("UPDATE edits SET updated_at = ?2 WHERE id = ?1")
        .bind(edit_id)
        .bind(now)
        .execute(db)
        .await?;
    Ok(())
}

/// Freezes the edit as the mapper approved it.
pub async fn approve(
    db: &mut SqliteConnection,
    ticket_id: &str,
    edit_id: &str,
    payload: &Payload,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE edits SET status = 'approved', updated_at = ?2 WHERE id = ?1")
        .bind(edit_id)
        .bind(now)
        .execute(&mut *db)
        .await?;
    sqlx::query(
        "INSERT INTO approvals (id, ticket_id, edit_id, payload_json, approved_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(new_id())
    .bind(ticket_id)
    .bind(edit_id)
    .bind(to_json(payload)?)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

/// Takes back the approval, so that the edit can change again.
pub async fn withdraw(db: &mut SqliteConnection, ticket_id: &str, now: i64) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE approvals SET withdrawn_at = ?2 WHERE ticket_id = ?1 AND withdrawn_at IS NULL",
    )
    .bind(ticket_id)
    .bind(now)
    .execute(&mut *db)
    .await?;
    sqlx::query(
        "UPDATE edits SET status = 'open', updated_at = ?2
         WHERE ticket_id = ?1 AND status = 'approved'",
    )
    .bind(ticket_id)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}
