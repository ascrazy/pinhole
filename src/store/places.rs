//! Places in OpenStreetMap: what is around a walk, what a photo may show, and what it shows.

use osm_companion_api::{
    Location, ObjectId, ObjectType, Place, PlaceAnswer, Replaced, Suggestion, Tags,
};
use sqlx::{FromRow, SqliteConnection};

use super::{Text, from_json, to_json};
use crate::places::{
    Element, Point, distance,
    overpass::{Area, QUERY_VERSION},
};

/// Every place where a photo of the walk was taken.
pub async fn points_of_walk(db: &mut SqliteConnection, walk_id: &str) -> sqlx::Result<Vec<Point>> {
    sqlx::query_as(
        "SELECT DISTINCT lat, lon FROM tickets WHERE walk_id = ?1 AND lat IS NOT NULL
         ORDER BY lat, lon",
    )
    .bind(walk_id)
    .fetch_all(db)
    .await
}

/// The walk's surroundings, if they were read after `since`.
pub async fn area(
    db: &mut SqliteConnection,
    walk_id: &str,
    since: i64,
) -> sqlx::Result<Option<Area>> {
    let row: Option<(String, u32, Option<String>, String)> = sqlx::query_as(
        "SELECT points_json, radius_m, data_as_of, places_json FROM osm_areas
         WHERE walk_id = ?1 AND fetched_at >= ?2 ORDER BY fetched_at DESC, id DESC LIMIT 1",
    )
    .bind(walk_id)
    .bind(since)
    .fetch_optional(db)
    .await?;
    row.map(|(points, radius, as_of, places)| {
        Ok(Area {
            points: from_json(&points)?,
            radius,
            as_of,
            places: from_json(&places)?,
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
    sqlx::query("DELETE FROM osm_areas WHERE walk_id = ?1")
        .bind(walk_id)
        .execute(&mut *db)
        .await?;
    sqlx::query(
        "INSERT INTO osm_areas (id, walk_id, points_json, radius_m, data_as_of, places_json,
             fetched_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )
    .bind(id)
    .bind(walk_id)
    .bind(to_json(&area.points)?)
    .bind(area.radius)
    .bind(&area.as_of)
    .bind(to_json(&area.places)?)
    .bind(now)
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
    sqlx::query("UPDATE osm_areas SET points_json = ?2, places_json = ?3 WHERE walk_id = ?1")
        .bind(walk_id)
        .bind(to_json(&area.points)?)
        .bind(to_json(&area.places)?)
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
    let areas: Vec<(String, String, u32, String)> =
        sqlx::query_as("SELECT id, points_json, radius_m, places_json FROM osm_areas")
            .fetch_all(&mut *db)
            .await?;
    for (id, points, radius, places) in areas {
        let before: Vec<Element> = from_json(&places)?;
        let mut places = before.clone();
        places.retain(|place| Some(place.object) != gone);
        if let Some(now) = now {
            let points: Vec<Point> = from_json(&points)?;
            let is_near = |point: &Point| distance(*point, (now.lat, now.lon)) < radius.into();
            if let Some(known) = places.iter_mut().find(|place| place.object == now.object) {
                known.clone_from(now);
            } else if points.iter().any(is_near) {
                places.push(now.clone());
            }
        }
        if places == before {
            continue;
        }
        sqlx::query("UPDATE osm_areas SET places_json = ?2 WHERE id = ?1")
            .bind(id)
            .bind(to_json(&places)?)
            .execute(&mut *db)
            .await?;
    }
    Ok(())
}

async fn replaced(
    db: &mut SqliteConnection,
    column: &str,
    id: &str,
) -> sqlx::Result<Vec<(String, Replaced)>> {
    let sql = format!(
        "SELECT t.id, s.osm_id, s.tags_json FROM tickets t
         JOIN osm_snapshots s ON s.ticket_id = t.id AND s.osm_type = 'node'
           AND s.osm_id = t.replaces_id
         WHERE {column} = ?1 ORDER BY s.fetched_at, s.id"
    );
    let rows: Vec<(String, i64, String)> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_all(db)
        .await?;
    let kind = ObjectType::Node;
    let replaced = |(ticket_id, id, tags): (String, i64, String)| {
        let object = ObjectId { kind, id };
        let tags = from_json(&tags)?;
        Ok((ticket_id, Replaced { object, tags }))
    };
    rows.into_iter().map(replaced).collect()
}

/// The places that are replaced by new ones, by ticket. The last one of a ticket counts.
pub async fn replaced_of_walk(
    db: &mut SqliteConnection,
    walk_id: &str,
) -> sqlx::Result<Vec<(String, Replaced)>> {
    replaced(db, "t.walk_id", walk_id).await
}

/// The place that a ticket's new one replaces, as the mapper saw it.
pub async fn replaced_of_ticket(
    db: &mut SqliteConnection,
    ticket_id: &str,
) -> sqlx::Result<Option<Replaced>> {
    let mut found = replaced(db, "t.id", ticket_id).await?;
    Ok(found.pop().map(|(_, replaced)| replaced))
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
    sqlx::query(
        "INSERT INTO searches (id, ticket_id, lat, lon, radius_m, provider, query_version,
             data_as_of, hidden_count, suggested_answer, fetched_at, model, none_chance,
             suggested_kind)
         VALUES (?1, ?2, ?3, ?4, ?5, 'overpass', ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
    )
    .bind(search.id)
    .bind(search.ticket_id)
    .bind(search.point.0)
    .bind(search.point.1)
    .bind(search.radius)
    .bind(QUERY_VERSION)
    .bind(search.as_of)
    .bind(i64::try_from(search.hidden).unwrap_or(i64::MAX))
    .bind(search.answer.map(PlaceAnswer::as_str))
    .bind(now)
    .bind(search.model)
    .bind(search.none_chance)
    .bind(search.kind)
    .execute(&mut *db)
    .await?;
    for (rank, (place, distance, chance)) in (1..).zip(&search.candidates) {
        sqlx::query(
            "INSERT INTO candidates (search_id, osm_type, osm_id, osm_version, lat, lon,
                 distance_m, rank, tags_json, chance)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )
        .bind(search.id)
        .bind(place.object.kind.as_str())
        .bind(place.object.id)
        .bind(place.version)
        .bind(place.lat)
        .bind(place.lon)
        .bind(distance)
        .bind(rank)
        .bind(to_json(&place.tags)?)
        .bind(chance)
        .execute(&mut *db)
        .await?;
    }
    Ok(())
}

#[derive(FromRow)]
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

type SearchRow = (String, Option<Text<PlaceAnswer>>, Option<String>);

/// What each ticket of a walk may show, by its latest search.
pub async fn suggestions_of_walk(
    db: &mut SqliteConnection,
    walk_id: &str,
) -> sqlx::Result<Vec<(String, Suggestion)>> {
    let searches: Vec<SearchRow> = sqlx::query_as(
        "SELECT t.id, s.suggested_answer, s.suggested_kind
         FROM tickets t JOIN searches s ON s.id = t.current_search_id WHERE t.walk_id = ?1",
    )
    .bind(walk_id)
    .fetch_all(&mut *db)
    .await?;
    let candidates: Vec<Candidate> = sqlx::query_as(
        "SELECT t.id AS ticket_id, c.osm_type, c.osm_id, c.lat, c.lon, c.distance_m, c.tags_json,
                c.chance
         FROM tickets t JOIN candidates c ON c.search_id = t.current_search_id
         WHERE t.walk_id = ?1 ORDER BY c.rank",
    )
    .bind(walk_id)
    .fetch_all(db)
    .await?;
    let mut all: Vec<(String, Suggestion)> = searches
        .into_iter()
        .map(|(ticket_id, answer, kind)| {
            let suggestion = Suggestion {
                answer: answer.map(|Text(answer)| answer),
                kind,
                places: Vec::new(),
            };
            (ticket_id, suggestion)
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
    let kind: Option<Option<String>> = sqlx::query_scalar(
        "SELECT s.suggested_kind FROM tickets t JOIN searches s ON s.id = t.current_search_id
         WHERE t.id = ?1",
    )
    .bind(ticket_id)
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
    sqlx::query(
        "INSERT INTO osm_snapshots (id, ticket_id, osm_type, osm_id, osm_version, tags_json,
             fetched_at, lat, lon)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )
    .bind(id)
    .bind(ticket_id)
    .bind(place.object.kind.as_str())
    .bind(place.object.id)
    .bind(place.version)
    .bind(to_json(&place.tags)?)
    .bind(now)
    .bind(place.lat)
    .bind(place.lon)
    .execute(db)
    .await?;
    Ok(())
}

/// The object that a ticket is about, as it was when its edit was made.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub object: ObjectId,
    pub version: i64,
    pub location: Option<Point>,
    pub tags: Tags,
}

#[derive(FromRow)]
struct SnapshotRow {
    ticket_id: String,
    osm_type: Text<ObjectType>,
    osm_id: i64,
    osm_version: i64,
    tags_json: String,
    lat: Option<f64>,
    lon: Option<f64>,
}

async fn snapshots(
    db: &mut SqliteConnection,
    column: &str,
    id: &str,
) -> sqlx::Result<Vec<(String, Snapshot)>> {
    let sql = format!(
        "SELECT t.id AS ticket_id, s.osm_type, s.osm_id, s.osm_version, s.tags_json, s.lat, s.lon
         FROM tickets t JOIN osm_snapshots s ON s.id = t.current_snapshot_id WHERE {column} = ?1"
    );
    let rows: Vec<SnapshotRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_all(db)
        .await?;
    let snapshot = |row: SnapshotRow| {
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
    };
    rows.into_iter().map(snapshot).collect()
}

pub async fn snapshots_of_walk(
    db: &mut SqliteConnection,
    walk_id: &str,
) -> sqlx::Result<Vec<(String, Snapshot)>> {
    snapshots(db, "t.walk_id", walk_id).await
}

pub async fn snapshot_of_ticket(
    db: &mut SqliteConnection,
    ticket_id: &str,
) -> sqlx::Result<Option<Snapshot>> {
    let mut found = snapshots(db, "t.id", ticket_id).await?;
    Ok(found.pop().map(|(_, snapshot)| snapshot))
}
