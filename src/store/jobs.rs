//! What was left to do on tickets while the server still handed out the work. Nothing does it here any more.

use pinhole_api::{ReadingState, text_enum};
use sqlx::SqliteConnection;

text_enum!(JobKind {
    /// Read the ticket's photos with the vision model.
    ReadPhotos = "read_photos",
    FindPlace = "find_place",
    FetchObject = "fetch_object",
});

/// How the background work on a ticket is going.
#[derive(Debug)]
pub struct Progress {
    pub id: String,
    pub ticket_id: String,
    pub kind: JobKind,
    pub status: String,
    /// How often it went wrong.
    pub attempts: u32,
    pub error_code: Option<String>,
}

impl Progress {
    pub fn reading(&self) -> ReadingState {
        match (self.kind, self.status.as_str()) {
            // Everything else comes after reading.
            (JobKind::FindPlace | JobKind::FetchObject, _) | (_, "succeeded") => ReadingState::Done,
            (_, "running") => ReadingState::Reading,
            (_, "failed") => ReadingState::Failed,
            _ => ReadingState::Waiting,
        }
    }

    /// Whether the work failed and will not be tried again.
    pub fn stuck(&self) -> bool {
        self.status == "failed"
    }
}

/// The latest job of every ticket in a walk.
pub async fn progress_of_walk(
    db: &mut SqliteConnection,
    walk_id: &str,
) -> sqlx::Result<Vec<Progress>> {
    sqlx::query_as!(
        Progress,
        r#"SELECT id, ticket_id, kind AS "kind: JobKind", status, attempts AS "attempts: u32",
                  error_code FROM (
             SELECT j.*, row_number() OVER (PARTITION BY j.ticket_id
                                            ORDER BY j.created_at DESC, j.id DESC) AS place
             FROM jobs j JOIN tickets t ON t.id = j.ticket_id
             WHERE t.walk_id = ?1)
         WHERE place = 1"#,
        walk_id
    )
    .fetch_all(db)
    .await
}
