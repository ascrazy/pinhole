//! What a mapper has changed on OpenStreetMap, with this app or any other one.

use serde::{Deserialize, Serialize};

use crate::data::{HoursRule, Location, ObjectId, Tags, text::text_enum};

text_enum!(
    /// What an edit did to an object.
    Deed {
        Added = "added",
        Changed = "changed",
        Deleted = "deleted",
    }
);

/// `GET /edits`, newest first. `?before=<next>` continues where the last answer ended.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Edits {
    /// One that was in the last answer may come again.
    pub edits: Vec<Edit>,
    /// None if there are no older ones.
    pub next: Option<String>,
}

/// One of OpenStreetMap's changesets. Those without any change are left out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Edit {
    pub id: i64,
    pub created_at: String,
    /// What the mapper or the app wrote about it.
    pub comment: Option<String>,
    /// The app that it was made with, in that app's own words, such as `iD 2.43.1`.
    pub made_with: Option<String>,
    /// Whether that was this app.
    pub by_pinhole: bool,
    /// How many objects it changed.
    pub change_count: u32,
    pub bounds: Option<Bounds>,
    /// Its page on OpenStreetMap.
    pub url: String,
    /// The photo that it came from. None if this server has no such photo, or is older than this field.
    #[serde(default)]
    pub source: Option<EditSource>,
}

/// The ticket whose changes were sent as an edit, and its walk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditSource {
    pub walk_id: String,
    pub ticket_id: String,
}

/// The part of the map that an edit touched.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Bounds {
    pub south: f64,
    pub west: f64,
    pub north: f64,
    pub east: f64,
}

/// `GET /edits/{id}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditDetail {
    pub edit: Edit,
    /// The most important ones first.
    pub objects: Vec<EditedObject>,
    /// How many points without tags changed as well. They only give lines and areas their shape.
    pub bare_points: u32,
    /// How many more objects changed than are listed here.
    pub left_out: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditedObject {
    pub object: ObjectId,
    pub deed: Deed,
    /// None for lines and areas.
    pub location: Option<Location>,
    /// As the edit left them, or the last ones of a deleted object.
    pub tags: Tags,
    pub changes: Vec<EditedTag>,
    /// How far a point was moved, in metres.
    pub moved_m: Option<f64>,
    /// Whether a line, an area or a relation consists of other parts now.
    pub reshaped: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditedTag {
    pub key: String,
    /// None if the object did not have the tag.
    pub old: Option<String>,
    /// None if the object does not have it any more.
    pub new: Option<String>,
    /// For opening hours: both as on a sign, if they are easy to read.
    #[serde(default)]
    pub old_hours: Option<Vec<HoursRule>>,
    #[serde(default)]
    pub new_hours: Option<Vec<HoursRule>>,
}
