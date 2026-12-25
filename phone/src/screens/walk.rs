//! One walk: what is to do, done and skipped, each a list of its own. While photos are on their way,
//! a panel floats above them.

use osm_companion_api::{Outcome, Ticket, TicketState};
use rune::{
    Align, Color, El, Icon, ScrollSpec, TextStyle, Tx, Vec2, col, el, icon, row, text, tok::Theme,
};
use rune_kit::Spinner;

use super::{
    BODY, HEADING, NAME, SMALL, back, countdown, dots, first_time, floating, menu, menu_item,
    messages, orange, red, rising, soft, thumbnail,
};
use crate::{
    app::{Menu, State, Ui, pick, preview_key},
    batch::{Stage, View},
    cells::{Cell, cells},
    labels::{count, walk_details, walk_name},
    review::{Group, Tab, groups, reason, title, to_check},
    worker::{Status, is_at_limit},
};

/// Room below the list, so that the panel hides nothing for good.
const PANEL: f32 = 148.0;
/// The panel is higher while it explains the daily limit.
const LIMIT: f32 = 72.0;
const PREVIEW: f32 = 40.0;
/// The name of the open list.
const CHOSEN: TextStyle = TextStyle::new(15.0, 600.0);
const ROUND: f32 = 10.0;

pub fn screen(s: &State, ui: &Ui, id: &str) -> El {
    let t = &ui.theme;
    let detail = s.details.get(id);
    // Until its photos are here, what the list of walks says about it.
    let listed = s.walks.iter().find(|walk| walk.id == id);
    let walk = detail.map(|detail| &detail.walk).or(listed);
    let photos = cells(s.photos(id), s.local(id));
    let copying = s.picked.get(id).copied().unwrap_or(0);
    let total = photos.len() + copying;
    let captured =
        first_time(&photos).or_else(|| walk.and_then(|walk| walk.first_captured_local.as_deref()));
    let title = walk.and_then(|walk| walk.title.as_deref());
    let tickets = s.tickets(id);
    let groups = groups(tickets);

    let stages = s.stages(id);
    let batch = s.batches.get(id);
    let has_panel = batch.is_some_and(|batch| !batch.is_empty() || s.picked.contains_key(id));
    let panel = batch.filter(|_| has_panel).map(|batch| {
        let view = batch.view(&stages, copying, s.progress);
        if batch.is_done {
            good_news(&view)
        } else {
            panel(s, ui, &view)
        }
    });

    let mut list = col().w_full().px(16.0).gap(12.0).pb(match &panel {
        Some(_) if s.account.as_ref().is_some_and(is_at_limit) => PANEL + LIMIT,
        Some(_) => PANEL,
        None => 24.0,
    });
    let is_coming = detail.is_none() && listed.is_some();
    list = if is_coming {
        list.child(soft(
            t,
            if s.offline.is_some() {
                "Its photos appear here once there is a connection."
            } else {
                "Loading…"
            },
        ))
    } else if total == 0 && detail.is_some() {
        list.child(soft(t, "There are no photos in this walk."))
    } else {
        let shown: Vec<_> = groups.iter().filter(|group| group.tab == s.tab).collect();
        if shown.is_empty() {
            let is_waiting = stages.iter().any(|(_, stage)| stage.is_pending()) || copying > 0;
            list.child(nothing(t, s.tab, is_waiting, tickets))
        } else {
            list.child(results(s, ui, &shown))
        }
    };
    let unloaded = listed.filter(|_| is_coming);
    let details = walk_details(
        captured,
        unloaded.map_or(0, |walk| walk.photo_count as usize) + total,
    );
    let page = col()
        .w_full()
        .h_full()
        .gap(10.0)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .pr(8.0)
                .child(back(t, "walk", "Walks"))
                .child(dots(t, Menu::Walk).size(44.0, 44.0).mt(8.0).radius(22.0)),
        )
        .child(
            col()
                .w_full()
                .px(16.0)
                .gap(2.0)
                .child(
                    text(walk_name(title, captured))
                        .font(HEADING)
                        .color(t.text)
                        .w_full()
                        .wrap(),
                )
                .child(soft(t, details)),
        )
        .child(tabs(s, t, (!is_coming).then_some(&groups)))
        .child(
            col()
                .key(format!("photos-{id}-{}", s.tab.title()))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                // What is on the screen stays there when photos appear above it.
                .scroll(ScrollSpec::default())
                .scroll_anchor()
                .child(list),
        );
    // The panel says it itself while photos wait.
    let says_offline = has_panel && s.left_to_upload(id) > 0;
    el().w_full()
        .h_full()
        .child(page)
        .child(
            col()
                .pin(Some(12.0), None, Some(12.0), Some(14.0))
                .gap(8.0)
                .child(messages(s, ui, "walk", !says_offline))
                .children(countdown(s, ui, "walk"))
                .children(panel),
        )
        .children(more(s, ui, id))
}

