//! Home: all walks.

use osm_companion_api::{Cover, Walk};
use rune::{Align, El, Icon, ScrollSpec, Tx, col, el, icon, row, text, tok::Theme};

use super::{
    BODY, COVERS, HEADING, NAME,
    account::{opener, refused},
    button, countdown, first_time, messages, pill, soft, thumbnail,
};
use crate::{
    app::{APP_NAME, State, Ui, pick},
    cells::cells,
    labels::{walk_details, walk_name},
    worker::WALKS_WITH_COVERS,
};

/// The same drawing as the icon on the phone's home screen.
pub static LOGO: Icon = Icon {
    name: "logo",
    view: 100.0,
    body: include_str!("../../../favicon.svg"),
};

pub fn screen(s: &State, ui: &Ui) -> El {
    let t = &ui.theme;
    let mut list = col().w_full().gap(10.0).px(16.0).pb(16.0);
    list = list.children(refused(s, t));
    let mut shown = 0;
    // Walks that only exist on this phone so far come first.
    let mut new: Vec<_> = s
        .local
        .iter()
        .map(|photo| &photo.walk_id)
        .chain(s.picked.keys())
        .collect();
    new.sort_unstable();
    new.dedup();
    new.retain(|id| !s.walks.iter().any(|walk| walk.id == **id));
    for id in new.into_iter().rev() {
        list = list.child(card(s, ui, id, None, true));
        shown += 1;
    }
    for walk in &s.walks {
        list = list.child(card(s, ui, &walk.id, Some(walk), shown < WALKS_WITH_COVERS));
        shown += 1;
    }
    // Not before it is certain, or it would flash up at every start.
    if shown == 0 && (s.knows_walks || s.offline.is_some()) {
        list = list.child(welcome(t));
    }
    let page = col()
        .w_full()
        .h_full()
        .gap(12.0)
        .child(
            col().w_full().px(16.0).pt(16.0).child(
                row()
                    .w_full()
                    .h(44.0)
                    .items_center()
                    .justify_between()
                    .child(text("Walks").font(HEADING).color(t.text))
                    .children(opener(s)),
            ),
        )
        .child(
            col()
                .key("walks-list")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(list),
        )
        .child(col().w_full().px(16.0).pb(16.0).child(
            button(t, "add", "Add photos").on_press(|_: &mut State, tx: &mut Tx| pick(tx, None)),
        ));
    el().w_full().h_full().child(page).child(
        col()
            .pin(Some(16.0), None, Some(16.0), Some(82.0))
            .gap(8.0)
            .child(messages(s, ui, "walks", true))
            .children(countdown(s, ui, "walks")),
    )
}

/// The start page before the first walk.
fn welcome(t: &Theme) -> El {
    col()
        .key("welcome")
        .w_full()
        .pt(72.0)
        .gap(14.0)
        .items_center()
        .child(icon(&LOGO, 104.0))
        .child(text(APP_NAME).font(HEADING).color(t.text))
        .child(
            text("Photograph shop doors on a walk. Then add the photos here, and turn them into pins on OpenStreetMap.")
                .font(BODY)
                .color(t.text_secondary)
                .align(Align::Center)
                .max_w(300.0)
                .wrap(),
        )
}

fn card(s: &State, ui: &Ui, id: &str, walk: Option<&Walk>, with_covers: bool) -> El {
    let t = &ui.theme;
    let no_covers: &[Cover] = &[];
    let photos = cells(walk.map_or(no_covers, |walk| &walk.covers), s.local(id));
    let captured = first_time(&photos);
    let name = walk_name(walk.and_then(|walk| walk.title.as_deref()), captured);
    let mut heading = row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(8.0)
        .child(
            text(name.clone())
                .font(NAME)
                .color(t.text)
                .shrink()
                .truncate(),
        );
    let status = match (s.left_to_upload(id), walk) {
        (0, None) => None,
        (0, Some(walk)) => match walk {
            Walk {
                unread_count: n @ 1..,
                ..
            } => Some(format!("{n} in progress")),
            Walk {
                to_check_count: n @ 1..,
                ..
            } => Some(format!("{n} to check")),
            // The others are on the map in a moment.
            Walk {
                ready_count,
                sending_count,
                ..
            } if ready_count > sending_count => {
                Some(format!("{} not sent", ready_count - sending_count))
            }
            Walk {
                ready_count: 1.., ..
            }
            | Walk {
                sent_count: 1.., ..
            } => Some("sent".into()),
            _ => None,
        },
        (left, _) => Some(format!("{left} to upload")),
    };
    if let Some(status) = status {
        heading = heading.child(pill(t, status));
    }
    let on_server = walk.map_or(0, |walk| walk.photo_count as usize);
    let total = on_server + s.local(id).count() + s.picked.get(id).copied().unwrap_or(0);
    let mut card = col()
        .key(format!("walk-{id}"))
        .label(name)
        .w_full()
        .padding(14.0)
        .gap(4.0)
        .radius(16.0)
        .fill(t.card)
        .press_scale(0.99)
        .child(heading)
        .child(soft(t, walk_details(captured, total)));
    if with_covers {
        let mut strip = row().w_full().pt(6.0).gap(6.0).equal_columns(COVERS);
        for cell in photos.iter().take(COVERS) {
            strip = strip.child(thumbnail(s, t, "cover", cell, 8.0));
        }
        card = card.child(strip);
    }
    let id = id.to_owned();
    card.on_press(move |s: &mut State, tx: &mut Tx| s.open_walk(id.clone(), tx))
}
