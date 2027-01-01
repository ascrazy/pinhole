//! Pins and buttons on the map. The map is light in dark mode too, so the colours of the pins and of
//! the main button never change.

use rune::{Color, El, Icon, el, icon};

use crate::{
    components::{button, floating},
    icons,
    sizes::ROW_RADIUS,
    theme::Theme,
};

/// Size of a pin with an icon, of the chosen one, and of a dot, for a map that shows more.
pub const PIN: f32 = 30.0;
pub const CHOSEN_PIN: f32 = 42.0;
pub const DOT: f32 = 14.0;
/// Size of a button on the map with only an icon.
pub const TOOL: f32 = 44.0;

/// The map's own colour, where its pieces are not there yet. It is light in dark mode too.
#[must_use]
pub fn paper() -> Color {
    Color::srgb_u8(0xf2, 0xef, 0xe9)
}

/// What a place is, as far as its pin tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceKind {
    Health,
    Food,
    Beauty,
    Shop,
    Office,
    Other,
}

impl PlaceKind {
    pub const ALL: [Self; 6] = [
        Self::Health,
        Self::Food,
        Self::Beauty,
        Self::Shop,
        Self::Office,
        Self::Other,
    ];

    #[must_use]
    pub fn color(self) -> Color {
        match self {
            Self::Health => Color::srgb_u8(0xc2, 0x2f, 0x3d),
            Self::Food => Color::srgb_u8(0xc9, 0x62, 0x0c),
            Self::Beauty => Color::srgb_u8(0x9c, 0x36, 0xb5),
            Self::Shop => Color::srgb_u8(0x36, 0x4f, 0xc7),
            Self::Office => Color::srgb_u8(0x49, 0x50, 0x57),
            Self::Other => Color::srgb_u8(0x2b, 0x7a, 0x4b),
        }
    }

    #[must_use]
    pub fn icon(self) -> &'static Icon {
        match self {
            Self::Health => &icons::HEALTH,
            Self::Food => &icons::FOOD,
            Self::Beauty => &icons::BEAUTY,
            Self::Shop => &icons::SHOP,
            Self::Office => &icons::OFFICE,
            Self::Other => &icons::OTHER,
        }
    }
}

/// How long ago somebody last changed a place on OpenStreetMap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Age {
    Months,
    Years,
    /// Three years or more.
    Long,
}

impl Age {
    pub const ALL: [Self; 3] = [Self::Months, Self::Years, Self::Long];

    /// Darker with the time, so that they can be told apart without seeing the hue.
    #[must_use]
    pub fn color(self) -> Color {
        match self {
            Self::Months => Color::srgb_u8(0xc9, 0x8a, 0x00),
            Self::Years => Color::srgb_u8(0xd0, 0x45, 0x0c),
            Self::Long => Color::srgb_u8(0x86, 0x10, 0x2a),
        }
    }
}

/// A pin that says how old a place is, instead of what it is. The icon still does.
#[must_use]
pub fn aged_pin(kind: PlaceKind, age: Age, side: f32, is_chosen: bool) -> El {
    pin(kind, age.color(), side, is_chosen)
}

/// A round pin, `side` wide. Below the size of [`PIN`], it has no icon.
#[must_use]
pub fn place_pin(kind: PlaceKind, side: f32, is_chosen: bool) -> El {
    pin(kind, kind.color(), side, is_chosen)
}

fn pin(kind: PlaceKind, color: Color, side: f32, is_chosen: bool) -> El {
    let color = if is_chosen { Color::BLACK } else { color };
    let pin = el()
        .size(side, side)
        .radius(side / 2.0)
        .center()
        .fill(color)
        .border(if side < PIN { 2.0 } else { 2.5 }, Color::WHITE)
        .shadow(1.0, 4.0, Color::BLACK.alpha(0.35));
    if side < PIN {
        return pin;
    }
    pin.child(icon(kind.icon(), side * 0.54).color(Color::WHITE))
}

/// The main action, directly on the map. It is dark in dark mode too, because a light one would hardly
/// show there.
#[must_use]
pub fn map_button(t: &Theme, key: &str, words: &str) -> El {
    floating(button(&Theme::new(false, t.size), key, words))
}

/// A button on the map with only an icon. `words` say what it does to those who cannot see it. While
/// `is_on`, it is in the other colours.
#[must_use]
pub fn map_tool(t: &Theme, key: &str, words: &str, sign: &'static Icon, is_on: bool) -> El {
    let (back, front) = if is_on {
        (t.text, t.bg)
    } else {
        (t.raised, t.text)
    };
    let tool = el()
        .key(key.to_owned())
        .label(words.to_owned())
        .size(TOOL, TOOL)
        .center()
        .radius(ROW_RADIUS)
        .fill(back)
        .press_scale(0.94)
        .child(icon(sign, 22.0).color(front));
    // In dark mode, the other colours are light like the map, so the edge has the colour of
    // `map_button`. In light mode, the whole button has it already.
    floating(if is_on {
        tool.border(3.0, Theme::new(false, t.size).text)
    } else {
        tool
    })
}