/// Switches between the lists. The numbers are missing until the photos are known.
fn tabs(s: &State, t: &Theme, groups: Option<&Vec<Group>>) -> El {
    let share = 1.0 / Tab::ALL.len() as f32;
    let mut all = row().w_full().h_full();
    for (n, tab) in Tab::ALL.into_iter().enumerate() {
        let is_now = tab == s.tab;
        let own = groups
            .into_iter()
            .flatten()
            .filter(|group| group.tab == tab);
        let total: usize = own.clone().map(|group| group.tickets.len()).sum();
        let has_trouble = own.clone().any(|group| group.outcome == Outcome::NotSent);
        let color = if is_now { t.text } else { t.text_secondary };
        let font = if is_now { CHOSEN } else { BODY };
        let mut words = row()
            .gap(5.0)
            .items_center()
            .child(text(tab.title()).font(font).color(color));
        if groups.is_some() {
            words = words.child(text(total.to_string()).font(BODY).color(t.text_secondary));
        }
        if has_trouble {
            words = words.child(el().size(8.0, 8.0).radius(4.0).fill(orange()));
        }
        let trouble = if has_trouble { ", not all sent" } else { "" };
        all = all.child(
            el().key(format!("list-{n}"))
                .role("tab")
                .label(format!("{}, {total}{trouble}", tab.title()))
                .grow(1.0)
                .flex_basis(0.0)
                .h_full()
                .center()
                .child(words)
                .on_press(move |s: &mut State| s.tab = tab),
        );
    }
    let at = s.tab as usize as f32 * share;
    let now = el()
        .key("list-now")
        .pin_frac(Some(at), Some(0.0), Some(1.0 - at - share), Some(0.0))
        .radius(10.0)
        .fill(t.indicator)
        .shadow(1.0, 3.0, Color::BLACK.alpha(0.14));
    col().w_full().px(16.0).child(
        el().w_full()
            .padding(3.0)
            .radius(13.0)
            .fill(t.text.alpha(0.08))
            .child(el().w_full().h(40.0).child(now).child(all)),
    )
}

/// What an empty list says.
fn nothing(t: &Theme, tab: Tab, is_waiting: bool, tickets: &[Ticket]) -> El {
    let has = |wanted| tickets.iter().filter(|t| t.outcome() == wanted).count();
    let (sent, unsent) = (has(Outcome::Sent), has(Outcome::NotSent));
    let are = |n| if n == 1 { "is" } else { "are" };
    let (title, words) = match tab {
        Tab::ToDo if is_waiting => (None, "Photos appear here as soon as they are read.".into()),
        Tab::ToDo => (
            Some("All checked"),
            match (sent, unsent) {
                (0, 0) => "You skipped everything.".into(),
                (0, n) => format!("{} {} not sent yet.", count(n, "place"), are(n)),
                (n, 0) => format!("{} {} on the map.", count(n, "place"), are(n)),
                (n, unsent) => {
                    let places = count(n, "place");
                    format!("{places} {} on the map, {unsent} not sent yet.", are(n))
                }
            },
        ),
        Tab::Done => (
            None,
            "What you finish goes to OpenStreetMap, and then appears here.".into(),
        ),
        Tab::Skipped => (None, "Nothing skipped.".into()),
    };
    col()
        .key("nothing")
        .w_full()
        .px(24.0)
        .pt(64.0)
        .gap(4.0)
        .items_center()
        .children(title.map(|title| text(title).font(NAME).color(t.text)))
        .child(
            text(words)
                .font(BODY)
                .color(t.text_secondary)
                .align(Align::Center)
                .wrap(),
        )
}

