//! What would be sent to OpenStreetMap for a ticket, and what the mapper decided about it.

use pinhole_api::{Action, Change, Decision};
use sqlx::SqliteConnection;

use super::{Text, from_json, sending::Payload, to_json};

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

/// A ticket's new edit. What it changes is in its approval.
pub async fn insert(
    db: &mut SqliteConnection,
    id: &str,
    ticket_id: &str,
    snapshot_id: Option<&str>,
    rules_version: i64,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO edits (id, ticket_id, snapshot_id, rules_version, status, created_at,
             updated_at)
         VALUES (?1, ?2, ?3, ?4, 'open', ?5, ?5)",
        id,
        ticket_id,
        snapshot_id,
        rules_version,
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

struct Row {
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

/// With whether the mapper decided, and not the app. Edits that were handed over have none.
pub async fn changes_of_ticket(
    db: &mut SqliteConnection,
    ticket_id: &str,
) -> sqlx::Result<Vec<(Change, bool)>> {
    let rows = sqlx::query_as!(
        Row,
        r#"SELECT c.tag_key, c.action AS "action: Text<Action>", c.source, c.fact_id,
                  c.optional AS "optional: bool", c.old_value, c.suggested_value, c.final_value,
                  c.issues_json, c.decision AS "decision: Text<Decision>",
                  c.decided_by IS 'user' AS "by_user: bool"
           FROM edits e JOIN changes c ON c.edit_id = e.id
           WHERE e.ticket_id = ?1 AND e.status IN ('open', 'approved') ORDER BY c.id"#,
        ticket_id
    )
    .fetch_all(db)
    .await?;
    let change = |row: Row| {
        let change = Change {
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
        };
        Ok((change, row.by_user))
    };
    rows.into_iter().map(change).collect()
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
