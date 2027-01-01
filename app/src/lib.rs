//! Phone app of Pinhole. See docs/flow.md.

pub mod adding;
pub mod ai;
pub mod allowance;
pub mod answers;
pub mod app;
pub mod atlas;
pub mod background;
pub mod batch;
pub mod cache;
pub mod card_map;
pub mod cells;
pub mod chatgpt;
pub mod connection;
pub mod decisions;
pub mod details;
pub mod device;
mod diagnostics;
pub mod edits;
pub mod example;
pub mod facts;
pub mod home;
pub mod kinds;
pub mod labels;
pub mod library;
pub mod local;
pub mod location;
pub mod map;
pub mod notifications;
pub mod osm;
pub mod outbox;
pub mod owner;
pub mod permits;
pub mod photos;
pub mod provider;
pub mod publisher;
pub mod question;
pub mod reading;
pub mod removal;
pub mod review;
pub mod scout;
pub mod screens;
pub mod selection;
pub mod server;
pub mod session;
pub mod sign;
pub mod stale;
pub mod thumbnails;
pub mod tile_queue;
pub mod update;
pub mod viewer;
pub mod worker;

#[allow(unsafe_code)]
mod entry {
    rune::android_main!(crate::app::start);
}
