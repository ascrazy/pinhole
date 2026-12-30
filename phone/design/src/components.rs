//! The parts that screens are made of. What a tap does is up to the screen.

use rune::{
    Align, Autocapitalize, Color, El, EnterKeyHint, Icon, TextEdit, Tx, col, el, icon, row, text,
    text_input,
};
use rune_kit::{Kit, Spinner};

use crate::{
    icons::{ERROR, NEXT, PERSON, PLUS, TICK, WARNING},
    sizes::{
        BUTTON_HEIGHT, CARD_RADIUS, COMPACT_HEIGHT, ICON_BUTTON, MARGIN, ROW_RADIUS, ROW_SIDE,
    },
    text_size::{Style, TextSize},
    theme::{BODY, HEADING, INPUT, NAME, SMALL, Theme},
};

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
    let words = text(format!("‹ {to}"))
        .font(t.font(NAME))
        .color(t.text_secondary);
    el().key(key.to_owned())
        .label(format!("Back to {to}"))
        .shrink()
        .mx(8.0)
        .mt(8.0)
        // The largest text still fits.
        .h(44.0)
        .px(8.0)
        .center()
        .child(words.truncate())
}

/// The title of a page.
#[must_use]
pub fn page_title(t: &Theme, words: impl Into<String>) -> El {
    let title = text(words.into()).font(t.font(HEADING)).color(t.text);
    col().w_full().px(MARGIN).child(title.w_full().wrap())
}

/// The main action.
#[must_use]
pub fn button(t: &Theme, key: &str, words: &str) -> El {
    filled(t, key, words, t.text, t.bg)
}

/// The main action of a page that is a list, floating above it in a corner. `words` are for screen
/// readers.
#[must_use]
pub fn icon_button(t: &Theme, key: &str, sign: &'static Icon, words: &str) -> El {
    floating(
        el().key(key.to_owned())
            .label(words.to_owned())
            .size(ICON_BUTTON, ICON_BUTTON)
            .radius(ICON_BUTTON / 2.0)
            .center()
            .fill(t.text)
            .press_scale(0.94)
            .child(icon(sign, 24.0).color(t.bg)),
    )
}

/// Sends something to OpenStreetMap. No other button has this colour.
#[must_use]
pub fn send_button(t: &Theme, key: &str, words: &str) -> El {
    filled(t, key, words, t.action, t.on_color)
}

/// The words on a button. With large text, they can need a second line.
fn on_button(t: &Theme, words: &str, style: Style, color: Color) -> El {
    let words = text(words.to_owned()).font(t.font(style)).color(color);
    if t.size.is_large() {
        words.align(Align::Center).shrink().min_w(0.0).wrap()
    } else {
        words
    }
}

/// A main button in other colours.
#[must_use]
pub fn filled(t: &Theme, key: &str, words: &str, back: Color, front: Color) -> El {
    el().key(key.to_owned())
        .label(words.to_owned())
        .w_full()
        .min_h(t.size.high(BUTTON_HEIGHT, NAME))
        .px(8.0)
        .py(6.0)
        .center()
        .radius(ROW_RADIUS)
        .fill(back)
        .press_scale(0.98)
        .child(on_button(t, words, NAME, front))
}

/// A button that cannot be used now. Its words can still say what to do, so they stay readable.
#[must_use]
pub fn disabled(button: El) -> El {
    button
        // Rune takes for a button what can be pressed, so this one has to say that it is one.
        .role("button")
        // TalkBack only stops at it, and says that it is off, as long as it can have the focus.
        .focusable(true)
        .aria_disabled(true)
        .opacity(0.45)
}

