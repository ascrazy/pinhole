//! One walk. While the app works on it, a grid in which no photo ever moves. Afterwards, the
//! photos by result.

use std::collections::HashMap;

use osm_companion_api::{Ticket, TicketState};
use rune::{Color, El, ScrollSpec, TextStyle, Tx, col, el, row, text};
use rune_kit::Spinner;

use super::{
    HEADING, NAME, SMALL, back, button, first_time, messages, pill, quiet_button, soft, thumbnail,
};
use crate::{
    app::{State, Ui, pick},
    cells::{Cell, cells},
    labels::{count, walk_details, walk_name},
    review::{groups, reason, title, to_check},
    worker::Status,
};

pub fn screen(s: &State, ui: &Ui, id: &str) -> El {
    let t = &ui.theme;
    let detail = s.details.get(id);
    let photos = cells(s.photos(id), s.local(id));
    let picked = s.picked.get(id).copied().unwrap_or(0);
    let total = photos.len() + picked;
    let captured = first_time(&photos);
    let title = detail.and_then(|detail| detail.walk.title.as_deref());

    let tickets = s.tickets(id);
    let by_photo: HashMap<&str, &Ticket> = tickets
        .iter()
        .flat_map(|ticket| {
            ticket
                .photos
                .iter()
                .map(move |photo| (photo.sha256.as_str(), ticket))
        })
        .collect();
    let mut grid = row().w_full().gap(6.0).equal_columns(3);
    for cell in &photos {
        let ticket = by_photo.get(cell.sha256.as_str()).copied();
        grid = grid.child(square(s, ui, cell, ticket));
    }
    // Photos that are still being copied from the gallery.
    for n in 0..picked {
        let empty = el().key(format!("picked-{n}")).w_full().aspect_ratio(1.0);
        grid = grid.child(empty.radius(10.0).fill(t.control_track));
    }
    let sorted = s.sorted.contains(id);
    let mut list = col()
        .w_full()
        .px(16.0)
        .pb(16.0)
        .gap(12.0)
        // Always one line, so that nothing below it moves.
        .child(soft(t, progress(total, s.left_to_upload(id), tickets)));
    list = if sorted {
        list.child(results(s, ui, tickets))
    } else {
        list.child(grid)
    };
    let more = id.to_owned();
    col()
        .w_full()
        .h_full()
        .gap(10.0)
        .child(back(t, "walk", "Walks"))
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
                .child(soft(t, walk_details(captured, total))),
        )
        .child(messages(s, ui, "walk"))
        .child(
            col()
                .key(format!("photos-{id}-{sorted}"))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(list),
        )
        .child(
            col()
                .w_full()
                .px(16.0)
                .pb(8.0)
                .children(main_action(s, ui, id))
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .children(send_ready(s, ui, id))
                        .child(quiet_button(t, "add-more", "Add more photos").on_press(
                            move |_: &mut State, tx: &mut Tx| pick(tx, Some(more.clone())),
                        )),
                ),
        )
}

/// How many photos wait for the mapper, and how many places can be sent.
fn left_and_ready(s: &State, id: &str) -> (usize, usize) {
    let tickets = s.tickets(id);
    let count_if = |wanted: fn(&Ticket) -> bool| tickets.iter().filter(|t| wanted(t)).count();
    (
        count_if(to_check),
        count_if(|ticket| ticket.state == TicketState::Ready),
    )
}

/// What to do next with the walk, if there is something.
fn main_action(s: &State, ui: &Ui, id: &str) -> Option<El> {
    if !s.is_ready(id) {
        return None;
    }
    let t = &ui.theme;
    let walk_id = id.to_owned();
    match left_and_ready(s, id) {
        (0, 0) => None,
        (0, ready) => {
            let words = format!("Send {} to OpenStreetMap", count(ready, "place"));
            Some(
                button(t, "send", &words)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.open_send(&walk_id, tx)),
            )
        }
        // The photos are sorted only when asked, and never while someone looks at them.
        (left, _) => Some(
            button(t, "check", &format!("Check {}", count(left, "photo"))).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    s.sorted.insert(walk_id.clone());
                    s.next_photo(tx);
                },
            ),
        ),
    }
}

/// Lets the mapper send what is ready before everything is checked.
fn send_ready(s: &State, ui: &Ui, id: &str) -> Option<El> {
    let (1.., ready @ 1..) = left_and_ready(s, id) else {
        return None;
    };
    let walk_id = id.to_owned();
    Some(
        quiet_button(&ui.theme, "send", &format!("Send {ready} ready"))
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_send(&walk_id, tx)),
    )
}

