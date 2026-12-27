//! The parts that screens are made of. What a tap does is up to the screen.

use rune::{
    Align, Autocapitalize, Color, El, EnterKeyHint, TextEdit, Tx, col, el, icon, row, text,
    text_input,
};
use rune_kit::{Kit, Spinner};

use crate::{
    icons::{ERROR, NEXT, WARNING},
    sizes::{BUTTON_HEIGHT, COMPACT_HEIGHT, MARGIN, ROW_RADIUS},
    text_size::{Style, TextSize},
    theme::{BODY, HEADING, INPUT, NAME, SMALL, TIMES, TIMES_BOLD, Theme},
};

/// Width of a column of opening hours, as long as there is room for it.
const TIMES_WIDTH: f32 = 112.0;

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

/// The title of a page, with details below it if there are any.
#[must_use]
pub fn page_title(t: &Theme, words: impl Into<String>, details: Option<String>) -> El {
    let title = text(words.into()).font(t.font(HEADING)).color(t.text);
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
    filled(t, key, words, t.text, t.bg)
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
    button.opacity(0.45)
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

/// A line of a table of opening hours.
#[derive(Clone, Debug)]
pub struct Times {
    pub days: String,
    /// What they were before, if that is different. Several times in a day go below each other.
    pub old: Option<String>,
    pub new: String,
    pub is_bold: bool,
}

/// How a table of opening hours uses its width.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Columns {
    /// Days on the left, and next to them one or two columns that are this wide.
    Beside(f32),
    /// Days on a line of their own, and the times below them.
    Below,
}

/// Between the columns.
const TIMES_GAP: f32 = 8.0;

impl Columns {
    /// The first of these that breaks no days and no times apart. It is the same for all lines.
    fn new(t: &Theme, width: f32, count: usize, lines: &[Times]) -> Self {
        let widest = |all: &mut dyn Iterator<Item = &str>, style| {
            all.flat_map(str::split_whitespace)
                .map(|part| t.size.width_of(part, style).ceil())
                .fold(0.0, f32::max)
        };
        let days = widest(&mut lines.iter().map(|line| &*line.days), TIMES);
        let old = lines.iter().filter_map(|line| line.old.as_deref());
        let times = widest(
            &mut lines.iter().map(|line| &*line.new).chain(old),
            TIMES_BOLD,
        );
        let left = |column: f32| width - (column + TIMES_GAP) * count as f32;
        let usual = t.size.wide(TIMES_WIDTH, TIMES);
        [usual, times]
            .into_iter()
            .find(|column| times <= *column && days <= left(*column))
            .map_or(Self::Below, Self::Beside)
    }
}

/// Where the parts between spaces are, such as "9:00–12:00,".
fn parts(words: &str) -> Vec<std::ops::Range<usize>> {
    let mut at = 0;
    let part = |part: &str| {
        let range = at..at + part.len();
        at = range.end + 1;
        range
    };
    words.split(' ').map(part).collect()
}

