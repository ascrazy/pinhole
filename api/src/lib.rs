//! The JSON that the backend and the phone app exchange under `/api/v1`.
//!
//! Times ending in `_at` are RFC 3339 in UTC. `captured_local` is the camera's own clock, as
//! `2026-12-24T19:58:03`, without a time zone.

pub mod address;
mod edits;
pub mod kinds;
mod object;
mod taken;
mod text;
mod work;

use std::collections::BTreeMap;

pub use edits::{Bounds, Deed, Edit, EditDetail, EditSource, EditedObject, EditedTag, Edits};
pub use object::{ObjectId, ObjectType};
use serde::{Deserialize, Serialize};
pub use taken::{Clock, Taken};
pub use text::UnknownValue;
pub use work::{Match, Models, Nearby, NewFact};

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

/// How the server marked a photo that waited for the mapper's own AI, while it still kept what is left to do.
pub const OWN_AI_WAITS: &str = "own_ai_waits";

/// An object's tags in OpenStreetMap.
pub type Tags = BTreeMap<String, String>;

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
    /// Whether the map has the place that a photo shows.
    PlaceAnswer {
        /// It does. Its name and details may be out of date.
        Same = "same",
        /// It is not on the map yet.
        New = "new",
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

text_enum!(
    /// What kind of file a photo is.
    MimeType {
        Jpeg = "image/jpeg",
        Png = "image/png",
        Webp = "image/webp",
    }
);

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

/// `POST /session`: who someone is that may have photos on the server from before phones kept them. The server gets no permission to do anything in
/// their name.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Introduce {
    /// A note that OpenStreetMap has signed, for this app and for a moment.
    pub id_token: String,
    /// The secret whose SHA-256 is in it as `nonce`.
    pub secret: String,
}

/// With this, the app fetches what was there, and then ends it.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct SignedIn {
    pub token: String,
    pub osm_id: i64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Walk {
    pub id: String,
    pub title: Option<String>,
    pub created_at: String,
    /// When the first photo was taken, if any photo says so.
    pub first_captured_local: Option<String>,
    pub photo_count: u32,
    /// How many tickets the app still works on.
    pub unread_count: u32,
    /// How many wait for the mapper.
    #[serde(default)]
    pub to_check_count: u32,
    /// How many are done and not sent yet.
    #[serde(default)]
    pub ready_count: u32,
    /// How many of those are on their way. The others had some trouble.
    #[serde(default)]
    pub sending_count: u32,
    #[serde(default)]
    pub sent_count: u32,
    /// The first few photos, in the order they were taken.
    pub covers: Vec<Cover>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cover {
    pub id: String,
    pub sha256: String,
    pub captured_local: Option<String>,
}

/// A walk with everything in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WalkDetail {
    pub walk: Walk,
    /// In the order the photos were taken.
    pub tickets: Vec<Ticket>,
}

/// When an AI reads a photo that is not read yet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Turn {
    /// Never by itself: there is no AI, or the mapper began to check it by hand.
    #[default]
    None,
    /// After others.
    InLine,
    /// The mapper asked for it, so it comes before all others.
    Next,
    /// Once the AI can go on. Until then, the mapper can check it by hand.
    Paused,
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
    /// Whether an AI is going to read it.
    #[serde(default)]
    pub turn: Turn,
    /// For people: why reading failed or has to wait, why the place is not sent yet, or why it has to
    /// be checked again.
    pub problem: Option<String>,
    /// True if `problem` is a failure that stays until the mapper does something. False if the app
    /// goes on by itself, if the mapper only has to look again, or if an older server does not say.
    #[serde(default)]
    pub problem_is_error: bool,
    /// What the photos show. Empty until they are read.
    pub facts: Vec<Fact>,
    /// True if the background work gave up. "Try again" starts it again.
    #[serde(default)]
    pub stuck: bool,
    /// Which place it might be. None until the app has looked.
    #[serde(default)]
    pub suggestion: Option<Suggestion>,
    /// Which place it is. None until the app or the mapper has answered.
    #[serde(default)]
    pub place: Option<TicketPlace>,
    /// What would change in OpenStreetMap, in the order to show it.
    #[serde(default)]
    pub changes: Vec<Change>,
    /// The page that shows the place on the map, once it was sent.
    #[serde(default)]
    pub map_url: Option<String>,
}

/// How the app sorts a ticket for the mapper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Outcome {
    Working,
    NeedsChoice,
    /// Something would change on the map.
    Changes,
    /// The map is right. Only the date of the check would be added.
    StillCorrect,
    /// The mapper is done, but it could not be sent yet.
    NotSent,
    /// On the map, or on its way there.
    Sent,
    Skipped,
}

impl Ticket {
    pub fn outcome(&self) -> Outcome {
        match self.state {
            TicketState::Working => Outcome::Working,
            TicketState::NeedsChoice => Outcome::NeedsChoice,
            TicketState::NeedsReview if self.changes.iter().any(Change::matters) => {
                Outcome::Changes
            }
            TicketState::NeedsReview => Outcome::StillCorrect,
            TicketState::Ready if self.problem.is_some() => Outcome::NotSent,
            TicketState::Ready | TicketState::Sent => Outcome::Sent,
            TicketState::Skipped => Outcome::Skipped,
        }
    }

    /// How many changes still wait for a decision.
    pub fn pending(&self) -> usize {
        let pending = |change: &&Change| change.decision == Decision::Pending;
        self.changes.iter().filter(pending).count()
    }
}

