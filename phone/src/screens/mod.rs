//! The screens, and what they share.

pub mod account;
mod check;
mod choose;
pub mod edits;
pub mod locked;
pub mod map;
pub mod photo;
pub mod walk;
pub mod walks;

use rune::{
    Autocapitalize, BackGestureEvent, Color, El, EnterKeyHint, Icon, SurfaceFit, TextEdit,
    TextStyle, Transition, Tx, Vec2, col, el, icon, row, text, text_input, tok::Theme,
};
use rune_kit::Spinner;

use crate::{
    app::{Menu, State, Ui},
    cells::Cell,
    review::title,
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
    filled(key, words, t.text, t.bg)
}

/// Who made the map, and under which licence.
const COPYRIGHT: &str = "https://www.openstreetmap.org/copyright";

/// Sends something to OpenStreetMap. No other button has this colour.
fn send_button(key: &str, words: &str) -> El {
    filled(key, words, blue(), Color::WHITE)
}

fn filled(key: &str, words: &str, back: Color, front: Color) -> El {
    el().key(key.to_owned())
        .label(words.to_owned())
        .w_full()
        .h(52.0)
        .center()
        .radius(14.0)
        .fill(back)
        .press_scale(0.98)
        .child(text(words.to_owned()).font(NAME).color(front))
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
    let input = text_input(edit, TextStyle::new(17.0, 400.0))
        .key(key.to_owned())
        .label(hint.to_owned())
        .color(t.text)
        .placeholder(hint.to_owned(), t.text_secondary)
        .autocorrect(false)
        .autocapitalize(Autocapitalize::None)
        .w_full()
        .enter_key_hint(EnterKeyHint::Done)
        .on_edit(lens)
        .single_line()
        .on_submit(submit);
    row()
        .w_full()
        .min_h(48.0)
        .px(12.0)
        .py(10.0)
        .items_center()
        .radius(12.0)
        .fill(t.bg)
        .border(1.5, t.text_secondary)
        .child(input)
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
    row().shrink().px(8.0).pt(8.0).child(
        el().key(format!("{page}-back"))
            .shrink()
            .label(format!("Back to {to}"))
            .h(44.0)
            .px(8.0)
            .center()
            .child(
                text(format!("‹ {to}"))
                    .font(NAME)
                    .color(t.text_secondary)
                    .truncate(),
            )
            .on_press(|s: &mut State, tx: &mut Tx| s.back(tx)),
    )
}

/// Something that floats above the page.
fn floating(element: El) -> El {
    element.shadow(3.0, 14.0, Color::BLACK.alpha(0.22))
}

/// Opens and closes a menu.
fn dots(t: &Theme, menu: Menu) -> El {
    let key = match menu {
        Menu::Walk => "walk-menu",
        Menu::Photo => "photo-menu",
    };
    el().key(key)
        .label("More")
        .center()
        .press_scale(0.94)
        .child(icon(&DOTS, 22.0).color(t.text_secondary))
        .on_press(move |s: &mut State| {
            s.menu = if s.menu == Some(menu) {
                None
            } else {
                Some(menu)
            };
        })
}

/// An open menu. `place` puts it next to its button, from whose corner it grows. A tap elsewhere
/// closes it, and so does going back.
fn menu(t: &Theme, place: impl Fn(El) -> El, corner: Vec2, items: Vec<El>) -> Vec<El> {
    let card = col()
        .key("menu-card")
        .w(230.0)
        .radius(16.0)
        .fill(t.card)
        .border(1.0, t.control_track);
    vec![
        el().key("menu-away")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .on_press(|s: &mut State| s.menu = None)
            .on_back_gesture(|s: &mut State, event, _| {
                if matches!(event, BackGestureEvent::Committed) {
                    s.menu = None;
                }
                true
            }),
        floating(place(card))
            .transition(Transition::scale_anchor(0.9, corner))
            .children(items),
    ]
}

fn menu_item(key: &str, words: &str, color: Color) -> El {
    row()
        .key(key.to_owned())
        .label(words.to_owned())
        .w_full()
        .h(52.0)
        .px(18.0)
        .items_center()
        .child(text(words.to_owned()).font(BODY).color(color))
}

/// The app's own colour.
fn blue() -> Color {
    Color::srgb_u8(0x1a, 0x73, 0xe8)
}

/// For what has to wait.
fn orange() -> Color {
    Color::srgb_u8(0xe6, 0x7e, 0x00)
}

/// For what cannot be undone.
fn red() -> Color {
    Color::srgb_u8(0xe0, 0x31, 0x31)
}

static DOTS: Icon = Icon {
    name: "dots",
    view: 16.0,
    body: r#"<circle cx="3" cy="8" r="1.4" fill="currentColor"/><circle cx="8" cy="8" r="1.4" fill="currentColor"/><circle cx="13" cy="8" r="1.4" fill="currentColor"/>"#,
};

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
        let dot = el().size(8.0, 8.0).radius(4.0).fill(orange());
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

/// Slides in from below, and leaves the same way.
fn rising() -> Transition {
    Transition::offset(0.0, 60.0).combined(Transition::opacity())
}

/// What the mapper was done with last, and the seconds until it is sent. Tapping it takes "Done"
/// back. When the time is over, it stays a little longer without a use.
fn countdown(s: &State, ui: &Ui, page: &str) -> Option<El> {
    let t = &ui.theme;
    let held = s.held.last()?;
    let name = title(&held.before);
    let is_over = held.left == 0;
    let bar = row()
        .key(format!("{page}-undo-{}", held.before.id))
        .label(if is_over {
            format!("Sending {name}")
        } else {
            format!("Undo: {name} is sent in {} seconds", held.left)
        })
        .items_center()
        .press_scale(0.98)
        .on_press(|s: &mut State, tx: &mut Tx| s.undo(tx));
    if page == "photo" {
        let status = bar.h(52.0).pt(8.0).gap(8.0);
        return Some(if is_over {
            status
                .child(
                    Spinner::new()
                        .size(14.0)
                        .color(t.text_secondary)
                        .build(&ui.kit),
                )
                .child(text("Sending").font(SMALL).color(t.text_secondary))
        } else {
            status
                .child(
                    text(format!("Sending in {}s", held.left))
                        .font(SMALL)
                        .color(t.text_secondary),
                )
                .child(text("Undo").font(SMALL).color(blue()))
        });
    }
    let seconds = el().size(26.0, 26.0).center();
    let seconds = if is_over {
        seconds.child(Spinner::new().size(20.0).color(t.bg).build(&ui.kit))
    } else {
        let number = text(held.left.to_string()).font(SMALL).color(t.bg);
        seconds
            .radius(13.0)
            .border(2.0, t.bg.alpha(0.55))
            .child(number)
    };
    let undo = el()
        .h(34.0)
        .px(14.0)
        .center()
        .radius(10.0)
        .fill(t.bg.alpha(0.18))
        .child(text("Undo").font(NAME).color(t.bg));
    Some(
        floating(
            bar.w_full()
                .h(54.0)
                .pl(14.0)
                .pr(10.0)
                .gap(12.0)
                .radius(16.0)
                .fill(t.text),
        )
        .transition(rising())
        .child(seconds)
        .child(
            text(format!("Sending {name}"))
                .font(BODY)
                .color(t.bg)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .children((!is_over).then_some(undo)),
    )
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
