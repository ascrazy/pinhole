//! What is on its way to OpenStreetMap, and what has arrived.

use pinhole_api::{ObjectId, ObjectType};
use pinhole_core::edit::Published;
pub use pinhole_core::edit::{ApprovedChange, Payload};
use sqlx::SqliteConnection;

use super::{Text, from_json, to_json};
use crate::{osm::Uploaded, places::Element};

#[derive(Debug, Clone, PartialEq)]
pub struct Approved {
    pub approval_id: String,
    pub ticket_id: String,
    pub walk_id: String,
    pub payload: Payload,
}

struct Row {
    approval_id: String,
    ticket_id: String,
    walk_id: String,
    payload_json: String,
}

fn approved(row: Row) -> sqlx::Result<Approved> {
    Ok(Approved {
        approval_id: row.approval_id,
        ticket_id: row.ticket_id,
        walk_id: row.walk_id,
        payload: from_json(&row.payload_json)?,
    })
}

/// Every ticket that is done but not sent, with its owner, oldest first. Those whose owner has to
/// sign in again are left out, and those of people who are not invited any more.
pub async fn waiting(db: &mut SqliteConnection) -> sqlx::Result<Vec<(String, String)>> {
    sqlx::query!(
        r#"SELECT w.user_id AS "user_id!", t.id
         FROM tickets t JOIN approvals a ON a.ticket_id = t.id AND a.withdrawn_at IS NULL
         JOIN walks w ON w.id = t.walk_id
         JOIN users u ON u.id = w.user_id AND u.osm_token IS NOT NULL
         JOIN invites i ON i.osm_id = u.osm_id
         WHERE t.state = 'ready' ORDER BY a.approved_at, a.id"#,
    )
    .map(|row| (row.user_id, row.id))
    .fetch_all(db)
    .await
}

/// Every ticket that is done but that the server cannot send, because it has no permission of its owner any more.
pub async fn stranded(db: &mut SqliteConnection) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar!(
        r#"SELECT t.id
         FROM tickets t JOIN approvals a ON a.ticket_id = t.id AND a.withdrawn_at IS NULL
         JOIN walks w ON w.id = t.walk_id JOIN users u ON u.id = w.user_id
         WHERE t.state = 'ready' AND (u.osm_token IS NULL
               OR NOT EXISTS (SELECT 1 FROM invites i WHERE i.osm_id = u.osm_id))
         ORDER BY a.approved_at, a.id"#,
    )
    .fetch_all(db)
    .await
}

/// What to send for a ticket, if it is done and not sent yet.
pub async fn ready(db: &mut SqliteConnection, ticket_id: &str) -> sqlx::Result<Option<Approved>> {
    let row = sqlx::query_as!(
        Row,
        "SELECT a.id AS approval_id, t.id AS ticket_id, t.walk_id, a.payload_json
         FROM tickets t JOIN approvals a ON a.ticket_id = t.id AND a.withdrawn_at IS NULL
         WHERE t.id = ?1 AND t.state = 'ready'",
        ticket_id
    )
    .fetch_optional(db)
    .await?;
    row.map(approved).transpose()
}

/// How an edit gets on that a phone handed over.
#[derive(Debug, Clone, PartialEq)]
pub struct Progress {
    pub is_withdrawn: bool,
    pub is_sent: bool,
    /// The object on the map, if it is known.
    pub object: Option<ObjectId>,
    /// OpenStreetMap's number for the edit.
    pub changeset: Option<i64>,
    /// Why it is back or not sent yet.
    pub problem: Option<String>,
    /// The place as it was on the map at the end.
    pub now: Option<Element>,
}

/// None if nobody has handed over anything with this ID.
pub async fn progress(
    db: &mut SqliteConnection,
    approval_id: &str,
) -> sqlx::Result<Option<Progress>> {
    let row = sqlx::query!(
        r#"SELECT a.withdrawn_at, r.approval_id AS "sent?",
                  r.osm_type AS "osm_type?: Text<ObjectType>", r.osm_id AS "osm_id?",
                  c.osm_id AS "changeset?",
                  e.why AS "why?", e.object_json AS "object_json?", t.send_problem
           FROM approvals a JOIN tickets t ON t.id = a.ticket_id
           LEFT JOIN results r ON r.approval_id = a.id
           LEFT JOIN changesets c ON c.id = r.changeset_id
           LEFT JOIN approval_ends e ON e.approval_id = a.id
           WHERE a.id = ?1"#,
        approval_id
    )
    .fetch_optional(db)
    .await?;
    row.map(|row| {
        Ok(Progress {
            is_withdrawn: row.withdrawn_at.is_some(),
            is_sent: row.sent.is_some(),
            object: row
                .osm_type
                .zip(row.osm_id)
                .map(|(Text(kind), id)| ObjectId { kind, id }),
            changeset: row.changeset,
            problem: row.why.or(row.send_problem),
            now: row.object_json.as_deref().map(from_json).transpose()?,
        })
    })
    .transpose()
}

