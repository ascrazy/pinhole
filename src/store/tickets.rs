//! Tickets, their jobs and their history.

use osm_companion_api::{ObjectId, ObjectType, PlaceAnswer, TicketState, text_enum};
use serde_json::Value;
use sqlx::{FromRow, Row, SqliteConnection, sqlite::SqliteRow};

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

impl FromRow<'_, SqliteRow> for Ticket {
    fn from_row(row: &SqliteRow) -> sqlx::Result<Self> {
        let point = |lat, lon| -> sqlx::Result<Option<Point>> {
            Ok(row
                .try_get::<Option<f64>, _>(lat)?
                .zip(row.try_get::<Option<f64>, _>(lon)?))
        };
        let answer: Option<Text<PlaceAnswer>> = row.try_get("place_answer")?;
        let object_type: Option<Text<ObjectType>> = row.try_get("target_type")?;
        let object_id: Option<i64> = row.try_get("target_id")?;
        let new_location = point("new_lat", "new_lon")?;
        let replaces: Option<i64> = row.try_get("replaces_id")?;
        let kind = row.try_get("new_kind")?;
        let by: Option<String> = row.try_get("place_answered_by")?;
        Ok(Self {
            id: row.try_get("id")?,
            walk_id: row.try_get("walk_id")?,
            state: row.try_get::<Text<TicketState>, _>("state")?.0,
            generation: row.try_get("generation")?,
            revision: row.try_get("revision")?,
            location: point("lat", "lon")?,
            place: answer.map(|Text(answer)| Placed {
                answer,
                by_app: by.as_deref() == Some("app"),
                object: object_type
                    .zip(object_id)
                    .map(|(Text(kind), id)| ObjectId { kind, id }),
                replaces: replaces.map(|id| ObjectId {
                    kind: ObjectType::Node,
                    id,
                }),
                new_location,
                kind,
            }),
            search_id: row.try_get("current_search_id")?,
            snapshot_id: row.try_get("current_snapshot_id")?,
            send_problem: row.try_get("send_problem")?,
        })
    }
}

const COLUMNS: &str = "t.id, t.walk_id, t.state, t.generation, t.revision, t.lat, t.lon,
    t.place_answer, t.place_answered_by, t.target_type, t.target_id, t.new_lat, t.new_lon,
    t.new_kind, t.replaces_id, t.current_search_id, t.current_snapshot_id, t.send_problem";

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

/// Someone's most recently updated ticket that uses a photo.
pub async fn latest_with_photo(
    db: &mut SqliteConnection,
    user_id: &str,
    photo_id: &str,
) -> sqlx::Result<Option<Ticket>> {
    let sql = format!(
        "SELECT {COLUMNS} FROM ticket_photos tp JOIN tickets t ON t.id = tp.ticket_id
         JOIN walks w ON w.id = t.walk_id
         WHERE tp.photo_id = ?1 AND w.user_id = ?2 ORDER BY t.updated_at DESC, t.id DESC LIMIT 1"
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(photo_id)
        .bind(user_id)
        .fetch_optional(db)
        .await
}

pub async fn delete(db: &mut SqliteConnection, id: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM tickets WHERE id = ?1")
        .bind(id)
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

/// Remembers what went wrong with sending, or that it is over. This is no change of the ticket that
/// the mapper would have to see first.
pub async fn set_send_problem(
    db: &mut SqliteConnection,
    id: &str,
    code: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE tickets SET send_problem = ?2 WHERE id = ?1")
        .bind(id)
        .bind(code)
        .execute(db)
        .await?;
    Ok(())
}

/// Remembers the latest search. The place question stays open.
pub async fn set_search(db: &mut SqliteConnection, id: &str, search_id: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE tickets SET current_search_id = ?2 WHERE id = ?1")
        .bind(id)
        .bind(search_id)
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
    sqlx::query(
        "UPDATE tickets SET place_answer = ?2, place_answered_by = ?3, target_type = ?4,
             target_id = ?5, new_lat = ?6, new_lon = ?7, new_kind = ?8, current_snapshot_id = ?9,
             replaces_id = ?10, state = 'needs_review', revision = revision + 1, updated_at = ?11
         WHERE id = ?1",
    )
    .bind(id)
    .bind(place.answer.as_str())
    .bind(if place.by_app { "app" } else { "user" })
    .bind(place.object.map(|object| object.kind.as_str()))
    .bind(place.object.map(|object| object.id))
    .bind(place.new_location.map(|(lat, _)| lat))
    .bind(place.new_location.map(|(_, lon)| lon))
    .bind(&place.kind)
    .bind(snapshot_id)
    .bind(place.replaces.map(|object| object.id))
    .bind(now)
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
    sqlx::query(
        "UPDATE tickets SET lat = ?2, lon = ?3, location_source = 'user', place_answer = NULL,
             place_answered_by = NULL, target_type = NULL, target_id = NULL, new_lat = NULL,
             new_lon = NULL, new_kind = NULL, replaces_id = NULL, current_snapshot_id = NULL,
             current_search_id = NULL, state = 'working', generation = generation + 1,
             revision = revision + 1, updated_at = ?4
         WHERE id = ?1",
    )
    .bind(id)
    .bind(lat)
    .bind(lon)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

/// Asks the place question again.
pub async fn forget_place(db: &mut SqliteConnection, id: &str, now: i64) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE tickets SET place_answer = NULL, place_answered_by = NULL, target_type = NULL,
             target_id = NULL, new_lat = NULL, new_lon = NULL, new_kind = NULL,
             replaces_id = NULL, current_snapshot_id = NULL, state = 'needs_choice',
             revision = revision + 1,
             updated_at = ?2
         WHERE id = ?1",
    )
    .bind(id)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

/// The day of the ticket's first photo, as the camera saw it.
pub async fn capture_day(
    db: &mut SqliteConnection,
    id: &str,
) -> sqlx::Result<Option<chrono::NaiveDate>> {
    let first: Option<String> = sqlx::query_scalar(
        "SELECT min(p.captured_local) FROM ticket_photos tp JOIN photos p ON p.id = tp.photo_id
         WHERE tp.ticket_id = ?1",
    )
    .bind(id)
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
