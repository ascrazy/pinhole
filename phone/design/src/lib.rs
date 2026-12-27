//! How Pinhole looks: colours, text styles, sizes, icons and components.
//!
//! Nothing here knows what the app does, so that the gallery can show the same code on a web page.

mod components;
mod drawer;
pub mod icons;
mod places;
mod sizes;
mod theme;

pub use components::{
    Alert, TIMES_WIDTH, alert, arrow, back, button, centered, disabled, empty, field, filled,
    floating, half, loading, menu_item, message, message_height, middle, option, page_title, pill,
    plain_button, portrait, quiet_button, raised, send_button, soft, times_row, warning,
};
pub use drawer::{Confirmation, Effect, confirmation, drawer, rising};
pub use places::{CHOSEN_PIN, DOT, PIN, PlaceKind, TOOL, map_button, map_tool, place_pin};
pub use sizes::{
    BUTTON_HEIGHT, CARD_RADIUS, COMPACT_HEIGHT, DRAWER_RADIUS, MARGIN, ROW_RADIUS, TOP_GAP,
};
pub use theme::{
    BODY, CHOSEN, HEADING, INPUT, LABEL, LARGE, NAME, SMALL, STEP, TEXT_STYLES, TIMES, TIMES_BOLD,
    TITLE, Theme, contrast,
};
