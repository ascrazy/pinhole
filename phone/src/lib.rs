//! Phone app of OSM Companion. See docs/flow.md.

pub mod app;
pub mod cache;
pub mod cells;
pub mod labels;
pub mod outbox;
pub mod server;
pub mod thumbnails;
pub mod worker;

#[allow(unsafe_code)]
mod entry {
    rune::android_main!(crate::app::start);
}
