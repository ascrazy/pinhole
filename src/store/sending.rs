//! What is on its way to OpenStreetMap, and what has arrived.

use osm_companion_api::{Location, ObjectId, ObjectType, Replaced};
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

use super::{Text, from_json};
use crate::osm::Uploaded;

/// What the mapper approved for one ticket. It never changes afterwards.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Payload {
    pub format: u32,
    /// None for a new place.
    pub object: Option<ObjectId>,
    /// The object's version that the mapper saw.
    pub version: Option<i64>,
    /// The place that a new one replaces, as the mapper saw it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<Replaced>,
    /// Where a new place goes.
    pub location: Option<Location>,
    pub changes: Vec<ApprovedChange>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovedChange {
    pub key: String,
    pub old: Option<String>,
    /// None removes the tag.
    pub new: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Approved {
    pub approval_id: String,
    pub ticket_id: String,
    pub walk_id: String,
    pub payload: Payload,
}

type Row = (String, String, String, String);

fn approved((approval_id, ticket_id, walk_id, payload): Row) -> sqlx::Result<Approved> {
    Ok(Approved {
        approval_id,
        ticket_id,
        walk_id,
        payload: from_json(&payload)?,
    })
}

/// Every ticket that is done but not sent, with its owner, oldest first. Those whose owner has to
/// sign in again are left out, and those of people who are not invited any more.
pub async fn waiting(db: &mut SqliteConnection) -> sqlx::Result<Vec<(String, String)>> {
    sqlx::query_as(
        "SELECT w.user_id, t.id
         FROM tickets t JOIN approvals a ON a.ticket_id = t.id AND a.withdrawn_at IS NULL
         JOIN walks w ON w.id = t.walk_id
         JOIN users u ON u.id = w.user_id AND u.osm_token IS NOT NULL
         JOIN invites i ON i.osm_id = u.osm_id
         WHERE t.state = 'ready' ORDER BY a.approved_at, a.id",
    )
    .fetch_all(db)
    .await
}

/// What to send for a ticket, if it is done and not sent yet.
pub async fn ready(db: &mut SqliteConnection, ticket_id: &str) -> sqlx::Result<Option<Approved>> {
    let row: Option<Row> = sqlx::query_as(
        "SELECT a.id, t.id, t.walk_id, a.payload_json
         FROM tickets t JOIN approvals a ON a.ticket_id = t.id AND a.withdrawn_at IS NULL
         WHERE t.id = ?1 AND t.state = 'ready'",
    )
    .bind(ticket_id)
    .fetch_optional(db)
    .await?;
    row.map(approved).transpose()
}

/// Everything in a walk that is sent or will be.
pub async fn of_walk(db: &mut SqliteConnection, walk_id: &str) -> sqlx::Result<Vec<Approved>> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT a.id, t.id, t.walk_id, a.payload_json
         FROM tickets t JOIN approvals a ON a.ticket_id = t.id AND a.withdrawn_at IS NULL
         WHERE t.walk_id = ?1 AND t.state IN ('ready', 'sent') ORDER BY a.approved_at, a.id",
    )
    .bind(walk_id)
    .fetch_all(db)
    .await?;
    rows.into_iter().map(approved).collect()
}

/// Starts a changeset for an approval. Nothing is uploaded yet.
pub async fn add_changeset(
    db: &mut SqliteConnection,
    id: &str,
    approved: &Approved,
    comment: &str,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO changesets (id, walk_id, status, comment, created_at)
         VALUES (?1, ?2, 'open', ?3, ?4)",
    )
    .bind(id)
    .bind(&approved.walk_id)
    .bind(comment)
    .bind(now)
    .execute(&mut *db)
    .await?;
    sqlx::query("INSERT INTO sends (changeset_id, approval_id) VALUES (?1, ?2)")
        .bind(id)
        .bind(&approved.approval_id)
        .execute(db)
        .await?;
    Ok(())
}

