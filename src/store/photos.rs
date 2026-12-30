//! What the server knows about photos. The pictures are on the phones, except for those in `photo_blobs`,
//! which older versions of the app uploaded.

use sqlx::SqliteConnection;

#[derive(Debug, Clone)]
pub struct Photo {
    pub ticket_id: String,
    pub id: String,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
    pub captured_local: Option<String>,
    pub captured_offset: Option<String>,
    /// The model that read it for this ticket.
    pub read_by: Option<String>,
}

/// The photos of every ticket in a walk.
pub async fn of_walk(db: &mut SqliteConnection, walk_id: &str) -> sqlx::Result<Vec<Photo>> {
    sqlx::query_as!(
        Photo,
        r#"SELECT tp.ticket_id, p.id, p.sha256, p.width AS "width: u32",
                p.height AS "height: u32", p.captured_local, p.captured_offset,
                r.model AS "read_by?"
         FROM tickets t
         JOIN ticket_photos tp ON tp.ticket_id = t.id
         JOIN photos p ON p.id = tp.photo_id
         LEFT JOIN readings r ON r.id = tp.reading_id
         WHERE t.walk_id = ?1 ORDER BY tp.ticket_id, tp.position"#,
        walk_id
    )
    .fetch_all(db)
    .await
}

/// What the server still has of what older versions of the app uploaded.
#[derive(Debug, PartialEq, Eq)]
pub struct Pictures {
    pub photos: i64,
    pub bytes: i64,
    pub mappers: i64,
    /// Those that a mapper has not finished: not read yet, and still to be checked.
    pub unread: i64,
    pub to_check: i64,
}

pub async fn pictures(db: &mut SqliteConnection) -> sqlx::Result<Pictures> {
    sqlx::query_as!(
        Pictures,
        r#"SELECT count(DISTINCT b.photo_id) AS photos,
                  (SELECT coalesce(sum(length(original) + length(thumbnail)), 0)
                   FROM photo_blobs) AS "bytes!: i64",
                  count(DISTINCT w.user_id) AS mappers,
                  count(DISTINCT b.photo_id) FILTER (WHERE t.state = 'working') AS unread,
                  count(DISTINCT b.photo_id)
                      FILTER (WHERE t.state IN ('needs_choice', 'needs_review')) AS to_check
           FROM photo_blobs b LEFT JOIN ticket_photos tp ON tp.photo_id = b.photo_id
           LEFT JOIN tickets t ON t.id = tp.ticket_id LEFT JOIN walks w ON w.id = t.walk_id"#
    )
    .fetch_one(db)
    .await
}

/// Deletes one of the pictures, and notes that the photo had one. False if there was none left.
pub async fn forget_one(db: &mut SqliteConnection, now: i64) -> sqlx::Result<bool> {
    let id = sqlx::query_scalar!(
        "DELETE FROM photo_blobs WHERE photo_id = (SELECT min(photo_id) FROM photo_blobs)
         RETURNING photo_id"
    )
    .fetch_optional(&mut *db)
    .await?;
    let Some(id) = id else { return Ok(false) };
    sqlx::query!("UPDATE photos SET purged_at = ?2 WHERE id = ?1", id, now)
        .execute(db)
        .await?;
    Ok(true)
}

/// Deletes photos of a deleted ticket that no other ticket uses. Of the others, it deletes what was only
/// read for that ticket.
pub async fn delete_unused(db: &mut SqliteConnection, ids: &[String]) -> sqlx::Result<()> {
    for id in ids {
        sqlx::query!(
            "DELETE FROM photos WHERE id = ?1
             AND NOT EXISTS (SELECT 1 FROM ticket_photos WHERE photo_id = ?1)",
            id
        )
        .execute(&mut *db)
        .await?;
        sqlx::query!(
            "DELETE FROM readings WHERE photo_id = ?1 AND status <> 'running'
             AND NOT EXISTS (SELECT 1 FROM ticket_photos WHERE reading_id = readings.id)",
            id
        )
        .execute(&mut *db)
        .await?;
    }
    Ok(())
}