/// Days and their opening hours, in a table that is `width` wide and has `gap` between its lines.
/// With `titles`, there is a column for the times before as well, and both have a title.
#[must_use]
pub fn times_table(
    t: &Theme,
    width: f32,
    gap: f32,
    titles: Option<[&str; 2]>,
    lines: &[Times],
) -> El {
    let columns = Columns::new(t, width, 1 + usize::from(titles.is_some()), lines);
    let title = |words: &str| {
        text(words.to_owned())
            .font(t.font(SMALL))
            .color(t.text_secondary)
    };
    let heads = titles.and_then(|titles| {
        let Columns::Beside(column) = columns else {
            return None;
        };
        let titles = titles.map(|words| row().w(column).justify_end().child(title(words)));
        let head = row().w_full().gap(TIMES_GAP).justify_end();
        Some(head.children(titles))
    });
    let line = |line: &Times| {
        let days = text(line.days.clone()).font(t.font(TIMES)).color(t.text);
        let end = |words: El| words.shrink().min_w(0.0).align(Align::End).wrap();
        let old = line.old.as_ref().map(|old| {
            let words = text(old.clone())
                .font(t.font(TIMES))
                .color(t.text_secondary);
            end(words.strike(0, old.len(), None))
        });
        let font = if line.is_bold { TIMES_BOLD } else { TIMES };
        let new = end(text(line.new.clone()).font(t.font(font)).color(t.text));
        match columns {
            Columns::Beside(column) => {
                let column = |words: El| row().w(column).justify_end().child(words);
                row()
                    .w_full()
                    .gap(TIMES_GAP)
                    .child(days.grow(1.0).min_w(0.0).wrap())
                    .children(old.map(column))
                    .child(column(new))
            }
            Columns::Below => {
                let whole = |words: El, times: &str| words.no_wrap_ranges(parts(times));
                let new = whole(new, &line.new);
                // Without a change, there is nothing to tell apart.
                let (Some([before, after]), Some(old)) = (titles, old) else {
                    return row()
                        .w_full()
                        .flex_wrap()
                        .gaps(0.0, TIMES_GAP)
                        .justify_between()
                        .child(days.shrink().wrap())
                        .child(new);
                };
                let old = whole(old, line.old.as_deref().unwrap_or_default());
                let below = |words: &str, times: El| {
                    row()
                        .w_full()
                        .gap(TIMES_GAP)
                        .items_center()
                        .justify_between()
                        .child(title(words))
                        .child(times)
                };
                col()
                    .w_full()
                    .child(days.w_full().wrap())
                    .child(below(before, old))
                    .child(below(after, new))
            }
        }
    };
    let lines: Vec<_> = lines.iter().map(line).collect();
    col().w_full().gap(gap).children(heads).children(lines)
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
    row()
        .key(key.to_owned())
        .label(label.into())
        .w_full()
        .min_h(t.size.high(54.0, NAME))
        // The words begin where those on a card do.
        .px(14.0)
        .py(12.0)
        .gap(12.0)
        .items_center()
        .radius(ROW_RADIUS)
        .fill(t.card)
        .press_scale(0.99)
        .children(picture)
        .child(words.grow(1.0).min_w(0.0))
        .child(icon(&NEXT, 16.0).color(t.text_secondary).opacity(0.6))
}

/// A small dark label.
#[must_use]
pub fn pill(t: &Theme, words: impl Into<String>) -> El {
    el().px(9.0)
        .py(3.0)
        .radius(99.0)
        .fill(t.text)
        .child(text(words.into()).font(t.font(SMALL)).color(t.bg))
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
        .radius(20.0);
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
    use super::*;
    use crate::text_size::TextSize;

    #[test]
    fn a_table_of_hours_uses_the_room_it_has() {
        let line = |days: &str, old: Option<&str>, new: &str| Times {
            days: days.into(),
            old: old.map(Into::into),
            new: new.into(),
            is_bold: true,
        };
        let lines = [
            line("Mon–Fri", Some("9:00–18:00"), "10:00–20:00"),
            line("Sat", None, "10:00–14:00, 15:00–18:00"),
        ];
        let columns = |scale, width, count| {
            let t = Theme::new(false, TextSize::new(scale));
            Columns::new(&t, width, count, &lines)
        };
        // As wide as usual on a usual phone.
        assert_eq!(columns(1.0, 347.0, 2), Columns::Beside(TIMES_WIDTH));
        // On a small one, no days are broken apart.
        let Columns::Beside(narrow) = columns(1.0, 296.0, 2) else {
            panic!("there is room beside each other");
        };
        assert!((80.0..TIMES_WIDTH).contains(&narrow), "{narrow}");
        assert_eq!(columns(2.0, 296.0, 2), Columns::Below);
        assert!(matches!(columns(2.0, 347.0, 1), Columns::Beside(_)));
    }

    #[test]
    fn parts_are_what_spaces_separate() {
        let words = "9:00–12:00, 13:00–18:00";
        let all: Vec<_> = parts(words).into_iter().map(|part| &words[part]).collect();
        assert_eq!(all, ["9:00–12:00,", "13:00–18:00"]);
    }
}
