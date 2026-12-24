#![forbid(unsafe_code)]

pub mod app;
pub mod check;

rune::android_main!(app::start);
