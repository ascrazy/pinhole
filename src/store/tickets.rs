//! Tickets, their jobs and their history.

use serde::Serialize;
use serde_json::Value;
use sqlx::{FromRow, SqliteConnection};

use crate::domain::{
    text_enum,
    ticket::{Facts, JobKind, JobStatus, Resolution, State},
};

text_enum!(LocationSource {
    Exif = "exif",
    User = "user",
});

text_enum!(OsmType {
    Node = "node",
    Way = "way",
    Relation = "relation",
});

text_enum!(Actor {
    User = "user",
    Worker = "worker",
});

#[derive(Debug, Clone, PartialEq, FromRow)]
pub struct Ticket {
    pub id: String,
    pub state: State,
    pub resolution: Option<Resolution>,
    pub generation: i64,
    pub revision: i64,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub location_source: Option<LocationSource>,
    pub target_type: Option<OsmType>,
    pub target_id: Option<i64>,
    pub current_search_id: Option<String>,
    pub current_snapshot_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub closed_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, FromRow)]
pub struct Job {
    pub kind: JobKind,
    pub status: JobStatus,
    pub attempts: i64,
    pub run_after: i64,
    pub error_code: Option<String>,
}

#[derive(Debug, Clone, FromRow)]
pub struct Event {
    pub id: i64,
    pub at: i64,
    pub actor: Actor,
    pub kind: String,
    pub detail_json: String,
}

/// One line of the inbox or the history.
#[derive(Debug, Clone, FromRow)]
pub struct Summary {
    pub id: String,
    pub state: State,
    pub resolution: Option<Resolution>,
    pub revision: i64,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub created_at: i64,
    pub updated_at: i64,
    pub photo_id: Option<String>,
    pub job_status: Option<JobStatus>,
    pub job_attempts: Option<i64>,
    pub job_error_code: Option<String>,
    pub job_run_after: Option<i64>,
}

pub async fn get(db: &mut SqliteConnection, id: &str) -> sqlx::Result<Option<Ticket>> {
    sqlx::query_as(
        "SELECT id, state, resolution, generation, revision, lat, lon, location_source,
                target_type, target_id, current_search_id, current_snapshot_id, created_at,
                updated_at, closed_at
         FROM tickets WHERE id = ?1",
    )
    .bind(id)
    .fetch_optional(db)
    .await
}

pub async fn insert(
    db: &mut SqliteConnection,
    ticket: &Ticket,
    photo_id: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO tickets (id, state, generation, revision, lat, lon, location_source,
             created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )
    .bind(&ticket.id)
    .bind(ticket.state)
    .bind(ticket.generation)
    .bind(ticket.revision)
    .bind(ticket.lat)
    .bind(ticket.lon)
    .bind(ticket.location_source)
    .bind(ticket.created_at)
    .bind(ticket.updated_at)
    .execute(&mut *db)
    .await?;
    sqlx::query("INSERT INTO ticket_photos (ticket_id, photo_id) VALUES (?1, ?2)")
        .bind(&ticket.id)
        .bind(photo_id)
        .execute(db)
        .await?;
    Ok(())
}

/// Stores every field that can change.
pub async fn update(db: &mut SqliteConnection, ticket: &Ticket) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE tickets SET state = ?2, resolution = ?3, generation = ?4, revision = ?5, lat = ?6,
             lon = ?7, location_source = ?8, target_type = ?9, target_id = ?10,
             current_search_id = ?11, current_snapshot_id = ?12, updated_at = ?13, closed_at = ?14
         WHERE id = ?1",
    )
    .bind(&ticket.id)
    .bind(ticket.state)
    .bind(ticket.resolution)
    .bind(ticket.generation)
    .bind(ticket.revision)
    .bind(ticket.lat)
    .bind(ticket.lon)
    .bind(ticket.location_source)
    .bind(ticket.target_type)
    .bind(ticket.target_id)
    .bind(&ticket.current_search_id)
    .bind(&ticket.current_snapshot_id)
    .bind(ticket.updated_at)
    .bind(ticket.closed_at)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn delete(db: &mut SqliteConnection, id: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM tickets WHERE id = ?1")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn latest_job(db: &mut SqliteConnection, ticket_id: &str) -> sqlx::Result<Option<Job>> {
    sqlx::query_as(
        "SELECT kind, status, attempts, run_after, error_code FROM jobs
         WHERE ticket_id = ?1 ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .bind(ticket_id)
    .fetch_optional(db)
    .await
}

/// Collects what the workflow rules need to know.
pub async fn facts(
    db: &mut SqliteConnection,
    ticket: &Ticket,
    latest_job: Option<&Job>,
) -> sqlx::Result<Facts> {
    let (has_active_proposal, has_live_approval): (bool, bool) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM proposals WHERE ticket_id = ?1 AND status = 'active'),
                EXISTS (SELECT 1 FROM approvals WHERE ticket_id = ?1 AND withdrawn_at IS NULL)",
    )
    .bind(&ticket.id)
    .fetch_one(db)
    .await?;
    Ok(Facts {
        state: ticket.state,
        has_location: ticket.lat.is_some(),
        has_search: ticket.current_search_id.is_some(),
        has_target: ticket.target_id.is_some(),
        has_snapshot: ticket.current_snapshot_id.is_some(),
        has_active_proposal,
        has_live_approval,
        failed_job: latest_job
            .filter(|job| job.status == JobStatus::Failed)
            .map(|job| job.kind),
    })
}

