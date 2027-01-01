//! Sizes that have to be the same everywhere, each with its job.

/// Height of the main buttons.
pub const BUTTON_HEIGHT: f32 = 52.0;
/// Height of buttons that are next to each other or on a card.
pub const COMPACT_HEIGHT: f32 = 46.0;
/// Side of the round button that floats in a corner.
pub const ICON_BUTTON: f32 = 56.0;
/// Corners of buttons, and of the rows of a list.
pub const ROW_RADIUS: f32 = 14.0;
/// Between the edges of a row that leads somewhere and what is in it.
pub const ROW_SIDE: f32 = 14.0;
/// Corners of what is inside a card or something that floats, such as a field, an alert, or a part with a
/// colour or an outline of its own. A button has them too if it lines up with such parts.
pub const INNER_RADIUS: f32 = 12.0;
/// Corners of cards, and of panels and bars that float.
pub const CARD_RADIUS: f32 = 16.0;
/// Upper corners of a drawer.
pub const DRAWER_RADIUS: f32 = 22.0;
/// Below the way back, and below a page's title.
pub const TOP_GAP: f32 = 10.0;
/// Between the edge of the screen and what floats above a page, and below the main button. At the
/// bottom, the edge is where Android's own buttons begin.
pub const MARGIN: f32 = 16.0;
