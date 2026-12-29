//! Backend of Pinhole. See docs/flow.md and docs/data-model.md.

/// Set when a release is built.
pub const VERSION: &str = match option_env!("PINHOLE_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

pub mod accounts;
pub mod activity;
pub mod api;
pub mod app;
pub mod budget;
pub mod config;
pub mod edits;
pub mod finder;
pub mod flights;
pub mod gateway;
pub mod images;
pub mod osm;
pub mod places;
pub mod queue;
pub mod reader;
pub mod relay;
pub mod remote;
pub mod review;
pub mod rules;
pub mod send;
pub mod shrink;
pub mod store;
pub mod surroundings;
pub mod tiles;
pub mod vault;
pub mod work;
