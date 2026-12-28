//! What an edit does, on the photo and in the history.

use osm_companion_api::Deed;
use pinhole_design::{
    BODY, CHOSEN, HoursLook, SMALL, Theme, breaking, hours, hours_label,
    icons::{MINUS, PENCIL, PLUS},
};
use rune::{Color, El, col, el, icon, row, text};

use crate::details::Detail;

/// How far the colour behind a detail goes beyond its words.
pub(super) const EDGE: f32 = 8.0;
/// Side of the mark that says what happens to a detail.
pub(super) const MARK: f32 = 20.0;

/// What happened to an object, on the map and beside its name.
pub(super) fn mark(t: &Theme, deed: Deed, side: f32) -> El {
    let (color, sign) = match deed {
        Deed::Added => (t.done, &PLUS),
        Deed::Changed => (t.action, &PENCIL),
        Deed::Deleted => (t.danger, &MINUS),
    };
    el().size(side, side)
        .radius(side / 2.0)
        .center()
        .fill(color)
        .child(icon(sign, side * 0.55).color(t.on_color))
}

/// What is not on the map any more.
fn gone(t: &Theme, words: &str) -> El {
    let words = text(words.to_owned())
        .font(t.font(BODY))
        .color(t.text_secondary)
        .strike(0, words.len(), None);
    words.w_full().wrap_anywhere()
}

/// Details that can have different marks.
pub(super) fn rows() -> El {
    col().w_full().gap(3.0)
}

fn appearance(t: &Theme, deed: Deed) -> (Color, Color, &'static str) {
    match deed {
        Deed::Changed => (t.action_back, t.action_text, "Changed"),
        Deed::Added => (t.done_back, t.done_text, "Added"),
        Deed::Deleted => (t.danger_back, t.danger_text, "Removed"),
    }
}

/// A detail of the place. Only what the edit touches has a mark, a colour and dark words.
pub(super) fn detail(t: &Theme, detail: &Detail) -> El {
    let deed = detail.fate.deed();
    let (back, color, word) = match deed {
        Some(deed) => appearance(t, deed),
        None => (
            Color::TRANSPARENT,
            t.text_secondary,
            detail.note.unwrap_or_default(),
        ),
    };
    let mark = deed.map_or_else(|| el().size(MARK, MARK), |deed| mark(t, deed, MARK));
    let status = text(word).font(t.font(SMALL)).color(color);
    row()
        .label(label(detail, word))
        .w_full()
        .px(EDGE)
        .py(if deed.is_some() { 8.0 } else { 6.0 })
        .gap(10.0)
        .items_start()
        .radius(12.0)
        .fill(back)
        .child(mark)
        .child(words(t, detail, Some(status)).grow(1.0).min_w(0.0))
}

/// For a whole object added or deleted, the heading carries the mark once.
pub(super) fn group(t: &Theme, deed: Deed, all: &[Detail]) -> El {
    let (back, _, word) = appearance(t, deed);
    let lines = all
        .iter()
        .map(|detail| words(t, detail, None).w_full().label(label(detail, word)));
    col()
        .w_full()
        .padding(EDGE)
        .gap(8.0)
        .radius(12.0)
        .fill(back)
        .children(lines)
}

fn label(detail: &Detail, word: &str) -> String {
    let values = [&detail.old, &detail.new].into_iter().flatten();
    let values = values.cloned().chain(hours_label(&detail.hours));
    let values = values.collect::<Vec<_>>().join(", ");
    format!("{}, {word}: {values}", detail.key)
}

fn words(t: &Theme, detail: &Detail, status: Option<El>) -> El {
    let deed = detail.fate.deed();
    let title = text(detail.key.clone())
        .font(t.font(SMALL))
        .color(t.text_secondary)
        .shrink()
        .truncate();
    let top = breaking(t, row())
        .w_full()
        .justify_between()
        .gap(8.0)
        .child(title)
        .children(status);
    let (font, color) = match deed {
        Some(_) => (CHOSEN, t.text),
        None => (BODY, t.text_secondary),
    };
    let new = detail.new.as_ref().map(|new| {
        let words = text(new.clone()).font(t.font(font)).color(color);
        words.w_full().wrap_anywhere()
    });
    col()
        .gap(2.0)
        .child(top)
        .children(detail.old.as_ref().map(|old| gone(t, old)))
        .children((!detail.hours.is_empty()).then(|| {
            let look = if deed.is_some() {
                HoursLook::Usual
            } else {
                HoursLook::Quiet
            };
            hours(t, look, &detail.hours)
        }))
        .children(new)
}