/// The photos of one list by result, each with what to expect.
fn results(s: &State, ui: &Ui, groups: &[&Group]) -> El {
    let t = &ui.theme;
    let mut list = col().w_full().gap(8.0);
    // In a list with one kind of result, the tab says it already.
    let is_plain = |group: &Group| matches!(group.outcome, Outcome::Sent | Outcome::Skipped);
    let has_titles = groups.len() > 1 || !groups.iter().all(|group| is_plain(group));
    if !has_titles {
        list = list.pt(8.0);
    }
    for group in groups {
        if has_titles {
            list = list.child(
                row()
                    .key(format!("group-{}", group.title))
                    .w_full()
                    .justify_between()
                    .items_center()
                    .pt(8.0)
                    .child(text(group.title).font(NAME).color(t.text))
                    .child(
                        text(group.tickets.len().to_string())
                            .font(SMALL)
                            .color(t.text_secondary),
                    ),
            );
        }
        // The reason is mostly the same for all of them.
        let problem = group.tickets[0].problem.as_ref();
        if let Some(problem) = problem.filter(|_| group.outcome == Outcome::NotSent) {
            list = list.child(
                text(problem.clone())
                    .font(SMALL)
                    .color(t.text_secondary)
                    .w_full()
                    .wrap(),
            );
        }
        for ticket in &group.tickets {
            list = list.child(line(s, ui, ticket));
        }
    }
    list
}

fn line(s: &State, ui: &Ui, ticket: &Ticket) -> El {
    let t = &ui.theme;
    let name = title(ticket);
    let mut line = row()
        .key(format!("ticket-{}", ticket.id))
        .label(name.clone())
        .w_full()
        .items_center()
        .gap(12.0)
        .padding(8.0)
        .radius(14.0)
        .fill(t.card)
        .press_scale(0.99);
    if let Some(photo) = ticket.photos.first() {
        let cell = Cell {
            sha256: photo.sha256.clone(),
            captured_local: photo.captured_local.clone(),
            status: Status::Uploaded,
        };
        line = line.child(
            el().size(56.0, 56.0)
                .child(thumbnail(s, t, "small", &cell, ROUND)),
        );
    }
    let mut words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(text(name).font(NAME).color(t.text).w_full().truncate());
    words = words.child(
        text(reason(ticket))
            .font(SMALL)
            .color(t.text_secondary)
            .w_full()
            .truncate(),
    );
    line = line.child(words);
    if to_check(ticket) || ticket.state == TicketState::Skipped {
        line = line.child(icon(&NEXT, 16.0).color(t.text_secondary).opacity(0.6));
    }
    let id = ticket.id.clone();
    line.on_press(move |s: &mut State, tx: &mut Tx| s.open_photo(id.clone(), tx))
}

pub fn green() -> Color {
    Color::srgb_u8(0x2b, 0x8a, 0x3e)
}

/// How far the photos on their way have come.
fn panel(s: &State, ui: &Ui, view: &View) -> El {
    let t = &ui.theme;
    let (uploaded, finished) = view.progress();
    let part = |share: f32, color: Color| {
        el().pin_frac(Some(0.0), Some(0.0), Some(1.0 - share), Some(0.0))
            .radius(3.0)
            .fill(color)
    };
    let bar = el()
        .key("uploads-bar")
        .w_full()
        .h(6.0)
        .radius(3.0)
        .clip_rounded(3.0)
        .fill(t.control_track)
        .child(part(uploaded, t.text_secondary.alpha(0.55)))
        .child(part(finished, green()));
    let mut previews = row().px(14.0).gap(6.0);
    for (cell, stage) in &view.photos {
        previews = previews.child(preview(s, ui, cell, *stage, view.sending));
    }
    for n in 0..view.copying {
        previews = previews.child(
            el().key(format!("copying-{n}"))
                .size(PREVIEW, PREVIEW)
                .radius(8.0)
                .fill(t.control_track),
        );
    }
    let limit = resting(s, view);
    let words = match limit {
        Some(_) => format!("{} for now", waiting(view.queued())),
        None => view.title(s.offline.is_some()),
    };
    let mut heading = row()
        .w_full()
        .px(14.0)
        .justify_between()
        .gap(8.0)
        .child(text(words).font(BODY).color(t.text).shrink().truncate());
    let ready = view.finished - view.failed;
    if ready > 0 {
        heading = heading.child(
            text(format!("{ready} ready"))
                .font(BODY)
                .color(t.text_secondary),
        );
    }
    floating(
        col()
            .key("uploads")
            .w_full()
            .py(13.0)
            .gap(10.0)
            .radius(18.0)
            .fill(t.card),
    )
    .transition(rising())
    .child(heading)
    .children(limit.map(|limit| {
        let words = format!(
            "You reached the limit of {limit} photos in 24 hours. The rest are read by themselves, \
             also with the app closed."
        );
        col().w_full().px(14.0).key("limit").child(soft(t, words))
    }))
    .child(col().w_full().px(14.0).child(bar))
    .child(
        el().key("uploads-photos")
            .w_full()
            .scroll_x()
            .scroll_margin(60.0)
            .child(previews),
    )
}

