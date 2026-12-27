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

use pinhole_design::{
    BODY, CARD_RADIUS, MARGIN, NAME, SMALL, Theme, empty, floating, icons::DOTS, loading, middle,
    question, quiet_button, raised, soft,
};
use rune::{
    BackGestureEvent, Color, El, SurfaceFit, Transition, Tx, Vec2, col, el, icon, row, text,
};
use rune_kit::Spinner;

use crate::{
    app::{Ask, Menu, State, Ui},
    cells::Cell,
    review::title,
};

const COVERS: usize = 6;

/// Who made the map, and under which licence.
const COPYRIGHT: &str = "https://www.openstreetmap.org/copyright";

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

/// Asks before something happens, with everything else out of reach. A tap elsewhere means no, and so
/// does going back. It reaches below the page, behind Android's own buttons.
fn ask(ui: &Ui, ask: &Ask, title: &str, words: String, yes: El, no: &str) -> Vec<El> {
    let t = &ui.theme;
    let below = Some(-ui.bottom);
    let ask = ask.clone();
    let yes = yes.on_press(move |s: &mut State, tx: &mut Tx| s.confirm(&ask, tx));
    let no = quiet_button("cancel", no, t.text_secondary)
        .on_press(|s: &mut State, tx: &mut Tx| s.decline(tx));
    vec![
        el().key("ask-away")
            .pin(Some(0.0), Some(0.0), Some(0.0), below)
            .fill(Color::BLACK.alpha(0.45))
            .on_press(|s: &mut State, tx: &mut Tx| s.decline(tx))
            .on_back_gesture(|s: &mut State, event, _| {
                if matches!(event, BackGestureEvent::Committed) {
                    s.ask = None;
                }
                true
            }),
        question(t, title, words, yes, no)
            .key("ask")
            .pb(MARGIN + ui.bottom)
            .pin(Some(0.0), None, Some(0.0), below)
            .transition(rising()),
    ]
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
        middle().child(loading(&ui.theme, &ui.kit, doing))
    }
}

/// Slides in from below, and leaves the same way.
fn rising() -> Transition {
    Transition::offset(0.0, 60.0).combined(Transition::opacity())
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
                .child(text("Sending").font(SMALL).color(t.text_secondary))
        } else {
            status
                .child(
                    text(format!("Sending in {}s", held.left))
                        .font(SMALL)
                        .color(t.text_secondary),
                )
                .child(text("Undo").font(SMALL).color(t.action_text))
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
                .radius(CARD_RADIUS)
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
