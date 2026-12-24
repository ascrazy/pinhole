//! Photos and their image data. Lists never read `photo_blobs`.

use serde::Serialize;
use sqlx::{FromRow, SqliteConnection};

use crate::domain::text_enum;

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

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Photo {
    pub id: String,
    pub mime_type: MimeType,
    pub width: i64,
    pub height: i64,
    pub exif_lat: Option<f64>,
    pub exif_lon: Option<f64>,
    pub captured_local: Option<String>,
    pub captured_offset: Option<String>,
    pub captured_at: Option<i64>,
    pub purged_at: Option<i64>,
}

pub async fn insert(
    db: &mut SqliteConnection,
    id: &str,
    photo: &NewPhoto,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO photos (id, sha256, mime_type, byte_size, width, height, original_filename,
             exif_lat, exif_lon, exif_accuracy_m, captured_local, captured_offset, captured_at,
             imported_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
    )
    .bind(id)
    .bind(&photo.sha256)
    .bind(photo.mime_type)
    .bind(i64::try_from(photo.original.len()).unwrap_or(i64::MAX))
    .bind(photo.width)
    .bind(photo.height)
    .bind(&photo.original_filename)
    .bind(photo.exif_location.map(|(lat, _)| lat))
    .bind(photo.exif_location.map(|(_, lon)| lon))
    .bind(photo.exif_accuracy_m)
    .bind(&photo.captured_local)
    .bind(&photo.captured_offset)
    .bind(photo.captured_at)
    .bind(now)
    .execute(&mut *db)
    .await?;
    insert_images(db, id, photo).await
}

async fn insert_images(db: &mut SqliteConnection, id: &str, photo: &NewPhoto) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO photo_blobs (photo_id, original, thumbnail) VALUES (?1, ?2, ?3)")
        .bind(id)
        .bind(&photo.original)
        .bind(&photo.thumbnail)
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
    sqlx::query("UPDATE photos SET purged_at = NULL WHERE id = ?1")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// The ID of a photo with these exact bytes, and whether its images were purged.
pub async fn find_by_hash(
    db: &mut SqliteConnection,
    sha256: &str,
) -> sqlx::Result<Option<(String, bool)>> {
    sqlx::query_as("SELECT id, purged_at IS NOT NULL FROM photos WHERE sha256 = ?1")
        .bind(sha256)
        .fetch_optional(db)
        .await
}

pub async fn of_ticket(db: &mut SqliteConnection, ticket_id: &str) -> sqlx::Result<Vec<Photo>> {
    sqlx::query_as(
        "SELECT p.id, p.mime_type, p.width, p.height, p.exif_lat, p.exif_lon, p.captured_local,
                p.captured_offset, p.captured_at, p.purged_at
         FROM ticket_photos tp JOIN photos p ON p.id = tp.photo_id
         WHERE tp.ticket_id = ?1 ORDER BY tp.position",
    )
    .bind(ticket_id)
    .fetch_all(db)
    .await
}

/// Deletes photos of a deleted ticket that no other ticket uses.
pub async fn delete_unused(db: &mut SqliteConnection, ids: &[String]) -> sqlx::Result<()> {
    for id in ids {
        sqlx::query(
            "DELETE FROM photos WHERE id = ?1
             AND NOT EXISTS (SELECT 1 FROM ticket_photos WHERE photo_id = ?1)",
        )
        .bind(id)
        .execute(&mut *db)
        .await?;
    }
    Ok(())
}
