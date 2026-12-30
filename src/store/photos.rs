//! What the server knows about photos. The pictures are on the phones, except for those in `photo_blobs`,
//! which older versions of the app uploaded.

use pinhole_api::{MimeType, NewPhoto};
use sqlx::SqliteConnection;

use super::Text;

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
    pub on_server: bool,
}

pub async fn insert(
    db: &mut SqliteConnection,
    id: &str,
    photo: &NewPhoto,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO photos (id, sha256, mime_type, byte_size, width, height, exif_lat, exif_lon,
             captured_local, captured_offset, imported_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        id,
        &photo.sha256,
        photo.mime_type.as_str(),
        photo.byte_size,
        photo.width,
        photo.height,
        photo.location.lat,
        photo.location.lon,
        &photo.captured_local,
        &photo.captured_offset,
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

/// The ID of the photo with this hash.
pub async fn find_by_hash(db: &mut SqliteConnection, sha256: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar!("SELECT id FROM photos WHERE sha256 = ?1", sha256)
        .fetch_optional(db)
        .await
}

/// The photos of every ticket in a walk.
pub async fn of_walk(db: &mut SqliteConnection, walk_id: &str) -> sqlx::Result<Vec<Photo>> {
    sqlx::query_as!(
        Photo,
        r#"SELECT tp.ticket_id, p.id, p.sha256, p.width AS "width: u32",
                p.height AS "height: u32", p.captured_local, p.captured_offset,
                r.model AS "read_by?",
                EXISTS (SELECT 1 FROM photo_blobs WHERE photo_id = p.id) AS "on_server: bool"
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

pub async fn ids_of_ticket(
    db: &mut SqliteConnection,
    ticket_id: &str,
) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar!(
        "SELECT photo_id FROM ticket_photos WHERE ticket_id = ?1",
        ticket_id
    )
    .fetch_all(db)
    .await
}

/// Photos of a ticket that were not read for it yet, by ID and hash.
pub async fn unread(
    db: &mut SqliteConnection,
    ticket_id: &str,
) -> sqlx::Result<Vec<(String, String)>> {
    sqlx::query!(
        "SELECT p.id, p.sha256 FROM ticket_photos tp JOIN photos p ON p.id = tp.photo_id
         WHERE tp.ticket_id = ?1 AND tp.reading_id IS NULL ORDER BY tp.position",
        ticket_id
    )
    .map(|row| (row.id, row.sha256))
    .fetch_all(db)
    .await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Thumbnail,
    Original,
}

#[derive(Debug)]
pub struct ImageData {
    pub mime_type: Text<MimeType>,
    /// None if only phones have it.
    pub bytes: Option<Vec<u8>>,
    /// Whether a smaller copy took the place of the original.
    pub shrunk: bool,
}

pub async fn image(
    db: &mut SqliteConnection,
    id: &str,
    size: Size,
) -> sqlx::Result<Option<ImageData>> {
    match size {
        Size::Thumbnail => {
            sqlx::query_as!(
                ImageData,
                r#"SELECT 'image/jpeg' AS "mime_type: Text<MimeType>", b.thumbnail AS "bytes?",
                          p.shrunk_at IS NOT NULL AS "shrunk: bool"
                   FROM photos p LEFT JOIN photo_blobs b ON b.photo_id = p.id WHERE p.id = ?1"#,
                id
            )
            .fetch_optional(db)
            .await
        }
        Size::Original => {
            sqlx::query_as!(
                ImageData,
                r#"SELECT p.mime_type AS "mime_type: Text<MimeType>", b.original AS "bytes?",
                          p.shrunk_at IS NOT NULL AS "shrunk: bool"
                   FROM photos p LEFT JOIN photo_blobs b ON b.photo_id = p.id WHERE p.id = ?1"#,
                id
            )
            .fetch_optional(db)
            .await
        }
    }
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

/// Photos whose original is still here, although everything on them is on the map.
pub async fn to_shrink(db: &mut SqliteConnection) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar!(
        "SELECT id FROM photos p WHERE shrunk_at IS NULL
           AND EXISTS (SELECT 1 FROM photo_blobs WHERE photo_id = p.id)
           AND EXISTS (SELECT 1 FROM ticket_photos WHERE photo_id = p.id)
           AND NOT EXISTS (SELECT 1 FROM ticket_photos tp JOIN tickets t ON t.id = tp.ticket_id
                           WHERE tp.photo_id = p.id AND t.state <> 'sent')
         ORDER BY id"
    )
    .fetch_all(db)
    .await
}

/// Puts a smaller copy, a JPEG, in the place of the original.
pub async fn shrink(
    db: &mut SqliteConnection,
    id: &str,
    copy: &[u8],
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE photo_blobs SET original = ?2 WHERE photo_id = ?1",
        id,
        copy
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "UPDATE photos SET mime_type = ?2, byte_size = ?3, shrunk_at = ?4 WHERE id = ?1",
        id,
        MimeType::Jpeg.as_str(),
        i64::try_from(copy.len()).unwrap_or(i64::MAX),
        now
    )
    .execute(db)
    .await?;
    Ok(())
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