/// The photos by result, each with what to expect.
fn results(s: &State, ui: &Ui, tickets: &[Ticket]) -> El {
    let t = &ui.theme;
    let mut list = col().w_full().gap(8.0);
    for group in groups(tickets) {
        list = list.child(
            row()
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
        for ticket in group.tickets {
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
    let pending = ticket.pending();
    if to_check(ticket) && pending > 0 {
        line = line.child(pill(t, format!("{pending} to decide")));
    }
    let id = ticket.id.clone();
    line.on_press(move |s: &mut State, tx: &mut Tx| s.open_photo(id.clone(), tx))
}

fn progress(total: usize, left: usize, tickets: &[Ticket]) -> String {
    let count_if = |wanted: fn(&Ticket) -> bool| tickets.iter().filter(|t| wanted(t)).count();
    if total == 0 {
        return "These photos are already in another walk.".into();
    }
    if left > 0 {
        return format!("{} of {} uploaded", total - left, count(total, "photo"));
    }
    let stuck = count_if(|ticket| ticket.stuck);
    let working = count_if(|ticket| ticket.state == TicketState::Working && !ticket.stuck);
    if working > 0 || tickets.is_empty() {
        let done = total - working.min(total);
        return format!("{done} of {} looked up", count(total, "photo"));
    }
    if stuck > 0 {
        return format!("{} could not be looked up", count(stuck, "photo"));
    }
    match (
        count_if(to_check),
        count_if(|t| t.state == TicketState::Ready),
    ) {
        (0, 0) => "Nothing left to do.".into(),
        (0, ready) => format!("All checked, {} ready", count(ready, "photo")),
        (left, _) => format!(
            "{} of {} checked",
            total - left.min(total),
            count(total, "photo")
        ),
    }
}

const ROUND: f32 = 10.0;

fn square(s: &State, ui: &Ui, cell: &Cell, ticket: Option<&Ticket>) -> El {
    let photo = thumbnail(s, &ui.theme, "photo", cell, ROUND).clip_rounded(ROUND);
    if let Some(sign) = on_the_way(ui, cell) {
        return photo.child(sign);
    }
    let Some(ticket) = ticket else { return photo };
    let photo = if ticket.stuck {
        let mark = text("!")
            .font(TextStyle::new(15.0, 700.0))
            .color(Color::WHITE);
        photo.child(chip(cell).child(mark))
    } else if ticket.state == TicketState::Working {
        let spinner = Spinner::new().size(14.0).color(Color::WHITE).build(&ui.kit);
        photo.child(chip(cell).child(spinner))
    } else {
        photo.child(caption(cell, &title(ticket)))
    };
    let (label, id) = (title(ticket), ticket.id.clone());
    photo
        .label(label)
        .press_scale(0.97)
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_photo(id.clone(), tx))
}

/// Covers a photo until it has reached the server.
fn on_the_way(ui: &Ui, cell: &Cell) -> Option<El> {
    let sign = match cell.status {
        Status::Uploaded => return None,
        Status::Waiting => text("↑")
            .font(TextStyle::new(20.0, 600.0))
            .color(Color::WHITE),
        Status::Sending => Spinner::new().size(22.0).color(Color::WHITE).build(&ui.kit),
    };
    let cover = el().key(format!("overlay-{}", cell.sha256));
    Some(
        cover
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(Color::BLACK.alpha(0.5))
            .center()
            .child(sign),
    )
}

/// A small mark in the corner, while a photo is being read or after that failed.
fn chip(cell: &Cell) -> El {
    el().key(format!("chip-{}", cell.sha256))
        .pin(None, None, Some(6.0), Some(6.0))
        .size(26.0, 26.0)
        .radius(13.0)
        .fill(Color::BLACK.alpha(0.6))
        .center()
}

/// The business's name along the lower edge.
fn caption(cell: &Cell, name: &str) -> El {
    let words = text(name.to_owned()).font(SMALL).color(Color::WHITE);
    row()
        .key(format!("caption-{}", cell.sha256))
        .pin(Some(0.0), None, Some(0.0), Some(0.0))
        .px(8.0)
        .py(5.0)
        .fill(Color::BLACK.alpha(0.6))
        .child(words.shrink().truncate())
}
