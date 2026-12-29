//! Home: all walks.

use pinhole_api::{Cover, Walk};
use pinhole_design::{
    BODY, BUTTON_HEIGHT, CARD_RADIUS, HEADING, MARGIN, NAME, Theme, breaking, busy_pill, button,
    centered, icons::LOGO, middle, page_title, pill, soft,
};
use rune::{El, ScrollSpec, Tx, col, el, icon, row, text};

use super::{
    COVERS,
    account::{opener, refused},
    countdown, first_time, message_room, messages_about_photos, thumbnail,
};
use crate::{
    app::{APP_NAME, State, Ui, pick},
    cells::cells,
    labels::{walk_details, walk_name},
    worker::WALKS_WITH_COVERS,
};

/// Between what floats, and between that and the button.
const GAP: f32 = 8.0;

pub fn screen(s: &State, ui: &Ui) -> El {
    let t = &ui.theme;
    let mut list = col().w_full().gap(10.0).px(16.0).pb(message_room(ui));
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
            col().w_full().pt(16.0).pr(16.0).child(
                row()
                    .w_full()
                    .h(t.size.high(44.0, HEADING))
                    .items_center()
                    .child(page_title(t, "Walks", None).shrink())
                    .children(opener(s, t)),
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
        .child(col().w_full().px(MARGIN).pb(MARGIN).child(
            button(t, "add", "Add photos").on_press(|_: &mut State, tx: &mut Tx| pick(tx, None)),
        ));
    let above_button = MARGIN + t.size.high(BUTTON_HEIGHT, NAME) + GAP;
    el().w_full().h_full().child(page).child(
        col()
            .pin(Some(MARGIN), None, Some(MARGIN), Some(above_button))
            .gap(GAP)
            .child(messages_about_photos(s, ui, "walks", true))
            .children(countdown(s, ui, "walks")),
    )
}

/// The start page before the first walk.
fn welcome(t: &Theme) -> El {
    let words = "Photograph shop doors on a walk. Then add the photos here, and turn them into \
                 pins on OpenStreetMap.";
    middle(t)
        .key("welcome")
        .gap(14.0)
        .child(icon(&LOGO, 104.0))
        .child(text(APP_NAME).font(t.font(HEADING)).color(t.text))
        .child(centered(t, words, BODY))
}

fn card(s: &State, ui: &Ui, id: &str, walk: Option<&Walk>, with_covers: bool) -> El {
    let t = &ui.theme;
    let no_covers: &[Cover] = &[];
    let photos = cells(walk.map_or(no_covers, |walk| &walk.covers), s.local(id));
    let captured = first_time(&photos);
    let name = walk_name(walk.and_then(|walk| walk.title.as_deref()), captured);
    let mut heading = breaking(t, row())
        .w_full()
        .items_center()
        .justify_between()
        .gap(8.0)
        .child(
            text(name.clone())
                .font(t.font(NAME))
                .color(t.text)
                .shrink()
                .truncate(),
        );
    let is_uploading = s.is_uploading(id);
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
            Walk {
                ready_count,
                sending_count,
                ..
            } if ready_count > sending_count => {
                Some(format!("{} not sent", ready_count - sending_count))
            }
            Walk {
                ready_count: 1.., ..
            } => Some("sending".into()),
            Walk {
                sent_count: 1.., ..
            } => Some("sent".into()),
            _ => None,
        },
        (left, _) if is_uploading => Some(format!("{left} uploading")),
        (left, _) => Some(format!("{left} to upload")),
    };
    let on_server = walk.map_or(0, |walk| walk.photo_count as usize);
    let total = on_server + s.local(id).count() + s.picked.get(id).copied().unwrap_or(0);
    let details = walk_details(captured, total);
    let mut label = format!("{name}, {details}");
    if let Some(status) = status {
        label = format!("{label}, {status}");
        heading = heading.child(if is_uploading {
            busy_pill(t, &ui.kit, status)
        } else {
            pill(t, status)
        });
    }
    let mut card = col()
        .key(format!("walk-{id}"))
        .label(label)
        .w_full()
        .padding(14.0)
        .gap(4.0)
        .radius(CARD_RADIUS)
        .fill(t.card)
        .press_scale(0.99)
        .child(heading)
        .child(soft(t, details));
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
