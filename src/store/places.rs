//! Places in OpenStreetMap: what is around a walk, what a photo may show, and what it shows.

use pinhole_api::{Location, ObjectId, ObjectType, Place, PlaceAnswer, Replaced, Suggestion, Tags};
use sqlx::SqliteConnection;

use super::{Text, from_json, to_json};
use crate::places::{
    Element, Point, distance,
    overpass::{Area, QUERY_VERSION},
};

/// Every place where a photo of the walk was taken.
pub async fn points_of_walk(db: &mut SqliteConnection, walk_id: &str) -> sqlx::Result<Vec<Point>> {
    sqlx::query!(
        r#"SELECT DISTINCT lat AS "lat!", lon AS "lon!" FROM tickets
         WHERE walk_id = ?1 AND lat IS NOT NULL
         ORDER BY lat, lon"#,
        walk_id
    )
    .map(|row| (row.lat, row.lon))
    .fetch_all(db)
    .await
}

/// The walk's surroundings, if they were read after `since`. Those from before the app asked for
/// houses have none.
pub async fn area(
    db: &mut SqliteConnection,
    walk_id: &str,
    since: i64,
) -> sqlx::Result<Option<Area>> {
    let row = sqlx::query!(
        r#"SELECT points_json, radius_m AS "radius_m: u32", data_as_of, places_json,
                houses_json
         FROM osm_areas
         WHERE walk_id = ?1 AND fetched_at >= ?2 ORDER BY fetched_at DESC, id DESC LIMIT 1"#,
        walk_id,
        since
    )
    .fetch_optional(db)
    .await?;
    row.map(|row| {
        Ok(Area {
            points: from_json(&row.points_json)?,
            radius: row.radius_m,
            as_of: row.data_as_of,
            places: from_json(&row.places_json)?,
            houses: row.houses_json.as_deref().map(from_json).transpose()?,
        })
    })
    .transpose()
}

