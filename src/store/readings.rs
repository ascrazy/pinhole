//! What the vision model read in each photo.

use pinhole_api::{Area, Fact, HoursRule, Owner};
use serde::Deserialize;
use sqlx::SqliteConnection;

use super::{Text, from_json};

/// The part of a fact that differs by kind.
#[derive(Deserialize)]
struct Content {
    text: Option<String>,
    hours: Option<Vec<HoursRule>>,
    #[serde(default)]
    days_guessed: bool,
}

struct Row {
    id: String,
    photo_id: String,
    kind: String,
    value_json: String,
    quote: Option<String>,
    owner: Text<Owner>,
    certain: bool,
    temporary: bool,
    x: Option<f64>,
    y: Option<f64>,
    w: Option<f64>,
    h: Option<f64>,
}

fn fact(row: Row) -> sqlx::Result<Fact> {
    let content: Content = from_json(&row.value_json)?;
    let area = row.x.zip(row.y).zip(row.w.zip(row.h));
    Ok(Fact {
        id: row.id,
        photo_id: row.photo_id,
        kind: row.kind,
        text: content.text,
        hours: content.hours,
        days_guessed: content.days_guessed,
        quote: row.quote,
        owner: row.owner.0,
        certain: row.certain,
        temporary: row.temporary,
        area: area.map(|((x, y), (w, h))| Area { x, y, w, h }),
    })
}

/// From the readings that belong to it.
pub async fn facts_of_ticket(
    db: &mut SqliteConnection,
    ticket_id: &str,
) -> sqlx::Result<Vec<Fact>> {
    let rows = sqlx::query_as!(
        Row,
        r#"SELECT f.id, r.photo_id, f.kind, f.value_json, f.quote, f.owner AS "owner: Text<Owner>",
                  f.certainty = 'clear' AS "certain: bool", f.temporary AS "temporary: bool",
                  f.x, f.y, f.w, f.h
           FROM ticket_photos tp
           JOIN readings r ON r.id = tp.reading_id
           JOIN facts f ON f.reading_id = r.id
           WHERE tp.ticket_id = ?1 ORDER BY tp.position, f.id"#,
        ticket_id
    )
    .fetch_all(db)
    .await?;
    rows.into_iter().map(fact).collect()
}