/// Writes down how a ticket's approval ends, for whoever handed it over. Without `why`, it was sent.
pub async fn end(
    db: &mut SqliteConnection,
    ticket_id: &str,
    why: Option<&str>,
    now_there: Option<&Element>,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO approval_ends (approval_id, why, object_json, ended_at)
         SELECT id, ?2, ?3, ?4 FROM approvals WHERE ticket_id = ?1 AND withdrawn_at IS NULL
         ON CONFLICT DO NOTHING",
        ticket_id,
        why,
        now_there.map(to_json).transpose()?,
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

/// The approval of a ticket that counts, if there is one.
pub async fn current(db: &mut SqliteConnection, ticket_id: &str) -> sqlx::Result<Option<Approved>> {
    let row = sqlx::query_as!(
        Row,
        "SELECT a.id AS approval_id, t.id AS ticket_id, t.walk_id, a.payload_json
         FROM tickets t JOIN approvals a ON a.ticket_id = t.id AND a.withdrawn_at IS NULL
         WHERE t.id = ?1",
        ticket_id
    )
    .fetch_optional(db)
    .await?;
    row.map(approved).transpose()
}

/// Starts a changeset for an approval. Nothing is uploaded yet.
pub async fn add_changeset(
    db: &mut SqliteConnection,
    id: &str,
    approved: &Approved,
    comment: &str,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO changesets (id, walk_id, status, comment, created_at)
         VALUES (?1, ?2, 'open', ?3, ?4)",
        id,
        &approved.walk_id,
        comment,
        now
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "INSERT INTO sends (changeset_id, approval_id) VALUES (?1, ?2)",
        id,
        &approved.approval_id
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Remembers which of OpenStreetMap's changesets the upload goes into.
pub async fn start_upload(db: &mut SqliteConnection, id: &str, osm_id: i64) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE changesets SET osm_id = ?2, status = 'uploading' WHERE id = ?1",
        id,
        osm_id
    )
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
    sqlx::query!(
        "UPDATE changesets SET status = iif(?2 IS NULL, 'done', 'failed'), error_detail = ?2,
             finished_at = ?3
         WHERE id = ?1",
        id,
        error,
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

/// A changeset whose end was never recorded, because of a crash or a lost connection.
#[derive(Debug, Clone)]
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
    sqlx::query_as!(
        Unfinished,
        "SELECT c.id, c.osm_id FROM changesets c
         JOIN sends s ON s.changeset_id = c.id JOIN approvals a ON a.id = s.approval_id
         WHERE a.ticket_id = ?1 AND c.status IN ('open', 'uploading')
         ORDER BY c.created_at DESC, c.id DESC LIMIT 1",
        ticket_id
    )
    .fetch_optional(db)
    .await
}

/// Whether one of OpenStreetMap's changesets is from here, as far as this database knows.
pub async fn is_known(db: &mut SqliteConnection, osm_id: i64) -> sqlx::Result<bool> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM changesets WHERE osm_id = ?1) AS "known: bool""#,
        osm_id
    )
    .fetch_one(db)
    .await
}

/// All edits on OpenStreetMap that the server has sent for someone, and the tickets that they are from.
pub async fn published(db: &mut SqliteConnection, user_id: &str) -> sqlx::Result<Vec<Published>> {
    sqlx::query!(
        r#"SELECT c.osm_id AS "osm_id!", a.ticket_id
         FROM walks w
         JOIN changesets c ON c.walk_id = w.id AND c.osm_id IS NOT NULL
         JOIN results r ON r.changeset_id = c.id
         JOIN approvals a ON a.id = r.approval_id
         WHERE w.user_id = ?1 ORDER BY c.osm_id"#,
        user_id
    )
    .map(|row| Published {
        changeset: row.osm_id,
        ticket_id: row.ticket_id,
    })
    .fetch_all(db)
    .await
}

/// The objects on the map that were sent, by ticket.
pub async fn objects_of_walk(
    db: &mut SqliteConnection,
    walk_id: &str,
) -> sqlx::Result<Vec<(String, ObjectId)>> {
    sqlx::query!(
        r#"SELECT t.id, r.osm_type AS "kind!: Text<ObjectType>", r.osm_id AS "osm_id!"
         FROM tickets t
         JOIN approvals a ON a.ticket_id = t.id AND a.withdrawn_at IS NULL
         JOIN results r ON r.approval_id = a.id
         WHERE t.walk_id = ?1 AND r.osm_id IS NOT NULL"#,
        walk_id
    )
    .map(|row| {
        let Text(kind) = row.kind;
        let id = row.osm_id;
        (row.id, ObjectId { kind, id })
    })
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
    sqlx::query!(
        "INSERT INTO results (approval_id, changeset_id, osm_type, osm_id, osm_version, sent_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        approval_id,
        changeset_id,
        object.map(|object| object.object.kind.as_str()),
        object.map(|object| object.object.id),
        object.map(|object| object.version),
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Why the last edit of a ticket came back, and how its place is on the map, if it has no newer one.
pub async fn unseen(
    db: &mut SqliteConnection,
    ticket_id: &str,
) -> sqlx::Result<Option<(String, Option<Element>)>> {
    let row = sqlx::query!(
        r#"SELECT n.why AS "why!", n.object_json FROM edits e
           JOIN approvals a ON a.edit_id = e.id AND a.withdrawn_at IS NOT NULL
           JOIN approval_ends n ON n.approval_id = a.id
           WHERE e.ticket_id = ?1 AND e.status = 'open' AND n.why IN ('changed', 'in_use')
           ORDER BY a.approved_at DESC, a.id DESC LIMIT 1"#,
        ticket_id
    )
    .fetch_optional(db)
    .await?;
    row.map(|row| {
        let now_there = row.object_json.as_deref().map(from_json).transpose()?;
        Ok((row.why, now_there))
    })
    .transpose()
}
