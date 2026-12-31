//! Answers of the AI that were paid for, by the IDs that phones made for their questions.

use pinhole_ai::cloudflare::Tokens;
use sqlx::SqliteConnection;

pub async fn add(
    db: &mut SqliteConnection,
    device_id: i64,
    id: &str,
    answer: &str,
    tokens: Tokens,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO ai_questions (device_id, id, answer_json, input_tokens, output_tokens, asked_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT DO NOTHING",
        device_id,
        id,
        answer,
        tokens.input,
        tokens.output,
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

/// The answer to a phone's question.
pub async fn get(
    db: &mut SqliteConnection,
    device_id: i64,
    id: &str,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar!(
        "SELECT answer_json FROM ai_questions WHERE device_id = ?1 AND id = ?2",
        device_id,
        id
    )
    .fetch_optional(db)
    .await
}

/// The phone has made something of it.
pub async fn delete(db: &mut SqliteConnection, device_id: i64, id: &str) -> sqlx::Result<()> {
    sqlx::query!(
        "DELETE FROM ai_questions WHERE device_id = ?1 AND id = ?2",
        device_id,
        id
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Deletes what no phone has asked for in a long time.
pub async fn tidy(db: &mut SqliteConnection, before: i64) -> sqlx::Result<()> {
    sqlx::query!("DELETE FROM ai_questions WHERE asked_at < ?1", before)
        .execute(db)
        .await?;
    Ok(())
}
