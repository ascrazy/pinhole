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

use osm_companion_api::Ticket;
use pinhole_design::{
    BODY, CARD_RADIUS, Confirmation, NAME, SMALL, TextSize, Theme, alert, confirmation, empty,
    floating, icons::DOTS, loading, middle, raised, rising, shortened, soft,
};
use rune::{BackGestureEvent, El, SurfaceFit, Transition, Tx, Vec2, col, el, icon, row, text};
use rune_kit::Spinner;

use crate::{
    app::{Ask, Menu, State, Ui},
    cells::Cell,
    review::{problem_kind, title},
};

const COVERS: usize = 6;

/// Said on every page as long as it is true.
pub const OFFLINE: &str = "No connection to the server";

/// Who made the map, and under which licence.
const COPYRIGHT: &str = "https://www.openstreetmap.org/copyright";

/// What went wrong with a ticket.
fn problem(t: &Theme, ticket: &Ticket) -> Option<El> {
    let words = ticket.problem.clone()?;
    Some(alert(t, problem_kind(ticket), words))
}

/// The way back, with the name of the page it leads to.
fn back(t: &Theme, page: &str, to: &str) -> El {
    row().shrink().px(8.0).pt(8.0).child(
        el().key(format!("{page}-back"))
            .shrink()
            .label(format!("Back to {to}"))
            // The largest text still fits.
            .h(44.0)
            .px(8.0)
            .center()
            .child(
                text(format!("‹ {to}"))
                    .font(t.font(NAME))
                    .color(t.text_secondary)
                    .truncate(),
            )
            .on_press(|s: &mut State, tx: &mut Tx| s.back(tx)),
    )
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
fn menu(ui: &Ui, place: impl Fn(El) -> El, corner: Vec2, items: Vec<El>) -> Vec<El> {
    let t = &ui.theme;
    let card = col()
        .key("menu-card")
        .w(t.size.wide(230.0, BODY).min(ui.width - 32.0))
        .radius(CARD_RADIUS)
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
        raised(t, place(card))
            .transition(Transition::scale_anchor(0.9, corner))
            .children(items),
    ]
}

/// Asks before something happens. What the answers do is up to the state.
fn ask(ui: &Ui, ask: &Ask, asked: Confirmation<'_>) -> Vec<El> {
    let ask = ask.clone();
    confirmation(
        &ui.theme,
        "ask",
        ui.bottom,
        asked,
        move |s: &mut State, tx: &mut Tx| s.confirm(&ask, tx),
        |s: &mut State, tx: &mut Tx| s.decline(tx),
    )
}

/// What went wrong, if anything. Tapping a notice hides it, and tapping the line about the
/// connection says why.
fn messages(s: &State, ui: &Ui, page: &str, with_offline: bool) -> El {
    let t = &ui.theme;
    let mut list = col().w_full().gap(8.0).items_center();
    let card = |key: &str| {
        raised(
            t,
            row()
                .key(format!("{page}-{key}"))
                .max_w_full()
                .px(16.0)
                .py(11.0)
                .gap(9.0)
                .items_center()
                .radius(20.0),
        )
    };
    let small = |words: String| {
        text(words)
            .font(t.font(SMALL))
            .color(t.text)
            .shrink()
            .wrap()
    };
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
            format!("{OFFLINE}: {why}")
        } else {
            OFFLINE.into()
        };
        let dot = el().size(8.0, 8.0).radius(4.0).fill(t.waiting);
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

/// How much of the lower end of a page is below messages and the countdown. A page with large text
/// leaves that room at the end of what it scrolls, or some of it could never be read.
fn covered(s: &State, ui: &Ui) -> f32 {
    let size = ui.theme.size;
    if !size.is_large() {
        return 0.0;
    }
    // Without the edges of the screen and of the message, and without its dot.
    let width = ui.width - 32.0 - 32.0 - 17.0;
    let messages = s.messages().into_iter();
    let messages = messages.map(|words| size.height_of(words, SMALL, width) + 22.0 + 8.0);
    let countdown = s.held.last().map(|_| countdown_height(size) + 8.0);
    messages.chain(countdown).sum()
}

/// Large text can need two lines for the name.
fn countdown_height(size: TextSize) -> f32 {
    if size.is_large() {
        (2.0 * size.line(BODY) + 8.0).max(54.0)
    } else {
        54.0
    }
}

/// A spinner with what the app is `doing`. Without a connection nothing comes, so the words about
/// `later` take its place.
fn waiting(s: &State, ui: &Ui, doing: &str, later: &str) -> El {
    if s.offline.is_some() {
        soft(&ui.theme, later)
    } else {
        loading(&ui.theme, &ui.kit, doing)
    }
}

/// The same for a whole page.
fn waiting_page(s: &State, ui: &Ui, doing: &str, later: &str) -> El {
    if s.offline.is_some() {
        empty(&ui.theme, None, later)
    } else {
        middle(&ui.theme).child(loading(&ui.theme, &ui.kit, doing))
    }
}

/// What the mapper was done with last, and the seconds until it is sent. Tapping it takes "Publish"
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
                .child(text("Sending").font(t.font(SMALL)).color(t.text_secondary))
        } else {
            // The way back needs some of the row too.
            let mut words = format!("Sending in {}s", held.left);
            if t.size.width_of(&words, SMALL) > 0.35 * ui.width {
                words = format!("{}s", held.left);
            }
            status
                .child(text(words).font(t.font(SMALL)).color(t.text_secondary))
                .child(text("Undo").font(t.font(SMALL)).color(t.text))
        });
    }
    let round = t.size.high(26.0, SMALL);
    let seconds = el().size(round, round).center();
    let seconds = if is_over {
        seconds.child(Spinner::new().size(20.0).color(t.bg).build(&ui.kit))
    } else {
        let number = text(held.left.to_string()).font(t.font(SMALL)).color(t.bg);
        seconds
            .radius(round / 2.0)
            .border(2.0, t.bg.alpha(0.55))
            .child(number)
    };
    let undo = el()
        .h(t.size.high(34.0, NAME))
        .px(14.0)
        .center()
        .radius(10.0)
        .fill(t.bg.alpha(0.18))
        .child(text("Undo").font(t.font(NAME)).color(t.bg));
    Some(
        floating(
            bar.w_full()
                .h(countdown_height(t.size))
                .pl(14.0)
                .pr(10.0)
                .gap(12.0)
                .radius(CARD_RADIUS)
                .fill(t.text),
        )
        .transition(rising())
        .child(seconds)
        .child(shortened(
            t,
            text(format!("Sending {name}"))
                .font(t.font(BODY))
                .color(t.bg)
                .grow(1.0)
                .min_w(0.0),
        ))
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
