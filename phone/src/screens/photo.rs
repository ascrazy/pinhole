//! One photo, and below it what the ticket needs: facts, a choice, or a review.
//!
//! Each number on the photo is where its fact was found.

use osm_companion_api::{ReadingState, Ticket, TicketState};
use rune::{Color, El, ScrollSpec, TextStyle, col, el, row, text};
use rune_kit::Spinner;

use super::{BODY, NAME, SMALL, back, button, choose, messages, review, soft};
use crate::{
    app::{Look, State, Ui},
    facts::{self, Row, Value},
    labels::walk_name,
    review::to_check,
    viewer::{Placement, around, place},
    worker::Command,
};

/// Height of the photo, as a share of the window's width.
const TALL: f32 = 0.86;
/// The same while there is a lot to read and decide below it.
const SMALLER: f32 = 0.6;
/// The same above the keyboard.
const STRIP: f32 = 0.3;
/// Size of a number.
const PIN: f32 = 24.0;

pub fn screen(s: &State, ui: &Ui, walk_id: &str, ticket_id: &str) -> El {
    let t = &ui.theme;
    let walk = s.details.get(walk_id).map(|detail| &detail.walk);
    let name = walk_name(
        walk.and_then(|walk| walk.title.as_deref()),
        walk.and_then(|walk| walk.first_captured_local.as_deref()),
    );
    let tickets = s.tickets(walk_id);
    let left = tickets.iter().filter(|ticket| to_check(ticket)).count();
    let mut top = row()
        .w_full()
        .items_center()
        .justify_between()
        .pr(16.0)
        .child(back(t, "photo", &name));
    if left > 0 {
        top = top.child(
            text(format!("{left} to check"))
                .font(SMALL)
                .color(t.text_secondary)
                .pt(8.0),
        );
    }
    let page = col().w_full().h_full().gap(8.0).child(top);
    let Some(ticket) = s.ticket(walk_id, ticket_id) else {
        return page.child(col().px(16.0).child(soft(t, "This photo is gone.")));
    };
    let rows = facts::rows(&ticket.facts);
    let choosing = s.choosing.as_deref() == Some(ticket_id);
    let is_last = left <= usize::from(to_check(ticket));
    let (tall, content, footer) = match ticket.state {
        TicketState::Working => (TALL, below(s, ui, ticket, &rows), None),
        TicketState::NeedsChoice => (
            SMALLER,
            choose::body(s, ui, ticket),
            Some(choose::footer(s, ui, ticket)),
        ),
        TicketState::NeedsReview if choosing => (
            SMALLER,
            choose::body(s, ui, ticket),
            Some(choose::footer(s, ui, ticket)),
        ),
        _ => (
            SMALLER,
            review::body(s, ui, ticket, &rows),
            Some(review::footer(s, ui, ticket, is_last)),
        ),
    };
    let mut page = page.child(messages(s, ui, "photo"));
    // The keyboard leaves little room. What is being corrected stays visible, though.
    let tall = match s.editing {
        _ if ui.keyboard == 0.0 => Some(tall),
        Some(_) => Some(STRIP),
        None => None,
    };
    if let Some(tall) = tall {
        let photo = viewer(s, ui, ticket, &rows.about, tall);
        page = page.child(col().w_full().px(16.0).child(photo));
    }
    page = page.child(
        col()
            .key(format!(
                "facts-{ticket_id}-{choosing}-{}",
                ticket.state.as_str()
            ))
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(content),
    );
    match footer {
        Some(footer) if ui.keyboard == 0.0 => page.child(footer),
        _ => page,
    }
}

fn viewer(s: &State, ui: &Ui, ticket: &Ticket, rows: &[Row], tall: f32) -> El {
    let size = (ui.width - 32.0, ui.width * tall);
    let frame = el()
        .key("viewer")
        .w_full()
        .h(size.1)
        .radius(16.0)
        .clip_rounded(16.0)
        .fill(Color::BLACK);
    let Some(photo) = ticket.photos.first() else {
        return frame;
    };
    let chosen = match s.look {
        Look::Fact(n) => rows.get(n).and_then(|row| row.area),
        _ => None,
    };
    let part = match s.look {
        Look::Whole => None,
        Look::Facts => around(rows.iter().filter_map(|row| row.area)),
        Look::Fact(_) => chosen,
    };
    let Placement { x, y, w, h } = place(size, photo.width as f32 / photo.height as f32, part);
    let mut whole = el().key("viewer-photo").absolute(x, y).size(w, h);
    // The small copy is there at once, and the large one covers it a moment later.
    if let Some(image) = s.thumbnails.get(&photo.sha256) {
        whole = whole.pixels(image.pixels());
    }
    let large = s.large.iter().find(|(sha256, _)| *sha256 == photo.sha256);
    if let Some((_, image)) = large.filter(|(_, image)| image.size().is_some()) {
        let cover = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
        whole = whole.child(cover.pixels(image.pixels()));
    }
    for (n, row) in rows.iter().enumerate() {
        let (Some(area), Some(number)) = (row.area, row.number) else {
            continue;
        };
        let (left, top) = (area.x as f32, area.y as f32);
        if s.look == Look::Fact(n) {
            let (right, bottom) = (1.0 - left - area.w as f32, 1.0 - top - area.h as f32);
            whole = whole.child(
                el().key("viewer-frame")
                    .pin_frac(Some(left), Some(top), Some(right), Some(bottom))
                    .radius(4.0)
                    .border(2.0, Color::WHITE),
            );
        }
        // Beside the text and not on it, as long as there is room on the photo.
        let pin = (left * w - PIN - 4.0).max(2.0);
        let middle = (top + area.h as f32 / 2.0) * h - PIN / 2.0;
        whole = whole.child(
            el().key(format!("pin-{n}"))
                .absolute(pin, middle.clamp(2.0, (h - PIN - 2.0).max(2.0)))
                .child(mark(number, s.look == Look::Fact(n))),
        );
    }
    frame.label("Photo").child(whole).on_press(|s: &mut State| {
        s.look = match s.look {
            Look::Facts => Look::Whole,
            Look::Whole | Look::Fact(_) => Look::Facts,
        };
    })
}

