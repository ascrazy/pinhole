//! A finished edit, as the mapper approved it. It never changes afterwards.

use pinhole_api::{Location, ObjectId, Replaced};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Payload {
    pub format: u32,
    /// None for a new place.
    pub object: Option<ObjectId>,
    /// The object's version that the mapper saw.
    pub version: Option<i64>,
    /// The place that a new one replaces, as the mapper saw it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<Replaced>,
    /// Where a new place goes.
    pub location: Option<Location>,
    pub changes: Vec<ApprovedChange>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovedChange {
    pub key: String,
    pub old: Option<String>,
    /// None removes the tag.
    pub new: Option<String>,
}

/// `GET /servers`: whom a phone asks about the map, so that they can change without an update of the app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Servers {
    pub overpass_url: String,
    /// With `{z}`, `{x}` and `{y}`.
    pub tiles_url: String,
}

/// `GET /ai`: the Pinhole provider for whoever is asking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiOffer {
    /// None if the server has no AI.
    pub models: Option<pinhole_api::Models>,
    /// About how many more photos the budget is enough for.
    pub photos_left: u32,
}
