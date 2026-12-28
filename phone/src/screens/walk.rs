//! One walk: what is to do, done and skipped, each a list of its own. While photos are on their way,
//! a panel floats above them.

use chrono::NaiveDate;
use pinhole_api::{Account, Outcome, Ticket, TicketState};
use pinhole_design::{
    BODY, CARD_RADIUS, CHOSEN, MARGIN, NAME, SMALL, TOP_GAP, TextSize, Theme, empty, floating,
    link_row, menu_item, page_title, raised, shortened, soft,
};
use rune::{Align, Color, El, ScrollSpec, Tx, col, el, row, text};
use rune_kit::Spinner;

use super::{
    back, countdown, dots, first_time, menu, message_room, messages, problem, rising, thumbnail,
    waiting_page,
};
use crate::{
    app::{Menu, State, Ui, pick, preview_key},
    batch::{Stage, View},
    cells::{Cell, cells},
    edits::today,
    labels::{clock, count, walk_details, walk_name},
    review::{Group, Tab, groups, reason, title},
    worker::{Status, is_at_limit},
};

/// Room below the list, so that the panel hides nothing for good. This is for normal text.
const PANEL: f32 = 150.0;
/// The panel is higher while it explains the daily limit.
const LIMIT: f32 = 72.0;
/// Between the edge of the panel and its words.
const INSIDE: f32 = 14.0;
/// The longest that the panel says while photos are on their way.
const LONGEST: &str = "Waiting for the server, 88 of 88 uploaded";
const PREVIEW: f32 = 40.0;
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
            good_news(&ui.theme, &view)
        } else {
            panel(s, ui, &view)
        }
    });

    let width = panel_width(ui);
    let grown = panel_line(ui) - TextSize::NORMAL.line(BODY);
    let room = PANEL + grown.max(0.0);
    let limited = s.account.as_ref().filter(|account| is_at_limit(account));
    let mut list = col()
        .w_full()
        .px(16.0)
        .gap(12.0)
        .pb(match (&panel, limited) {
            (Some(_), Some(account)) => {
                let words = resting_words(account, today());
                room + LIMIT + t.size.more(&words, BODY, width).min(resting_height(ui))
            }
            (Some(_), None) => room,
            (None, _) => MARGIN,
        } + message_room(ui));
    let is_coming = detail.is_none() && listed.is_some();
    list = if is_coming {
        let later = "Its photos appear here once there is a connection.";
        list.child(waiting_page(s, ui, "Loading photos…", later))
    } else if total == 0 && detail.is_some() {
        list.child(empty(t, None, "There are no photos in this walk."))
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
                .child(messages(s, ui, "walk", !says_offline))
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

/// Width of the words on the panel.
fn panel_width(ui: &Ui) -> f32 {
    ui.width - 2.0 * (MARGIN + INSIDE)
}

/// Height of what the panel says. With large text there is always room for a second line if that can
/// be necessary, because the words change while photos are sent and read.
fn panel_line(ui: &Ui) -> f32 {
    let size = ui.theme.size;
    let lines = if size.is_large() && size.width_of(LONGEST, BODY) > panel_width(ui) {
        2.0
    } else {
        1.0
    };
    lines * size.line(BODY)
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
        .child(part(finished, t.done));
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
    let limit = resting(s, view).map(|account| resting_words(account, today()));
    let words = match &limit {
        Some(_) => format!("{} for now", waiting(view.queued())),
        None => view.title(s.offline.is_some()),
    };
    let mut heading = row()
        .w_full()
        .px(INSIDE)
        .justify_between()
        .gap(8.0)
        .child(shortened(
            t,
            text(words).font(t.font(BODY)).color(t.text).shrink(),
        ));
    if t.size.is_large() {
        heading = heading.h(panel_line(ui));
    }
    let ready = view.finished - view.failed;
    if ready > 0 {
        heading = heading.child(
            text(format!("{ready} ready"))
                .font(t.font(BODY))
                .color(t.text_secondary),
        );
    }
    raised(
        t,
        col()
            .key("uploads")
            .w_full()
            .py(13.0)
            .gap(10.0)
            .radius(CARD_RADIUS),
    )
    .transition(rising())
    .child(heading)
    .children(limit.map(|words| {
        let words = soft(t, words);
        let place = col().w_full().px(INSIDE).key("limit");
        if !t.size.is_large() {
            return place.child(words);
        }
        // On a small screen, the panel would cover the tabs.
        place
            .max_h(resting_height(ui))
            .scroll(ScrollSpec::default())
            .child(words)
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

/// Which limit is reached, and when reading goes on. A server from before `photos_again_at` does not
/// say when.
fn resting_words(account: &Account, today: NaiveDate) -> String {
    let limit = if account.photos_read >= account.photos_limit {
        let limit = account.photos_limit;
        format!("You reached the limit of {limit} photos in 24 hours.")
    } else {
        "All mappers together reached the limit for 24 hours.".into()
    };
    let start = account.photos_again_at.as_deref().and_then(clock);
    let start = start.map_or("by themselves".into(), |at| {
        let day = if at.date() > today {
            "tomorrow"
        } else {
            "today"
        };
        format!("from about {} {day}", at.format("%-H:%M"))
    });
    format!("{limit} The rest are read {start}, also with the app closed.")
}

/// The most that these words get when text is large. The rest can be scrolled to.
fn resting_height(ui: &Ui) -> f32 {
    (0.2 * ui.height).max(2.5 * ui.theme.size.line(BODY))
}

/// The daily limit, if the photos wait for nothing else.
fn resting<'a>(s: &'a State, view: &View) -> Option<&'a Account> {
    let account = s.account.as_ref().filter(|account| is_at_limit(account))?;
    let is_all_there = view.uploaded == view.total && view.reading + view.finding == 0;
    (is_all_there && view.queued() > 0).then_some(account)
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
    let t = &ui.theme;
    let photo = thumbnail(s, t, "up", cell, 8.0).clip_rounded(8.0);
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
            .child(
                text(words.to_owned())
                    .font(SMALL.fixed())
                    .color(Color::WHITE),
            )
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
        Stage::Done => photo.child(badge(t.done, "✓")),
        Stage::Failed => photo.child(badge(t.danger, "!")),
    };
    let sha256 = cell.sha256.clone();
    el().key(preview_key(&cell.sha256))
        .size(PREVIEW, PREVIEW)
        .child(photo)
        .press_scale(0.95)
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_preview(&sha256, tx))
}

/// Takes the panel's place for a moment.
fn good_news(t: &Theme, view: &View) -> El {
    let words = format!("✓ {}", view.result());
    floating(
        row()
            .key("uploads-done")
            .w_full()
            .min_h(t.size.high(52.0, NAME))
            .px(12.0)
            .py(6.0)
            .center()
            .radius(CARD_RADIUS)
            .fill(t.done),
    )
    .transition(rising())
    .child(
        text(words)
            .font(t.font(NAME))
            .color(Color::WHITE)
            .align(Align::Center)
            .shrink()
            .min_w(0.0)
            .wrap(),
    )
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_limit_says_whose_it_is_and_when_it_is_over() {
        let mut account = Account {
            osm_id: 42,
            name: "anna".into(),
            profile_url: None,
            photos_read: 100,
            photos_limit: 100,
            photos_again_at: None,
            can_send: true,
        };
        let today = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        assert_eq!(
            resting_words(&account, today),
            "You reached the limit of 100 photos in 24 hours. The rest are read by themselves, \
             also with the app closed."
        );
        let at = "2026-12-28T12:05:00.000Z";
        account.photos_again_at = Some(at.into());
        account.photos_read = 3;
        // The clock depends on where this test runs.
        let local = clock(at).unwrap();
        let time = local.format("%-H:%M");
        assert_eq!(
            resting_words(&account, local.date()),
            format!(
                "All mappers together reached the limit for 24 hours. The rest are read from about \
                 {time} today, also with the app closed."
            )
        );
        let yesterday = local.date().pred_opt().unwrap();
        let words = resting_words(&account, yesterday);
        assert!(words.contains(&format!("{time} tomorrow")), "{words}");
    }
}
