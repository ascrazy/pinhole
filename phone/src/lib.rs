//! Phone app of OSM Companion. See docs/flow.md.

pub mod app;
pub mod labels;
pub mod outbox;
pub mod server;
pub mod worker;

#[allow(unsafe_code)]
mod entry {
    rune::android_main!(crate::app::start);
}
