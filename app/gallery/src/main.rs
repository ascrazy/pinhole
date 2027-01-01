//! Everything in pinhole-design on one page, for a browser or a desktop window.

use pinhole_design::{
    Age, Alert, BODY, BUTTON_HEIGHT, CARD_RADIUS, CHOSEN_PIN, COMPACT_HEIGHT, Confirmation, DOT,
    DRAWER_RADIUS, Effect, HEADING, Hours, HoursLook, INNER_RADIUS, MARGIN, NAME, PIN, PlaceKind,
    ROW_RADIUS, SMALL, SMALL_PIN, Stop, TEXT_STYLES, TITLE, TOP_GAP, TextSize, Theme, Tick,
    aged_pin, alert, back, breaking, button, confirmation, contrast, disabled, drawer, empty,
    field, filled, half, half_of, hours, icon_button, icons, link_row, loading, locked_send_button,
    map_button, map_tool, menu, menu_button, menu_choice, menu_item, message, middle, option,
    page_title, paper, place_pin, plain_button, quiet_button, raised, send_button, shortened,
    small, soft, stops, tick, title_menu,
};
use rune::{App, AppSpec, Color, Cx, El, ScrollSpec, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::Kit;

/// The widest that the page gets.
const WIDE: f32 = 860.0;
/// What components get at most, like on a phone.
const PHONE: f32 = 360.0;
const GAP: f32 = 12.0;

#[derive(Clone, Copy, PartialEq)]
enum Look {
    System,
    Light,
    Dark,
}

struct State {
    look: Look,
    /// Instead of the text size of the system.
    size: Option<f32>,
    empty: TextEdit,
    filled: TextEdit,
    answer: usize,
}

impl Default for State {
    fn default() -> Self {
        Self {
            look: Look::System,
            size: None,
            empty: TextEdit::new(""),
            filled: TextEdit::new("Corner Bakery"),
            answer: 0,
        }
    }
}

fn main() {
    App::new(AppSpec::new(
        "Pinhole design",
        (WIDE, 900.0),
        State::default,
        view,
    ))
    .run();
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = match s.look {
        Look::System => cx.system_dark(),
        Look::Light => false,
        Look::Dark => true,
    };
    let size = TextSize::new(s.size.unwrap_or(cx.system_text_scale()));
    let (t, kit) = (&Theme::new(dark, size), &Kit::neutral(dark));
    let window = cx.window_size().0;
    let width = (window - 32.0).min(WIDE);
    let page = col()
        .w(width)
        .py(24.0)
        .gap(40.0)
        .child(top(s, t))
        .child(colors(t, width))
        .child(text_styles(t))
        .child(sizes(t, width))
        .child(buttons(t, width))
        .child(inputs(s, t, width))
        .child(parts(t, width))
        .child(times(t, width))
        .child(menus(t, width))
        .child(drawers(t, width))
        .child(tops(t, width))
        .child(messages(t, width))
        .child(pages(t, kit, width))
        .child(signs(t, width))
        .child(pins(t, width))
        .child(on_the_map(t, width));
    col()
        .key("page")
        .w_full()
        .h_full()
        .fill(t.bg)
        .scroll(ScrollSpec::default())
        .child(col().w_full().items_center().child(page))
}

fn top(s: &State, t: &Theme) -> El {
    let looks = [
        ("System", Look::System),
        ("Light", Look::Light),
        ("Dark", Look::Dark),
    ];
    // Android offers these, and some between them.
    let sizes = [
        ("System's text", None),
        ("85 %", Some(0.85)),
        ("100 %", Some(1.0)),
        ("130 %", Some(1.3)),
        ("150 %", Some(1.5)),
        ("200 %", Some(2.0)),
    ];
    col()
        .w_full()
        .gap(16.0)
        .child(
            row()
                .w_full()
                .gap(14.0)
                .items_center()
                .child(icon(&icons::LOGO, 52.0))
                .child(text("Pinhole design").font(t.font(HEADING)).color(t.text)),
        )
        .child(
            row()
                .role("radiogroup")
                .gap(8.0)
                .children(looks.into_iter().map(|(words, look)| {
                    option(t, format!("look-{words}"), words, s.look == look)
                        .on_press(move |s: &mut State| s.look = look)
                })),
        )
        .child(
            row()
                .role("radiogroup")
                .w_full()
                .flex_wrap()
                .gap(8.0)
                .children(sizes.into_iter().map(|(words, size)| {
                    option(t, format!("size-{words}"), words, s.size == size)
                        .on_press(move |s: &mut State| s.size = size)
                })),
        )
}

fn section(t: &Theme, title: &str) -> El {
    col()
        .w_full()
        .gap(16.0)
        .child(text(title.to_owned()).font(t.font(TITLE)).color(t.text))
}

/// Rows of cells that are about `least` wide or wider.
fn grid(width: f32, least: f32, cells: Vec<El>) -> El {
    let columns = (((width + GAP) / (least + GAP)) as usize).max(1);
    let mut cells = cells.into_iter().peekable();
    let mut rows = col().w_full().gap(GAP * 1.5);
    while cells.peek().is_some() {
        rows = rows.child(
            row()
                .w_full()
                .gap(GAP)
                .equal_columns(columns)
                .children(cells.by_ref().take(columns)),
        );
    }
    rows
}

/// A component with its name above it.
fn example(t: &Theme, name: &str, shown: El) -> El {
    col()
        .w_full()
        .gap(8.0)
        .child(
            text(name.to_owned())
                .font(t.font(SMALL))
                .color(t.text_secondary),
        )
        .child(col().w_full().max_w(PHONE).child(shown))
}

fn colors(t: &Theme, width: f32) -> El {
    // The last one is what the contrast is measured against.
    let all = [
        ("bg", "Behind everything", t.bg, None),
        ("card", "Cards", t.card, None),
        ("raised", "What floats", t.raised, None),
        (
            "control_track",
            "Quiet fills and lines",
            t.control_track,
            None,
        ),
        ("indicator", "The open tab", t.indicator, None),
        ("text", "Text, main buttons", t.text, Some((t.bg, "on bg"))),
        (
            "text_secondary",
            "Details",
            t.text_secondary,
            Some((t.bg, "on bg")),
        ),
        (
            "brand",
            "The logo's green",
            t.brand,
            Some((t.on_color, "with on_color")),
        ),
        (
            "action",
            "Goes to OpenStreetMap, or changed",
            t.action,
            Some((t.on_color, "with on_color")),
        ),
        (
            "action_text",
            "The same as words",
            t.action_text,
            Some((t.raised, "on raised")),
        ),
        (
            "done",
            "Finished",
            t.done,
            Some((t.on_color, "with on_color")),
        ),
        (
            "done_text",
            "The same as words",
            t.done_text,
            Some((t.raised, "on raised")),
        ),
        (
            "waiting",
            "Has to wait, or look twice",
            t.waiting,
            Some((t.on_color, "with on_color")),
        ),
        (
            "danger",
            "Cannot be undone, or failed",
            t.danger,
            Some((t.on_color, "with on_color")),
        ),
        (
            "danger_text",
            "The same as words",
            t.danger_text,
            Some((t.raised, "on raised")),
        ),
        (
            "done_back",
            "Behind what is added",
            t.done_back,
            Some((t.done_text, "with done_text")),
        ),
        (
            "action_back",
            "Behind what changes",
            t.action_back,
            Some((t.action_text, "with action_text")),
        ),
        (
            "danger_back",
            "Behind what is removed",
            t.danger_back,
            Some((t.danger_text, "with danger_text")),
        ),
        (
            "warning_back",
            "Behind a warning, on cards and the page",
            t.warning_back,
            None,
        ),
        (
            "error_back",
            "Behind an error, on cards and the page",
            t.error_back,
            None,
        ),
        ("on_color", "Text on the colours", t.on_color, None),
        (
            "photo_point",
            "Where a photo was taken",
            t.photo_point,
            None,
        ),
        ("moving_pin", "The pin you move", t.moving_pin, None),
    ];
    let cells = all.into_iter().map(|(name, job, color, on)| {
        let mut details = color.hex();
        if color.a >= 1.0 {
            details.truncate(7);
        }
        if let Some((other, words)) = on {
            details = format!("{details} · {:.1} {words}", contrast(color, other));
        }
        col()
            .gap(3.0)
            .child(
                el().w_full()
                    .h(64.0)
                    .radius(ROW_RADIUS)
                    .fill(color)
                    .border(1.0, t.control_track),
            )
            .child(text(name).font(t.font(NAME)).color(t.text).pt(4.0))
            .child(soft(t, job))
            .child(small(t, details))
    });
    section(t, "Colours").child(grid(width, 150.0, cells.collect()))
}

fn text_styles(t: &Theme) -> El {
    let mut list = section(t, "Text");
    for (name, style) in TEXT_STYLES {
        list = list.child(
            col()
                .w_full()
                .gap(2.0)
                .child(
                    text("Corner Bakery, Mo–Fr 08:00–18:30")
                        .font(t.font(style))
                        .color(t.text)
                        .w_full()
                        .wrap(),
                )
                .child(
                    text(format!("{name} · {} / {}", style.size, style.weight))
                        .font(t.font(SMALL))
                        .color(t.text_secondary),
                ),
        );
    }
    list
}

/// Each size as a shape that has it.
fn sizes(t: &Theme, width: f32) -> El {
    let button = |height: f32| el().w_full().h(height).radius(ROW_RADIUS).fill(t.text);
    let corners = |radius: f32| el().w_full().h(64.0).radius(radius).fill(t.card);
    // Something that floats, and the edges of the screen next to it.
    let margin = el()
        .w_full()
        .h(64.0)
        .px(MARGIN)
        .center()
        .fill(t.card)
        .child(el().w_full().h(32.0).radius(CARD_RADIUS).fill(t.text));
    let bar = || el().w_full().grow(1.0).fill(t.text);
    let top_gap = col().w_full().h(64.0).gap(TOP_GAP).fill(t.card);
    let top_gap = top_gap.child(bar()).child(bar());
    let all = [
        (
            "BUTTON_HEIGHT",
            BUTTON_HEIGHT,
            "Main buttons",
            button(BUTTON_HEIGHT),
        ),
        (
            "COMPACT_HEIGHT",
            COMPACT_HEIGHT,
            "Buttons next to each other or on a card",
            button(COMPACT_HEIGHT),
        ),
        (
            "ROW_RADIUS",
            ROW_RADIUS,
            "Buttons and rows",
            corners(ROW_RADIUS),
        ),
        (
            "INNER_RADIUS",
            INNER_RADIUS,
            "Fields, alerts and coloured parts inside a card",
            corners(INNER_RADIUS),
        ),
        (
            "CARD_RADIUS",
            CARD_RADIUS,
            "Cards, and what floats",
            corners(CARD_RADIUS),
        ),
        (
            "DRAWER_RADIUS",
            DRAWER_RADIUS,
            "Upper corners of a drawer",
            corners(DRAWER_RADIUS),
        ),
        (
            "MARGIN",
            MARGIN,
            "From the edge of the screen to what floats, and to the main button",
            margin,
        ),
        (
            "TOP_GAP",
            TOP_GAP,
            "Below the way back, and below a page's title",
            top_gap,
        ),
    ];
    let cells = all.into_iter().map(|(name, size, job, shown)| {
        col()
            .gap(3.0)
            .child(el().w_full().h(64.0).child(shown))
            .child(text(name).font(t.font(NAME)).color(t.text).pt(4.0))
            .child(soft(t, job))
            .child(
                text(size.to_string())
                    .font(t.font(SMALL))
                    .color(t.text_secondary),
            )
    });
    section(t, "Sizes").child(grid(width, 170.0, cells.collect()))
}

fn buttons(t: &Theme, width: f32) -> El {
    let pressed = |button: El| button.on_press(|_: &mut State| {});
    let halves = row()
        .w_full()
        .gap(8.0)
        .child(pressed(half(t, "half-1", "Edit")))
        .child(pressed(half(t, "half-2", "Leave out")))
        .child(pressed(half_of(t, "half-3", "Delete", t.danger_text)));
    let danger = filled(t, "danger", "Delete my account", t.danger, t.on_color);
    let cells = vec![
        example(t, "button", pressed(button(t, "main", "Accept"))),
        example(
            t,
            "icon_button, floating in a corner",
            row().child(pressed(icon_button(t, "add", &icons::PLUS, "Add photos"))),
        ),
        example(
            t,
            "disabled button, not possible now",
            disabled(button(t, "off", "Tap a place on the map")),
        ),
        example(
            t,
            "send_button, only for sending",
            pressed(send_button(t, "send", "Publish")),
        ),
        example(
            t,
            "locked_send_button, as long as something is open",
            pressed(locked_send_button(
                t,
                "locked",
                "Publish",
                "2 left to accept",
            )),
        ),
        example(
            t,
            "tick, at the end of a row: open, optional, accepted",
            row().gap(8.0).children(
                [Tick::Open, Tick::Optional, Tick::Accepted]
                    .into_iter()
                    .enumerate()
                    .map(|(n, is)| pressed(tick(t, &format!("tick-{n}"), "Accept", is))),
            ),
        ),
        example(t, "filled, with danger", pressed(danger)),
        example(t, "half, two next to each other, compact", halves),
        example(
            t,
            "plain_button, as high as button",
            pressed(plain_button(t, "plain", "Cancel").w_full()),
        ),
        example(
            t,
            "quiet_button",
            pressed(quiet_button(
                t,
                "quiet",
                "Use another account",
                t.text_secondary,
            )),
        ),
        example(
            t,
            "quiet_button, with danger_text",
            pressed(quiet_button(
                t,
                "remove",
                "Remove this photo",
                t.danger_text,
            )),
        ),
    ];
    section(t, "Buttons").child(grid(width, 300.0, cells))
}

fn inputs(s: &State, t: &Theme, width: f32) -> El {
    let answers = ["Yes", "No", "Not sure"].into_iter().enumerate();
    let answers = row()
        .role("radiogroup")
        .gap(8.0)
        .children(answers.map(|(n, words)| {
            option(t, format!("answer-{n}"), words, s.answer == n)
                .on_press(move |s: &mut State| s.answer = n)
        }));
    let cells = vec![
        example(
            t,
            "field, empty",
            field(
                t,
                "empty",
                "Search, for example bakery",
                &s.empty,
                |s: &mut State| &mut s.empty,
                |_, tx| tx.blur(),
            ),
        ),
        example(
            t,
            "field",
            field(
                t,
                "filled",
                "Name",
                &s.filled,
                |s: &mut State| &mut s.filled,
                |_, tx| tx.blur(),
            ),
        ),
        example(t, "option", answers),
    ];
    section(t, "Fields and choices").child(grid(width, 300.0, cells))
}

fn parts(t: &Theme, width: f32) -> El {
    let card = || col().w_full().radius(CARD_RADIUS).fill(t.card);
    let link = |key, label, picture, words| {
        link_row(t, key, label, picture, words).on_press(|_: &mut State| {})
    };
    let name = || text("Corner Bakery").font(t.font(NAME)).color(t.text);
    let about = text("New place")
        .font(t.font(SMALL))
        .color(t.text_secondary);
    let picture = el().size(56.0, 56.0).radius(10.0).fill(t.control_track);
    let links = col()
        .w_full()
        .gap(8.0)
        .child(link(
            "link-picture",
            "Corner Bakery, New place",
            Some(picture),
            col().gap(2.0).child(name()).child(about),
        ))
        .child(link("link", "Corner Bakery", None, name()));
    let alerts = |around: El| {
        let all = [
            (Alert::Warning, "The sign gives no days, so check them."),
            (
                Alert::Warning,
                "The connection was lost. The app is finding out whether it arrived.",
            ),
            (Alert::Error, "The AI service did not answer."),
            (
                Alert::Error,
                "That pin is part of a building, so it can't be replaced. Choose another place.",
            ),
        ];
        let all = all.map(|(kind, words)| alert(t, kind, words));
        around.w_full().gap(8.0).children(all)
    };
    let words = "Your choice is saved. This photo goes on once there is a connection.";
    let on_card = |words: El| card().padding(14.0).child(words);
    // Both are long enough to show what large text changes.
    let long = text("Corner Bakery and Coffee House at the Old Harbour")
        .font(t.font(NAME))
        .color(t.text);
    let part = |words: &str, color| text(words.to_owned()).font(t.font(SMALL)).color(color);
    let both = breaking(t, row())
        .w_full()
        .justify_between()
        .gap(8.0)
        .child(part("opening_hours:kitchen", t.text_secondary))
        .child(part("Matches the sign", t.text));
    let cells = vec![
        example(t, "soft, on a card", on_card(soft(t, words))),
        example(t, "small, on a card", on_card(small(t, words))),
        example(t, "alert, on a card", alerts(card().padding(14.0))),
        example(t, "alert, on the page", alerts(col())),
        example(t, "shortened", on_card(shortened(t, long.w_full()))),
        example(t, "breaking", on_card(both)),
        example(t, "link_row, with a picture and without", links),
    ];
    section(t, "Parts").child(grid(width, 300.0, cells))
}

/// Opening hours, wherever the app shows them.
fn times(t: &Theme, width: f32) -> El {
    let line = |days: &str, old: Option<&str>, new: Option<&str>| Hours {
        days: days.into(),
        old: old.map(Into::into),
        new: new.map(Into::into),
    };
    let same = |days: &str, times: &str| Hours::same(days.into(), times.into());
    let short = [
        line("Mon–Fri", Some("9:00–18:00"), Some("8:00–20:00")),
        same("Sat", "10:00–14:00"),
        same("Sun", "closed"),
    ];
    let long = [
        line(
            "Mon, Wed",
            Some("8:00–12:00, 14:00–18:00"),
            Some("8:00–12:00, 14:00–20:00"),
        ),
        same("Tue, Thu, Fri", "8:00–12:00, 14:00–18:00"),
        line("Sun", Some("10:00–14:00"), Some("closed")),
        line("Trading Sundays", None, Some("10:00–14:00")),
        line("Public holidays", Some("closed"), None),
    ];
    let new = [
        line("Mon–Fri", None, Some("8:00–20:00")),
        line("Sat, Sun", None, Some("closed")),
    ];
    let strange = [
        line("", Some("Mo-Fr 09:00-18:00; Sa[1,3] 10:00-14:00"), None),
        line("Mon–Fri", None, Some("8:00–20:00")),
    ];
    let week = [same("Mon–Fri", "8:00–20:00"), same("Sat", "10:00–14:00")];
    let on_card = |look, all: &[Hours]| {
        let card = col()
            .w_full()
            .padding(14.0)
            .radius(CARD_RADIUS)
            .fill(t.card);
        card.child(hours(t, look, all))
    };
    let cells = vec![
        example(t, "Changed and not", on_card(HoursLook::Usual, &short)),
        example(
            t,
            "Long, added and removed",
            on_card(HoursLook::Usual, &long),
        ),
        example(t, "New", on_card(HoursLook::Usual, &new)),
        example(
            t,
            "Instead of a value that the app cannot read",
            on_card(HoursLook::Usual, &strange),
        ),
        example(t, "Quiet", on_card(HoursLook::Quiet, &week)),
        example(t, "Small", on_card(HoursLook::Small, &week)),
    ];
    section(t, "Opening hours").child(grid(width, 300.0, cells))
}

/// A small screen with something that is `open` on it. Here it stays open.
fn screen(t: &Theme, key: &str, open: Vec<El>) -> El {
    let host = format!("{key}-screen");
    // The rest of the gallery stays within reach.
    let open = open.into_iter().map(|el| el.modal_scope(host.clone()));
    el().key(host.clone())
        .w_full()
        .h(300.0)
        .fill(t.bg)
        .clip_rounded(CARD_RADIUS)
        .children(open)
}

fn stay(_: &mut State, _: &mut Tx) {}

fn menus(t: &Theme, width: f32) -> El {
    let items = vec![
        menu_item(t, "skip", "Skip this photo", t.text),
        menu_item(t, "remove", "Remove this photo", t.danger_text),
    ];
    let page = row()
        .w_full()
        .justify_end()
        .px(8.0)
        .pt(8.0)
        .child(menu_button(t, "menu-button"));
    let mut open = vec![page];
    open.extend(menu(t, PHONE.min(width), 54.0, stay, items));
    let words = "menu below its menu_button, with menu_item";
    let page = screen(t, "menu", open)
        .h(180.0)
        .radius(CARD_RADIUS)
        .border(1.0, t.control_track);
    let lists = [
        ("Inbox", 12, None),
        ("Done", 30, Some(t.waiting)),
        ("Skipped", 2, None),
    ];
    let choices = lists.map(|(name, number, dot)| {
        menu_choice(t, name, name, number, name == "Inbox", dot).on_press(|_: &mut State| {})
    });
    let title = text("Inbox").font(t.font(HEADING)).color(t.text);
    let mut open = vec![el().px(MARGIN).pt(8.0).child(title)];
    let top = 14.0 + t.size.line(HEADING);
    open.extend(title_menu(
        t,
        PHONE.min(width),
        top,
        "Lists",
        stay,
        choices.into(),
    ));
    let below_title = screen(t, "title-menu", open)
        .h(top + 3.0 * t.size.high(48.0, BODY) + 28.0)
        .radius(CARD_RADIUS)
        .border(1.0, t.control_track);
    let cells = vec![
        example(t, words, page),
        example(t, "title_menu below a title, with menu_choice", below_title),
    ];
    section(t, "Menu").child(grid(width, 300.0, cells))
}

/// Drawers at the bottom of small screens.
fn drawers(t: &Theme, width: f32) -> El {
    let anything = vec![
        text("Settings").font(t.font(TITLE)).color(t.text),
        soft(t, "Any content goes here."),
        plain_button(t, "any-button", "A button"),
    ];
    let ask = |key: &str, effect, title, words: &str, confirm, cancel| {
        let asked = Confirmation {
            title,
            words: words.to_owned(),
            confirm,
            cancel,
            effect,
        };
        screen(t, key, confirmation(t, key, 0.0, asked, stay, stay))
    };
    let cells = vec![
        example(
            t,
            "drawer",
            screen(t, "any", drawer(t, "any", 0.0, "Settings", stay, anything)),
        ),
        example(
            t,
            "confirmation, Plain",
            ask(
                "plain",
                Effect::Plain,
                "Sign out?",
                "Your photos stay on this phone.",
                "Sign out",
                "Stay signed in",
            ),
        ),
        example(
            t,
            "confirmation, Send",
            ask(
                "send",
                Effect::Send,
                "Publish on OpenStreetMap?",
                "Everyone will see it on the map.",
                "Publish",
                "Not now",
            ),
        ),
        example(
            t,
            "confirmation, Destroy",
            ask(
                "destroy",
                Effect::Destroy,
                "Delete everything?",
                "This cannot be undone.",
                "Delete my account",
                "Keep my account",
            ),
        ),
    ];
    section(t, "Drawers").child(grid(width, 300.0, cells))
}

/// What a page says instead of its content, always at the same height.
fn tops(t: &Theme, width: f32) -> El {
    let page = |key: &str, to: &str| {
        let back = back(t, key, to).on_press(|_: &mut State| {});
        col()
            .w_full()
            .pb(TOP_GAP)
            .gap(TOP_GAP)
            .radius(CARD_RADIUS)
            .border(1.0, t.control_track)
            .child(row().w_full().child(back))
    };
    let cells = vec![example(
        t,
        "back and page_title, TOP_GAP between them",
        page("back-1", "Account").child(page_title(t, "My changesets")),
    )];
    section(t, "Top of a page").child(grid(width, 300.0, cells))
}

fn messages(t: &Theme, width: f32) -> El {
    let shown = |key: &str, words: &str, dot| {
        let message = message(t, key, words, dot).on_press(|_: &mut State| {});
        col().w_full().items_center().child(message)
    };
    let long = "No connection to the server: the server did not answer in time";
    let cells = vec![
        example(
            t,
            "message",
            shown("message-1", "No browser could be opened", None),
        ),
        example(
            t,
            "message, with a dot for what goes on",
            shown("message-2", "No connection to the server", Some(t.waiting)),
        ),
        example(
            t,
            "message, with more words",
            shown("message-3", long, Some(t.waiting)),
        ),
    ];
    section(t, "Messages above a page").child(grid(width, 300.0, cells))
}

fn pages(t: &Theme, kit: &Kit, width: f32) -> El {
    let page = |content: El| {
        el().w_full()
            .h(150.0)
            .radius(CARD_RADIUS)
            .border(1.0, t.control_track)
            .child(content)
    };
    let words = "2 places are on the map.";
    let cells = vec![
        example(
            t,
            "loading, in the middle",
            page(middle(t).child(loading(t, kit, "Loading photos…"))),
        ),
        example(t, "empty", page(empty(t, None, "Nothing skipped."))),
        example(
            t,
            "empty, with a title",
            page(empty(t, Some("All checked"), words)),
        ),
        example(
            t,
            "loading, in a part of a page",
            loading(t, kit, "Comparing with the map…"),
        ),
    ];
    section(t, "Pages without content").child(grid(width, 300.0, cells))
}

fn signs(t: &Theme, width: f32) -> El {
    let cells = icons::ALL.into_iter().map(|sign| {
        col()
            .gap(6.0)
            .items_center()
            .child(icon(sign, 28.0).color(t.text))
            .child(text(sign.name).font(t.font(SMALL)).color(t.text_secondary))
    });
    section(t, "Icons").child(grid(width, 64.0, cells.collect()))
}

fn pins(t: &Theme, width: f32) -> El {
    let cells = PlaceKind::ALL.into_iter().map(|kind| {
        col()
            .gap(8.0)
            .items_center()
            .child(
                row()
                    .h(CHOSEN_PIN)
                    .gap(8.0)
                    .items_center()
                    .child(place_pin(kind, DOT, false))
                    .child(place_pin(kind, PIN, false))
                    .child(place_pin(kind, CHOSEN_PIN, true)),
            )
            .child(
                text(format!("{kind:?}"))
                    .font(t.font(BODY))
                    .color(Color::BLACK),
            )
    });
    let pins = grid(width - 32.0, 120.0, cells.collect());
    let ages = Age::ALL.into_iter().map(|age| {
        let pins = [(DOT, false), (SMALL_PIN, false), (CHOSEN_PIN, true)];
        let pins = pins.map(|(side, is_chosen)| aged_pin(PlaceKind::Shop, age, side, is_chosen));
        col()
            .gap(8.0)
            .items_center()
            .child(row().h(CHOSEN_PIN).gap(8.0).items_center().children(pins))
            .child(
                text(format!("{age:?}"))
                    .font(t.font(BODY))
                    .color(Color::BLACK),
            )
    });
    let ages = grid(width - 32.0, 120.0, ages.collect());
    let names = ["3 months +", "1 year +", "3 years +"];
    let bar = [0, 1, 2].map(|n| Stop {
        sign: aged_pin(PlaceKind::Food, Age::ALL[n], SMALL_PIN, false),
        name: names[n],
    });
    section(t, "Pins: far away, near, chosen")
        .child(on_paper().child(pins))
        .child(small(
            t,
            "On the map of places to update, by their last change",
        ))
        .child(on_paper().child(ages))
        .child(small(t, "A bar with a few stops, here for the age"))
        .child(stops(
            t,
            "stops",
            "Age",
            width.min(400.0) - 32.0,
            1,
            bar.into(),
            |_: &mut State, _, _| {},
        ))
}

/// A piece of the map.
fn on_paper() -> El {
    col()
        .w_full()
        .padding(16.0)
        .radius(CARD_RADIUS)
        .fill(paper())
}

fn on_the_map(t: &Theme, width: f32) -> El {
    let pressed = |button: El| button.on_press(|_: &mut State| {});
    let tool = |key, words, sign, is_on| pressed(map_tool(t, key, words, sign, is_on));
    let tools = row()
        .gap(8.0)
        .child(tool("tool", "New pin", &icons::NEW_PIN, false))
        .child(tool("tool-on", "Choose existing", &icons::NEW_PIN, true))
        .child(tool("tool-full", "Full map", &icons::EXPAND, false));
    let next_to = row()
        .w_full()
        .gap(8.0)
        .child(pressed(raised(
            t,
            plain_button(t, "map-cancel", "Cancel").px(22.0),
        )))
        .child(pressed(
            map_button(t, "map-put", "Put it here")
                .grow(1.0)
                .flex_basis(0.0),
        ));
    let cells = vec![
        example(
            t,
            "map_button",
            on_paper().child(pressed(map_button(t, "map-main", "I was here"))),
        ),
        example(
            t,
            "map_button, next to a raised plain_button",
            on_paper().child(next_to),
        ),
        example(t, "map_tool, the second one is on", on_paper().child(tools)),
    ];
    section(t, "Buttons on the map").child(grid(width, 300.0, cells))
}
