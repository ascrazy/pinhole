//! A finished edit, as the mapper approved it. It never changes afterwards.

use pinhole_api::{Location, ObjectId, Replaced};
use serde::{Deserialize, Serialize};

use crate::{places::Element, record::Record};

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

/// `GET /publish/{id}`: how an edit gets on that the server got before phones sent them themselves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Fate {
    /// Not sent yet. Without a problem, it is on its way.
    Waiting { problem: Option<String> },
    Sent {
        object: Option<ObjectId>,
        /// Its page on OpenStreetMap.
        url: Option<String>,
        /// As it is on the map now.
        now: Option<Element>,
        /// OpenStreetMap's number for the edit. None if the map said the same already.
        #[serde(default)]
        changeset: Option<i64>,
    },
    /// The mapper has to look at it again. This ID is over.
    Back { why: String, now: Option<Element> },
}

/// Why an edit is back that the server cannot send any more, because it has no permission of the mapper. The
/// phone sends it itself, with nothing to check again.
pub const RETURNED: &str = "returned";

/// `GET /changesets`: an edit on OpenStreetMap that the server has sent, and the ticket that it is from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Published {
    pub changeset: i64,
    pub ticket_id: String,
}

/// `GET /export`: everything that an account had on the server before phones kept it themselves.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Export {
    pub walks: Vec<ExportedWalk>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportedWalk {
    pub id: String,
    /// Unix milliseconds.
    pub created_at: i64,
    pub tickets: Vec<Record>,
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
