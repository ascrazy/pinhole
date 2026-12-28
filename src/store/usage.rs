//! What was asked of paid AI models in the last 24 hours, and the limits for it.
//!
//! It is kept by OpenStreetMap's number of whoever caused it, and apart from everything else. So
//! deleting a photo, a ticket or an account gives nothing back.

use pinhole_api::text_enum;
use sqlx::SqliteConnection;

use super::users;

/// How long a request counts, in milliseconds.
const DAY: i64 = 24 * 60 * 60 * 1000;

text_enum!(
    /// What a request was for. Each kind has its own limits.
    Use {
        ReadPhoto = "read_photo",
    }
);

/// How many requests of one kind can start in 24 hours.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub everyone: u32,
    pub per_user: u32,
}

/// Records a request for the owner of a ticket, right before it starts. False if a limit is reached:
/// then it must not start. Call it in a write, so that requests at the same time cannot pass a limit
/// together.
pub async fn charge(
    db: &mut SqliteConnection,
    ticket_id: &str,
    kind: Use,
    limits: Limits,
    now: i64,
) -> sqlx::Result<bool> {
    let osm_id = users::osm_id_of_ticket(db, ticket_id).await?;
    if again_at(db, osm_id, kind, limits, now).await?.is_some() {
        return Ok(false);
    }
    sqlx::query!(
        "INSERT INTO ai_uses (osm_id, kind, at) VALUES (?1, ?2, ?3)",
        osm_id,
        kind,
        now
    )
    .execute(db)
    .await?;
    Ok(true)
}

/// When someone's next request can start, if one of the limits is reached. Without a number, only the
/// limit for everyone counts.
pub async fn again_at(
    db: &mut SqliteConnection,
    osm_id: Option<i64>,
    kind: Use,
    limits: Limits,
    now: i64,
) -> sqlx::Result<Option<i64>> {
    let mut again = full_until(db, None, kind, limits.everyone, now).await?;
    if osm_id.is_some() {
        again = again.max(full_until(db, osm_id, kind, limits.per_user, now).await?);
    }
    Ok(again)
}

/// When fewer than `limit` requests will count, if that is not so now.
async fn full_until(
    db: &mut SqliteConnection,
    osm_id: Option<i64>,
    kind: Use,
    limit: u32,
    now: i64,
) -> sqlx::Result<Option<i64>> {
    let Some(newer) = limit.checked_sub(1) else {
        return Ok(Some(now + DAY));
    };
    // Once this one is too old, there is room again.
    let last = sqlx::query_scalar!(
        "SELECT at FROM ai_uses WHERE kind = ?1 AND at > ?2 AND (?3 IS NULL OR osm_id = ?3)
         ORDER BY at DESC LIMIT 1 OFFSET ?4",
        kind,
        now - DAY,
        osm_id,
        newer
    )
    .fetch_optional(db)
    .await?;
    Ok(last.map(|at| at + DAY))
}

/// How many requests someone has caused in the last 24 hours.
pub async fn count(
    db: &mut SqliteConnection,
    osm_id: i64,
    kind: Use,
    now: i64,
) -> sqlx::Result<u32> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "count: u32" FROM ai_uses
         WHERE osm_id = ?1 AND kind = ?2 AND at > ?3"#,
        osm_id,
        kind,
        now - DAY
    )
    .fetch_one(db)
    .await
}

/// Deletes what does not count any more.
pub async fn forget_old(db: &mut SqliteConnection, now: i64) -> sqlx::Result<()> {
    sqlx::query!("DELETE FROM ai_uses WHERE at <= ?1", now - DAY)
        .execute(db)
        .await?;
    Ok(())
}
