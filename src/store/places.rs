//! Places in OpenStreetMap: what a photo may show, and what it shows.

use pinhole_api::{Location, ObjectId, ObjectType, Place, PlaceAnswer, Suggestion, Tags};
use sqlx::SqliteConnection;

use super::{Text, from_json, to_json};
use crate::places::{Element, Point};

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
        r#"SELECT s.osm_type AS "osm_type: Text<ObjectType>", s.osm_id, s.osm_version, s.tags_json, s.lat, s.lon
           FROM tickets t JOIN osm_snapshots s ON s.ticket_id = t.id AND s.osm_type = 'node'
             AND s.osm_id = t.replaces_id
           WHERE t.id = ?1 ORDER BY s.fetched_at DESC, s.id DESC LIMIT 1"#,
        ticket_id
    )
    .fetch_optional(db)
    .await?;
    row.map(snapshot).transpose()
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
    osm_type: Text<ObjectType>,
    osm_id: i64,
    osm_version: i64,
    tags_json: String,
    lat: Option<f64>,
    lon: Option<f64>,
}

fn snapshot(row: SnapshotRow) -> sqlx::Result<Snapshot> {
    Ok(Snapshot {
        object: ObjectId {
            kind: row.osm_type.0,
            id: row.osm_id,
        },
        version: row.osm_version,
        location: row.lat.zip(row.lon),
        tags: from_json(&row.tags_json)?,
    })
}

pub async fn snapshot_of_ticket(
    db: &mut SqliteConnection,
    ticket_id: &str,
) -> sqlx::Result<Option<Snapshot>> {
    let row = sqlx::query_as!(
        SnapshotRow,
        r#"SELECT s.osm_type AS "osm_type: Text<ObjectType>", s.osm_id, s.osm_version, s.tags_json,
                  s.lat, s.lon
           FROM tickets t JOIN osm_snapshots s ON s.id = t.current_snapshot_id
           WHERE t.id = ?1"#,
        ticket_id
    )
    .fetch_optional(db)
    .await?;
    row.map(snapshot).transpose()
}
