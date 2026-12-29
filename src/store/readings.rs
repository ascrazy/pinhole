//! What the vision model read in each photo.

use pinhole_ai::read::{PROMPT_VERSION, SCHEMA_VERSION};
use pinhole_api::{Area, Fact, HoursRule, NewFact, NewReading, Owner};
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

use super::{Text, from_json, to_json};
use crate::{images::ModelImage, reader::Reply};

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
        reply.and_then(|reply| reply.raw["id"].as_str()),
        reply.and_then(|reply| reply.tokens.input),
        reply.and_then(|reply| reply.tokens.output),
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

/// A photo that was read on a phone.
pub async fn add(
    db: &mut SqliteConnection,
    id: &str,
    job_id: &str,
    reading: &NewReading,
    now: i64,
) -> sqlx::Result<()> {
    // If our provider was asked, it has kept the whole answer.
    sqlx::query!(
        "INSERT INTO readings (id, photo_id, status, model, prompt_version, schema_version,
             sent_sha256, sent_width, sent_height, raw_response_json, input_tokens, output_tokens,
             started_at, finished_at)
         SELECT ?1, ?2, 'succeeded', ?3, ?4, ?5, ?6, ?7, ?8, a.answer_json, a.input_tokens,
                a.output_tokens, coalesce(a.asked_at, ?10), ?10
         FROM (SELECT 1) LEFT JOIN ai_answers a ON a.job_id = ?9",
        id,
        &reading.photo_id,
        &reading.model,
        reading.prompt_version,
        reading.schema_version,
        &reading.sent_sha256,
        reading.sent_width,
        reading.sent_height,
        job_id,
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

/// From now on, this is what a photo shows for a ticket. Other tickets with the photo have their own.
pub async fn use_for(
    db: &mut SqliteConnection,
    id: &str,
    ticket_id: &str,
    photo_id: &str,
) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE ticket_photos SET reading_id = ?1 WHERE ticket_id = ?2 AND photo_id = ?3",
        id,
        ticket_id,
        photo_id
    )
    .execute(db)
    .await?;
    Ok(())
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

/// The facts of all tickets for which this column has this value, from the readings that
/// belong to them.
macro_rules! facts_where {
    ($column:literal, $value:expr) => {
        sqlx::query_as!(
            Row,
            r#"SELECT tp.ticket_id, f.id, r.photo_id, f.kind, f.value_json, f.quote,
                      f.owner AS "owner: Text<Owner>", f.certainty = 'clear' AS "certain: bool",
                      f.temporary AS "temporary: bool", f.x, f.y, f.w, f.h
               FROM tickets t
               JOIN ticket_photos tp ON tp.ticket_id = t.id
               JOIN readings r ON r.id = tp.reading_id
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
