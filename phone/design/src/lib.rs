//! How Pinhole looks: colours, text styles, icons and components.
//!
//! Nothing here knows what the app does, so that the gallery can show the same code on a web page.

mod components;
pub mod icons;
mod places;
mod theme;

pub use components::{
    button, field, filled, floating, half, menu_item, option, pill, plain_button, portrait,
    quiet_button, raised, send_button, soft,
};
pub use places::{CHOSEN_PIN, DOT, PIN, PlaceKind, place_pin};
pub use theme::{
    BODY, CHOSEN, HEADING, INPUT, LABEL, LARGE, NAME, SMALL, STEP, TEXT_STYLES, TIMES, TIMES_BOLD,
    TITLE, Theme, contrast,
};
