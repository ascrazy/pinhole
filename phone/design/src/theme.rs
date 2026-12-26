//! Colours and text styles, each with its job.

use rune::{Color, TextStyle, tok};

/// The name of a page.
pub const HEADING: TextStyle = TextStyle::new(28.0, 700.0);
/// The value that is being checked.
pub const LARGE: TextStyle = TextStyle::new(23.0, 600.0);
/// The title of a question, and the mapper's name.
pub const TITLE: TextStyle = TextStyle::new(21.0, 600.0);
/// Names of things, and the main buttons.
pub const NAME: TextStyle = TextStyle::new(17.0, 600.0);
/// What someone writes.
pub const INPUT: TextStyle = TextStyle::new(17.0, 400.0);
/// Opening hours.
pub const TIMES: TextStyle = TextStyle::new(16.0, 400.0);
/// Opening hours that change.
pub const TIMES_BOLD: TextStyle = TextStyle::new(16.0, 700.0);
/// The open tab.
pub const CHOSEN: TextStyle = TextStyle::new(15.0, 600.0);
/// Sentences, and the smaller buttons.
pub const BODY: TextStyle = TextStyle::new(15.0, 400.0);
/// What a step is about.
pub const STEP: TextStyle = TextStyle::new(14.0, 600.0);
/// Details.
pub const SMALL: TextStyle = TextStyle::new(13.0, 500.0);
/// Names on the map.
pub const LABEL: TextStyle = TextStyle::new(11.0, 600.0);

/// All text styles, from large to small.
pub const TEXT_STYLES: [(&str, TextStyle); 12] = [
    ("Heading", HEADING),
    ("Large", LARGE),
    ("Title", TITLE),
    ("Name", NAME),
    ("Input", INPUT),
    ("Times bold", TIMES_BOLD),
    ("Times", TIMES),
    ("Chosen", CHOSEN),
    ("Body", BODY),
    ("Step", STEP),
    ("Small", SMALL),
    ("Label", LABEL),
];

/// The colours for light or dark.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    /// Behind everything.
    pub bg: Color,
    pub card: Color,
    /// Text, and the main buttons.
    pub text: Color,
    pub text_secondary: Color,
    /// Quiet fills and lines.
    pub control_track: Color,
    /// The open tab.
    pub indicator: Color,
    /// Text and icons on the colours below.
    pub on_color: Color,
    /// The green of the logo.
    pub brand: Color,
    /// Sends something to OpenStreetMap, or leads there.
    pub action: Color,
    /// Finished.
    pub done: Color,
    /// Has to wait.
    pub waiting: Color,
    /// Cannot be undone, or went wrong.
    pub danger: Color,
    /// Where a photo was taken.
    pub photo_point: Color,
    /// The pin that the mapper moves.
    pub moving_pin: Color,
}

impl Theme {
    #[must_use]
    pub fn new(dark: bool) -> Self {
        let base = tok::theme(dark);
        Self {
            bg: base.bg,
            card: base.card,
            text: base.text,
            text_secondary: base.text_secondary,
            control_track: base.control_track,
            indicator: base.indicator,
            on_color: Color::WHITE,
            brand: Color::srgb_u8(0x1f, 0x5b, 0x41),
            action: Color::srgb_u8(0x1a, 0x73, 0xe8),
            done: Color::srgb_u8(0x2b, 0x8a, 0x3e),
            waiting: Color::srgb_u8(0xe6, 0x7e, 0x00),
            danger: Color::srgb_u8(0xe0, 0x31, 0x31),
            photo_point: Color::srgb_u8(0x1a, 0x73, 0xe8),
            moving_pin: Color::srgb_u8(0xd9, 0x30, 0x25),
        }
    }
}
