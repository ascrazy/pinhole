//! Walks and what the home screen shows about them.

use sqlx::{FromRow, SqliteConnection};

#[derive(Debug, Clone, FromRow)]
pub struct Walk {
    pub id: String,
    pub title: Option<String>,
    pub created_at: i64,
    pub first_captured_local: Option<String>,
    pub photo_count: u32,
    /// Tickets that the app works on.
    pub unread_count: u32,
    pub to_check_count: u32,
    pub ready_count: u32,
    /// Those that are ready and had no trouble so far.
    pub sending_count: u32,
    pub sent_count: u32,
    /// A JSON list.
    pub covers: String,
}

const COVERS: &str = "6";

/// Creates a walk, or changes its title. Without a title, an existing one stays.
pub async fn put(
    db: &mut SqliteConnection,
    id: &str,
    title: Option<&str>,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO walks (id, title, created_at) VALUES (?1, ?2, ?3)
         ON CONFLICT (id) DO UPDATE SET title = coalesce(excluded.title, title)",
    )
    .bind(id)
    .bind(title)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn exists(db: &mut SqliteConnection, id: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM walks WHERE id = ?1)")
        .bind(id)
        .fetch_one(db)
        .await
}

fn select(filter: &str) -> String {
    format!(
        "WITH shown AS (
             SELECT t.walk_id, p.id, p.sha256, p.captured_local,
                    row_number() OVER (PARTITION BY t.walk_id
                        ORDER BY p.captured_local IS NULL, p.captured_local, p.sha256) AS place
             FROM tickets t
             JOIN ticket_photos tp ON tp.ticket_id = t.id
             JOIN photos p ON p.id = tp.photo_id)
         SELECT w.id, w.title, w.created_at,
                min(s.captured_local) AS first_captured_local,
                count(DISTINCT s.id) AS photo_count,
                (SELECT count(*) FROM jobs j JOIN tickets t ON t.id = j.ticket_id
                 WHERE t.walk_id = w.id AND j.status IN ('queued', 'running')) AS unread_count,
                (SELECT count(*) FROM tickets WHERE walk_id = w.id
                   AND state IN ('needs_choice', 'needs_review')) AS to_check_count,
                (SELECT count(*) FROM tickets WHERE walk_id = w.id
                   AND state = 'ready') AS ready_count,
                (SELECT count(*) FROM tickets WHERE walk_id = w.id
                   AND state = 'ready' AND send_problem IS NULL) AS sending_count,
                (SELECT count(*) FROM tickets WHERE walk_id = w.id
                   AND state = 'sent') AS sent_count,
                json_group_array(json_object('id', s.id, 'sha256', s.sha256,
                                             'captured_local', s.captured_local) ORDER BY s.place)
                    FILTER (WHERE s.place <= {COVERS}) AS covers
         FROM walks w LEFT JOIN shown s ON s.walk_id = w.id
         {filter}
         GROUP BY w.id
         ORDER BY coalesce(min(s.captured_local), strftime('%Y-%m-%dT%H:%M:%S', w.created_at / 1000, 'unixepoch')) DESC, w.id DESC"
    )
}

/// Walks with photos, newest first. If all photos of a new walk were in another one already, it
/// stays empty and is not worth showing.
pub async fn list(db: &mut SqliteConnection) -> sqlx::Result<Vec<Walk>> {
    sqlx::query_as(sqlx::AssertSqlSafe(select(
        "WHERE EXISTS (SELECT 1 FROM tickets WHERE walk_id = w.id)",
    )))
    .fetch_all(db)
    .await
}

pub async fn get(db: &mut SqliteConnection, id: &str) -> sqlx::Result<Option<Walk>> {
    sqlx::query_as(sqlx::AssertSqlSafe(select("WHERE w.id = ?1")))
        .bind(id)
        .fetch_optional(db)
        .await
}
