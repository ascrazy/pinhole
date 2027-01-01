//! The screens, and what they share.

mod ai;
mod check;
mod choose;
pub(crate) mod diagnostics;
pub mod edits;
pub mod home;
pub mod locked;
pub mod map;
pub mod new_photos;
pub mod photo;
pub mod picture;
pub mod removal;
mod selecting;
pub mod settings;
pub mod stale;
mod summary;

use pinhole_core::data::Ticket;
use pinhole_design::{
    BODY, CARD_RADIUS, Confirmation, Effect, MARGIN, NAME, SMALL, TextSize, Theme, alert,
    confirmation, empty, floating, loading, menu_button, message, message_height, middle, rising,
    shortened, soft,
};
use rune::{El, Tx, col, el, row, text};
use rune_kit::Spinner;

use crate::{
    app::{Ask, Menu, State, Ui},
    decisions::Act,
    review::{problem_kind, title},
};

pub(crate) use ai::until;

/// Stays on every page for as long as it is true.
pub const OFFLINE: &str = "No connection";
/// Between messages, and between them and what is next to them.
const MESSAGE_GAP: f32 = 8.0;

/// Who made the map, and under which licence.
const WEBSITE: &str = "https://www.openstreetmap.org";
const COPYRIGHT: &str = "https://www.openstreetmap.org/copyright";

/// What went wrong with a ticket.
fn problem(t: &Theme, ticket: &Ticket) -> Option<El> {
    let words = ticket.problem.clone()?;
    Some(alert(t, problem_kind(ticket), words))
}

/// The way back from a page.
fn back(t: &Theme, page: &str, to: &str) -> El {
    pinhole_design::back(t, &format!("{page}-back"), to)
        .on_press(|s: &mut State, tx: &mut Tx| s.back(tx))
}

/// Opens a menu, at the right end of the row at the top.
fn dots(t: &Theme, key: &str, menu: Menu) -> El {
    menu_button(t, key)
        .mt(8.0)
        .on_press(move |s: &mut State| s.menu = Some(menu))
}

/// The open menu, just below its button.
fn menu(ui: &Ui, items: Vec<El>) -> Vec<El> {
    let close = |s: &mut State, _: &mut Tx| s.menu = None;
    pinhole_design::menu(&ui.theme, ui.width, ui.top + 54.0, close, items)
}

/// The questions that can come up on every page from which the mapper can sign in.
fn anywhere(s: &State, ui: &Ui) -> Vec<El> {
    let Some(question) = &s.ask else {
        return Vec::new();
    };
    let asked = match question {
        Ask::Activate => ai::activate_question(),
        Ask::NotAccepted => ai::not_accepted(),
        Ask::ConnectPlan(_) => ai::connect_question(),
        Ask::Update => update_question(s),
        Ask::RemoveSelected => return selecting::question(s, ui),
        Ask::LeftOut => return new_photos::why_left_out(s, ui),
        _ => return Vec::new(),
    };
    ask(ui, question, asked)
}

fn update_question(s: &State) -> Confirmation<'static> {
    let version = s.newer.as_deref().unwrap_or_default();
    Confirmation {
        title: "There is a new Pinhole",
        words: format!(
            "Version {version} is ready to install. Your photos and places stay as they are."
        ),
        confirm: "Update",
        cancel: "Later",
        effect: Effect::Plain,
    }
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

/// Between the edges of a toast and its words.
const TOAST_SIDE: f32 = 14.0;
const TOAST_TOP: f32 = 12.0;

/// Says something for a moment, at the bottom of a page.
fn toast(t: &Theme, words: &str) -> El {
    let words = text(words.to_owned()).font(t.font(BODY)).color(t.bg);
    let toast = row()
        .key("toast")
        .px(TOAST_SIDE)
        .py(TOAST_TOP)
        .justify_center()
        .radius(CARD_RADIUS)
        .fill(t.text)
        .child(words.shrink().wrap());
    floating(toast).transition(rising())
}

/// What went wrong, if anything. Tapping a notice hides it, and tapping the line about the
/// connection says why.
fn messages(s: &State, ui: &Ui, page: &str, with_offline: bool) -> El {
    let t = &ui.theme;
    let mut list = col().w_full().gap(MESSAGE_GAP).items_center();
    if let Some(notice) = &s.notice {
        list = list.child(
            message(t, &format!("{page}-notice"), notice, None)
                .label(format!("Hide: {notice}"))
                .on_press(|s: &mut State| s.notice = None),
        );
    }
    if let Some(why) = s.offline.as_ref().filter(|_| with_offline) {
        let words = if s.offline_details {
            format!("{OFFLINE}: {why}")
        } else {
            OFFLINE.to_owned()
        };
        list = list.child(
            message(t, &format!("{page}-offline"), words, Some(t.waiting))
                .on_press(|s: &mut State| s.offline_details = !s.offline_details),
        );
    }
    list
}

/// What the line about the connection covers, with the space between it and what is above. It stays
/// for as long as there is no connection, so every list ends with this room. It is there all the time,
/// because a list that is scrolled to its end would jump if it came and went.
fn message_room(ui: &Ui) -> f32 {
    message_room_in(ui, ui.width - 2.0 * MARGIN)
}

/// The same for a line in a place that is `width` wide.
fn message_room_in(ui: &Ui, width: f32) -> f32 {
    message_height(ui.theme.size, OFFLINE, width) + MESSAGE_GAP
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
    let is_removal = matches!(held.done.act, Act::RemovePlace(_));
    let (doing, done) = if is_removal {
        ("Removing", "removed")
    } else {
        ("Sending", "sent")
    };
    let bar = row()
        .key(format!("{page}-undo-{}", held.before.id))
        .label(if is_over {
            format!("{doing} {name}")
        } else {
            format!("Undo: {name} is {done} in {} seconds", held.left)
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
                .child(text(doing).font(t.font(SMALL)).color(t.text_secondary))
        } else {
            // The way back needs some of the row too.
            let mut words = format!("{doing} in {}s", held.left);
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
            text(format!("{doing} {name}"))
                .font(t.font(BODY))
                .color(t.bg)
                .grow(1.0)
                .min_w(0.0),
        ))
        .children((!is_over).then_some(undo)),
    )
}
