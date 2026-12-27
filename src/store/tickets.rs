//! Tickets, their jobs and their history.

use osm_companion_api::{ObjectId, ObjectType, PlaceAnswer, TicketState, text_enum};
use serde_json::Value;
use sqlx::SqliteConnection;

use super::Text;
use crate::places::Point;

text_enum!(LocationSource {
    Exif = "exif",
    User = "user",
});

text_enum!(Actor {
    User = "user",
    Worker = "worker",
});

#[derive(Debug, Clone, PartialEq)]
pub struct Ticket {
    pub id: String,
    pub walk_id: String,
    pub state: TicketState,
    pub generation: i64,
    pub revision: i64,
    /// Where the photo was taken.
    pub location: Option<Point>,
    pub place: Option<Placed>,
    pub search_id: Option<String>,
    pub snapshot_id: Option<String>,
    /// Why the place is not sent yet, or why it has to be checked again.
    pub send_problem: Option<String>,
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
    generation: i64,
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
    current_search_id: Option<String>,
    current_snapshot_id: Option<String>,
    send_problem: Option<String>,
}

impl From<Row> for Ticket {
    fn from(row: Row) -> Self {
        Self {
            id: row.id,
            walk_id: row.walk_id,
            state: row.state.0,
            generation: row.generation,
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
            search_id: row.current_search_id,
            snapshot_id: row.current_snapshot_id,
            send_problem: row.send_problem,
        }
    }
}

/// Tickets, called `t`, from what follows on `FROM`.
macro_rules! tickets_from {
    ($from:literal, $($value:expr),+) => {
        sqlx::query_as!(
            Row,
            r#"SELECT t.id AS "id!", t.walk_id AS "walk_id!", t.state AS "state!: Text<TicketState>",
                      t.generation AS "generation!", t.revision AS "revision!", t.lat, t.lon,
                      t.place_answer AS "place_answer: Text<PlaceAnswer>",
                      t.place_answered_by, t.target_type AS "target_type: Text<ObjectType>",
                      t.target_id, t.new_lat, t.new_lon, t.new_kind, t.replaces_id,
                      t.current_search_id, t.current_snapshot_id, t.send_problem
               FROM "# + $from,
            $($value),+
        )
        .map(Ticket::from)
    };
}

/// A new ticket, waiting for its photo to be read.
pub async fn insert(
    db: &mut SqliteConnection,
    id: &str,
    walk_id: &str,
    photo_id: &str,
    location: Option<(f64, f64)>,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO tickets (id, walk_id, state, lat, lon, location_source, created_at,
             updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
        id,
        walk_id,
        TicketState::Working.as_str(),
        location.map(|(lat, _)| lat),
        location.map(|(_, lon)| lon),
        location.map(|_| LocationSource::Exif),
        now
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "INSERT INTO ticket_photos (ticket_id, photo_id) VALUES (?1, ?2)",
        id,
        photo_id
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

/// Someone's most recently updated ticket that uses a photo.
pub async fn latest_with_photo(
    db: &mut SqliteConnection,
    user_id: &str,
    photo_id: &str,
) -> sqlx::Result<Option<Ticket>> {
    tickets_from!(
        "ticket_photos tp JOIN tickets t ON t.id = tp.ticket_id JOIN walks w ON w.id = t.walk_id
         WHERE tp.photo_id = ?1 AND w.user_id = ?2 ORDER BY t.updated_at DESC, t.id DESC LIMIT 1",
        photo_id,
        user_id
    )
    .fetch_optional(db)
    .await
}

pub async fn delete(db: &mut SqliteConnection, id: &str) -> sqlx::Result<()> {
    sqlx::query!("DELETE FROM tickets WHERE id = ?1", id)
        .execute(db)
        .await?;
    Ok(())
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

/// Remembers the latest search. The place question stays open.
pub async fn set_search(db: &mut SqliteConnection, id: &str, search_id: &str) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE tickets SET current_search_id = ?2 WHERE id = ?1",
        id,
        search_id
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

/// Moves the photo to where the mapper says it was taken, and forgets the place.
pub async fn set_location(
    db: &mut SqliteConnection,
    id: &str,
    (lat, lon): Point,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE tickets SET lat = ?2, lon = ?3, location_source = 'user', place_answer = NULL,
             place_answered_by = NULL, target_type = NULL, target_id = NULL, new_lat = NULL,
             new_lon = NULL, new_kind = NULL, replaces_id = NULL, current_snapshot_id = NULL,
             current_search_id = NULL, state = 'working', generation = generation + 1,
             revision = revision + 1, updated_at = ?4
         WHERE id = ?1",
        id,
        lat,
        lon,
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Asks the place question again.
pub async fn forget_place(db: &mut SqliteConnection, id: &str, now: i64) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE tickets SET place_answer = NULL, place_answered_by = NULL, target_type = NULL,
             target_id = NULL, new_lat = NULL, new_lon = NULL, new_kind = NULL,
             replaces_id = NULL, current_snapshot_id = NULL, state = 'needs_choice',
             revision = revision + 1,
             updated_at = ?2
         WHERE id = ?1",
        id,
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

/// The day of the ticket's first photo, as the camera saw it.
pub async fn capture_day(
    db: &mut SqliteConnection,
    id: &str,
) -> sqlx::Result<Option<chrono::NaiveDate>> {
    let first = sqlx::query_scalar!(
        r#"SELECT min(p.captured_local) AS "first?"
         FROM ticket_photos tp JOIN photos p ON p.id = tp.photo_id
         WHERE tp.ticket_id = ?1"#,
        id
    )
    .fetch_one(db)
    .await?;
    Ok(first.and_then(|time| time.get(..10)?.parse().ok()))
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
