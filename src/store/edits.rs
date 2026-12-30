//! What would be sent to OpenStreetMap for a ticket, and what the mapper decided about it.

use pinhole_api::{Action, Change, Decision};
use sqlx::SqliteConnection;

use super::{Text, from_json, sending::Payload, to_json};
use crate::app::new_id;

/// The ticket's edit that is open or approved.
pub async fn current(db: &mut SqliteConnection, ticket_id: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar!(
        "SELECT id FROM edits WHERE ticket_id = ?1 AND status IN ('open', 'approved')",
        ticket_id
    )
    .fetch_optional(db)
    .await
}

/// Puts away the ticket's edit, for example because its place changed.
pub async fn supersede(db: &mut SqliteConnection, ticket_id: &str, now: i64) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE edits SET status = 'superseded', updated_at = ?2
         WHERE ticket_id = ?1 AND status IN ('open', 'approved')",
        ticket_id,
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Tickets in review whose edit was made by rules before this version.
pub async fn outdated(db: &mut SqliteConnection, version: i64) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar!(
        "SELECT t.id FROM tickets t
         JOIN edits e ON e.ticket_id = t.id AND e.status = 'open' AND e.rules_version < ?1
         WHERE t.state = 'needs_review'",
        version
    )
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
    sqlx::query!(
        "INSERT INTO edits (id, ticket_id, snapshot_id, rules_version, status, created_at,
             updated_at)
         VALUES (?1, ?2, ?3, ?4, 'open', ?5, ?5)",
        &edit_id,
        ticket_id,
        snapshot_id,
        rules_version,
        now
    )
    .execute(&mut *db)
    .await?;
    for (change, by_user) in changes {
        let decided_by = match change.decision {
            Decision::Pending => None,
            _ if *by_user => Some("user"),
            _ => Some("app"),
        };
        sqlx::query!(
            "INSERT INTO changes (id, edit_id, tag_key, action, source, fact_id, optional,
                 old_value, suggested_value, final_value, issues_json, decision, decided_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            // Sorts by time, which keeps the order.
            new_id(),
            &edit_id,
            &change.key,
            change.action.as_str(),
            &change.source,
            &change.fact_id,
            change.optional,
            &change.old,
            &change.suggested,
            &change.value,
            to_json(&change.issues)?,
            change.decision.as_str(),
            decided_by
        )
        .execute(&mut *db)
        .await?;
    }
    Ok(())
}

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

/// The changes of all tickets for which this column has this value.
macro_rules! changes_where {
    ($column:literal, $value:expr) => {
        sqlx::query_as!(
            Row,
            r#"SELECT t.id AS ticket_id, c.tag_key, c.action AS "action: Text<Action>", c.source,
                      c.fact_id, c.optional AS "optional: bool", c.old_value, c.suggested_value,
                      c.final_value, c.issues_json, c.decision AS "decision: Text<Decision>",
                      c.decided_by IS 'user' AS "by_user: bool"
               FROM tickets t
               JOIN edits e ON e.ticket_id = t.id AND e.status IN ('open', 'approved')
               JOIN changes c ON c.edit_id = e.id
               WHERE "#
                + $column
                + " = ?1 ORDER BY c.id",
            $value
        )
    };
}

fn stored(row: Row) -> sqlx::Result<Stored> {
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
}

pub async fn changes_of_walk(
    db: &mut SqliteConnection,
    walk_id: &str,
) -> sqlx::Result<Vec<(String, Change)>> {
    let rows = changes_where!("t.walk_id", walk_id).fetch_all(db).await?;
    let change = |row| stored(row).map(|s| (s.ticket_id, s.change));
    rows.into_iter().map(change).collect()
}

/// With whether the mapper decided, and not the app.
pub async fn changes_of_ticket(
    db: &mut SqliteConnection,
    ticket_id: &str,
) -> sqlx::Result<Vec<(Change, bool)>> {
    let rows = changes_where!("t.id", ticket_id).fetch_all(db).await?;
    let change = |row| stored(row).map(|s| (s.change, s.by_user));
    rows.into_iter().map(change).collect()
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
    sqlx::query!(
        "UPDATE changes SET decision = ?3, final_value = ?4,
             decided_by = iif(?3 = 'pending', NULL, 'user')
         WHERE edit_id = ?1 AND tag_key = ?2",
        edit_id,
        key,
        decision.as_str(),
        value
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "UPDATE edits SET updated_at = ?2 WHERE id = ?1",
        edit_id,
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Freezes the edit as the mapper approved it.
pub async fn approve(
    db: &mut SqliteConnection,
    id: &str,
    ticket_id: &str,
    edit_id: &str,
    payload: &Payload,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE edits SET status = 'approved', updated_at = ?2 WHERE id = ?1",
        edit_id,
        now
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "INSERT INTO approvals (id, ticket_id, edit_id, payload_json, approved_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        id,
        ticket_id,
        edit_id,
        to_json(payload)?,
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Takes back the approval, so that the edit can change again.
pub async fn withdraw(db: &mut SqliteConnection, ticket_id: &str, now: i64) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE approvals SET withdrawn_at = ?2 WHERE ticket_id = ?1 AND withdrawn_at IS NULL",
        ticket_id,
        now
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "UPDATE edits SET status = 'open', updated_at = ?2
         WHERE ticket_id = ?1 AND status = 'approved'",
        ticket_id,
        now
    )
    .execute(db)
    .await?;
    Ok(())
}
