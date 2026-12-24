//! The JSON that the backend and the phone app exchange under `/api/v1`.
//!
//! Times ending in `_at` are RFC 3339 in UTC. `captured_local` is the camera's own clock, as
//! `2026-12-24T19:58:03`, without a time zone.

mod text;

use serde::{Deserialize, Serialize};
pub use text::UnknownValue;

text_enum!(
    /// What a ticket is waiting for. See docs/data-model.md.
    TicketState {
        Working = "working",
        NeedsChoice = "needs_choice",
        NeedsReview = "needs_review",
        Ready = "ready",
        Sent = "sent",
        Skipped = "skipped",
    }
);

/// `PUT /walks/{id}`. The phone chooses the ID, a UUID, so a walk can start offline.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PutWalk {
    /// Without a title, a walk is named by its day and time. Leaving this out later keeps the
    /// current title, so repeating the first request changes nothing.
    pub title: Option<String>,
}

/// `GET /walks`, newest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Walks {
    pub walks: Vec<Walk>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Walk {
    pub id: String,
    pub title: Option<String>,
    pub created_at: String,
    /// When the first photo was taken, if any photo says so.
    pub first_captured_local: Option<String>,
    pub photo_count: u32,
    /// The first few photos, in the order they were taken.
    pub covers: Vec<Cover>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cover {
    pub id: String,
    pub sha256: String,
    pub captured_local: Option<String>,
}

/// `GET /walks/{id}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WalkDetail {
    pub walk: Walk,
    /// In the order the photos were taken.
    pub tickets: Vec<Ticket>,
}

/// One business seen on one walk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ticket {
    pub id: String,
    pub state: TicketState,
    pub revision: i64,
    pub location: Option<Location>,
    pub photos: Vec<Photo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Location {
    pub lat: f64,
    pub lon: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Photo {
    pub id: String,
    /// Hash of the original file, by which the phone recognises its own photos.
    pub sha256: String,
    pub width: u32,
    pub height: u32,
    pub captured_local: Option<String>,
    /// For example `+01:00`.
    pub captured_offset: Option<String>,
}

/// Answer to `POST /walks/{id}/photos`, whose body is the image itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AddedPhoto {
    pub photo_id: String,
    pub ticket_id: String,
    /// The walk that has the photo. For a duplicate, this may be an earlier walk.
    pub walk_id: String,
    pub duplicate: bool,
}

/// Any error, as `application/problem+json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Problem {
    /// Stable, for programs.
    pub code: String,
    /// For people.
    pub detail: String,
}
