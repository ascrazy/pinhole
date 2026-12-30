//! Answers of the AI that were paid for, by the IDs that phones made for their questions.

use pinhole_ai::cloudflare::Tokens;
use sqlx::SqliteConnection;

pub async fn add(
    db: &mut SqliteConnection,
    osm_id: i64,
    id: &str,
    answer: &str,
    tokens: Tokens,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO ai_questions (osm_id, id, answer_json, input_tokens, output_tokens, asked_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT DO NOTHING",
        osm_id,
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

/// The answer to someone's question. Those from before phones made the IDs belong to a job.
pub async fn get(db: &mut SqliteConnection, osm_id: i64, id: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar!(
        r#"SELECT answer_json AS "answer!" FROM ai_questions WHERE osm_id = ?1 AND id = ?2
         UNION ALL
         SELECT a.answer_json FROM ai_answers a JOIN jobs j ON j.id = a.job_id
         JOIN tickets t ON t.id = j.ticket_id JOIN walks w ON w.id = t.walk_id
         JOIN users u ON u.id = w.user_id WHERE u.osm_id = ?1 AND j.id = ?2"#,
        osm_id,
        id
    )
    .fetch_optional(db)
    .await
}

/// The phone has made something of it.
pub async fn delete(db: &mut SqliteConnection, osm_id: i64, id: &str) -> sqlx::Result<()> {
    sqlx::query!(
        "DELETE FROM ai_questions WHERE osm_id = ?1 AND id = ?2",
        osm_id,
        id
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "DELETE FROM ai_answers WHERE job_id = ?2 AND job_id IN (
             SELECT j.id FROM jobs j JOIN tickets t ON t.id = j.ticket_id
             JOIN walks w ON w.id = t.walk_id JOIN users u ON u.id = w.user_id
             WHERE u.osm_id = ?1)",
        osm_id,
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
