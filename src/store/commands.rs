//! Which decisions of the mapper were carried out already.

use sqlx::SqliteConnection;

/// The ticket's revision right after a decision was carried out. None if it was not.
pub async fn revision_after(
    db: &mut SqliteConnection,
    ticket_id: &str,
    id: &str,
) -> sqlx::Result<Option<i64>> {
    sqlx::query_scalar!(
        "SELECT revision FROM handled_commands WHERE ticket_id = ?1 AND id = ?2",
        ticket_id,
        id
    )
    .fetch_optional(db)
    .await
}

/// All that were carried out for a ticket, with the revision after each.
pub async fn of_ticket(
    db: &mut SqliteConnection,
    ticket_id: &str,
) -> sqlx::Result<Vec<(String, i64)>> {
    sqlx::query!(
        "SELECT id, revision FROM handled_commands WHERE ticket_id = ?1 ORDER BY handled_at, id",
        ticket_id
    )
    .map(|row| (row.id, row.revision))
    .fetch_all(db)
    .await
}

pub async fn add(
    db: &mut SqliteConnection,
    ticket_id: &str,
    id: &str,
    revision: i64,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO handled_commands (ticket_id, id, revision, handled_at)
         VALUES (?1, ?2, ?3, ?4)",
        ticket_id,
        id,
        revision,
        now
    )
    .execute(db)
    .await?;
    Ok(())
}