/// `send_button` as long as something has to be done first. The second line says what. It has the same
/// height, so that nothing moves once the button can be used.
#[must_use]
pub fn locked_send_button(t: &Theme, key: &str, words: &str, why: &str) -> El {
    let button = el()
        .key(key.to_owned())
        .label(format!("{words}: {why}"))
        .w_full()
        .h(t.size.high(BUTTON_HEIGHT, NAME))
        .px(8.0)
        .center()
        .radius(ROW_RADIUS)
        .fill(t.action.alpha(0.3))
        .press_scale(0.98);
    let line = |words: &str, style| text(words.to_owned()).font(t.font(style)).color(t.text);
    // Two lines of large text need more room than the button has.
    if t.size.is_large() {
        return button.child(line(why, NAME).shrink().min_w(0.0).truncate());
    }
    button.child(
        col()
            .items_center()
            .child(line(words, NAME))
            .child(line(why, SMALL)),
    )
}

/// Side of the round button that accepts something, and of what a finger can hit.
const TICK_SIDE: f32 = 34.0;
const TICK_ROOM: f32 = 48.0;

/// What a [`tick`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tick {
    /// It waits to be accepted.
    Open,
    /// It can be added, but nothing waits for it.
    Optional,
    /// It is accepted. Another tap takes that back.
    Accepted,
}

/// The round button at the end of a row, which accepts what the row says. `words` say what a tap does
/// to those who cannot see it.
#[must_use]
pub fn tick(t: &Theme, key: &str, words: &str, is: Tick) -> El {
    let (back, edge, front, sign) = match is {
        Tick::Open => (t.card, t.text_secondary, t.text_secondary, &TICK),
        Tick::Optional => (t.card, t.text_secondary, t.text_secondary, &PLUS),
        Tick::Accepted => (t.text, t.text, t.bg, &TICK),
    };
    el().key(key.to_owned())
        .label(words.to_owned())
        .size(TICK_ROOM, TICK_ROOM)
        .center()
        .press_scale(0.9)
        .child(
            el().size(TICK_SIDE, TICK_SIDE)
                .radius(TICK_SIDE / 2.0)
                .center()
                .fill(back)
                .border(2.0, edge)
                .child(icon(sign, 17.0).color(front)),
        )
}

/// A less prominent action.
#[must_use]
pub fn quiet_button(t: &Theme, key: &str, words: &str, color: Color) -> El {
    el().key(key.to_owned())
        .label(words.to_owned())
        .w_full()
        .min_h(t.size.high(44.0, BODY))
        .px(8.0)
        .py(6.0)
        .center()
        .press_scale(0.98)
        .child(on_button(t, words, BODY, color))
}

/// One of two smaller buttons next to each other.
#[must_use]
pub fn half(t: &Theme, key: &str, words: &str) -> El {
    el().key(key.to_owned())
        .label(words.to_owned())
        .grow(1.0)
        .flex_basis(0.0)
        .min_h(t.size.high(COMPACT_HEIGHT, BODY))
        .px(8.0)
        .py(6.0)
        .center()
        .radius(ROW_RADIUS)
        .fill(t.card)
        .press_scale(0.98)
        .child(on_button(t, words, BODY, t.text))
}

/// Less prominent than the main button, and just as high.
#[must_use]
pub fn plain_button(t: &Theme, key: &str, words: &str) -> El {
    el().key(key.to_owned())
        .label(words.to_owned())
        // As high as the main button, whose words are larger.
        .min_h(t.size.high(BUTTON_HEIGHT, NAME))
        .px(8.0)
        .py(6.0)
        .center()
        .radius(ROW_RADIUS)
        .fill(t.card)
        .press_scale(0.98)
        .child(on_button(t, words, BODY, t.text))
}

/// One of several answers next to each other. Their row has the role "radiogroup".
#[must_use]
pub fn option(t: &Theme, key: String, words: &str, chosen: bool) -> El {
    let (back, front) = if chosen {
        (t.text, t.bg)
    } else {
        (t.control_track, t.text)
    };
    el().key(key)
        .role("radio")
        .checked(chosen)
        .label(words.to_owned())
        .min_h(t.size.high(40.0, SMALL))
        .px(14.0)
        .center()
        .radius(10.0)
        .fill(back)
        .press_scale(0.97)
        .child(text(words.to_owned()).font(t.font(SMALL)).color(front))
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
    let input = text_input(edit, t.font(INPUT))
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
        .font(t.font(BODY))
        .color(t.text_secondary)
        .w_full()
        .wrap()
}

