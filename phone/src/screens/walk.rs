//! One walk: a grid of its photos. A photo never moves in the grid, whatever happens to it.

use std::collections::HashMap;

use osm_companion_api::{ReadingState, Ticket};
use rune::{Color, El, ScrollSpec, TextStyle, Tx, col, el, row, text};
use rune_kit::Spinner;

use super::{HEADING, SMALL, back, button, first_time, messages, soft, thumbnail};
use crate::{
    app::{State, Ui, pick},
    cells::{Cell, cells},
    facts,
    labels::{count, walk_details, walk_name},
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

    let tickets: Vec<&Ticket> = detail.iter().flat_map(|detail| &detail.tickets).collect();
    let by_photo: HashMap<&str, &Ticket> = tickets
        .iter()
        .flat_map(|ticket| {
            ticket
                .photos
                .iter()
                .map(|photo| (photo.sha256.as_str(), *ticket))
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
    let list = col()
        .w_full()
        .px(16.0)
        .pb(16.0)
        .gap(12.0)
        // Always one line, so that nothing below it moves.
        .child(soft(t, progress(total, s.left_to_upload(id), &tickets)))
        .child(grid);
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
                .key(format!("photos-{id}"))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(list),
        )
        .child(
            col().w_full().px(16.0).pb(16.0).child(
                button(t, "add-more", "Add more photos")
                    .on_press(move |_: &mut State, tx: &mut Tx| pick(tx, Some(more.clone()))),
            ),
        )
}

fn progress(total: usize, left: usize, tickets: &[&Ticket]) -> String {
    let in_state = |state| tickets.iter().filter(|t| t.reading == state).count();
    let (done, failed) = (in_state(ReadingState::Done), in_state(ReadingState::Failed));
    let lost = tickets
        .iter()
        .filter(|ticket| ticket.location.is_none())
        .count();
    if total == 0 {
        return "These photos are already in another walk.".into();
    }
    if left > 0 {
        return format!("{} of {} uploaded", total - left, count(total, "photo"));
    }
    if done + failed < total {
        return format!("{} of {} read", done + failed, count(total, "photo"));
    }
    match (failed, lost) {
        (0, 0) => "All photos are read.".into(),
        (0, _) => format!("{} without a location", count(lost, "photo")),
        _ => format!("{} could not be read", count(failed, "photo")),
    }
}

const ROUND: f32 = 10.0;

fn square(s: &State, ui: &Ui, cell: &Cell, ticket: Option<&Ticket>) -> El {
    let photo = thumbnail(s, &ui.theme, "photo", cell, ROUND).clip_rounded(ROUND);
    if let Some(sign) = on_the_way(ui, cell) {
        return photo.child(sign);
    }
    let Some(ticket) = ticket else { return photo };
    let photo = match ticket.reading {
        ReadingState::Waiting | ReadingState::Reading => {
            let spinner = Spinner::new().size(14.0).color(Color::WHITE).build(&ui.kit);
            photo.child(chip(cell).child(spinner))
        }
        ReadingState::Failed => {
            let mark = text("!")
                .font(TextStyle::new(15.0, 700.0))
                .color(Color::WHITE);
            photo.child(chip(cell).child(mark))
        }
        ReadingState::Done => photo.child(caption(cell, facts::name(&ticket.facts))),
    };
    let (label, id) = (
        facts::name(&ticket.facts).unwrap_or("Photo").to_owned(),
        ticket.id.clone(),
    );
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
fn caption(cell: &Cell, name: Option<&str>) -> El {
    let words = text(name.unwrap_or("No name").to_owned())
        .font(SMALL)
        .color(Color::WHITE);
    row()
        .key(format!("caption-{}", cell.sha256))
        .pin(Some(0.0), None, Some(0.0), Some(0.0))
        .px(8.0)
        .py(5.0)
        .fill(Color::BLACK.alpha(0.6))
        .child(words.shrink().truncate())
}
