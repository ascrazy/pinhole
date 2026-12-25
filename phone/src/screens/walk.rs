//! One walk: its photos by result. While photos are on their way, a panel floats above them.

use osm_companion_api::{Ticket, TicketState};
use rune::{Color, El, Icon, ScrollSpec, Transition, Tx, col, el, icon, row, text};
use rune_kit::Spinner;

use super::{
    BODY, HEADING, NAME, SMALL, back, button, first_time, floating, messages, soft, thumbnail,
};
use crate::{
    app::{State, Ui, pick, preview_key},
    batch::{Stage, View},
    cells::{Cell, cells},
    labels::{count, walk_checked, walk_details, walk_name},
    review::{groups, reason, title, to_check},
    worker::Status,
};

/// Room below the list, so that the panel hides nothing for good.
const PANEL: f32 = 148.0;
const PREVIEW: f32 = 40.0;
const ROUND: f32 = 10.0;

pub fn screen(s: &State, ui: &Ui, id: &str) -> El {
    let t = &ui.theme;
    let detail = s.details.get(id);
    // Until its photos are here, what the list of walks says about it.
    let listed = s.walks.iter().find(|walk| walk.id == id);
    let walk = detail.map(|detail| &detail.walk).or(listed);
    let photos = cells(s.photos(id), s.local(id));
    let total = photos.len() + s.picked.get(id).copied().unwrap_or(0);
    let captured =
        first_time(&photos).or_else(|| walk.and_then(|walk| walk.first_captured_local.as_deref()));
    let title = walk.and_then(|walk| walk.title.as_deref());
    let tickets = s.tickets(id);

    let stages = s.stages(id);
    let batch = s.batches.get(id);
    let has_panel = batch.is_some_and(|batch| !batch.is_empty() || s.picked.contains_key(id));
    let panel = batch.filter(|_| has_panel).map(|batch| {
        let copying = s.picked.get(id).copied().unwrap_or(0);
        let view = batch.view(&stages, copying, s.progress);
        if batch.is_done {
            good_news(&view)
        } else {
            panel(s, ui, &view)
        }
    });

    let mut list = col()
        .w_full()
        .px(16.0)
        .gap(12.0)
        .pb(if panel.is_some() { PANEL } else { 24.0 });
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
        list.child(soft(t, "These photos are already in another walk."))
    } else {
        list.child(results(s, ui, id, tickets))
    };
    let details = match listed.filter(|_| is_coming) {
        Some(walk) => walk_details(captured, walk.photo_count as usize + total),
        None => walk_checked(captured, total, tickets),
    };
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
                .child(
                    el().key("menu")
                        .label("More")
                        .size(44.0, 44.0)
                        .mt(8.0)
                        .center()
                        .radius(22.0)
                        .press_scale(0.94)
                        .child(icon(&DOTS, 22.0).color(t.text_secondary))
                        .on_press(|s: &mut State| s.menu = !s.menu),
                ),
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
        .child(
            col()
                .key(format!("photos-{id}"))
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
                .children(panel),
        )
        .children(s.menu.then(|| menu(ui, id)).into_iter().flatten())
}

/// The photos by result, each with what to expect.
fn results(s: &State, ui: &Ui, id: &str, tickets: &[Ticket]) -> El {
    let t = &ui.theme;
    let mut list = col().w_full().gap(8.0);
    for group in groups(tickets) {
        let name = group.title;
        list = list.child(
            row()
                .key(format!("group-{name}"))
                .w_full()
                .justify_between()
                .items_center()
                .pt(8.0)
                .child(text(name).font(NAME).color(t.text))
                .child(
                    text(group.tickets.len().to_string())
                        .font(SMALL)
                        .color(t.text_secondary),
                ),
        );
        // It belongs to the photos that it sends.
        if group.tickets[0].state == TicketState::Ready {
            let words = format!(
                "Send {} to OpenStreetMap",
                count(group.tickets.len(), "place")
            );
            let walk_id = id.to_owned();
            list = list.child(
                button(t, "send", &words)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.open_send(&walk_id, tx)),
            );
        }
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
    if to_check(ticket) {
        line = line.child(icon(&NEXT, 16.0).color(t.text_secondary).opacity(0.6));
    }
    let id = ticket.id.clone();
    line.on_press(move |s: &mut State, tx: &mut Tx| s.open_photo(id.clone(), tx))
}

fn green() -> Color {
    Color::srgb_u8(0x2b, 0x8a, 0x3e)
}

/// Slides in from below, and leaves the same way.
fn rising() -> Transition {
    Transition::offset(0.0, 60.0).combined(Transition::opacity())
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
    let mut heading = row().w_full().px(14.0).justify_between().gap(8.0).child(
        text(view.title(s.offline.is_some()))
            .font(BODY)
            .color(t.text)
            .shrink()
            .truncate(),
    );
    if view.finished > 0 {
        heading = heading.child(
            text(format!("{} ready", view.finished))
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
    .child(col().w_full().px(14.0).child(bar))
    .child(
        el().key("uploads-photos")
            .w_full()
            .scroll_x()
            .scroll_margin(60.0)
            .child(previews),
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
        Stage::Reading => {
            let spinner = Spinner::new().size(16.0).color(Color::WHITE).build(&ui.kit);
            photo.child(cover(0.0, 0.25).center().child(spinner))
        }
        Stage::Done => photo.child(badge(green(), "✓")),
        Stage::Failed => photo.child(badge(Color::srgb_u8(0xc9, 0x2a, 0x2a), "!")),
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

/// The menu below its button. A tap elsewhere closes it.
fn menu(ui: &Ui, id: &str) -> Vec<El> {
    let t = &ui.theme;
    let id = id.to_owned();
    let item = |key: &str, words: &str| {
        row()
            .key(key.to_owned())
            .label(words.to_owned())
            .w_full()
            .h(52.0)
            .px(18.0)
            .items_center()
            .child(text(words.to_owned()).font(BODY).color(t.text))
    };
    vec![
        el().key("menu-away")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .on_press(|s: &mut State| s.menu = false),
        floating(
            col()
                .key("menu-card")
                .pin(None, Some(ui.top + 54.0), Some(12.0), None)
                .w(230.0)
                .radius(16.0)
                .clip_rounded(16.0)
                .fill(t.card),
        )
        .transition(Transition::scale_anchor(0.9, rune::Vec2::new(1.0, 0.0)))
        .child(
            item("add-more", "Add more photos").on_press(move |s: &mut State, tx: &mut Tx| {
                s.menu = false;
                pick(tx, Some(id.clone()));
            }),
        ),
    ]
}

static DOTS: Icon = Icon {
    name: "dots",
    view: 16.0,
    body: r#"<circle cx="3" cy="8" r="1.4" fill="currentColor"/><circle cx="8" cy="8" r="1.4" fill="currentColor"/><circle cx="13" cy="8" r="1.4" fill="currentColor"/>"#,
};
static NEXT: Icon = Icon {
    name: "next",
    view: 16.0,
    body: r#"<path d="M6 3L11 8L6 13" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
