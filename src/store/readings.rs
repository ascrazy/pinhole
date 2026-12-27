//! What the vision model read in each photo.

use osm_companion_api::{Area, Fact, HoursRule, Owner};
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

use super::{Text, from_json, to_json};
use crate::{
    images::ModelImage,
    vision::{NewFact, PROMPT_VERSION, Reply, SCHEMA_VERSION},
};

pub async fn start(
    db: &mut SqliteConnection,
    id: &str,
    photo_id: &str,
    model: &str,
    sent: &ModelImage,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO readings (id, photo_id, status, model, prompt_version, schema_version,
             sent_sha256, sent_width, sent_height, started_at)
         VALUES (?1, ?2, 'running', ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        id,
        photo_id,
        model,
        PROMPT_VERSION,
        SCHEMA_VERSION,
        &sent.sha256,
        sent.width,
        sent.height,
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Keeps the answer, also an unusable one, since it was paid for.
pub async fn finish(
    db: &mut SqliteConnection,
    id: &str,
    reply: Option<&Reply>,
    error_code: Option<&str>,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE readings SET status = iif(?2 IS NULL, 'succeeded', 'failed'), error_code = ?2,
             raw_response_json = ?3, provider_request_id = ?4, input_tokens = ?5,
             output_tokens = ?6, finished_at = ?7
         WHERE id = ?1",
        id,
        error_code,
        reply.map(|reply| reply.raw.to_string()),
        reply.and_then(|reply| reply.request_id.as_deref()),
        reply.and_then(|reply| reply.input_tokens),
        reply.and_then(|reply| reply.output_tokens),
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

pub async fn count_since(db: &mut SqliteConnection, start: i64) -> sqlx::Result<u32> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "count: u32" FROM readings WHERE started_at >= ?1"#,
        start
    )
    .fetch_one(db)
    .await
}

/// Like [`count_since`], for the photos of one user.
pub async fn count_of_user(
    db: &mut SqliteConnection,
    user_id: &str,
    start: i64,
) -> sqlx::Result<u32> {
    sqlx::query_scalar!(
        r#"SELECT count(DISTINCT r.id) AS "count: u32" FROM readings r
         JOIN ticket_photos tp ON tp.photo_id = r.photo_id JOIN tickets t ON t.id = tp.ticket_id
         JOIN walks w ON w.id = t.walk_id WHERE w.user_id = ?1 AND r.started_at >= ?2"#,
        user_id,
        start
    )
    .fetch_one(db)
    .await
}

/// The part of a fact that differs by kind.
#[derive(Serialize, Deserialize)]
struct Content {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    hours: Option<Vec<HoursRule>>,
    #[serde(skip_serializing_if = "std::ops::Not::not", default)]
    days_guessed: bool,
}

pub async fn add_fact(
    db: &mut SqliteConnection,
    id: &str,
    reading_id: &str,
    fact: &NewFact,
) -> sqlx::Result<()> {
    let content = Content {
        text: fact.text.clone(),
        hours: fact.hours.clone(),
        days_guessed: fact.days_guessed,
    };
    let content = to_json(&content)?;
    sqlx::query!(
        "INSERT INTO facts (id, reading_id, kind, value_json, quote, owner, certainty, temporary,
             x, y, w, h)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        id,
        reading_id,
        &fact.kind,
        content,
        &fact.quote,
        fact.owner.as_str(),
        if fact.certain { "clear" } else { "unsure" },
        fact.temporary,
        fact.area.map(|area| area.x),
        fact.area.map(|area| area.y),
        fact.area.map(|area| area.w),
        fact.area.map(|area| area.h)
    )
    .execute(db)
    .await?;
    Ok(())
}

struct Row {
    ticket_id: String,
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

/// The facts of all tickets for which this column has this value, from the latest successful reading
/// of each photo.
macro_rules! facts_where {
    ($column:literal, $value:expr) => {
        sqlx::query_as!(
            Row,
            r#"SELECT tp.ticket_id, f.id, r.photo_id, f.kind, f.value_json, f.quote,
                      f.owner AS "owner: Text<Owner>", f.certainty = 'clear' AS "certain: bool",
                      f.temporary AS "temporary: bool", f.x, f.y, f.w, f.h
               FROM tickets t
               JOIN ticket_photos tp ON tp.ticket_id = t.id
               JOIN readings r ON r.id = (SELECT id FROM readings
                                          WHERE photo_id = tp.photo_id AND status = 'succeeded'
                                          ORDER BY started_at DESC, id DESC LIMIT 1)
               JOIN facts f ON f.reading_id = r.id
               WHERE "#
                + $column
                + " = ?1 ORDER BY tp.ticket_id, tp.position, f.id",
            $value
        )
    };
}

fn fact(row: Row) -> sqlx::Result<(String, Fact)> {
    let content: Content = from_json(&row.value_json)?;
    let area = row.x.zip(row.y).zip(row.w.zip(row.h));
    let fact = Fact {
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
    };
    Ok((row.ticket_id, fact))
}

pub async fn facts_of_walk(
    db: &mut SqliteConnection,
    walk_id: &str,
) -> sqlx::Result<Vec<(String, Fact)>> {
    let rows = facts_where!("t.walk_id", walk_id).fetch_all(db).await?;
    rows.into_iter().map(fact).collect()
}

pub async fn facts_of_ticket(
    db: &mut SqliteConnection,
    ticket_id: &str,
) -> sqlx::Result<Vec<Fact>> {
    let rows = facts_where!("t.id", ticket_id).fetch_all(db).await?;
    let fact = |row| fact(row).map(|(_, fact)| fact);
    rows.into_iter().map(fact).collect()
}
