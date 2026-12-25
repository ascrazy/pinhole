//! The screens, and what they share.

mod choose;
pub mod map;
pub mod photo;
mod review;
pub mod send;
pub mod walk;
pub mod walks;

use rune::{
    Autocapitalize, El, EnterKeyHint, SurfaceFit, TextEdit, TextStyle, Tx, col, el, row, text,
    text_input, tok::Theme,
};

use crate::{
    app::{State, Ui},
    cells::Cell,
};

const HEADING: TextStyle = TextStyle::new(28.0, 700.0);
const NAME: TextStyle = TextStyle::new(17.0, 600.0);
const BODY: TextStyle = TextStyle::new(15.0, 400.0);
const SMALL: TextStyle = TextStyle::new(13.0, 500.0);
const COVERS: usize = 6;

fn soft(t: &Theme, words: impl Into<String>) -> El {
    text(words.into())
        .font(BODY)
        .color(t.text_secondary)
        .w_full()
        .wrap()
}

fn button(t: &Theme, key: &str, words: &str) -> El {
    el().key(key.to_owned())
        .label(words.to_owned())
        .w_full()
        .h(52.0)
        .center()
        .radius(14.0)
        .fill(t.text)
        .press_scale(0.98)
        .child(text(words.to_owned()).font(NAME).color(t.bg))
}

/// A line to write in. The element itself has the given key, so that it can be focused.
fn field(
    t: &Theme,
    key: &str,
    hint: &str,
    edit: &TextEdit,
    lens: fn(&mut State) -> &mut TextEdit,
    submit: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    writing(t, key, hint, edit, lens, |input| {
        input.single_line().on_submit(submit)
    })
}

/// Like [`field`], with room for several lines.
fn writing(
    t: &Theme,
    key: &str,
    hint: &str,
    edit: &TextEdit,
    lens: fn(&mut State) -> &mut TextEdit,
    finish: impl FnOnce(El) -> El,
) -> El {
    let input = text_input(edit, TextStyle::new(17.0, 400.0))
        .key(key.to_owned())
        .label(hint.to_owned())
        .color(t.text)
        .placeholder(hint.to_owned(), t.text_secondary)
        .autocorrect(false)
        .autocapitalize(Autocapitalize::None)
        .w_full()
        .enter_key_hint(EnterKeyHint::Done)
        .on_edit(lens);
    row()
        .w_full()
        .min_h(48.0)
        .px(12.0)
        .py(10.0)
        .items_center()
        .radius(12.0)
        .fill(t.bg)
        .border(1.5, t.text_secondary)
        .child(finish(input))
}

/// A less prominent action.
fn quiet_button(t: &Theme, key: &str, words: &str) -> El {
    el().key(key.to_owned())
        .label(words.to_owned())
        .w_full()
        .h(44.0)
        .center()
        .press_scale(0.98)
        .child(text(words.to_owned()).font(BODY).color(t.text_secondary))
}

/// One of several answers next to each other.
fn option(t: &Theme, key: String, words: &str, chosen: bool) -> El {
    let (back, front) = if chosen {
        (t.text, t.bg)
    } else {
        (t.control_track, t.text)
    };
    el().key(key)
        .label(words.to_owned())
        .h(40.0)
        .px(14.0)
        .center()
        .radius(10.0)
        .fill(back)
        .press_scale(0.97)
        .child(text(words.to_owned()).font(SMALL).color(front))
}

/// One of several answers below each other, with a mark if it is chosen.
fn choice(t: &Theme, key: String, words: &str, more: Option<String>, chosen: bool) -> El {
    let mark = el().size(20.0, 20.0).radius(10.0).border(
        if chosen { 6.0 } else { 1.5 },
        if chosen { t.text } else { t.text_secondary },
    );
    let mut lines = col().grow(1.0).min_w(0.0).child(
        text(words.to_owned())
            .font(BODY)
            .color(t.text)
            .w_full()
            .wrap(),
    );
    if let Some(more) = more {
        lines = lines.child(
            text(more)
                .font(SMALL)
                .color(t.text_secondary)
                .w_full()
                .wrap(),
        );
    }
    row()
        .key(key)
        .label(words.to_owned())
        .w_full()
        .min_h(48.0)
        .px(12.0)
        .py(8.0)
        .gap(12.0)
        .items_center()
        .radius(12.0)
        .fill(t.card)
        .press_scale(0.99)
        .child(mark)
        .child(lines)
}

/// Part of a page that belongs together.
fn heading(t: &Theme, words: &str) -> El {
    text(words.to_owned()).font(NAME).color(t.text).pt(8.0)
}

/// A small dark label.
fn pill(t: &Theme, words: impl Into<String>) -> El {
    el().px(9.0)
        .py(3.0)
        .radius(99.0)
        .fill(t.text)
        .child(text(words.into()).font(SMALL).color(t.bg))
}

/// The way back, with the name of the page it leads to.
fn back(t: &Theme, page: &str, to: &str) -> El {
    row().px(8.0).pt(8.0).child(
        el().key(format!("{page}-back"))
            .label(format!("Back to {to}"))
            .h(44.0)
            .px(8.0)
            .center()
            .child(text(format!("‹ {to}")).font(NAME).color(t.text_secondary))
            .on_press(|s: &mut State, tx: &mut Tx| s.back(tx)),
    )
}

/// What went wrong, if anything. Tapping a notice hides it.
fn messages(s: &State, ui: &Ui, page: &str) -> El {
    let t = &ui.theme;
    let mut list = col().w_full().px(16.0).gap(8.0);
    let card = |key: &str| {
        col()
            .key(format!("{page}-{key}"))
            .w_full()
            .padding(12.0)
            .gap(2.0)
            .radius(12.0)
            .fill(t.card)
    };
    if let Some(why) = &s.offline {
        let detail = format!("Photos wait on this phone until it's back. ({why})");
        list = list.child(
            card("offline")
                .child(text("Can't reach the server").font(SMALL).color(t.text))
                .child(
                    text(detail)
                        .font(SMALL)
                        .color(t.text_secondary)
                        .w_full()
                        .wrap(),
                ),
        );
    }
    if let Some(notice) = &s.notice {
        list = list.child(
            card("notice")
                .label(format!("Hide: {notice}"))
                .child(
                    text(notice.clone())
                        .font(SMALL)
                        .color(t.text)
                        .w_full()
                        .wrap(),
                )
                .on_press(|s: &mut State| s.notice = None),
        );
    }
    list
}

fn thumbnail(s: &State, t: &Theme, page: &str, cell: &Cell, radius: f32) -> El {
    let square = el()
        .key(format!("{page}-{}", cell.sha256))
        .w_full()
        .aspect_ratio(1.0)
        .radius(radius)
        .fill(t.control_track);
    match s.thumbnails.get(&cell.sha256) {
        Some(image) => square.pixels_fit(image.pixels(), SurfaceFit::Fill),
        None => square,
    }
}

/// The first photo's time, from the photos themselves, so a new walk has its name at once.
fn first_time(cells: &[Cell]) -> Option<&str> {
    cells.first()?.captured_local.as_deref()
}
