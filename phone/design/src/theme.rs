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
    /// What floats above cards. A shadow alone does not show in the dark.
    pub raised: Color,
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
    /// Sends something to OpenStreetMap, or leads there. On the mark of a detail or an object, it
    /// means "changed", next to `done` for added and `danger` for removed.
    pub action: Color,
    /// The same as words, which have to be lighter in the dark.
    pub action_text: Color,
    /// Finished.
    pub done: Color,
    /// The same as words.
    pub done_text: Color,
    /// Has to wait, or has to be looked at twice.
    pub waiting: Color,
    /// Cannot be undone, or went wrong.
    pub danger: Color,
    /// The same as words.
    pub danger_text: Color,
    /// Behind words about what is added, changed or removed.
    pub done_back: Color,
    pub action_back: Color,
    pub danger_back: Color,
    /// Where a photo was taken.
    pub photo_point: Color,
    /// The pin that the mapper moves.
    pub moving_pin: Color,
}

impl Theme {
    #[must_use]
    pub fn new(dark: bool) -> Self {
        let base = tok::theme(dark);
        let action = Color::srgb_u8(0x1a, 0x73, 0xe8);
        let danger = Color::srgb_u8(0xe0, 0x31, 0x31);
        let or = |light: Color, in_the_dark: Color| if dark { in_the_dark } else { light };
        Self {
            bg: base.bg,
            card: base.card,
            raised: or(base.card, Color::srgb_u8(0x2e, 0x30, 0x34)),
            text: base.text,
            text_secondary: base.text_secondary,
            control_track: base.control_track,
            indicator: base.indicator,
            on_color: Color::WHITE,
            brand: Color::srgb_u8(0x1f, 0x5b, 0x41),
            action,
            action_text: or(action, Color::srgb_u8(0x74, 0xa9, 0xff)),
            done: Color::srgb_u8(0x2b, 0x8a, 0x3e),
            done_text: or(
                Color::srgb_u8(0x23, 0x74, 0x3a),
                Color::srgb_u8(0x73, 0xcf, 0x88),
            ),
            waiting: Color::srgb_u8(0xe6, 0x7e, 0x00),
            danger,
            danger_text: or(danger, Color::srgb_u8(0xff, 0x7b, 0x74)),
            done_back: or(
                Color::srgb_u8(0xe9, 0xf5, 0xec),
                Color::srgb_u8(0x1c, 0x31, 0x23),
            ),
            action_back: or(
                Color::srgb_u8(0xe8, 0xf1, 0xfd),
                Color::srgb_u8(0x1b, 0x2b, 0x43),
            ),
            danger_back: or(
                Color::srgb_u8(0xfd, 0xec, 0xeb),
                Color::srgb_u8(0x3b, 0x20, 0x20),
            ),
            photo_point: Color::srgb_u8(0x1a, 0x73, 0xe8),
            moving_pin: Color::srgb_u8(0xd9, 0x30, 0x25),
        }
    }
}

/// How readable one colour is on another, from 1 to 21. Text needs 4.5.
#[must_use]
pub fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (a.luminance(), b.luminance());
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_readable_in_the_dark() {
        let t = Theme::new(true);
        for (back, on) in [("bg", t.bg), ("card", t.card), ("raised", t.raised)] {
            for (name, color) in [
                ("text", t.text),
                ("text_secondary", t.text_secondary),
                ("action_text", t.action_text),
                ("done_text", t.done_text),
                ("danger_text", t.danger_text),
            ] {
                let contrast = contrast(color, on);
                assert!(contrast >= 4.5, "{name} on {back}: {contrast}");
            }
        }
    }

    #[test]
    fn words_are_readable_on_their_colour() {
        for dark in [false, true] {
            let t = Theme::new(dark);
            for (back, on, word) in [
                ("done_back", t.done_back, t.done_text),
                ("action_back", t.action_back, t.action_text),
                ("danger_back", t.danger_back, t.danger_text),
            ] {
                for (name, color, least) in [
                    ("text", t.text, 4.5),
                    ("text_secondary", t.text_secondary, 4.5),
                    // Next to an icon that says the same.
                    ("its word", word, 3.5),
                ] {
                    let contrast = contrast(color, on);
                    assert!(contrast >= least, "{name} on {back}, {dark}: {contrast}");
                }
            }
        }
    }
}
