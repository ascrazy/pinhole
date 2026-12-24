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

text_enum!(
    /// How far the photos of a ticket have been read.
    ReadingState {
        Waiting = "waiting",
        Reading = "reading",
        Done = "done",
        Failed = "failed",
    }
);

text_enum!(
    /// Whose fact it is. Doors also show numbers of security companies and the like.
    Owner {
        Business = "business",
        SomeoneElse = "someone_else",
        Unsure = "unsure",
    }
);

text_enum!(
    /// Which place the photo shows, and what happened to it.
    PlaceAnswer {
        /// The place is listed. Update its details.
        Same = "same",
        /// The same business has a new name.
        Renamed = "renamed",
        /// Another business is there now.
        TakenOver = "taken_over",
        /// The place is not listed yet.
        New = "new",
        /// The business has closed or left.
        Gone = "gone",
    }
);

text_enum!(
    Action {
        Set = "set",
        Remove = "remove",
    }
);

text_enum!(
    Decision {
        /// The mapper has to decide.
        Pending = "pending",
        Accepted = "accepted",
        Rejected = "rejected",
    }
);

text_enum!(
    /// A day on a sign, in the order of a week.
    #[derive(PartialOrd, Ord)]
    Day {
        Mo = "Mo",
        Tu = "Tu",
        We = "We",
        Th = "Th",
        Fr = "Fr",
        Sa = "Sa",
        Su = "Su",
        /// The few Sundays a year on which Polish shops may open.
        TradingSu = "TradingSu",
        /// Public holidays.
        Ph = "PH",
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

/// `GET /walks`, newest first. Walks without photos are left out.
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
    /// How many tickets still wait for their photos to be read.
    pub unread_count: u32,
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
    pub reading: ReadingState,
    /// Why reading failed or has to wait, for people.
    pub problem: Option<String>,
    /// What the photos show. Empty until they are read.
    pub facts: Vec<Fact>,
}

/// Something a photo shows, as the vision model read it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fact {
    pub id: String,
    pub photo_id: String,
    /// `name`, `category`, `hours`, `phone`, `website`, `email`, `wifi`, `payment`, `dogs`,
    /// `parcels`, `appointment`, `accessibility`, `notice` or `other`.
    pub kind: String,
    /// What it says. For hours that do not fit `hours`, the text on the sign.
    pub text: Option<String>,
    pub hours: Option<Vec<HoursRule>>,
    /// Exactly as written on the sign.
    pub quote: Option<String>,
    pub owner: Owner,
    /// False if the model was not sure what it read.
    pub certain: bool,
    /// True for dated notices such as holiday hours.
    pub temporary: bool,
    /// Where it is on the photo, if known.
    pub area: Option<Area>,
}

/// Days that share the same opening hours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoursRule {
    pub days: Vec<Day>,
    pub closed: bool,
    pub intervals: Vec<Interval>,
}

/// Times as `HH:MM`. A closing time before the opening time is on the next day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Interval {
    pub open: String,
    pub close: String,
}

/// A part of a photo. The full width and height are 1, and the origin is at the top left.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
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
