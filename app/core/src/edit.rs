//! A finished edit, as the mapper approved it. It never changes afterwards.

use crate::data::{Location, ObjectId, Replaced};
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