pub fn mark(number: usize, chosen: bool) -> El {
    let (back, front) = if chosen {
        (Color::BLACK, Color::WHITE)
    } else {
        (Color::WHITE, Color::BLACK)
    };
    el().size(PIN, PIN)
        .radius(PIN / 2.0)
        .center()
        .fill(back)
        .border(1.5, front)
        .child(
            text(number.to_string())
                .font(TextStyle::new(13.0, 700.0))
                .color(front),
        )
}

fn below(s: &State, ui: &Ui, ticket: &Ticket, rows: &facts::Rows) -> El {
    let t = &ui.theme;
    let list = col().w_full().px(16.0).pb(24.0).gap(8.0);
    if ticket.stuck {
        let id = ticket.id.clone();
        let what = match ticket.reading {
            ReadingState::Done => "The place could not be looked up",
            _ => "This photo could not be read",
        };
        return list
            .child(text(what).font(NAME).color(t.text))
            .child(soft(t, ticket.problem.clone().unwrap_or_default()))
            .child(
                button(t, "retry", "Try again")
                    .on_press(move |s: &mut State| s.send(Command::Retry(id.clone()))),
            );
    }
    let waiting = |words: &str| {
        let spinner = Spinner::new()
            .size(18.0)
            .color(t.text_secondary)
            .build(&ui.kit);
        row()
            .w_full()
            .gap(10.0)
            .items_center()
            .child(spinner)
            .child(text(words.to_owned()).font(BODY).color(t.text_secondary))
    };
    match ticket.reading {
        ReadingState::Waiting | ReadingState::Reading | ReadingState::Failed => {
            list.child(waiting("Reading this photo…"))
        }
        ReadingState::Done => {
            let mut list = list.child(waiting("Looking for this place on the map…"));
            for (n, row) in rows.about.iter().enumerate() {
                list = list.child(fact(s, ui, n, row));
            }
            if rows.about.is_empty() {
                list = list.child(soft(t, "Nothing about a business was found."));
            }
            if !rows.unused.is_empty() {
                list = list.child(
                    text("Not used")
                        .font(SMALL)
                        .color(t.text_secondary)
                        .pt(10.0),
                );
                for row in &rows.unused {
                    let Value::Text(words) = &row.value else {
                        continue;
                    };
                    list = list.child(soft(t, format!("{}: {words}", row.label)));
                }
            }
            list
        }
    }
}

fn fact(s: &State, ui: &Ui, n: usize, fact: &Row) -> El {
    let t = &ui.theme;
    let chosen = s.look == Look::Fact(n);
    let mut heading = row()
        .w_full()
        .justify_between()
        .child(text(fact.label).font(SMALL).color(t.text_secondary));
    if !fact.certain {
        heading = heading.child(text("not sure").font(SMALL).color(t.text));
    }
    let mut words = col().grow(1.0).min_w(0.0).gap(2.0).child(heading);
    match &fact.value {
        Value::Text(value) => {
            words = words.child(text(value.clone()).font(NAME).color(t.text).w_full().wrap());
        }
        Value::Hours(lines) => {
            for (days, times) in lines {
                words = words.child(
                    row()
                        .w_full()
                        .justify_between()
                        .gap(12.0)
                        .child(text(days.clone()).font(BODY).color(t.text))
                        .child(text(times.clone()).font(NAME).color(t.text)),
                );
            }
        }
    }
    let mark = match fact.number {
        Some(number) => mark(number, chosen),
        None => el().size(PIN, PIN),
    };
    let card = row()
        .key(format!("fact-{n}"))
        .w_full()
        .padding(12.0)
        .gap(12.0)
        .items_start()
        .radius(14.0)
        .fill(t.card)
        .child(mark)
        .child(words);
    if fact.area.is_none() {
        return card;
    }
    card.label(fact.label)
        .press_scale(0.99)
        .on_press(move |s: &mut State| {
            s.look = if s.look == Look::Fact(n) {
                Look::Facts
            } else {
                Look::Fact(n)
            };
        })
}
