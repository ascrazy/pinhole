//! The parts that screens are made of. What a tap does is up to the screen.

use rune::{
    Autocapitalize, Color, El, EnterKeyHint, TextEdit, TextStyle, Tx, el, row, text, text_input,
};

use crate::theme::{BODY, INPUT, NAME, SMALL, Theme};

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
        .h(52.0)
        .center()
        .radius(14.0)
        .fill(back)
        .press_scale(0.98)
        .child(text(words.to_owned()).font(NAME).color(front))
}

/// A less prominent action.
#[must_use]
pub fn quiet_button(t: &Theme, key: &str, words: &str) -> El {
    el().key(key.to_owned())
        .label(words.to_owned())
        .w_full()
        .h(44.0)
        .center()
        .press_scale(0.98)
        .child(text(words.to_owned()).font(BODY).color(t.text_secondary))
}

/// One of two smaller buttons next to each other.
#[must_use]
pub fn half(t: &Theme, key: &str, words: &str) -> El {
    el().key(key.to_owned())
        .label(words.to_owned())
        .grow(1.0)
        .flex_basis(0.0)
        .h(46.0)
        .center()
        .radius(13.0)
        .fill(t.card)
        .press_scale(0.98)
        .child(text(words.to_owned()).font(BODY).color(t.text))
}

/// Less prominent than the main button, and just as high.
#[must_use]
pub fn plain_button(t: &Theme, key: &str, words: &str) -> El {
    el().key(key.to_owned())
        .label(words.to_owned())
        .h(52.0)
        .center()
        .radius(14.0)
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
