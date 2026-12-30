//! Which decisions of the mapper were carried out while the server still did that.

use sqlx::SqliteConnection;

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
