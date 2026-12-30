//! How a photo becomes an edit: finding its place, comparing it with the map, and sending it to OpenStreetMap.
//! Nothing in here knows where anything is stored, or which library sends requests. So the phone and the backend
//! do the same.

pub mod edit;
pub mod edits;
pub mod identity;
pub mod osm;
pub mod places;
pub mod record;
pub mod remote;
pub mod rules;
pub mod send;
pub mod tiles;
pub mod words;
