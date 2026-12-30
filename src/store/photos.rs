//! Photos and their image data. Lists never read `photo_blobs`.

use pinhole_api::text_enum;
use sqlx::SqliteConnection;

text_enum!(MimeType {
    Jpeg = "image/jpeg",
    Png = "image/png",
    Webp = "image/webp",
});

/// A decoded and checked photo, ready to store.
#[derive(Debug, Clone)]
pub struct NewPhoto {
    pub sha256: String,
    pub mime_type: MimeType,
    pub width: i64,
    pub height: i64,
    pub original_filename: Option<String>,
    pub exif_location: Option<(f64, f64)>,
    pub exif_accuracy_m: Option<f64>,
    pub captured_local: Option<String>,
    pub captured_offset: Option<String>,
    pub captured_at: Option<i64>,
    pub original: Vec<u8>,
    pub thumbnail: Vec<u8>,
}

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

pub async fn insert(
    db: &mut SqliteConnection,
    id: &str,
    photo: &NewPhoto,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO photos (id, sha256, mime_type, byte_size, width, height, original_filename,
             exif_lat, exif_lon, exif_accuracy_m, captured_local, captured_offset, captured_at,
             imported_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        id,
        &photo.sha256,
        photo.mime_type,
        i64::try_from(photo.original.len()).unwrap_or(i64::MAX),
        photo.width,
        photo.height,
        &photo.original_filename,
        photo.exif_location.map(|(lat, _)| lat),
        photo.exif_location.map(|(_, lon)| lon),
        photo.exif_accuracy_m,
        &photo.captured_local,
        &photo.captured_offset,
        photo.captured_at,
        now
    )
    .execute(&mut *db)
    .await?;
    insert_images(db, id, photo).await
}

async fn insert_images(db: &mut SqliteConnection, id: &str, photo: &NewPhoto) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO photo_blobs (photo_id, original, thumbnail) VALUES (?1, ?2, ?3)",
        id,
        &photo.original,
        &photo.thumbnail
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Puts back the images of a purged photo that was imported again.
pub async fn restore_images(
    db: &mut SqliteConnection,
    id: &str,
    photo: &NewPhoto,
) -> sqlx::Result<()> {
    insert_images(db, id, photo).await?;
    sqlx::query!(
        "UPDATE photos SET purged_at = NULL, shrunk_at = NULL WHERE id = ?1",
        id
    )
    .execute(db)
    .await?;
    Ok(())
}

/// The ID of a photo with these exact bytes, and whether its images were purged.
pub async fn find_by_hash(
    db: &mut SqliteConnection,
    sha256: &str,
) -> sqlx::Result<Option<(String, bool)>> {
    sqlx::query!(
        r#"SELECT id, purged_at IS NOT NULL AS "purged: bool" FROM photos WHERE sha256 = ?1"#,
        sha256
    )
    .map(|row| (row.id, row.purged))
    .fetch_optional(db)
    .await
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
    pub mime_type: MimeType,
    /// None once the photo was purged.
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
                r#"SELECT 'image/jpeg' AS "mime_type: MimeType", b.thumbnail AS "bytes?",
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
                r#"SELECT p.mime_type AS "mime_type: MimeType", b.original AS "bytes?",
                          p.shrunk_at IS NOT NULL AS "shrunk: bool"
                   FROM photos p LEFT JOIN photo_blobs b ON b.photo_id = p.id WHERE p.id = ?1"#,
                id
            )
            .fetch_optional(db)
            .await
        }
    }
}

/// Photos whose original is still here, although everything on them is on the map.
pub async fn to_shrink(db: &mut SqliteConnection) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar!(
        "SELECT id FROM photos p WHERE shrunk_at IS NULL AND purged_at IS NULL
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
        MimeType::Jpeg,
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
