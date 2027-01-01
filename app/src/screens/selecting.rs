//! The bar for selected photos. It takes the place of everything else that floats above the grid.

use pinhole_design::{
    CARD_RADIUS, CHOSEN, COMPACT_HEIGHT, Confirmation, Effect, INNER_RADIUS, MARGIN, NAME, Theme,
    floating,
    icons::{CLOSE, TICK},
    rising,
};
use rune::{BackGestureEvent, Color, El, Tx, col, el, icon, row, text};

use crate::{
    app::{Ask, State, Ui},
    labels::count,
};

/// Around the buttons.
const EDGE: f32 = 9.0;
const GAP: f32 = 4.0;
/// Beside the words on a button.
const SIDE: f32 = 14.0;
/// What a finger needs.
const CLOSE_SIDE: f32 = 48.0;
/// The most that the bar usually has to say.
const LONGEST: &str = "888 selected";
/// The round mark on a photo.
const MARK: f32 = 24.0;
/// How much smaller a selected photo is, on each side.
pub(super) const INSET: f32 = 9.0;

/// Whether everything fits beside each other. With large text on a small phone, the buttons get their own row.
/// It does not depend on which buttons there are, so that the bar keeps its height.
fn is_one_row(ui: &Ui) -> bool {
    let size = ui.theme.size;
    let button = |words| size.width_of(words, CHOSEN) + 2.0 * SIDE;
    let needed = EDGE
        + CLOSE_SIDE
        + size.width_of(LONGEST, NAME)
        + button("Skip")
        + button("Delete")
        + 2.0 * GAP
        + EDGE;
    needed <= ui.width - 2.0 * MARGIN
}

fn button_height(t: &Theme) -> f32 {
    t.size.high(COMPACT_HEIGHT, CHOSEN)
}

pub(super) fn height(ui: &Ui) -> f32 {
    let t = &ui.theme;
    let buttons = button_height(t) + 2.0 * EDGE;
    if is_one_row(ui) {
        buttons
    } else {
        buttons + t.size.high(CLOSE_SIDE, NAME)
    }
}

/// How many photos are selected, and what can be done with them.
pub(super) fn bar(s: &State, ui: &Ui) -> El {
    let t = &ui.theme;
    let is_one_row = is_one_row(ui);
    let button = |key: &str, words: &str, label: &str, front: Color| {
        let button = el()
            .key(key.to_owned())
            .label(label.to_owned())
            .h(button_height(t))
            .px(SIDE)
            .center()
            .radius(INNER_RADIUS)
            .press_scale(0.97)
            .child(text(words.to_owned()).font(t.font(CHOSEN)).color(front));
        if is_one_row { button } else { button.grow(1.0) }
    };
    let close = el()
        .key("stop-selecting")
        .label("Stop selecting")
        .size(CLOSE_SIDE, CLOSE_SIDE)
        .center()
        .press_scale(0.9)
        .child(icon(&CLOSE, 18.0).color(t.bg))
        .on_press(|s: &mut State| s.selected.clear());
    let number = text(format!("{} selected", s.selected.len()))
        .key("selected-number")
        .font(t.font(NAME))
        .color(t.bg)
        .grow(1.0)
        .min_w(0.0)
        .truncate();
    let skip = s.can_skip_selected().then(|| {
        button("skip-selected", "Skip", "Skip selected photos", t.bg)
            .on_press(|s: &mut State| s.skip_selected())
    });
    let delete = button(
        "delete-selected",
        "Delete",
        "Delete selected photos",
        t.on_color,
    )
    .fill(t.danger)
    .on_press(|s: &mut State| s.remove_selected());
    let words = row().items_center().child(close).child(number);
    let buttons = row().gap(GAP).items_center().children(skip).child(delete);
    let content = if is_one_row {
        row()
            .w_full()
            .h_full()
            .gap(GAP)
            .items_center()
            .child(words.grow(1.0).min_w(0.0))
            .child(buttons)
    } else {
        col()
            .w_full()
            .h_full()
            .justify_between()
            .child(words.w_full().h(t.size.high(CLOSE_SIDE, NAME)))
            .child(buttons.w_full())
    };
    // Without this, a tap between the buttons would reach the photo below.
    let shield = el()
        .key("selection-shield")
        .a11y_hidden()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .on_press(|_: &mut State| {});
    floating(
        el().key("selection")
            .w_full()
            .h(height(ui))
            .padding(EDGE)
            .radius(CARD_RADIUS)
            .fill(t.text),
    )
    .transition(rising())
    .on_back_gesture(|s: &mut State, event, _: &mut Tx| {
        if matches!(event, BackGestureEvent::Committed) {
            s.selected.clear();
        }
        true
    })
    .child(shield)
    .child(content)
}

/// Whether a photo is selected, in the corner that nothing else uses.
pub(super) fn mark(t: &Theme, is_selected: bool) -> El {
    let from_edge = if is_selected { 3.0 } else { 6.0 };
    let mark = el()
        .pin(Some(from_edge), Some(from_edge), None, None)
        .size(MARK, MARK)
        .radius(MARK / 2.0)
        .center();
    if is_selected {
        mark.fill(t.text)
            .border(2.0, t.bg)
            .child(icon(&TICK, 14.0).color(t.bg))
    } else {
        // It has to be seen on any photo.
        mark.fill(Color::BLACK.alpha(0.3)).border(2.0, Color::WHITE)
    }
}

/// Asks before all selected photos are deleted.
pub(super) fn question(s: &State, ui: &Ui) -> Vec<El> {
    let number = s.selected.len();
    let is_one = number == 1;
    let what = if is_one {
        "this photo".into()
    } else {
        count(number, "photo")
    };
    let (they_are, them) = if is_one {
        ("It is", "it")
    } else {
        ("They are", "them")
    };
    let decided = if s.is_selection_on_map() {
        ". What you published stays on OpenStreetMap".into()
    } else {
        format!(", with everything you decided about {them}")
    };
    let asked = Confirmation {
        title: &format!("Delete {what}?"),
        words: format!("{they_are} deleted from Pinhole{decided}. This cannot be undone."),
        confirm: &format!("Delete {what}"),
        cancel: &format!("Keep {them}"),
        effect: Effect::Destroy,
    };
    super::ask(ui, &Ask::RemoveSelected, asked)
}