/// Replaces the walk's surroundings.
pub async fn set_area(
    db: &mut SqliteConnection,
    id: &str,
    walk_id: &str,
    area: &Area,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!("DELETE FROM osm_areas WHERE walk_id = ?1", walk_id)
        .execute(&mut *db)
        .await?;
    sqlx::query!(
        "INSERT INTO osm_areas (id, walk_id, points_json, radius_m, data_as_of, places_json,
             fetched_at, houses_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        id,
        walk_id,
        to_json(&area.points)?,
        area.radius,
        &area.as_of,
        to_json(&area.places)?,
        now,
        area.houses.as_ref().map(to_json).transpose()?
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Stores the walk's surroundings with more points. They stay as old as their oldest part.
pub async fn extend_area(
    db: &mut SqliteConnection,
    walk_id: &str,
    area: &Area,
) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE osm_areas SET points_json = ?2, places_json = ?3, houses_json = ?4
         WHERE walk_id = ?1",
        walk_id,
        to_json(&area.points)?,
        to_json(&area.places)?,
        area.houses.as_ref().map(to_json).transpose()?
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Puts what has changed on the map into all stored surroundings, so that nobody has to wait for
/// the next query.
pub async fn update_areas(
    db: &mut SqliteConnection,
    gone: Option<ObjectId>,
    now: Option<&Element>,
) -> sqlx::Result<()> {
    let areas = sqlx::query!(
        r#"SELECT id, points_json, radius_m AS "radius_m: u32", places_json FROM osm_areas"#
    )
    .fetch_all(&mut *db)
    .await?;
    for area in areas {
        let before: Vec<Element> = from_json(&area.places_json)?;
        let mut places = before.clone();
        places.retain(|place| Some(place.object) != gone);
        if let Some(now) = now {
            let points: Vec<Point> = from_json(&area.points_json)?;
            let is_near =
                |point: &Point| distance(*point, (now.lat, now.lon)) < area.radius_m.into();
            if let Some(known) = places.iter_mut().find(|place| place.object == now.object) {
                known.clone_from(now);
            } else if points.iter().any(is_near) {
                places.push(now.clone());
            }
        }
        if places == before {
            continue;
        }
        sqlx::query!(
            "UPDATE osm_areas SET places_json = ?2 WHERE id = ?1",
            area.id,
            to_json(&places)?
        )
        .execute(&mut *db)
        .await?;
    }
    Ok(())
}

struct ReplacedRow {
    ticket_id: String,
    osm_id: i64,
    tags_json: String,
}

/// The places that are replaced, of all tickets for which this column has this value.
macro_rules! replaced_where {
    ($column:literal, $value:expr) => {
        sqlx::query_as!(
            ReplacedRow,
            "SELECT t.id AS ticket_id, s.osm_id, s.tags_json FROM tickets t
             JOIN osm_snapshots s ON s.ticket_id = t.id AND s.osm_type = 'node'
               AND s.osm_id = t.replaces_id
             WHERE "
                + $column
                + " = ?1 ORDER BY s.fetched_at, s.id",
            $value
        )
    };
}

fn replaced(row: ReplacedRow) -> sqlx::Result<(String, Replaced)> {
    let object = ObjectId {
        kind: ObjectType::Node,
        id: row.osm_id,
    };
    let tags = from_json(&row.tags_json)?;
    Ok((row.ticket_id, Replaced { object, tags }))
}

/// The places that are replaced by new ones, by ticket. The last one of a ticket counts.
pub async fn replaced_of_walk(
    db: &mut SqliteConnection,
    walk_id: &str,
) -> sqlx::Result<Vec<(String, Replaced)>> {
    let rows = replaced_where!("t.walk_id", walk_id).fetch_all(db).await?;
    rows.into_iter().map(replaced).collect()
}

/// The place that a ticket's new one replaces, as the mapper saw it.
pub async fn replaced_of_ticket(
    db: &mut SqliteConnection,
    ticket_id: &str,
) -> sqlx::Result<Option<Replaced>> {
    let mut rows = replaced_where!("t.id", ticket_id).fetch_all(db).await?;
    let last = rows.pop().map(replaced).transpose()?;
    Ok(last.map(|(_, replaced)| replaced))
}

pub struct NewSearch<'a> {
    pub id: &'a str,
    pub ticket_id: &'a str,
    pub point: Point,
    pub radius: u32,
    pub as_of: Option<&'a str>,
    /// Places nearby that are not among the candidates.
    pub hidden: usize,
    pub model: Option<&'a str>,
    pub none_chance: Option<f64>,
    pub answer: Option<PlaceAnswer>,
    pub kind: Option<&'a str>,
    /// Best first, with distance and chance.
    pub candidates: Vec<(&'a Element, f64, Option<f64>)>,
}

pub async fn add_search(
    db: &mut SqliteConnection,
    search: &NewSearch<'_>,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO searches (id, ticket_id, lat, lon, radius_m, provider, query_version,
             data_as_of, hidden_count, suggested_answer, fetched_at, model, none_chance,
             suggested_kind)
         VALUES (?1, ?2, ?3, ?4, ?5, 'overpass', ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        search.id,
        search.ticket_id,
        search.point.0,
        search.point.1,
        search.radius,
        QUERY_VERSION,
        search.as_of,
        i64::try_from(search.hidden).unwrap_or(i64::MAX),
        search.answer.map(PlaceAnswer::as_str),
        now,
        search.model,
        search.none_chance,
        search.kind
    )
    .execute(&mut *db)
    .await?;
    for (rank, (place, distance, chance)) in (1..).zip(&search.candidates) {
        sqlx::query!(
            "INSERT INTO candidates (search_id, osm_type, osm_id, osm_version, lat, lon,
                 distance_m, rank, tags_json, chance)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            search.id,
            place.object.kind.as_str(),
            place.object.id,
            place.version,
            place.lat,
            place.lon,
            distance,
            rank,
            to_json(&place.tags)?,
            chance
        )
        .execute(&mut *db)
        .await?;
    }
    Ok(())
}

struct Candidate {
    ticket_id: String,
    osm_type: Text<ObjectType>,
    osm_id: i64,
    lat: f64,
    lon: f64,
    distance_m: f64,
    tags_json: String,
    chance: Option<f64>,
}

/// What each ticket of a walk may show, by its latest search.
pub async fn suggestions_of_walk(
    db: &mut SqliteConnection,
    walk_id: &str,
) -> sqlx::Result<Vec<(String, Suggestion)>> {
    let searches = sqlx::query!(
        r#"SELECT t.id, s.suggested_answer AS "suggested_answer: Text<PlaceAnswer>",
                s.suggested_kind
         FROM tickets t JOIN searches s ON s.id = t.current_search_id WHERE t.walk_id = ?1"#,
        walk_id
    )
    .fetch_all(&mut *db)
    .await?;
    let candidates = sqlx::query_as!(
        Candidate,
        r#"SELECT t.id AS ticket_id, c.osm_type AS "osm_type: Text<ObjectType>",
                c.osm_id, c.lat, c.lon, c.distance_m, c.tags_json,
                c.chance
         FROM tickets t JOIN candidates c ON c.search_id = t.current_search_id
         WHERE t.walk_id = ?1 ORDER BY c.rank"#,
        walk_id
    )
    .fetch_all(db)
    .await?;
    let mut all: Vec<(String, Suggestion)> = searches
        .into_iter()
        .map(|row| {
            let suggestion = Suggestion {
                answer: row.suggested_answer.map(|Text(answer)| answer),
                // Only the facts tell.
                no_budget: false,
                kind: row.suggested_kind,
                places: Vec::new(),
            };
            (row.id, suggestion)
        })
        .collect();
    for row in candidates {
        let place = Place {
            object: ObjectId {
                kind: row.osm_type.0,
                id: row.osm_id,
            },
            location: Location {
                lat: row.lat,
                lon: row.lon,
            },
            tags: from_json(&row.tags_json)?,
            distance_m: row.distance_m,
            chance: row.chance,
            same_hours: None,
            hours: None,
        };
        if let Some((_, suggestion)) = all.iter_mut().find(|(id, _)| *id == row.ticket_id) {
            suggestion.places.push(place);
        }
    }
    Ok(all)
}

