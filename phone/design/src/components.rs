//! The parts that screens are made of. What a tap does is up to the screen.

use rune::{
    Align, Autocapitalize, Color, El, EnterKeyHint, TextEdit, TextStyle, Tx, col, el, icon, row,
    text, text::measure, text_input,
};
use rune_kit::{Kit, Spinner};

use crate::{
    icons::{ERROR, NEXT, WARNING},
    sizes::{BUTTON_HEIGHT, COMPACT_HEIGHT, MARGIN, ROW_RADIUS},
    theme::{BODY, HEADING, INPUT, NAME, SMALL, TIMES, TIMES_BOLD, Theme},
};

/// Width of a column of opening hours.
pub const TIMES_WIDTH: f32 = 112.0;

/// The edges of a message.
const MESSAGE_SIDE: f32 = 16.0;
const MESSAGE_TOP: f32 = 11.0;
/// The dot in a message, and the space beside it.
const MESSAGE_DOT: f32 = 8.0;
const MESSAGE_GAP: f32 = 9.0;

/// The way back at the top of a page, with the name of the page it leads to. Below it, there is
/// `TOP_GAP`.
#[must_use]
pub fn back(t: &Theme, key: &str, to: &str) -> El {
    let words = text(format!("‹ {to}")).font(NAME).color(t.text_secondary);
    el().key(key.to_owned())
        .label(format!("Back to {to}"))
        .shrink()
        .mx(8.0)
        .mt(8.0)
        .h(44.0)
        .px(8.0)
        .center()
        .child(words.truncate())
}

/// The title of a page, with details below it if there are any.
#[must_use]
pub fn page_title(t: &Theme, words: impl Into<String>, details: Option<String>) -> El {
    let title = text(words.into()).font(HEADING).color(t.text);
    col()
        .w_full()
        .px(MARGIN)
        .gap(2.0)
        .child(title.w_full().wrap())
        .children(details.map(|details| soft(t, details)))
}

/// The main action.
#[must_use]
pub fn button(t: &Theme, key: &str, words: &str) -> El {
    filled(key, words, t.text, t.bg)
}

/// Sends something to OpenStreetMap. No other button has this colour.
#[must_use]
pub fn send_button(t: &Theme, key: &str, words: &str) -> El {
    filled(key, words, t.action, t.on_color)
}

/// A main button in other colours.
#[must_use]
pub fn filled(key: &str, words: &str, back: Color, front: Color) -> El {
    el().key(key.to_owned())
        .label(words.to_owned())
        .w_full()
        .h(BUTTON_HEIGHT)
        .center()
        .radius(ROW_RADIUS)
        .fill(back)
        .press_scale(0.98)
        .child(text(words.to_owned()).font(NAME).color(front))
}

/// A button that cannot be used now. Its words can still say what to do, so they stay readable.
#[must_use]
pub fn disabled(button: El) -> El {
    button.opacity(0.45)
}

/// A less prominent action.
#[must_use]
pub fn quiet_button(key: &str, words: &str, color: Color) -> El {
    el().key(key.to_owned())
        .label(words.to_owned())
        .w_full()
        .h(44.0)
        .center()
        .press_scale(0.98)
        .child(text(words.to_owned()).font(BODY).color(color))
}

/// One of two smaller buttons next to each other.
#[must_use]
pub fn half(t: &Theme, key: &str, words: &str) -> El {
    el().key(key.to_owned())
        .label(words.to_owned())
        .grow(1.0)
        .flex_basis(0.0)
        .h(COMPACT_HEIGHT)
        .center()
        .radius(ROW_RADIUS)
        .fill(t.card)
        .press_scale(0.98)
        .child(text(words.to_owned()).font(BODY).color(t.text))
}

/// Less prominent than the main button, and just as high.
#[must_use]
pub fn plain_button(t: &Theme, key: &str, words: &str) -> El {
    el().key(key.to_owned())
        .label(words.to_owned())
        .h(BUTTON_HEIGHT)
        .center()
        .radius(ROW_RADIUS)
        .fill(t.card)
        .press_scale(0.98)
        .child(text(words.to_owned()).font(BODY).color(t.text))
}

/// One of several answers next to each other.
#[must_use]
pub fn option(t: &Theme, key: String, words: &str, chosen: bool) -> El {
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

/// A line to write in. The element itself has the given key, so that it can be focused.
pub fn field<S: 'static>(
    t: &Theme,
    key: &str,
    hint: &str,
    edit: &TextEdit,
    lens: fn(&mut S) -> &mut TextEdit,
    submit: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let input = text_input(edit, INPUT)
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

/// A sentence that explains something.
#[must_use]
pub fn soft(t: &Theme, words: impl Into<String>) -> El {
    text(words.into())
        .font(BODY)
        .color(t.text_secondary)
        .w_full()
        .wrap()
}

/// Which kind of alert it is. What counts is whether the mapper has to do something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alert {
    /// Something to look at twice, or something that is delayed while the app goes on by itself.
    Warning,
    /// Something failed or is not possible, and it stays that way until the mapper does something,
    /// such as trying again or writing something else.
    Error,
}

/// Says in the middle of a page what to look at twice, or what went wrong. What only explains
/// something is `soft` instead, so that this stays rare enough to be noticed.
#[must_use]
pub fn alert(t: &Theme, kind: Alert, words: impl Into<String>) -> El {
    let (back, sign) = match kind {
        Alert::Warning => (t.warning_back, warning(t, 18.0)),
        Alert::Error => (t.error_back, icon(&ERROR, 18.0).color(t.danger)),
    };
    let words = text(words.into()).font(BODY).color(t.text);
    row()
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(8.0)
        .items_center()
        .radius(12.0)
        .fill(back)
        .child(sign)
        .child(words.grow(1.0).min_w(0.0).wrap())
}

