//! Tickets, their jobs and their history.

use osm_companion_api::{TicketState, text_enum};
use serde_json::Value;
use sqlx::{FromRow, SqliteConnection};

text_enum!(LocationSource {
    Exif = "exif",
    User = "user",
});

text_enum!(Actor {
    User = "user",
    Worker = "worker",
});

#[derive(Debug, Clone, PartialEq, FromRow)]
pub struct Ticket {
    pub id: String,
    pub walk_id: String,
    #[sqlx(try_from = "String")]
    pub state: TicketState,
    pub generation: i64,
    pub revision: i64,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
}

const COLUMNS: &str = "t.id, t.walk_id, t.state, t.generation, t.revision, t.lat, t.lon";

/// A new ticket, waiting for its photo to be read.
pub async fn insert(
    db: &mut SqliteConnection,
    id: &str,
    walk_id: &str,
    photo_id: &str,
    location: Option<(f64, f64)>,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO tickets (id, walk_id, state, lat, lon, location_source, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
    )
    .bind(id)
    .bind(walk_id)
    .bind(TicketState::Working.as_str())
    .bind(location.map(|(lat, _)| lat))
    .bind(location.map(|(_, lon)| lon))
    .bind(location.map(|_| LocationSource::Exif))
    .bind(now)
    .execute(&mut *db)
    .await?;
    sqlx::query("INSERT INTO ticket_photos (ticket_id, photo_id) VALUES (?1, ?2)")
        .bind(id)
        .bind(photo_id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn get(db: &mut SqliteConnection, id: &str) -> sqlx::Result<Option<Ticket>> {
    let sql = format!("SELECT {COLUMNS} FROM tickets t WHERE t.id = ?1");
    sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(db)
        .await
}

/// In the order the photos were taken.
pub async fn of_walk(db: &mut SqliteConnection, walk_id: &str) -> sqlx::Result<Vec<Ticket>> {
    let sql = format!(
        "SELECT {COLUMNS} FROM tickets t
         LEFT JOIN ticket_photos tp ON tp.ticket_id = t.id
         LEFT JOIN photos p ON p.id = tp.photo_id
         WHERE t.walk_id = ?1 GROUP BY t.id
         ORDER BY min(p.captured_local) IS NULL, min(p.captured_local), min(p.sha256), t.id"
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(walk_id)
        .fetch_all(db)
        .await
}

/// The most recently updated ticket that uses a photo.
pub async fn latest_with_photo(
    db: &mut SqliteConnection,
    photo_id: &str,
) -> sqlx::Result<Option<Ticket>> {
    let sql = format!(
        "SELECT {COLUMNS} FROM ticket_photos tp JOIN tickets t ON t.id = tp.ticket_id
         WHERE tp.photo_id = ?1 ORDER BY t.updated_at DESC, t.id DESC LIMIT 1"
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(photo_id)
        .fetch_optional(db)
        .await
}

/// Any approval, including a withdrawn one.
pub async fn has_approvals(db: &mut SqliteConnection, ticket_id: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM approvals WHERE ticket_id = ?1)")
        .bind(ticket_id)
        .fetch_one(db)
        .await
}

pub async fn delete(db: &mut SqliteConnection, id: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM tickets WHERE id = ?1")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Moves a ticket on after its photos were read, and marks it as changed.
pub async fn set_state(
    db: &mut SqliteConnection,
    id: &str,
    state: TicketState,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE tickets SET state = ?2, revision = revision + 1, updated_at = ?3 WHERE id = ?1",
    )
    .bind(id)
    .bind(state.as_str())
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
