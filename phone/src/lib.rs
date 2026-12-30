//! Phone app of Pinhole. See docs/flow.md.

pub mod adding;
pub mod ahead;
pub mod ai;
pub mod answers;
pub mod app;
pub mod background;
pub mod batch;
pub mod cache;
pub mod card_map;
pub mod cells;
pub mod chatgpt;
pub mod decisions;
pub mod details;
pub mod edits;
pub mod facts;
pub mod home;
pub mod kinds;
pub mod labels;
pub mod map;
pub mod notifications;
pub mod outbox;
pub mod photos;
pub mod provider;
pub mod question;
pub mod reading;
pub mod review;
pub mod screens;
pub mod server;
pub mod session;
pub mod thumbnails;
pub mod tile_queue;
pub mod viewer;
pub mod worker;

#[allow(unsafe_code)]
mod entry {
    rune::android_main!(crate::app::start);
}
