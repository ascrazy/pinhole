//! The queue of work on tickets. A ticket has at most one job that is queued or running.

use pinhole_api::{AskForWork, ReadingState, text_enum};
use serde::Serialize;
use serde_json::Value;
use sqlx::SqliteConnection;

use crate::gateway::AI_LIMIT;

text_enum!(JobKind {
    /// Read the ticket's photos with the vision model.
    ReadPhotos = "read_photos",
    FindPlace = "find_place",
    FetchObject = "fetch_object",
});

pub async fn enqueue(
    db: &mut SqliteConnection,
    id: &str,
    ticket_id: &str,
    kind: JobKind,
    input: &Value,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO jobs (id, ticket_id, kind, generation, input_json, status, run_after,
             created_at)
         SELECT ?1, id, ?3, generation, ?4, 'queued', ?5, ?5 FROM tickets WHERE id = ?2",
        id,
        ticket_id,
        kind,
        input.to_string(),
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Ends a job. False if its result no longer matters: it was cancelled, or the ticket moved on.
pub async fn succeed(db: &mut SqliteConnection, id: &str, now: i64) -> sqlx::Result<bool> {
    let done = sqlx::query!(
        "UPDATE jobs SET status = 'succeeded', finished_at = ?2, error_code = NULL,
             error_detail = NULL
         WHERE id = ?1 AND status IN ('queued', 'running')
           AND generation = (SELECT generation FROM tickets WHERE id = jobs.ticket_id)",
        id,
        now
    )
    .execute(db)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// The kind of a ticket's latest job, if that job failed.
pub async fn failed_kind(
    db: &mut SqliteConnection,
    ticket_id: &str,
) -> sqlx::Result<Option<JobKind>> {
    let latest = sqlx::query!(
        r#"SELECT kind AS "kind: JobKind", status FROM jobs WHERE ticket_id = ?1
         ORDER BY created_at DESC, id DESC LIMIT 1"#,
        ticket_id
    )
    .fetch_optional(db)
    .await?;
    Ok(latest
        .filter(|job| job.status == "failed")
        .map(|job| job.kind))
}

/// How the background work on a ticket is going.
#[derive(Debug)]
pub struct Progress {
    pub id: String,
    pub ticket_id: String,
    pub kind: JobKind,
    pub status: String,
    /// How often it went wrong.
    pub attempts: u32,
    pub error_code: Option<String>,
}

impl Progress {
    pub fn reading(&self) -> ReadingState {
        match (self.kind, self.status.as_str()) {
            // Everything else comes after reading.
            (JobKind::FindPlace | JobKind::FetchObject, _) | (_, "succeeded") => ReadingState::Done,
            (_, "running") => ReadingState::Reading,
            (_, "failed") => ReadingState::Failed,
            _ => ReadingState::Waiting,
        }
    }

    /// Whether the work failed and will not be tried again.
    pub fn stuck(&self) -> bool {
        self.status == "failed"
    }
}

/// The latest job of every ticket in a walk.
pub async fn progress_of_walk(
    db: &mut SqliteConnection,
    walk_id: &str,
) -> sqlx::Result<Vec<Progress>> {
    sqlx::query_as!(
        Progress,
        r#"SELECT id, ticket_id, kind AS "kind: JobKind", status, attempts AS "attempts: u32",
                  error_code FROM (
             SELECT j.*, row_number() OVER (PARTITION BY j.ticket_id
                                            ORDER BY j.created_at DESC, j.id DESC) AS place
             FROM jobs j JOIN tickets t ON t.id = j.ticket_id
             WHERE t.walk_id = ?1)
         WHERE place = 1"#,
        walk_id
    )
    .fetch_all(db)
    .await
}

#[derive(Debug, Clone, Serialize)]
pub struct QueueStatus {
    pub queued: i64,
    pub running: i64,
    pub failed: i64,
    #[serde(skip)]
    pub oldest_due_at: Option<i64>,
}

pub async fn status(db: &mut SqliteConnection) -> sqlx::Result<QueueStatus> {
    sqlx::query_as!(
        QueueStatus,
        "SELECT count(*) FILTER (WHERE status = 'queued') AS queued,
                count(*) FILTER (WHERE status = 'running') AS running,
                count(*) FILTER (WHERE status = 'failed') AS failed,
                min(run_after) FILTER (WHERE status = 'queued') AS oldest_due_at
         FROM jobs"
    )
    .fetch_one(db)
    .await
}

/// A job for a phone.
#[derive(Debug, Clone)]
pub struct ForPhone {
    pub id: String,
    pub ticket_id: String,
    pub kind: JobKind,
    /// How often it failed before.
    pub attempts: u32,
    pub has_answer: bool,
}

/// What phones may do before one of them reports something. After that, the job is probably why the app
/// stops each time.
const MOST_STARTS: i64 = 10;

/// Takes jobs back from phones that are gone, or that do not work on them any more, and gives those that
/// this phone still works on more time.
pub async fn renew(
    db: &mut SqliteConnection,
    user_id: &str,
    phone: &str,
    doing: &[String],
    until: i64,
    now: i64,
) -> sqlx::Result<()> {
    let doing = super::to_json(&doing)?;
    sqlx::query!(
        "UPDATE jobs SET leased_until = ?4
         WHERE status = 'running' AND phone = ?2 AND id IN (SELECT value FROM json_each(?3))
           AND ticket_id IN (SELECT t.id FROM tickets t JOIN walks w ON w.id = t.walk_id
                             WHERE w.user_id = ?1)",
        user_id,
        phone,
        doing,
        until
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "UPDATE jobs SET status = 'queued', phone = NULL, leased_until = NULL
         WHERE status = 'running' AND phone IS NOT NULL
           AND (leased_until < ?4
                OR phone = ?2 AND id NOT IN (SELECT value FROM json_each(?3)))
           AND ticket_id IN (SELECT t.id FROM tickets t JOIN walks w ON w.id = t.walk_id
                             WHERE w.user_id = ?1)",
        user_id,
        phone,
        doing,
        now
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "UPDATE jobs SET status = 'failed', finished_at = ?3, error_code = 'crashed',
             error_detail = 'phones started it again and again'
         WHERE status = 'queued' AND starts >= ?2
           AND ticket_id IN (SELECT t.id FROM tickets t JOIN walks w ON w.id = t.walk_id
                             WHERE w.user_id = ?1)",
        user_id,
        MOST_STARTS,
        now
    )
    .execute(&mut *db)
    .await?;
    // From when such photos were still accepted. There is nowhere to search for the place.
    sqlx::query!(
        "UPDATE jobs SET status = 'failed', finished_at = ?2, error_code = 'no_location',
             error_detail = 'the photo has no location'
         WHERE status = 'queued'
           AND ticket_id IN (SELECT t.id FROM tickets t JOIN walks w ON w.id = t.walk_id
                             WHERE w.user_id = ?1 AND t.lat IS NULL)",
        user_id,
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Whether a phone with some photos, a JSON list of hashes as the last value, can do a job `j`. Only
/// phones that have a photo can read it, or any if the server has it, too.
macro_rules! jobs_for_phone {
    ($row:ident, $start:literal, $end:literal, $($value:expr),+) => {
        sqlx::query_as!(
            $row,
            $start + r#"NOT EXISTS (
                SELECT 1 FROM ticket_photos tp JOIN photos p ON p.id = tp.photo_id
                WHERE tp.ticket_id = j.ticket_id AND tp.reading_id IS NULL
                  AND p.sha256 NOT IN (SELECT value FROM json_each(?2))
                  AND NOT EXISTS (SELECT 1 FROM photo_blobs WHERE photo_id = p.id))"#
                + $end,
            $($value),+
        )
    };
}

/// Gives a phone jobs of one kind that are due and that it can do, those that wait longest first.
pub async fn hand_out(
    db: &mut SqliteConnection,
    user_id: &str,
    ask: &AskForWork,
    kind: JobKind,
    most: u32,
    until: i64,
    now: i64,
) -> sqlx::Result<Vec<ForPhone>> {
    let mut jobs = jobs_for_phone!(
        ForPhone,
        r#"UPDATE jobs SET status = 'running', phone = ?3, leased_until = ?6, starts = starts + 1,
               started_at = ?7
           WHERE id IN (SELECT j.id FROM jobs j JOIN tickets t ON t.id = j.ticket_id
                        JOIN walks w ON w.id = t.walk_id
                        WHERE w.user_id = ?1 AND j.kind = ?4 AND j.status = 'queued'
                          AND j.run_after <= ?7 AND "#,
        r#" ORDER BY j.run_after, j.id LIMIT ?5)
           RETURNING id, ticket_id, kind AS "kind: JobKind", attempts AS "attempts: u32",
               EXISTS (SELECT 1 FROM ai_answers WHERE job_id = jobs.id) AS "has_answer!: bool""#,
        user_id,
        super::to_json(&ask.photos)?,
        &ask.phone,
        kind,
        most,
        until,
        now
    )
    .fetch_all(db)
    .await?;
    jobs.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(jobs)
}

/// Someone's job that is not over yet.
#[derive(Debug, Clone)]
pub struct Live {
    pub id: String,
    pub ticket_id: String,
    pub kind: JobKind,
    pub run_after: i64,
    pub phone: Option<String>,
    pub leased_until: Option<i64>,
    pub error_code: Option<String>,
}

/// All of someone's jobs that this phone can do, also those that another one is doing.
pub async fn live_for_phone(
    db: &mut SqliteConnection,
    user_id: &str,
    ask: &AskForWork,
) -> sqlx::Result<Vec<Live>> {
    jobs_for_phone!(
        Live,
        r#"SELECT j.id, j.ticket_id, j.kind AS "kind: JobKind", j.run_after, j.phone,
                  j.leased_until, j.error_code
           FROM jobs j JOIN tickets t ON t.id = j.ticket_id JOIN walks w ON w.id = t.walk_id
           WHERE w.user_id = ?1 AND j.status IN ('queued', 'running') AND "#,
        " ORDER BY j.id",
        user_id,
        super::to_json(&ask.photos)?
    )
    .fetch_all(db)
    .await
}

/// The ticket and the kind of a job, if it belongs to this user and is not over yet.
pub async fn live(
    db: &mut SqliteConnection,
    user_id: &str,
    id: &str,
) -> sqlx::Result<Option<(String, JobKind)>> {
    sqlx::query!(
        r#"SELECT j.ticket_id, j.kind AS "kind: JobKind"
           FROM jobs j JOIN tickets t ON t.id = j.ticket_id JOIN walks w ON w.id = t.walk_id
           WHERE j.id = ?2 AND w.user_id = ?1 AND j.status IN ('queued', 'running')"#,
        user_id,
        id
    )
    .map(|row| (row.ticket_id, row.kind))
    .fetch_optional(db)
    .await
}

/// Whether the AI refused a job of a walk's owner because it has no money, and the next try is still to
/// come. Until then, their other photos are not even tried.
pub async fn waits_for_money(
    db: &mut SqliteConnection,
    walk_id: &str,
    now: i64,
) -> sqlx::Result<bool> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM jobs j JOIN tickets t ON t.id = j.ticket_id
             JOIN walks w ON w.id = t.walk_id
             WHERE w.user_id = (SELECT user_id FROM walks WHERE id = ?1)
               AND j.status = 'queued' AND j.error_code = ?2 AND j.run_after > ?3)
           AS "waits: bool""#,
        walk_id,
        AI_LIMIT,
        now
    )
    .fetch_one(db)
    .await
}

/// The phone still works on a job.
pub async fn extend(db: &mut SqliteConnection, id: &str, until: i64) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE jobs SET leased_until = ?2 WHERE id = ?1 AND status = 'running'
           AND phone IS NOT NULL",
        id,
        until
    )
    .execute(db)
    .await?;
    Ok(())
}

/// What a phone reports about a job that it could not do. Without a next time, the job fails.
pub async fn give_back(
    db: &mut SqliteConnection,
    id: &str,
    next: Option<i64>,
    counts: bool,
    code: &str,
    detail: &str,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE jobs SET status = iif(?2 IS NULL, 'failed', 'queued'),
             run_after = coalesce(?2, run_after), finished_at = iif(?2 IS NULL, ?6, NULL),
             attempts = attempts + ?3, starts = 0, phone = NULL, leased_until = NULL,
             error_code = ?4, error_detail = ?5
         WHERE id = ?1 AND status IN ('queued', 'running')",
        id,
        next,
        counts,
        code,
        detail,
        now
    )
    .execute(db)
    .await?;
    Ok(())
}
