//! The button with three dots, the menu that it opens, and the menu below a title.

use rune::{Color, El, Transition, Tx, Vec2, col, el, icon, row, text};

use crate::{
    components::raised,
    drawer::beside,
    icons::DOTS,
    sizes::{CARD_RADIUS, MARGIN},
    theme::{BODY, CHOSEN, Theme},
};

/// Between the edge of a `title_menu` and what is in it.
const INSET: f32 = 6.0;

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

/// One of several lists in a `title_menu`, with how many things are in it. A `dot` says that something
/// in it needs a look.
#[must_use]
pub fn menu_choice(
    t: &Theme,
    key: &str,
    words: &str,
    number: usize,
    is_chosen: bool,
    dot: Option<Color>,
) -> El {
    let font = if is_chosen { CHOSEN } else { BODY };
    let dot = dot.map(|color| el().size(8.0, 8.0).radius(4.0).fill(color));
    let choice = row()
        .key(key.to_owned())
        .role("radio")
        .checked(is_chosen)
        .label(format!("{words}, {number}"))
        .w_full()
        .min_h(t.size.high(48.0, BODY))
        .px(18.0 - INSET)
        // Inside the corners of the menu.
        .radius(CARD_RADIUS - INSET)
        .gap(8.0)
        .items_center()
        .child(text(words.to_owned()).font(t.font(font)).color(t.text))
        .children(dot)
        .child(el().grow(1.0))
        .child(
            text(number.to_string())
                .font(t.font(BODY))
                .color(t.text_secondary),
        );
    if is_chosen {
        choice.fill(t.control_track)
    } else {
        choice
    }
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
    open(
        t,
        width,
        "More",
        [None, Some(top), Some(MARGIN)],
        close,
        items,
    )
}

/// The same at the left edge, below a title that is the button. `name` is what screen readers call it.
/// For each line, it has a `menu_choice`.
#[must_use]
pub fn title_menu<S: 'static>(
    t: &Theme,
    width: f32,
    top: f32,
    name: &str,
    close: impl Fn(&mut S, &mut Tx) + 'static,
    items: Vec<El>,
) -> Vec<El> {
    let items = col().w_full().padding(INSET).children(items);
    open(
        t,
        width,
        name,
        [Some(MARGIN), Some(top), None],
        close,
        vec![items],
    )
}

fn open<S: 'static>(
    t: &Theme,
    width: f32,
    name: &str,
    [left, top, right]: [Option<f32>; 3],
    close: impl Fn(&mut S, &mut Tx) + 'static,
    items: Vec<El>,
) -> Vec<El> {
    let corner = if left.is_some() { 0.0 } else { 1.0 };
    let card = col()
        .key("menu")
        .label(name.to_owned())
        .pin(left, top, right, None)
        .w(t.size.wide(230.0, BODY).min(width - 2.0 * MARGIN))
        .radius(CARD_RADIUS)
        .border(1.0, t.control_track)
        .modal_trap()
        // Out of the button.
        .transition(Transition::scale_anchor(0.9, Vec2::new(corner, 0.0)));
    vec![beside("menu", 0.0, close), raised(t, card).children(items)]
}
