//! Reading photos and finding their places, which the app does with the AI. The server keeps what is
//! left to do, and hands it out so that no two phones do the same. See docs/reading.md.

use serde::{Deserialize, Serialize};

use crate::{Area, Fact, HoursRule, ObjectId, Owner, Tags};

/// `POST /work`. Also tells the server that the phone is still working.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AskForWork {
    /// A UUID that the app made up when it was installed.
    pub phone: String,
    /// The tasks that this phone works on. Others that it once got are free again.
    pub doing: Vec<String>,
    /// The hashes of photos that this phone has, and that may still have to be read. It gets no others,
    /// because it could not read them.
    pub photos: Vec<String>,
    /// How many more photos it can read now, and how many places it can find.
    pub reads: u32,
    pub finds: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Work {
    /// New ones. They are for this phone for a few minutes, and longer while it asks about them.
    pub tasks: Vec<Task>,
    /// How many tasks there are for the AI that this phone can do, or that another one is doing for it.
    /// Without those that wait for more budget, or for the AI service to have money again.
    pub left: u32,
    /// When it is worth to ask again although nothing new happened, in milliseconds. None if never.
    pub again_in_ms: Option<u64>,
    /// What the Pinhole provider accepts.
    pub models: Models,
}

/// The models behind the Pinhole provider.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Models {
    pub reads: String,
    pub finds: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub ticket_id: String,
    /// The photo to read. None if it is read, and its place has to be found.
    pub photo: Option<ToRead>,
    /// How often it went wrong before.
    pub failures: u32,
    /// The server has an answer of the AI, or is waiting for one.
    pub asked: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToRead {
    pub id: String,
    /// Hash of the original file.
    pub sha256: String,
}

/// `GET /work/{id}/places`: all that is needed to find the place.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ToFind {
    pub facts: Vec<Fact>,
    /// Closest first.
    pub places: Vec<Nearby>,
}

/// A business near a photo, as far as a model needs it to recognise one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Nearby {
    pub object: ObjectId,
    pub tags: Tags,
    pub distance_m: f64,
}

/// `POST /work/{id}/reading`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewReading {
    pub photo_id: String,
    pub model: String,
    pub prompt_version: i64,
    pub schema_version: i64,
    /// Of the copy that the model got.
    pub sent_sha256: String,
    pub sent_width: u32,
    pub sent_height: u32,
    pub facts: Vec<NewFact>,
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

/// `POST /work/{id}/place`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FoundPlace {
    /// None if no model was asked, because the sign says too little or the budget is used up.
    pub found: Option<Match>,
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

/// `POST /work/{id}/failed`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Failed {
    /// Such as `bad_answer`. The server has words for the mapper for each.
    pub code: String,
    /// For the server's log. Without anything from the photo.
    pub detail: String,
    /// None to give up, until the mapper wants to try it again.
    pub again_in_ms: Option<u64>,
    /// False if nothing is wrong with the task, so that it can wait as often as it takes.
    pub counts: bool,
}