/// Any approval, including a withdrawn one.
pub async fn has_approvals(db: &mut SqliteConnection, ticket_id: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM approvals WHERE ticket_id = ?1)")
        .bind(ticket_id)
        .fetch_one(db)
        .await
}

pub async fn cancel_live_jobs(
    db: &mut SqliteConnection,
    ticket_id: &str,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE jobs SET status = 'cancelled', finished_at = ?2
         WHERE ticket_id = ?1 AND status IN ('queued', 'running')",
    )
    .bind(ticket_id)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn enqueue(
    db: &mut SqliteConnection,
    id: &str,
    ticket: &Ticket,
    kind: JobKind,
    input: &Value,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO jobs (id, ticket_id, kind, generation, input_json, status, run_after, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 'queued', ?6, ?6)",
    )
    .bind(id)
    .bind(&ticket.id)
    .bind(kind)
    .bind(ticket.generation)
    .bind(input.to_string())
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn supersede_proposal(
    db: &mut SqliteConnection,
    ticket_id: &str,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE proposals SET status = 'superseded', updated_at = ?2
         WHERE ticket_id = ?1 AND status = 'active'",
    )
    .bind(ticket_id)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn add_event(
    db: &mut SqliteConnection,
    ticket_id: &str,
    actor: Actor,
    kind: &str,
    detail: &Value,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO ticket_events (ticket_id, at, actor, kind, detail_json)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(ticket_id)
    .bind(now)
    .bind(actor)
    .bind(kind)
    .bind(detail.to_string())
    .execute(db)
    .await?;
    Ok(())
}

pub async fn events(db: &mut SqliteConnection, ticket_id: &str) -> sqlx::Result<Vec<Event>> {
    sqlx::query_as(
        "SELECT id, at, actor, kind, detail_json FROM ticket_events
         WHERE ticket_id = ?1 ORDER BY id",
    )
    .bind(ticket_id)
    .fetch_all(db)
    .await
}

/// The most recently updated ticket that uses a photo.
pub async fn latest_with_photo(
    db: &mut SqliteConnection,
    photo_id: &str,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(
        "SELECT t.id FROM ticket_photos tp JOIN tickets t ON t.id = tp.ticket_id
         WHERE tp.photo_id = ?1 ORDER BY t.updated_at DESC, t.id DESC LIMIT 1",
    )
    .bind(photo_id)
    .fetch_optional(db)
    .await
}

/// Newest first. `after` is the creation time and ID of the last ticket already seen.
pub async fn list(
    db: &mut SqliteConnection,
    states: &[State],
    after: Option<(i64, &str)>,
    limit: i64,
) -> sqlx::Result<Vec<Summary>> {
    let states = serde_json::json!(states).to_string();
    sqlx::query_as(
        "SELECT t.id, t.state, t.resolution, t.revision, t.lat, t.lon, t.created_at, t.updated_at,
                (SELECT photo_id FROM ticket_photos
                 WHERE ticket_id = t.id ORDER BY position LIMIT 1) AS photo_id,
                j.status AS job_status, j.attempts AS job_attempts,
                j.error_code AS job_error_code, j.run_after AS job_run_after
         FROM tickets t
         LEFT JOIN jobs j ON j.id = (SELECT id FROM jobs WHERE ticket_id = t.id
                                     ORDER BY created_at DESC, id DESC LIMIT 1)
         WHERE t.state IN (SELECT value FROM json_each(?1))
           AND (?2 IS NULL OR (t.created_at, t.id) < (?2, ?3))
         ORDER BY t.created_at DESC, t.id DESC LIMIT ?4",
    )
    .bind(states)
    .bind(after.map(|(created_at, _)| created_at))
    .bind(after.map(|(_, id)| id))
    .bind(limit)
    .fetch_all(db)
    .await
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct QueueStatus {
    pub queued: i64,
    pub running: i64,
    #[serde(skip)]
    pub oldest_due_at: Option<i64>,
}

pub async fn queue_status(db: &mut SqliteConnection) -> sqlx::Result<QueueStatus> {
    sqlx::query_as(
        "SELECT count(*) FILTER (WHERE status = 'queued') AS queued,
                count(*) FILTER (WHERE status = 'running') AS running,
                min(run_after) FILTER (WHERE status = 'queued') AS oldest_due_at
         FROM jobs WHERE status IN ('queued', 'running')",
    )
    .fetch_one(db)
    .await
}
