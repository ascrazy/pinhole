//! Backend of Pinhole, which is only Pinhole AI: it passes questions of phones on, and charges their budgets. See
//! docs/activation.md and docs/data-model.md.

/// Set when a release is built.
pub const VERSION: &str = match option_env!("PINHOLE_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

pub mod activation;
pub mod activity;
pub mod api;
pub mod app;
pub mod attestation;
pub mod budget;
mod cloudflare;
pub mod config;
pub mod flights;
mod form;
pub mod gateway;
pub mod relay;
pub mod remote;
pub mod store;