/// A remark about what is next to it, such as where a value comes from, or something that only has to
/// be there, such as a licence. A sentence that stands on its own is `soft` instead.
#[must_use]
pub fn small(t: &Theme, words: impl Into<String>) -> El {
    text(words.into())
        .font(t.font(SMALL))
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
    let words = text(words.into()).font(t.font(BODY)).color(t.text);
    row()
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(8.0)
        .items_center()
        .radius(12.0)
        .fill(back)
        .child(sign)
        .child(if t.size.is_large() {
            words.grow(1.0).min_w(0.0).wrap_anywhere()
        } else {
            words.grow(1.0).min_w(0.0).wrap()
        })
}

/// How high an alert is in a place that is `width` wide.
#[must_use]
pub fn alert_height(t: &Theme, words: &str, width: f32) -> f32 {
    // Without its icon, and the space around that and the words.
    let height = t.size.height_of(words, BODY, width - 24.0 - 18.0 - 8.0);
    height.max(18.0) + 20.0
}

/// The sign of a warning, for where there is no room for one.
#[must_use]
pub fn warning(t: &Theme, size: f32) -> El {
    icon(&WARNING, size).color(t.waiting)
}

/// The same in the middle of a page.
#[must_use]
pub fn centered(t: &Theme, words: impl Into<String>, font: Style) -> El {
    text(words.into())
        .font(t.font(font))
        .color(t.text_secondary)
        .align(Align::Center)
        .max_w(t.size.wide(310.0, font))
        .wrap()
}

/// Words that have one line and end with dots if there is no room. Large text gets a second line.
#[must_use]
pub fn shortened(t: &Theme, words: El) -> El {
    if t.size.is_large() {
        words.wrap().max_lines(2)
    } else {
        words.truncate()
    }
}

/// A row that can break when its text is large, so that nothing in it gets squeezed. Before that, its
/// parts share one line.
#[must_use]
pub fn breaking(t: &Theme, row: El) -> El {
    if t.size.is_large() {
        row.flex_wrap()
    } else {
        row
    }
}

/// The place for what a page says instead of its content. It is the same on all pages, so that
/// nothing moves when a page turns out to be empty.
#[must_use]
pub fn middle(t: &Theme) -> El {
    let page = col().w_full().pt(64.0).items_center();
    // Large text can be as wide as the page.
    if t.size.is_large() {
        page.px(16.0)
    } else {
        page
    }
}

/// Says that there is nothing here, and why.
#[must_use]
pub fn empty(t: &Theme, title: Option<&str>, words: impl Into<String>) -> El {
    middle(t)
        .gap(4.0)
        .children(title.map(|title| text(title.to_owned()).font(t.font(NAME)).color(t.text)))
        .child(centered(t, words, BODY))
}

/// Says what the app waits for. For a whole page, it goes into `middle`.
#[must_use]
pub fn loading(t: &Theme, kit: &Kit, words: &str) -> El {
    let spinner = Spinner::new().size(18.0).color(t.text_secondary).build(kit);
    let words = text(words.to_owned())
        .font(t.font(BODY))
        .color(t.text_secondary);
    row()
        .gap(10.0)
        .items_center()
        .child(spinner)
        .child(words.shrink().wrap())
}

/// A row that opens a page. It is as high as its picture and words need. The label is all that a
/// screen reader says, so it has to tell this row from the others.
#[must_use]
pub fn link_row(
    t: &Theme,
    key: &str,
    label: impl Into<String>,
    picture: Option<El>,
    words: El,
) -> El {
    link_row_on(t, key, label, None, picture, words)
}

