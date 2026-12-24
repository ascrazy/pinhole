//! What the model reports. Version 1 of the schema in docs/backend-plan.md §8.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct Observations {
    pub legibility: Legibility,
    /// Whether the named business is in the photo.
    pub subject_visible: SubjectVisible,
    /// The business name as written on the sign.
    pub sign_name: Option<Observation>,
    pub phones: Vec<Observation>,
    pub websites: Vec<Observation>,
    /// Regular weekly hours only. Null if none are shown.
    pub hours: Option<Hours>,
    /// Temporary, dated or handwritten notices.
    pub notices: Vec<Notice>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Legibility {
    Clear,
    Partial,
    Unreadable,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SubjectVisible {
    Yes,
    No,
    Unsure,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct Observation {
    pub value: String,
    /// The exact text on the sign, in its original language.
    pub supporting_text: String,
    pub ambiguous: bool,
    pub ambiguity_reason: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct Hours {
    /// The exact text on the sign, in its original language.
    pub supporting_text: String,
    /// One rule per group of days with the same hours. Empty if not representable.
    pub rules: Vec<Rule>,
    /// The hours text, if it does not fit in rules. Otherwise null.
    pub not_representable: Option<String>,
    pub ambiguous: bool,
    pub ambiguity_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Rule {
    pub days: Vec<Day>,
    /// True only if the sign says the business is closed on these days.
    pub closed: bool,
    /// Empty if closed.
    pub intervals: Vec<Interval>,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
pub enum Day {
    Mo,
    Tu,
    We,
    Th,
    Fr,
    Sa,
    Su,
    /// Public holidays, only if the sign mentions them.
    #[serde(rename = "PH")]
    Ph,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
pub struct Interval {
    /// 24-hour HH:MM.
    pub open: String,
    /// 24-hour HH:MM. Earlier than open means after midnight. Midnight is 24:00.
    pub close: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct Notice {
    pub text: String,
    pub kind: NoticeKind,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    Temporary,
    Holiday,
    Closure,
    Moved,
    Other,
}
