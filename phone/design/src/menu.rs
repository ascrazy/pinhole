//! The button with three dots, and the menu that it opens.

use rune::{El, Transition, Tx, Vec2, col, el, icon};

use crate::{
    components::raised,
    drawer::beside,
    icons::DOTS,
    sizes::{CARD_RADIUS, MARGIN},
    theme::{BODY, Theme},
};

/// Opens a menu. It belongs at the right edge of the page, because that is where the menu is.
#[must_use]
pub fn menu_button(t: &Theme, key: &str) -> El {
    el().key(key.to_owned())
        .label("More")
        .size(44.0, 44.0)
        .radius(22.0)
        .center()
        .press_scale(0.94)
        .child(icon(&DOTS, 22.0).color(t.text_secondary))
}

/// An open menu at the right edge, `top` below the top of the page, with a `menu_item` for each
/// line. Everything else is out of reach, also for screen readers. A tap beside it calls `close`,
/// and so does going back.
///
/// Both elements go at the end of a page that fills the screen, which is `width` wide.
#[must_use]
pub fn menu<S: 'static>(
    t: &Theme,
    width: f32,
    top: f32,
    close: impl Fn(&mut S, &mut Tx) + 'static,
    items: Vec<El>,
) -> Vec<El> {
    let card = col()
        .key("menu")
        .label("More")
        .pin(None, Some(top), Some(MARGIN), None)
        .w(t.size.wide(230.0, BODY).min(width - 2.0 * MARGIN))
        .radius(CARD_RADIUS)
        .border(1.0, t.control_track)
        .modal_trap()
        // Out of the button.
        .transition(Transition::scale_anchor(0.9, Vec2::new(1.0, 0.0)));
    vec![beside("menu", 0.0, close), raised(t, card).children(items)]
}