/// Remembers which of OpenStreetMap's changesets the upload goes into.
pub async fn start_upload(db: &mut SqliteConnection, id: &str, osm_id: i64) -> sqlx::Result<()> {
    sqlx::query("UPDATE changesets SET osm_id = ?2, status = 'uploading' WHERE id = ?1")
        .bind(id)
        .bind(osm_id)
        .execute(db)
        .await?;
    Ok(())
}

/// Ends a changeset. With an error, nothing of it is on the map.
pub async fn end_changeset(
    db: &mut SqliteConnection,
    id: &str,
    error: Option<&str>,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE changesets SET status = iif(?2 IS NULL, 'done', 'failed'), error_detail = ?2,
             finished_at = ?3
         WHERE id = ?1",
    )
    .bind(id)
    .bind(error)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

/// A changeset whose end was never recorded, because of a crash or a lost connection.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Unfinished {
    pub id: String,
    /// None if nothing can have been uploaded.
    pub osm_id: Option<i64>,
}

/// The ticket's last upload, if nobody knows yet how it ended.
pub async fn unfinished(
    db: &mut SqliteConnection,
    ticket_id: &str,
) -> sqlx::Result<Option<Unfinished>> {
    sqlx::query_as(
        "SELECT c.id, c.osm_id FROM changesets c
         JOIN sends s ON s.changeset_id = c.id JOIN approvals a ON a.id = s.approval_id
         WHERE a.ticket_id = ?1 AND c.status IN ('open', 'uploading')
         ORDER BY c.created_at DESC, c.id DESC LIMIT 1",
    )
    .bind(ticket_id)
    .fetch_optional(db)
    .await
}

/// Whether one of OpenStreetMap's changesets is from here, as far as this database knows.
pub async fn is_known(db: &mut SqliteConnection, osm_id: i64) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM changesets WHERE osm_id = ?1)")
        .bind(osm_id)
        .fetch_one(db)
        .await
}

/// The objects on the map that were sent, by ticket.
pub async fn objects_of_walk(
    db: &mut SqliteConnection,
    walk_id: &str,
) -> sqlx::Result<Vec<(String, ObjectId)>> {
    let rows: Vec<(String, Text<ObjectType>, i64)> = sqlx::query_as(
        "SELECT t.id, r.osm_type, r.osm_id FROM tickets t
         JOIN approvals a ON a.ticket_id = t.id AND a.withdrawn_at IS NULL
         JOIN results r ON r.approval_id = a.id
         WHERE t.walk_id = ?1 AND r.osm_id IS NOT NULL",
    )
    .bind(walk_id)
    .fetch_all(db)
    .await?;
    let object = |(ticket_id, Text(kind), id)| (ticket_id, ObjectId { kind, id });
    Ok(rows.into_iter().map(object).collect())
}

/// Deletes what the mapper approved before for a ticket that came back.
pub async fn forget(db: &mut SqliteConnection, ticket_id: &str) -> sqlx::Result<()> {
    for sql in [
        "DELETE FROM sends
         WHERE approval_id IN (SELECT id FROM approvals WHERE ticket_id = ?1)",
        "DELETE FROM approvals WHERE ticket_id = ?1",
    ] {
        sqlx::query(sql).bind(ticket_id).execute(&mut *db).await?;
    }
    Ok(())
}

/// Records that an approval is on the map. Without a changeset, it was there already.
pub async fn add_result(
    db: &mut SqliteConnection,
    approval_id: &str,
    changeset_id: Option<&str>,
    object: Option<Uploaded>,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO results (approval_id, changeset_id, osm_type, osm_id, osm_version, sent_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )
    .bind(approval_id)
    .bind(changeset_id)
    .bind(object.map(|object| object.object.kind.as_str()))
    .bind(object.map(|object| object.object.id))
    .bind(object.map(|object| object.version))
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}