/// The kind of business that the ticket's latest search suggested.
pub async fn suggested_kind(
    db: &mut SqliteConnection,
    ticket_id: &str,
) -> sqlx::Result<Option<String>> {
    let kind: Option<Option<String>> = sqlx::query_scalar!(
        "SELECT s.suggested_kind FROM tickets t JOIN searches s ON s.id = t.current_search_id
         WHERE t.id = ?1",
        ticket_id
    )
    .fetch_optional(db)
    .await?;
    Ok(kind.flatten())
}

pub async fn add_snapshot(
    db: &mut SqliteConnection,
    id: &str,
    ticket_id: &str,
    place: &Element,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO osm_snapshots (id, ticket_id, osm_type, osm_id, osm_version, tags_json,
             fetched_at, lat, lon)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        id,
        ticket_id,
        place.object.kind.as_str(),
        place.object.id,
        place.version,
        to_json(&place.tags)?,
        now,
        place.lat,
        place.lon
    )
    .execute(db)
    .await?;
    Ok(())
}

/// The place that a ticket's new one replaces, as it was when the mapper chose it.
pub async fn replaced_element(
    db: &mut SqliteConnection,
    ticket_id: &str,
) -> sqlx::Result<Option<Snapshot>> {
    let row = sqlx::query_as!(
        SnapshotRow,
        r#"SELECT t.id AS ticket_id, s.osm_type AS "osm_type: Text<ObjectType>", s.osm_id,
                  s.osm_version, s.tags_json, s.lat, s.lon
           FROM tickets t JOIN osm_snapshots s ON s.ticket_id = t.id AND s.osm_type = 'node'
             AND s.osm_id = t.replaces_id
           WHERE t.id = ?1 ORDER BY s.fetched_at DESC, s.id DESC LIMIT 1"#,
        ticket_id
    )
    .fetch_optional(db)
    .await?;
    Ok(row.map(snapshot).transpose()?.map(|(_, snapshot)| snapshot))
}

/// The object that a ticket is about, as it was when its edit was made.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub object: ObjectId,
    pub version: i64,
    pub location: Option<Point>,
    pub tags: Tags,
}

struct SnapshotRow {
    ticket_id: String,
    osm_type: Text<ObjectType>,
    osm_id: i64,
    osm_version: i64,
    tags_json: String,
    lat: Option<f64>,
    lon: Option<f64>,
}

/// The current snapshots of all tickets for which this column has this value.
macro_rules! snapshots_where {
    ($column:literal, $value:expr) => {
        sqlx::query_as!(
            SnapshotRow,
            r#"SELECT t.id AS ticket_id, s.osm_type AS "osm_type: Text<ObjectType>", s.osm_id,
                      s.osm_version, s.tags_json, s.lat, s.lon
               FROM tickets t JOIN osm_snapshots s ON s.id = t.current_snapshot_id
               WHERE "#
                + $column
                + " = ?1",
            $value
        )
    };
}

fn snapshot(row: SnapshotRow) -> sqlx::Result<(String, Snapshot)> {
    let snapshot = Snapshot {
        object: ObjectId {
            kind: row.osm_type.0,
            id: row.osm_id,
        },
        version: row.osm_version,
        location: row.lat.zip(row.lon),
        tags: from_json(&row.tags_json)?,
    };
    Ok((row.ticket_id, snapshot))
}

pub async fn snapshots_of_walk(
    db: &mut SqliteConnection,
    walk_id: &str,
) -> sqlx::Result<Vec<(String, Snapshot)>> {
    let rows = snapshots_where!("t.walk_id", walk_id).fetch_all(db).await?;
    rows.into_iter().map(snapshot).collect()
}

pub async fn snapshot_of_ticket(
    db: &mut SqliteConnection,
    ticket_id: &str,
) -> sqlx::Result<Option<Snapshot>> {
    let row = snapshots_where!("t.id", ticket_id)
        .fetch_optional(db)
        .await?;
    let found = row.map(snapshot).transpose()?;
    Ok(found.map(|(_, snapshot)| snapshot))
}
