//! What is on its way to OpenStreetMap, and what has arrived.

use osm_companion_api::{Location, ObjectId, PlaceAnswer};
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

use super::from_json;
use crate::osm::Uploaded;

/// What the mapper approved for one ticket. It never changes afterwards.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Payload {
    pub format: u32,
    pub answer: PlaceAnswer,
    /// None for a new place.
    pub object: Option<ObjectId>,
    /// The object's version that the mapper saw.
    pub version: Option<i64>,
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
    pub payload: Payload,
}

async fn approved(db: &mut SqliteConnection, sql: &str, id: &str) -> sqlx::Result<Vec<Approved>> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_all(db)
        .await?;
    let approved = |(approval_id, ticket_id, payload): (String, String, String)| {
        Ok(Approved {
            approval_id,
            ticket_id,
            payload: from_json(&payload)?,
        })
    };
    rows.into_iter().map(approved).collect()
}

/// Everything in a walk that is done but not sent.
pub async fn ready(db: &mut SqliteConnection, walk_id: &str) -> sqlx::Result<Vec<Approved>> {
    approved(
        db,
        "SELECT a.id, t.id, a.payload_json
         FROM tickets t JOIN approvals a ON a.ticket_id = t.id AND a.withdrawn_at IS NULL
         WHERE t.walk_id = ?1 AND t.state = 'ready' ORDER BY a.approved_at, a.id",
        walk_id,
    )
    .await
}

/// What a changeset contains.
pub async fn of_changeset(db: &mut SqliteConnection, id: &str) -> sqlx::Result<Vec<Approved>> {
    approved(
        db,
        "SELECT a.id, a.ticket_id, a.payload_json
         FROM sends s JOIN approvals a ON a.id = s.approval_id
         WHERE s.changeset_id = ?1 ORDER BY a.approved_at, a.id",
        id,
    )
    .await
}

pub async fn add_changeset(
    db: &mut SqliteConnection,
    id: &str,
    walk_id: &str,
    comment: &str,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO changesets (id, walk_id, status, comment, created_at)
         VALUES (?1, ?2, 'open', ?3, ?4)",
    )
    .bind(id)
    .bind(walk_id)
    .bind(comment)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

/// Remembers what is about to be uploaded, and into which of OpenStreetMap's changesets.
pub async fn start_upload(
    db: &mut SqliteConnection,
    id: &str,
    osm_id: i64,
    approval_ids: &[String],
) -> sqlx::Result<()> {
    sqlx::query("UPDATE changesets SET osm_id = ?2, status = 'uploading' WHERE id = ?1")
        .bind(id)
        .bind(osm_id)
        .execute(&mut *db)
        .await?;
    for approval_id in approval_ids {
        sqlx::query("INSERT INTO sends (changeset_id, approval_id) VALUES (?1, ?2)")
            .bind(id)
            .bind(approval_id)
            .execute(&mut *db)
            .await?;
    }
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

pub async fn unfinished(db: &mut SqliteConnection, walk_id: &str) -> sqlx::Result<Vec<Unfinished>> {
    sqlx::query_as(
        "SELECT id, osm_id FROM changesets
         WHERE walk_id = ?1 AND status IN ('open', 'uploading') ORDER BY created_at, id",
    )
    .bind(walk_id)
    .fetch_all(db)
    .await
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
