//! Which decisions of the mapper were carried out already.

use sqlx::SqliteConnection;

/// The ticket's revision right after a decision was carried out. None if it was not.
pub async fn revision_after(
    db: &mut SqliteConnection,
    ticket_id: &str,
    id: &str,
) -> sqlx::Result<Option<i64>> {
    sqlx::query_scalar("SELECT revision FROM handled_commands WHERE ticket_id = ?1 AND id = ?2")
        .bind(ticket_id)
        .bind(id)
        .fetch_optional(db)
        .await
}

pub async fn add(
    db: &mut SqliteConnection,
    ticket_id: &str,
    id: &str,
    revision: i64,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO handled_commands (ticket_id, id, revision, handled_at) VALUES (?1, ?2, ?3, ?4)",
    )
    .bind(ticket_id)
    .bind(id)
    .bind(revision)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}