/// The same with something behind it, which must let the card's colour through so that the words stay
/// readable.
#[must_use]
pub fn link_row_on(
    t: &Theme,
    key: &str,
    label: impl Into<String>,
    behind: Option<El>,
    picture: Option<El>,
    words: El,
) -> El {
    row()
        .key(key.to_owned())
        .label(label.into())
        .w_full()
        .min_h(t.size.high(54.0, NAME))
        // The words begin where those on a card do.
        .px(ROW_SIDE)
        .py(12.0)
        .gap(12.0)
        .items_center()
        .radius(ROW_RADIUS)
        .fill(t.card)
        .press_scale(0.99)
        .children(behind)
        .children(picture)
        .child(words.grow(1.0).min_w(0.0))
        .child(icon(&NEXT, 16.0).color(t.text_secondary).opacity(0.6))
}

/// The first letter of the name, as a picture of the mapper.
#[must_use]
pub fn portrait(t: &Theme, name: &str, size: f32) -> El {
    let letter: String = name.chars().take(1).flat_map(char::to_uppercase).collect();
    let font = Style::new(size * 0.42, 600.0).fixed();
    el().size(size, size)
        .center()
        .radius(size / 2.0)
        .fill(t.brand)
        .child(text(letter).font(font).color(t.on_color))
}

/// In the place of a portrait, for someone who is not signed in.
#[must_use]
pub fn nobody(t: &Theme, size: f32) -> El {
    el().size(size, size)
        .center()
        .radius(size / 2.0)
        .fill(t.control_track)
        .child(icon(&PERSON, size * 0.6).color(t.text_secondary))
}

/// A line of a menu.
#[must_use]
pub fn menu_item(t: &Theme, key: &str, words: &str, color: Color) -> El {
    row()
        .key(key.to_owned())
        .label(words.to_owned())
        .w_full()
        .min_h(t.size.high(52.0, BODY))
        .px(18.0)
        .py(6.0)
        .items_center()
        .child(
            text(words.to_owned())
                .font(t.font(BODY))
                .color(color)
                .shrink()
                .min_w(0.0)
                .wrap(),
        )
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
        .radius(CARD_RADIUS);
    raised(t, card).children(dot).child(
        text(words)
            .font(t.font(SMALL))
            .color(t.text)
            .shrink()
            .wrap(),
    )
}

/// How high a message with a dot is in a place that is `width` wide. Without a dot, it is not higher.
#[must_use]
pub fn message_height(size: TextSize, words: &str, width: f32) -> f32 {
    let width = width - 2.0 * MESSAGE_SIDE - MESSAGE_DOT - MESSAGE_GAP;
    size.height_of(words, SMALL, width) + 2.0 * MESSAGE_TOP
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

#[cfg(test)]
mod tests {
    use rune::{
        Cx, Env, Runtime,
        a11y::{Role, Toggled},
    };

    use super::*;

    #[test]
    fn which_answer_is_chosen_can_be_heard() {
        let view = |(): &(), _: &mut Cx<()>| {
            let t = Theme::new(false, TextSize::NORMAL);
            let answers = [("Yes", true), ("No", false)];
            let answers = answers.map(|(words, chosen)| {
                option(&t, words.to_owned(), words, chosen).on_press(|(): &mut ()| {})
            });
            row().role("radiogroup").children(answers)
        };
        let mut rt = Runtime::new((), view, (300.0, 300.0), Env::new(false, 1.0));
        rt.frame(0.0);
        let nodes = rt.accessibility_tree().nodes;
        let answers = nodes.iter().map(|(_, node)| node);
        let answers = answers.filter(|node| node.role() == Role::RadioButton);
        let heard: Vec<_> = answers.map(|node| (node.label(), node.toggled())).collect();
        let wanted = [
            (Some("Yes"), Some(Toggled::True)),
            (Some("No"), Some(Toggled::False)),
        ];
        assert_eq!(heard, wanted);
    }
}
