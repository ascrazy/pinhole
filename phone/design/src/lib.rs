//! How Pinhole looks: colours, text styles, sizes, icons and components.
//!
//! Nothing here knows what the app does, so that the gallery can show the same code on a web page.

mod components;
pub mod icons;
mod places;
mod sizes;
mod theme;

pub use components::{
    TIMES_WIDTH, arrow, button, centered, disabled, empty, field, filled, floating, half, loading,
    menu_item, middle, notice, option, pill, plain_button, portrait, question, quiet_button,
    raised, send_button, soft, times_row, warning,
};
pub use places::{CHOSEN_PIN, DOT, PIN, PlaceKind, place_pin};
pub use sizes::{BUTTON_HEIGHT, CARD_RADIUS, COMPACT_HEIGHT, MARGIN, ROW_RADIUS};
pub use theme::{
    BODY, CHOSEN, HEADING, INPUT, LABEL, LARGE, NAME, SMALL, STEP, TEXT_STYLES, TIMES, TIMES_BOLD,
    TITLE, Theme, contrast,
};
