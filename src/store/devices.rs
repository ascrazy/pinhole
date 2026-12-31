//! The phones that use Pinhole AI. Nothing here says who uses them. Tokens are only stored as hashes.

use sqlx::SqliteConnection;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: i64,
    pub android_hash: String,
    /// Whether Pinhole AI is on.
    pub is_active: bool,
}

impl Device {
    /// Short enough to read out. The app shows it, and whoever runs the service finds the phone with it.
    pub fn code(&self) -> String {
        code(&self.android_hash)
    }
}

/// Such as `1A2B-3C4D`.
pub fn code(android_hash: &str) -> String {
    let start = android_hash.get(..8).unwrap_or(android_hash);
    let (first, second) = start.split_at(start.len() / 2);
    format!("{first}-{second}").to_uppercase()
}

/// Turns Pinhole AI on. A phone that was here before goes on with what is left of its budget. A token from before
/// ends.
pub async fn activate(
    db: &mut SqliteConnection,
    android_hash: &str,
    token_sha256: &str,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO devices (android_hash, token_sha256, activated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT (android_hash) DO UPDATE
         SET token_sha256 = excluded.token_sha256, activated_at = excluded.activated_at",
        android_hash,
        token_sha256,
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Turns it off, and deletes everything but what the phone has spent.
pub async fn deactivate(db: &mut SqliteConnection, id: i64) -> sqlx::Result<()> {
    sqlx::query!("DELETE FROM ai_questions WHERE device_id = ?1", id)
        .execute(&mut *db)
        .await?;
    sqlx::query!("UPDATE devices SET token_sha256 = NULL WHERE id = ?1", id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn of_token(
    db: &mut SqliteConnection,
    token_sha256: &str,
) -> sqlx::Result<Option<Device>> {
    sqlx::query_as!(
        Device,
        r#"SELECT id, android_hash, token_sha256 IS NOT NULL AS "is_active!: bool"
           FROM devices WHERE token_sha256 = ?1"#,
        token_sha256
    )
    .fetch_optional(db)
    .await
}

/// All that were ever activated, the newest first.
pub async fn all(db: &mut SqliteConnection) -> sqlx::Result<Vec<Device>> {
    sqlx::query_as!(
        Device,
        r#"SELECT id, android_hash, token_sha256 IS NOT NULL AS "is_active!: bool"
           FROM devices ORDER BY activated_at DESC, id DESC"#
    )
    .fetch_all(db)
    .await
}

/// The phone with this code. None if there is none, or if several have it.
pub async fn by_code(db: &mut SqliteConnection, wanted: &str) -> sqlx::Result<Option<Device>> {
    let wanted = wanted.trim().to_uppercase();
    let mut found = all(db).await?;
    found.retain(|device| device.code() == wanted);
    Ok(found.pop().filter(|_| found.is_empty()))
}

/// Deletes everything about a phone, so it starts again with a new budget.
pub async fn forget(db: &mut SqliteConnection, id: i64) -> sqlx::Result<()> {
    sqlx::query!("DELETE FROM devices WHERE id = ?1", id)
        .execute(db)
        .await?;
    Ok(())
}
