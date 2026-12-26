//! Pins on the map. The map is light in dark mode too, so their colours never change.

use rune::{Color, El, Icon, el, icon};

use crate::icons;

/// Size of a pin with an icon, of the chosen one, and of a dot, for a map that shows more.
pub const PIN: f32 = 30.0;
pub const CHOSEN_PIN: f32 = 42.0;
pub const DOT: f32 = 14.0;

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

/// A round pin, `side` wide. Below the size of [`PIN`], it has no icon.
#[must_use]
pub fn place_pin(kind: PlaceKind, side: f32, is_chosen: bool) -> El {
    let color = if is_chosen {
        Color::BLACK
    } else {
        kind.color()
    };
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
