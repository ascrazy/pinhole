//! All that the app and the server have to agree on: the JSON that they exchange under `/api/v1`, and the
//! limits of a question for Pinhole AI. The questions are in the formats of the AI models, see
//! docs/reading.md.
//!
//! Phones stay installed for long, so a change must also work with apps from before it. What only one of
//! the two needs does not belong in here.

use serde::{Deserialize, Serialize};

/// The backend asks apps with a smaller number to update. Raise it together with a change that older
/// apps cannot deal with, and add a line here. Two branches that both do so then conflict, instead of
/// sharing a number.
///
/// 1. People sign in.
/// 2. The app reads the photos. Before, the backend did.
/// 3. The app keeps the pictures. Before, it uploaded them.
/// 4. The app keeps everything: places, decisions and what is left to do. Before, the backend did.
/// 5. The app signs in with OpenStreetMap and publishes by itself. Before, the backend did.
/// 6. Pinhole AI is activated on the phone. Before, it needed an account.
pub const GENERATION: u32 = 6;

/// The header in which the app sends its [`GENERATION`].
pub const GENERATION_HEADER: &str = "x-app-generation";

/// `GET /device`: this phone, as it uses Pinhole AI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    /// By which whoever runs the server finds it, such as `1A2B-3C4D`.
    pub code: String,
    /// About how many photos its budget is enough for in all, and how many more.
    pub photos_limit: u32,
    pub photos_left: u32,
}

/// `GET /device/challenge`: what the phone's secure hardware has to sign, within a few minutes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Challenge {
    pub challenge: String,
}

/// `POST /device`: turns Pinhole AI on for a phone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Activate {
    pub challenge: String,
    /// Android's number for this phone and our app.
    pub android_id: String,
    /// The certificates in which the secure hardware confirms both, in Base64, from the key's own up to the root.
    /// Empty where there is no such hardware, which only a server for development accepts.
    pub certificates: Vec<String>,
}

/// The app sends `token` with every request to Pinhole AI, as `Authorization: Bearer`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activated {
    pub token: String,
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
    pub models: Option<Models>,
    /// About how many more photos the budget is enough for.
    pub photos_left: u32,
}

/// The models behind the Pinhole provider.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Models {
    pub reads: String,
    pub finds: String,
}

/// Any error, as `application/problem+json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Problem {
    /// Stable, for programs.
    pub code: String,
    /// For people.
    pub detail: String,
}

/// The longest answer about a photo that a question may ask for. It includes what the model thinks before.
pub const MAX_OUTPUT_TOKENS: u32 = 8000;
/// The longest question. Photos are made small enough for it.
pub const MAX_QUESTION_BYTES: usize = 8 * 1024 * 1024;
/// The longest edge of a photo in a question. Larger ones did not improve the readings in
/// experiments/vision.
pub const MAX_PHOTO_EDGE: u32 = 3000;

/// Claude models take Anthropic's format, and all others OpenAI's.
pub fn is_claude(model: &str) -> bool {
    model.starts_with("anthropic/")
}
