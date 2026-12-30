//! What an AI is asked about a photo and its place, and what it says. See docs/reading.md.

use serde::{Deserialize, Serialize};

use crate::{Area, HoursRule, ObjectId, Owner, Tags};

/// The models behind the Pinhole provider.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Models {
    pub reads: String,
    pub finds: String,
}

/// A business near a photo, as far as a model needs it to recognise one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Nearby {
    pub object: ObjectId,
    pub tags: Tags,
    pub distance_m: f64,
}

/// What a model read, before it is stored as a [`Fact`]. The fields mean the same.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewFact {
    pub kind: String,
    pub text: Option<String>,
    pub hours: Option<Vec<HoursRule>>,
    pub days_guessed: bool,
    pub quote: Option<String>,
    pub owner: Owner,
    pub certain: bool,
    pub temporary: bool,
    pub area: Option<Area>,
}

/// What a model thinks of the places.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Match {
    pub model: String,
    /// Every place with its chance, likeliest first.
    pub places: Vec<(ObjectId, f64)>,
    pub none_chance: f64,
    pub renamed: bool,
    pub kind: Option<String>,
}