/// An object in OpenStreetMap near a photo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub object: ObjectId,
    pub location: Location,
    pub tags: Tags,
    /// From where the photo was taken, which is often wrong by 100 metres and more.
    pub distance_m: f64,
    /// How likely the photo shows this place, from 0 to 1. None if that was not checked.
    pub chance: Option<f64>,
    /// Whether it has the opening hours on the sign. None if that cannot be compared.
    #[serde(default)]
    pub same_hours: Option<bool>,
    /// Its opening hours as on a sign, if they are easy to read.
    #[serde(default)]
    pub hours: Option<Vec<HoursRule>>,
}

/// Everything on the map around a photo, closest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Places {
    pub places: Vec<Place>,
    /// None if the server does not know the houses there.
    #[serde(default)]
    pub addresses: Option<address::Addresses>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Suggestion {
    /// None if the sign says too little, or if the AI was not asked.
    pub answer: Option<PlaceAnswer>,
    /// The AI was not asked, because the mapper's budget is used up.
    #[serde(default)]
    pub no_budget: bool,
    /// What kind of business the sign shows, such as `shop=massage`.
    pub kind: Option<String>,
    /// The likeliest places, best first.
    pub places: Vec<Place>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TicketPlace {
    pub answer: PlaceAnswer,
    /// True if the app was sure enough to answer by itself.
    pub by_app: bool,
    /// None for a new place.
    pub object: Option<ObjectId>,
    pub location: Option<Location>,
    /// The object's tags before any change. Empty for a new place.
    pub tags: Tags,
    /// Its opening hours as on a sign, if they are easy to read.
    #[serde(default)]
    pub hours: Option<Vec<HoursRule>>,
    /// What the sign says it is, such as `shop=massage`.
    pub kind: Option<String>,
    /// For a new place: the old one that it takes the place of.
    #[serde(default)]
    pub replaces: Option<Replaced>,
}

/// A place that is deleted from the map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Replaced {
    pub object: ObjectId,
    /// Its tags when the mapper chose it.
    pub tags: Tags,
}

/// One tag that would change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub key: String,
    pub action: Action,
    /// None if the object does not have the tag.
    pub old: Option<String>,
    pub suggested: Option<String>,
    /// What would be sent: the suggestion, or what the mapper wrote instead.
    pub value: Option<String>,
    pub decision: Decision,
    /// `fact`, `place_answer`, `check_date` or `user`.
    pub source: String,
    pub fact_id: Option<String>,
    /// An extra, which is left out unless the mapper adds it.
    pub optional: bool,
    /// Why to look twice: `unsure`, `from_capitals`, `spelling`, `replaces`, `unusual_notation`, `days_guessed`,
    /// `kind_guess` or `too_long`.
    pub issues: Vec<String>,
    /// For opening hours: `old` and `value` as on a sign, if they are easy to read.
    #[serde(default)]
    pub old_hours: Option<Vec<HoursRule>>,
    #[serde(default)]
    pub new_hours: Option<Vec<HoursRule>>,
}

impl Change {
    /// Whether it says what kind of business the place is. `kind` is the ticket's.
    pub fn says_kind(&self, kind: Option<&str>) -> bool {
        let key = self.key.as_str();
        self.source == "place_answer"
            && (kinds::KEYS.contains(&key)
                || kind.is_some_and(|kind| kinds::tags(kind).any(|(known, _)| known == key)))
    }

    /// Whether it was only suggested because the place has another name on the sign. Without the
    /// new name, it makes no sense.
    pub fn follows_name(&self, answer: PlaceAnswer) -> bool {
        answer == PlaceAnswer::Same && self.source == "place_answer"
    }

    /// What a decision about the name means for a change that follows it. None if nothing.
    pub fn after_name(&self, before: Decision, name: Decision) -> Option<Decision> {
        match (name, self.decision) {
            (Decision::Rejected, Decision::Pending | Decision::Accepted) => {
                Some(Decision::Rejected)
            }
            (Decision::Accepted | Decision::Pending, Decision::Rejected)
                if before == Decision::Rejected =>
            {
                Some(Decision::Pending)
            }
            _ => None,
        }
    }

    /// False for what is no news: check dates, and extras that were not added.
    pub fn matters(&self) -> bool {
        self.source != "check_date" && (!self.optional || self.decision == Decision::Accepted)
    }
}

/// The mapper says which place it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerPlace {
    pub expected_revision: i64,
    pub answer: PlaceAnswer,
    /// For `same`: which place it is.
    #[serde(default)]
    pub object: Option<ObjectId>,
    /// For `new`: which place it replaces. That one is deleted, and nothing of it is kept.
    #[serde(default)]
    pub replaces: Option<ObjectId>,
    /// For `new`: where it is. If it replaces another one, that one's position is the default.
    #[serde(default)]
    pub location: Option<Location>,
    /// What the business is, if the mapper says so. Without it, the suggested kind counts.
    #[serde(default)]
    pub kind: Option<String>,
}

/// The mapper decides about one detail.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decide {
    pub expected_revision: i64,
    pub key: String,
    pub decision: Decision,
    /// Another value than the suggested one.
    #[serde(default)]
    pub value: Option<String>,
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
    /// The sign gives times without days. Those in `hours` are a guess, and `text` is what it says.
    #[serde(default)]
    pub days_guessed: bool,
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
    /// The model that read it for this mapper. None until then, or from an older server.
    #[serde(default)]
    pub read_by: Option<String>,
}

/// What a photo is and says about itself, without the picture.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewPhoto {
    /// Of the whole file, in lower case.
    pub sha256: String,
    pub mime_type: MimeType,
    pub byte_size: u32,
    /// When it is upright.
    pub width: u32,
    pub height: u32,
    pub location: Location,
    pub captured_local: Option<String>,
    pub captured_offset: Option<String>,
}

/// Any error, as `application/problem+json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Problem {
    /// Stable, for programs.
    pub code: String,
    /// For people.
    pub detail: String,
}
