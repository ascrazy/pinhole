//! One walk: what is to do, done and skipped, each a list of its own. While photos are on their way,
//! a panel floats above them.

use pinhole_api::{Outcome, Ticket, TicketState};
use pinhole_design::{
    BODY, CHOSEN, MARGIN, NAME, SMALL, TOP_GAP, Theme, empty, link_row, menu_item, page_title,
    shortened,
};
use rune::{Color, El, ScrollSpec, Tx, col, el, row, text};

use super::{
    back, countdown, dots, first_time, menu, message_room, messages_about_photos, problem,
    thumbnail, uploads, waiting_page,
};
use crate::{
    app::{Menu, State, Ui, pick},
    cells::{Cell, cells},
    labels::{count, walk_details, walk_name},
    review::{Group, Tab, groups, reason, title},
    worker::Status,
};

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
            uploads::good_news(&ui.theme, id, &view)
        } else {
            uploads::panel(s, ui, id, &view)
        }
    });

    let mut list = col().w_full().px(16.0).gap(12.0).pb(match &panel {
        Some(_) => uploads::panel_room(s, ui, id),
        None => MARGIN,
    } + message_room(ui));
    let is_coming = detail.is_none() && listed.is_some();
    list = if is_coming {
        let later = "Its photos appear here once there is a connection.";
        list.child(waiting_page(s, ui, "Loading photos…", later))
    } else if total == 0 {
        // Without a photo that can be used, a new walk only exists on this page.
        let words = match detail {
            Some(_) => "There are no photos in this walk.",
            None => "No photos were added.",
        };
        list.child(empty(t, None, words))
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
        .gap(TOP_GAP)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .pr(8.0)
                .child(back(t, "walk", "Walks"))
                .child(dots(t, Menu::Walk)),
        )
        .child(page_title(t, walk_name(title, captured), Some(details)))
        .child(tabs(s, ui, (!is_coming).then_some(&groups)))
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
                .pin(Some(MARGIN), None, Some(MARGIN), Some(MARGIN))
                .gap(8.0)
                .child(messages_about_photos(s, ui, "walk", !says_offline))
                .children(countdown(s, ui, "walk"))
                .children(panel),
        )
        .children(more(s, ui, id))
}

/// Switches between the lists. The numbers are missing until the photos are known.
fn tabs(s: &State, ui: &Ui, groups: Option<&Vec<Group>>) -> El {
    let t = &ui.theme;
    let share = 1.0 / Tab::ALL.len() as f32;
    // With large text, the numbers go below the names. That does not depend on the numbers, so that
    // nothing moves when they change.
    let number = t.size.width_of("88", BODY);
    let widest = Tab::ALL.map(|tab| 5.0 + 13.0 + number + t.size.width_of(tab.title(), CHOSEN));
    let room = (ui.width - 38.0) * share;
    let is_high = t.size.is_large() && widest.into_iter().any(|width| width > room);
    let height = if is_high {
        2.0 * t.size.line(BODY) + 8.0
    } else {
        t.size.high(40.0, BODY)
    };
    let mut all = row().role("tablist").w_full().h_full();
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
        let name = text(tab.title()).font(t.font(font)).color(color);
        let number = text(total.to_string())
            .font(t.font(BODY))
            .color(t.text_secondary);
        let mut words = row().gap(5.0).items_center();
        if !is_high {
            words = words.child(name.clone());
        }
        if groups.is_some() {
            words = words.child(number);
        }
        if has_trouble {
            words = words.child(el().size(8.0, 8.0).radius(4.0).fill(t.waiting));
        }
        if is_high {
            let below = words.h(t.size.line(BODY));
            words = col().items_center().child(name).child(below);
        }
        let trouble = if has_trouble { ", not all sent" } else { "" };
        all = all.child(
            el().key(format!("list-{n}"))
                .role("tab")
                .checked(is_now)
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
            .child(el().w_full().h(height).child(now).child(all)),
    )
}

/// What an empty list says.
fn nothing(t: &Theme, tab: Tab, is_waiting: bool, tickets: &[Ticket]) -> El {
    let has = |wanted| tickets.iter().filter(|t| t.state == wanted).count();
    // "Publish" can still be taken back or fail, so only what has arrived is on the map.
    let (sent, unsent) = (has(TicketState::Sent), has(TicketState::Ready));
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
    empty(t, title, words).key("nothing")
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
                    .gap(8.0)
                    .child(
                        text(group.title)
                            .font(t.font(NAME))
                            .color(t.text)
                            .shrink()
                            .wrap(),
                    )
                    .child(
                        text(group.tickets.len().to_string())
                            .font(t.font(SMALL))
                            .color(t.text_secondary),
                    ),
            );
        }
        // The reason is mostly the same for all of them.
        if group.outcome == Outcome::NotSent {
            list = list.children(problem(t, group.tickets[0]));
        }
        for ticket in &group.tickets {
            list = list.child(line(s, ui, ticket));
        }
    }
    list
}

const ROUND: f32 = 10.0;

fn line(s: &State, ui: &Ui, ticket: &Ticket) -> El {
    let t = &ui.theme;
    let name = title(ticket);
    let reason = if s.waits(&ticket.id) {
        "Goes on once there is a connection".into()
    } else {
        reason(ticket)
    };
    let label = format!("{name}, {reason}");
    let picture = ticket.photos.first().map(|photo| {
        let cell = Cell {
            sha256: photo.sha256.clone(),
            captured_local: photo.captured_local.clone(),
            status: Status::Uploaded,
        };
        el().size(56.0, 56.0)
            .child(thumbnail(s, t, "small", &cell, ROUND))
    });
    let name = text(name).font(t.font(NAME)).color(t.text).w_full();
    let reason = text(reason).font(t.font(SMALL)).color(t.text_secondary);
    let words = col()
        .gap(2.0)
        .child(shortened(t, name))
        .child(shortened(t, reason.w_full()));
    let id = ticket.id.clone();
    link_row(t, &format!("ticket-{id}"), label, picture, words)
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_photo(id.clone(), tx))
}

fn more(s: &State, ui: &Ui, id: &str) -> Vec<El> {
    if s.menu != Some(Menu::Walk) {
        return Vec::new();
    }
    let id = id.to_owned();
    let add = menu_item(&ui.theme, "add-more", "Add more photos", ui.theme.text).on_press(
        move |s: &mut State, tx: &mut Tx| {
            s.menu = None;
            pick(tx, Some(id.clone()));
        },
    );
    menu(ui, vec![add])
}
