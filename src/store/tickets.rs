//! Tickets and their history.

use pinhole_api::{ObjectId, ObjectType, PlaceAnswer, TicketState, text_enum};
use serde_json::Value;
use sqlx::SqliteConnection;

use super::Text;
use crate::places::Point;

text_enum!(Actor {
    User = "user",
    Worker = "worker",
});

#[derive(Debug, Clone, PartialEq)]
pub struct Ticket {
    pub id: String,
    pub walk_id: String,
    pub state: TicketState,
    pub revision: i64,
    /// Where the photo was taken.
    pub location: Option<Point>,
    pub place: Option<Placed>,
    /// Why the place is not sent yet, or why it has to be checked again.
    pub send_problem: Option<String>,
    pub updated_at: i64,
}

/// The answer to which place a ticket is about.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub answer: PlaceAnswer,
    pub by_app: bool,
    /// None for a new place.
    pub object: Option<ObjectId>,
    /// The point on the map that a new place replaces.
    pub replaces: Option<ObjectId>,
    /// Where a new place goes.
    pub new_location: Option<Point>,
    /// What a new business is.
    pub kind: Option<String>,
}

struct Row {
    id: String,
    walk_id: String,
    state: Text<TicketState>,
    revision: i64,
    lat: Option<f64>,
    lon: Option<f64>,
    place_answer: Option<Text<PlaceAnswer>>,
    place_answered_by: Option<String>,
    target_type: Option<Text<ObjectType>>,
    target_id: Option<i64>,
    new_lat: Option<f64>,
    new_lon: Option<f64>,
    new_kind: Option<String>,
    replaces_id: Option<i64>,
    send_problem: Option<String>,
    updated_at: i64,
}

impl From<Row> for Ticket {
    fn from(row: Row) -> Self {
        Self {
            id: row.id,
            walk_id: row.walk_id,
            state: row.state.0,
            revision: row.revision,
            location: row.lat.zip(row.lon),
            place: row.place_answer.map(|Text(answer)| Placed {
                answer,
                by_app: row.place_answered_by.as_deref() == Some("app"),
                object: row
                    .target_type
                    .zip(row.target_id)
                    .map(|(Text(kind), id)| ObjectId { kind, id }),
                replaces: row.replaces_id.map(|id| ObjectId {
                    kind: ObjectType::Node,
                    id,
                }),
                new_location: row.new_lat.zip(row.new_lon),
                kind: row.new_kind,
            }),
            send_problem: row.send_problem,
            updated_at: row.updated_at,
        }
    }
}

/// Tickets, called `t`, from what follows on `FROM`.
macro_rules! tickets_from {
    ($from:literal, $($value:expr),+) => {
        sqlx::query_as!(
            Row,
            r#"SELECT t.id AS "id!", t.walk_id AS "walk_id!", t.state AS "state!: Text<TicketState>",
                      t.revision AS "revision!", t.lat, t.lon,
                      t.place_answer AS "place_answer: Text<PlaceAnswer>",
                      t.place_answered_by, t.target_type AS "target_type: Text<ObjectType>",
                      t.target_id, t.new_lat, t.new_lon, t.new_kind, t.replaces_id,
                      t.send_problem,
                      t.updated_at AS "updated_at!"
               FROM "# + $from,
            $($value),+
        )
        .map(Ticket::from)
    };
}

/// A ticket that a phone keeps itself. The server only learns of it when its edit is handed over.
pub async fn insert_bare(
    db: &mut SqliteConnection,
    id: &str,
    walk_id: &str,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO tickets (id, walk_id, state, created_at, updated_at)
         VALUES (?1, ?2, 'needs_choice', ?3, ?3)",
        id,
        walk_id,
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

pub async fn get(db: &mut SqliteConnection, id: &str) -> sqlx::Result<Option<Ticket>> {
    tickets_from!("tickets t WHERE t.id = ?1", id)
        .fetch_optional(db)
        .await
}

/// In the order the photos were taken.
pub async fn of_walk(db: &mut SqliteConnection, walk_id: &str) -> sqlx::Result<Vec<Ticket>> {
    tickets_from!(
        "tickets t
         LEFT JOIN ticket_photos tp ON tp.ticket_id = t.id
         LEFT JOIN photos p ON p.id = tp.photo_id
         WHERE t.walk_id = ?1 GROUP BY t.id
         ORDER BY min(p.captured_local) IS NULL, min(p.captured_local), min(p.sha256), t.id",
        walk_id
    )
    .fetch_all(db)
    .await
}

/// Moves a ticket on, and marks it as changed.
pub async fn set_state(
    db: &mut SqliteConnection,
    id: &str,
    state: TicketState,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE tickets SET state = ?2, revision = revision + 1, updated_at = ?3 WHERE id = ?1",
        id,
        state.as_str(),
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Remembers what went wrong with sending, or that it is over. This is no change of the ticket that
/// the mapper would have to see first.
pub async fn set_send_problem(
    db: &mut SqliteConnection,
    id: &str,
    code: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE tickets SET send_problem = ?2 WHERE id = ?1",
        id,
        code
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Stores the place answer. The ticket is then ready for review.
pub async fn set_place(
    db: &mut SqliteConnection,
    id: &str,
    place: &Placed,
    snapshot_id: Option<&str>,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE tickets SET place_answer = ?2, place_answered_by = ?3, target_type = ?4,
             target_id = ?5, new_lat = ?6, new_lon = ?7, new_kind = ?8, current_snapshot_id = ?9,
             replaces_id = ?10, state = 'needs_review', revision = revision + 1, updated_at = ?11
         WHERE id = ?1",
        id,
        place.answer.as_str(),
        if place.by_app { "app" } else { "user" },
        place.object.map(|object| object.kind.as_str()),
        place.object.map(|object| object.id),
        place.new_location.map(|(lat, _)| lat),
        place.new_location.map(|(_, lon)| lon),
        &place.kind,
        snapshot_id,
        place.replaces.map(|object| object.id),
        now
    )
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
    sqlx::query!(
        "INSERT INTO ticket_events (ticket_id, at, actor, kind, detail_json)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        ticket_id,
        now,
        actor,
        kind,
        detail.to_string()
    )
    .execute(db)
    .await?;
    Ok(())
}
