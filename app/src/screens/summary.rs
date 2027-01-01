//! What an edit does, on the photo and in the history.

use pinhole_core::data::Deed;
use pinhole_design::{
    Alert, BODY, CHOSEN, HoursLook, INNER_RADIUS, SMALL, Theme, breaking, hours, hours_label,
    icons::{ERROR, MINUS, PENCIL, PLUS, WARNING},
};
use rune::{Color, El, col, el, icon, row, text};

use crate::{
    details::{Detail, Fate, Line},
    review,
};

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
        .radius(INNER_RADIUS)
        .fill(back)
        .child(mark)
        .child(words(t, detail, Some(status), false).grow(1.0).min_w(0.0))
}

/// What happens to a line as a whole. Another type can have another key, which removes one tag and adds
/// another.
fn deed_of(line: &Line) -> Option<Deed> {
    let mut deeds = line.details.iter().filter_map(|detail| detail.fate.deed());
    let first = deeds.next()?;
    Some(if deeds.all(|deed| deed == first) {
        first
    } else {
        Deed::Changed
    })
}

/// The same while the mapper checks it. The `button` takes the place of the word about what happens,
/// which the mark and the colour say as well.
pub(super) fn line(t: &Theme, line: &Line, button: Option<El>, from_map: bool) -> El {
    let deed = deed_of(line);
    let back = deed.map_or(Color::TRANSPARENT, |deed| appearance(t, deed).0);
    let sign = deed.map_or_else(|| el().size(MARK, MARK), |deed| mark(t, deed, MARK));
    let status = |detail: &Detail| match (detail.fate.deed(), detail.note) {
        (_, Some(note)) => note,
        (Some(deed), None) if button.is_none() => appearance(t, deed).2,
        _ => "",
    };
    let all = line.details.iter().map(|detail| {
        let word = text(status(detail)).font(t.font(SMALL));
        words(t, detail, Some(word.color(t.text_secondary)), from_map).w_full()
    });
    let hints = line.step.as_ref().filter(|_| button.is_some());
    let hints = hints.map(review::hints).unwrap_or_default();
    let labels = line.details.iter().map(|detail| {
        let deed = detail.fate.deed().map(|deed| appearance(t, deed).2);
        let word = [deed, detail.note].into_iter().flatten();
        label(detail, &word.collect::<Vec<_>>().join(", "))
    });
    let labels = labels.chain(hints.iter().map(|(_, words)| words.clone()));
    let labels = labels.collect::<Vec<_>>().join(". ");
    let hints = hints.into_iter().map(|(kind, words)| hint(t, kind, words));
    row()
        .label(labels)
        .w_full()
        .pl(EDGE)
        .pr(if button.is_some() { 2.0 } else { EDGE })
        .gap(if button.is_some() { 4.0 } else { 0.0 })
        .items_center()
        .radius(INNER_RADIUS)
        .fill(back)
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .py(if deed.is_some() { 8.0 } else { 6.0 })
                .gap(10.0)
                .items_start()
                .child(sign)
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(6.0)
                        .children(all)
                        .children(hints),
                ),
        )
        .children(button)
}

/// Why to look twice, where there is no room for an alert.
fn hint(t: &Theme, kind: Alert, words: String) -> El {
    let (sign, color) = match kind {
        Alert::Warning => (&WARNING, t.waiting),
        Alert::Error => (&ERROR, t.danger),
    };
    let words = text(words).font(t.font(SMALL)).color(t.text);
    row()
        .w_full()
        .gap(5.0)
        .items_start()
        .child(icon(sign, 15.0).color(color))
        .child(words.grow(1.0).min_w(0.0).wrap())
}

/// For a whole object added or deleted, the heading carries the mark once.
pub(super) fn group(t: &Theme, deed: Deed, all: &[Detail]) -> El {
    let (back, _, word) = appearance(t, deed);
    let lines = all.iter().map(|detail| {
        words(t, detail, None, false)
            .w_full()
            .label(label(detail, word))
    });
    col()
        .w_full()
        .padding(EDGE)
        .gap(8.0)
        .radius(INNER_RADIUS)
        .fill(back)
        .children(lines)
}

fn label(detail: &Detail, word: &str) -> String {
    let values = [&detail.old, &detail.new].into_iter().flatten();
    let values = values.cloned().chain(hours_label(&detail.hours));
    let values = values.collect::<Vec<_>>().join(", ");
    format!("{}, {word}: {values}", detail.key)
}

fn words(t: &Theme, detail: &Detail, status: Option<El>, from_map: bool) -> El {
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
        None if from_map => (BODY, t.text),
        None => (BODY, t.text_secondary),
    };
    let is_left_out = detail.fate == Fate::Stays && detail.note == Some("Left out");
    let new = detail.new.as_ref().map(|new| {
        if is_left_out {
            return gone(t, new);
        }
        let words = text(new.clone()).font(t.font(font)).color(color);
        words.w_full().wrap_anywhere()
    });
    col()
        .gap(2.0)
        .child(top)
        .children(detail.old.as_ref().map(|old| gone(t, old)))
        .children((!detail.hours.is_empty()).then(|| {
            let look = if deed.is_some() || from_map {
                HoursLook::Usual
            } else {
                HoursLook::Quiet
            };
            hours(t, look, &detail.hours)
        }))
        .children(new)
}
