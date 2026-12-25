//! The screens, and what they share.

mod check;
mod choose;
pub mod map;
pub mod photo;
pub mod send;
pub mod walk;
pub mod walks;

use rune::{
    Autocapitalize, Color, El, EnterKeyHint, SurfaceFit, TextEdit, TextStyle, Tx, col, el, row,
    text, text_input, tok::Theme,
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

/// Something that floats above the page.
fn floating(element: El) -> El {
    element.shadow(3.0, 14.0, Color::BLACK.alpha(0.22))
}

/// What went wrong, if anything. Tapping a notice hides it, and tapping the line about the
/// connection says why.
fn messages(s: &State, ui: &Ui, page: &str, with_offline: bool) -> El {
    let t = &ui.theme;
    let mut list = col().w_full().gap(8.0).items_center();
    let card = |key: &str| {
        floating(
            row()
                .key(format!("{page}-{key}"))
                .max_w_full()
                .px(16.0)
                .py(11.0)
                .gap(9.0)
                .items_center()
                .radius(20.0)
                .fill(t.card),
        )
    };
    let small = |words: String| text(words).font(SMALL).color(t.text).shrink().wrap();
    if let Some(notice) = &s.notice {
        list = list.child(
            card("notice")
                .label(format!("Hide: {notice}"))
                .child(small(notice.clone()))
                .on_press(|s: &mut State| s.notice = None),
        );
    }
    if let Some(why) = s.offline.as_ref().filter(|_| with_offline) {
        let words = if s.offline_details {
            format!("No connection to the server: {why}")
        } else {
            "No connection to the server".into()
        };
        let dot = el()
            .size(8.0, 8.0)
            .radius(4.0)
            .fill(Color::srgb_u8(0xe6, 0x7e, 0x00));
        list = list.child(
            card("offline")
                .label(words.clone())
                .child(dot)
                .child(small(words))
                .on_press(|s: &mut State| s.offline_details = !s.offline_details),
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
