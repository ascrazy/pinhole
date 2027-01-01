//! How Pinhole looks: colours, text styles, sizes, icons and components.
//!
//! Nothing here knows what the app does, so that the gallery can show the same code on a web page.

mod components;
mod drawer;
mod hours;
pub mod icons;
mod menu;
mod places;
mod sizes;
mod stops;
mod text_size;
mod theme;

pub use components::{
    Alert, Tick, alert, alert_height, back, breaking, button, centered, disabled, empty, field,
    filled, floating, half, half_of, icon_button, link_row, link_row_on, loading,
    locked_send_button, menu_item, message, message_height, middle, option, page_title,
    plain_button, quiet_button, quiet_row_on, raised, send_button, shortened, small, soft, tick,
    warning,
};
pub use drawer::{Confirmation, Effect, clear_drawer, confirmation, drawer, rising};
pub use hours::{Hours, HoursLook, hours, hours_label, hours_lines};
pub use menu::{menu, menu_button, menu_choice, title_menu};
pub use places::{
    Age, CHOSEN_PIN, DOT, PIN, PlaceKind, SMALL_PIN, TOOL, aged_pin, map_button, map_tool, paper,
    place_pin,
};
pub use sizes::{
    BUTTON_HEIGHT, CARD_RADIUS, COMPACT_HEIGHT, DRAWER_RADIUS, ICON_BUTTON, INNER_RADIUS, MARGIN,
    ROW_RADIUS, ROW_SIDE, TOP_GAP,
};
pub use stops::{Stop, stops};
pub use text_size::{Style, TextSize};
pub use theme::{
    BODY, CHOSEN, HEADING, INPUT, LABEL, LARGE, NAME, SMALL, STEP, TEXT_STYLES, TITLE, Theme,
    contrast,
};
