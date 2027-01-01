//! A finished edit, as the mapper approved it. It never changes afterwards.

use crate::data::{Location, ObjectId, ObjectType, Replaced};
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
    /// The place is not there any more. A point is deleted, for which `changes` has everything that it said. An
    /// outline only loses what is in `changes`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removes: bool,
    /// An edit started from a map pin has no photo to establish a survey.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_map: bool,
}

impl Payload {
    /// The point that this deletes, without putting anything in its place.
    pub fn deletes(&self) -> Option<ObjectId> {
        self.object
            .filter(|object| self.removes && object.kind == ObjectType::Node)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovedChange {
    pub key: String,
    pub old: Option<String>,
    /// None removes the tag.
    pub new: Option<String>,
    /// An explicit correction to a check date follows the usual conflict rules.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub manual_date: bool,
}
