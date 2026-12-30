//! Walks: the photos that were added together.

use sqlx::SqliteConnection;

#[derive(Debug, Clone)]
pub struct Walk {
    pub id: String,
    pub created_at: i64,
}

/// Creates a walk, if there is none with this ID. False if it is someone else's.
pub async fn put(
    db: &mut SqliteConnection,
    user_id: &str,
    id: &str,
    now: i64,
) -> sqlx::Result<bool> {
    sqlx::query!(
        "INSERT INTO walks (id, created_at, user_id) VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING",
        id,
        now,
        user_id
    )
    .execute(&mut *db)
    .await?;
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM walks WHERE id = ?1 AND user_id = ?2) AS "own: bool""#,
        id,
        user_id
    )
    .fetch_one(db)
    .await
}

/// Someone's walks, newest first.
pub async fn list(db: &mut SqliteConnection, user_id: &str) -> sqlx::Result<Vec<Walk>> {
    sqlx::query_as!(
        Walk,
        "SELECT id, created_at FROM walks WHERE user_id = ?1 ORDER BY created_at DESC, id DESC",
        user_id
    )
    .fetch_all(db)
    .await
}