/// The sign of a warning, for where there is no room for one.
#[must_use]
pub fn warning(t: &Theme, size: f32) -> El {
    icon(&WARNING, size).color(t.waiting)
}

/// The same in the middle of a page.
#[must_use]
pub fn centered(t: &Theme, words: impl Into<String>, font: TextStyle) -> El {
    text(words.into())
        .font(font)
        .color(t.text_secondary)
        .align(Align::Center)
        .max_w(310.0)
        .wrap()
}

/// The place for what a page says instead of its content. It is the same on all pages, so that
/// nothing moves when a page turns out to be empty.
#[must_use]
pub fn middle() -> El {
    col().w_full().pt(64.0).items_center()
}

/// Says that there is nothing here, and why.
#[must_use]
pub fn empty(t: &Theme, title: Option<&str>, words: impl Into<String>) -> El {
    middle()
        .gap(4.0)
        .children(title.map(|title| text(title.to_owned()).font(NAME).color(t.text)))
        .child(centered(t, words, BODY))
}

/// Says what the app waits for. For a whole page, it goes into `middle`.
#[must_use]
pub fn loading(t: &Theme, kit: &Kit, words: &str) -> El {
    let spinner = Spinner::new().size(18.0).color(t.text_secondary).build(kit);
    let words = text(words.to_owned()).font(BODY).color(t.text_secondary);
    row()
        .gap(10.0)
        .items_center()
        .child(spinner)
        .child(words.shrink().wrap())
}

/// Days and their opening hours, with what they were before. Several times in a day go below each
/// other.
#[must_use]
pub fn times_row(t: &Theme, days: &str, old: Option<&str>, new: &str, bold: bool) -> El {
    let days = text(days.to_owned()).font(TIMES).color(t.text);
    let column = |words: El| {
        let words = words.shrink().min_w(0.0).align(Align::End).wrap();
        row().w(TIMES_WIDTH).justify_end().child(words)
    };
    let old = old.map(|old| {
        let words = text(old.to_owned()).font(TIMES).color(t.text_secondary);
        column(words.strike(0, old.len(), None))
    });
    let font = if bold { TIMES_BOLD } else { TIMES };
    row()
        .w_full()
        .gap(8.0)
        .child(days.grow(1.0).min_w(0.0).wrap())
        .children(old)
        .child(column(text(new.to_owned()).font(font).color(t.text)))
}

/// At the end of a line that opens a page.
#[must_use]
pub fn arrow(t: &Theme) -> El {
    icon(&NEXT, 16.0).color(t.text_secondary).opacity(0.6)
}

/// A small dark label.
#[must_use]
pub fn pill(t: &Theme, words: impl Into<String>) -> El {
    el().px(9.0)
        .py(3.0)
        .radius(99.0)
        .fill(t.text)
        .child(text(words.into()).font(SMALL).color(t.bg))
}

/// The first letter of the name, as a picture of the mapper.
#[must_use]
pub fn portrait(t: &Theme, name: &str, size: f32) -> El {
    let letter: String = name.chars().take(1).flat_map(char::to_uppercase).collect();
    let font = TextStyle::new(size * 0.42, 600.0);
    el().size(size, size)
        .center()
        .radius(size / 2.0)
        .fill(t.brand)
        .child(text(letter).font(font).color(t.on_color))
}

/// A line of a menu.
#[must_use]
pub fn menu_item(key: &str, words: &str, color: Color) -> El {
    row()
        .key(key.to_owned())
        .label(words.to_owned())
        .w_full()
        .h(52.0)
        .px(18.0)
        .items_center()
        .child(text(words.to_owned()).font(BODY).color(color))
}

/// Says something above a page. A `dot` in a colour is for what goes on. What is below a message that
/// stays can never be read, so a list ends with room for it: see `message_height`.
#[must_use]
pub fn message(t: &Theme, key: &str, words: impl Into<String>, dot: Option<Color>) -> El {
    let words = words.into();
    let dot = dot.map(|color| {
        el().size(MESSAGE_DOT, MESSAGE_DOT)
            .radius(MESSAGE_DOT / 2.0)
            .fill(color)
    });
    let card = row()
        .key(key.to_owned())
        .label(words.clone())
        .max_w_full()
        .px(MESSAGE_SIDE)
        .py(MESSAGE_TOP)
        .gap(MESSAGE_GAP)
        .items_center()
        .radius(20.0);
    raised(t, card)
        .children(dot)
        .child(text(words).font(SMALL).color(t.text).shrink().wrap())
}

/// How high a message with a dot is in a place that is `width` wide. Without a dot, it is not higher.
#[must_use]
pub fn message_height(words: &str, width: f32) -> f32 {
    let width = width - 2.0 * MESSAGE_SIDE - MESSAGE_DOT - MESSAGE_GAP;
    measure(words, &[], SMALL, Some(width.max(1.0))).1 + 2.0 * MESSAGE_TOP
}

/// Something that floats above the page, in the colour for it.
#[must_use]
pub fn raised(t: &Theme, element: El) -> El {
    floating(element.fill(t.raised))
}

/// Something that floats above the page and has a colour of its own.
#[must_use]
pub fn floating(element: El) -> El {
    element.shadow(3.0, 14.0, Color::BLACK.alpha(0.22))
}
