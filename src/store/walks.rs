//! Walks and what the home screen shows about them.

use sqlx::SqliteConnection;

#[derive(Debug, Clone)]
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
    /// Whether its owner's OpenStreetMap token works.
    pub can_send: bool,
    /// A JSON list with the first six photos.
    pub covers: String,
}

/// Creates a walk, or changes its title. Without a title, an existing one stays. False if the walk
/// is someone else's.
pub async fn put(
    db: &mut SqliteConnection,
    user_id: &str,
    id: &str,
    title: Option<&str>,
    now: i64,
) -> sqlx::Result<bool> {
    let put = sqlx::query!(
        "INSERT INTO walks (id, title, created_at, user_id) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (id) DO UPDATE SET title = coalesce(excluded.title, title)
         WHERE user_id = excluded.user_id",
        id,
        title,
        now,
        user_id
    )
    .execute(db)
    .await?;
    Ok(put.rows_affected() == 1)
}

/// Whose walk it is. None if there is no such walk.
pub async fn owner(db: &mut SqliteConnection, id: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar!(
        r#"SELECT user_id AS "user_id!" FROM walks WHERE id = ?1 AND user_id IS NOT NULL"#,
        id
    )
    .fetch_optional(db)
    .await
}

/// The walks, called `w`, for which a condition is true.
macro_rules! walks_where {
    ($filter:literal, $value:expr) => {
        sqlx::query_as!(
            Walk,
            r#"WITH shown AS (
                   SELECT t.walk_id, p.id, p.sha256, p.captured_local,
                          row_number() OVER (PARTITION BY t.walk_id
                              ORDER BY p.captured_local IS NULL, p.captured_local, p.sha256) AS place
                   FROM tickets t
                   JOIN ticket_photos tp ON tp.ticket_id = t.id
                   JOIN photos p ON p.id = tp.photo_id)
               SELECT w.id AS "id!", w.title, w.created_at AS "created_at!",
                      min(s.captured_local) AS "first_captured_local?: String",
                      count(DISTINCT s.id) AS "photo_count: u32",
                      (SELECT count(*) FROM jobs j JOIN tickets t ON t.id = j.ticket_id
                       WHERE t.walk_id = w.id AND j.status IN ('queued', 'running')) AS "unread_count: u32",
                      (SELECT count(*) FROM tickets WHERE walk_id = w.id
                         AND state IN ('needs_choice', 'needs_review')) AS "to_check_count: u32",
                      (SELECT count(*) FROM tickets WHERE walk_id = w.id
                         AND state = 'ready') AS "ready_count: u32",
                      (SELECT count(*) FROM tickets WHERE walk_id = w.id
                         AND state = 'ready' AND send_problem IS NULL) AS "sending_count: u32",
                      (SELECT count(*) FROM tickets WHERE walk_id = w.id
                         AND state = 'sent') AS "sent_count: u32",
                      EXISTS (SELECT 1 FROM users WHERE id = w.user_id
                                AND osm_token IS NOT NULL) AS "can_send: bool",
                      json_group_array(json_object('id', s.id, 'sha256', s.sha256,
                                                   'captured_local', s.captured_local) ORDER BY s.place)
                          FILTER (WHERE s.place <= 6) AS "covers!: String"
               FROM walks w LEFT JOIN shown s ON s.walk_id = w.id
               WHERE "# + $filter + "
               GROUP BY w.id
               ORDER BY coalesce(min(s.captured_local), strftime('%Y-%m-%dT%H:%M:%S', w.created_at / 1000, 'unixepoch')) DESC, w.id DESC",
            $value
        )
    };
}

/// Someone's walks with photos, newest first. If all photos of a new walk were in another one already, it
/// stays empty and is not worth showing.
pub async fn list(db: &mut SqliteConnection, user_id: &str) -> sqlx::Result<Vec<Walk>> {
    walks_where!(
        "w.user_id = ?1 AND EXISTS (SELECT 1 FROM tickets WHERE walk_id = w.id)",
        user_id
    )
    .fetch_all(db)
    .await
}

pub async fn get(db: &mut SqliteConnection, id: &str) -> sqlx::Result<Option<Walk>> {
    walks_where!("w.id = ?1", id).fetch_optional(db).await
}
