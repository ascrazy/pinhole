//! Backend of Pinhole. See docs/flow.md and docs/data-model.md.

/// Set when a release is built.
pub const VERSION: &str = match option_env!("PINHOLE_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

pub use pinhole_core::{places, rules};

pub mod accounts;
pub mod activity;
pub mod api;
pub mod app;
pub mod budget;
pub mod config;
pub mod edits;
pub mod export;
pub mod flights;
pub mod forget;
pub mod gateway;
pub mod handover;
pub mod images;
pub mod osm;
pub mod overpass;
pub mod relay;
pub mod remote;
pub mod review;
pub mod send;
pub mod store;
pub mod surroundings;
pub mod tiles;
pub mod vault;
pub mod work;