/// The daily limit, if the photos wait for nothing else.
fn resting(s: &State, view: &View) -> Option<u32> {
    let account = s.account.as_ref().filter(|account| is_at_limit(account))?;
    let is_all_there = view.uploaded == view.total && view.reading + view.finding == 0;
    (is_all_there && view.queued() > 0).then_some(account.photos_limit)
}

fn waiting(photos: usize) -> String {
    format!(
        "{} wait{}",
        count(photos, "photo"),
        if photos == 1 { "s" } else { "" }
    )
}

/// A small photo, dark until it is on the server, and with a tick once its result is known.
fn preview(s: &State, ui: &Ui, cell: &Cell, stage: Stage, sending: f32) -> El {
    let photo = thumbnail(s, &ui.theme, "up", cell, 8.0).clip_rounded(8.0);
    let cover = |top: f32, alpha: f32| {
        el().pin_frac(Some(0.0), Some(top), Some(0.0), Some(0.0))
            .fill(Color::BLACK.alpha(alpha))
    };
    let badge = |color: Color, words: &str| {
        el().pin(None, None, Some(2.0), Some(2.0))
            .size(16.0, 16.0)
            .radius(8.0)
            .center()
            .fill(color)
            .child(text(words.to_owned()).font(SMALL).color(Color::WHITE))
    };
    let photo = match stage {
        Stage::Waiting => photo.child(cover(0.0, 0.55)),
        // The photo appears from the top while it is sent.
        Stage::Sending => photo.child(cover(sending, 0.55)),
        Stage::Queued => photo.child(cover(0.0, 0.25)),
        Stage::Reading | Stage::FindingPlace => {
            let spinner = Spinner::new().size(16.0).color(Color::WHITE).build(&ui.kit);
            photo.child(cover(0.0, 0.25).center().child(spinner))
        }
        Stage::Done => photo.child(badge(green(), "✓")),
        Stage::Failed => photo.child(badge(red(), "!")),
    };
    let sha256 = cell.sha256.clone();
    el().key(preview_key(&cell.sha256))
        .size(PREVIEW, PREVIEW)
        .child(photo)
        .press_scale(0.95)
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_preview(&sha256, tx))
}

/// Takes the panel's place for a moment.
fn good_news(view: &View) -> El {
    let words = format!("✓ {}", view.result());
    floating(
        row()
            .key("uploads-done")
            .w_full()
            .h(52.0)
            .center()
            .radius(18.0)
            .fill(green()),
    )
    .transition(rising())
    .child(text(words).font(NAME).color(Color::WHITE))
}

fn more(s: &State, ui: &Ui, id: &str) -> Vec<El> {
    if s.menu != Some(Menu::Walk) {
        return Vec::new();
    }
    let id = id.to_owned();
    let add = menu_item("add-more", "Add more photos", ui.theme.text).on_press(
        move |s: &mut State, tx: &mut Tx| {
            s.menu = None;
            pick(tx, Some(id.clone()));
        },
    );
    let place = |card: El| card.pin(None, Some(ui.top + 54.0), Some(16.0), None);
    menu(&ui.theme, place, Vec2::new(1.0, 0.0), vec![add])
}

pub static NEXT: Icon = Icon {
    name: "next",
    view: 16.0,
    body: r#"<path d="M6 3L11 8L6 13" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
