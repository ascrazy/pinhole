//! Answers of the AI that were paid for, until a phone has made something of them.

use pinhole_ai::cloudflare::Tokens;
use sqlx::SqliteConnection;

pub async fn add(
    db: &mut SqliteConnection,
    job_id: &str,
    answer: &str,
    tokens: Tokens,
    now: i64,
) -> sqlx::Result<()> {
    // The photo may be deleted by now.
    sqlx::query!(
        "INSERT INTO ai_answers (job_id, answer_json, input_tokens, output_tokens, asked_at)
         SELECT id, ?2, ?3, ?4, ?5 FROM jobs WHERE id = ?1
         ON CONFLICT (job_id) DO NOTHING",
        job_id,
        answer,
        tokens.input,
        tokens.output,
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

pub async fn get(db: &mut SqliteConnection, job_id: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar!(
        "SELECT answer_json FROM ai_answers WHERE job_id = ?1",
        job_id
    )
    .fetch_optional(db)
    .await
}

/// After it was used, or was of no use.
pub async fn delete(db: &mut SqliteConnection, job_id: &str) -> sqlx::Result<()> {
    sqlx::query!("DELETE FROM ai_answers WHERE job_id = ?1", job_id)
        .execute(db)
        .await?;
    Ok(())
}
