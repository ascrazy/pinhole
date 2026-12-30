//! How a photo becomes an edit: finding its place, and comparing it with the map. Nothing in here knows
//! where anything is stored, or who sends requests. So the phone and the backend get the same results.

pub mod edit;
pub mod places;
pub mod record;
pub mod rules;
pub mod tiles;
pub mod words;
