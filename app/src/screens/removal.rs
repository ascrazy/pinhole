//! What goes away with a place that is not there any more. It looks like the page on which a photo is checked, without
//! the photo and without anything to decide about single tags.

use pinhole_core::data::{ObjectType, Ticket, address::own_address, kinds};
use pinhole_design::{CARD_RADIUS, INNER_RADIUS, filled, soft};
use rune::{El, ScrollSpec, Tx, col, el, row};

use super::{
    back,
    check::{BELOW, PAGE_GAP, SIDE, place_row, question, share},
    messages,
    summary::{self, EDGE},
};
use crate::{
    app::{State, Ui},
    details::details,
    review::name_of,
};

pub fn screen(s: &State, ui: &Ui) -> El {
    let page = el().w_full().h_full();
    let Some(removing) = &s.removing else {
        return page;
    };
    let ticket = &removing.ticket;
    let top = row().w_full().child(back(&ui.theme, "removal", "Map"));
    let content = col()
        .w_full()
        .h_full()
        .gap(PAGE_GAP)
        .child(top)
        .child(block(s, ui, ticket));
    let notices = el()
        .pin(Some(24.0), Some(ui.top + 62.0), Some(24.0), None)
        .child(messages(s, ui, "removal", true));
    page.child(content)
        .child(notices)
        .children(question(s, ui, ticket))
}

/// Which place it is, its tags, and what to do. All of it scrolls, as below a photo.
fn block(s: &State, ui: &Ui, ticket: &Ticket) -> El {
    let t = &ui.theme;
    let place = ticket.place.as_ref();
    let none = pinhole_core::data::Tags::new();
    let tags = place.map_or(&none, |place| &place.tags);
    let is_point = place
        .and_then(|place| place.object)
        .is_some_and(|object| object.kind == ObjectType::Node);
    let about = [kinds::place_tag(tags), own_address(tags)];
    let about = about.into_iter().flatten().collect::<Vec<_>>().join(" · ");
    let words = if is_point {
        "Is this place gone? All of this will be removed from OpenStreetMap."
    } else {
        "Is this place gone? What is red will be removed from OpenStreetMap. The rest stays."
    };
    let rows = details(ticket);
    let rows = summary::rows().children(rows.iter().map(|each| summary::detail(t, each)));
    let button = |key, words, back, front| filled(t, key, words, back, front).radius(INNER_RADIUS);
    let keep =
        button("keep", "Keep it", t.bg, t.text).on_press(|s: &mut State, tx: &mut Tx| s.back(tx));
    let remove = button("remove-now", "Remove", t.danger, t.on_color)
        .on_press(|s: &mut State, tx: &mut Tx| s.remove_place(tx));
    let inside = col()
        .w_full()
        .padding(EDGE)
        .gap(EDGE)
        .child(col().w_full().px(EDGE).py(4.0).child(soft(t, words)))
        .child(rows)
        .child(row().w_full().gap(EDGE).children([keep, remove].map(share)));
    let card = col()
        .key("card")
        .w_full()
        .radius(CARD_RADIUS)
        .clip_rounded(CARD_RADIUS)
        .fill(t.card)
        .child(place_row(s, t, ticket, name_of(tags), about, false))
        .child(inside);
    let area = col()
        .key("removal-area")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .clip_corners([CARD_RADIUS, CARD_RADIUS, 0.0, 0.0])
        .scroll(ScrollSpec::default())
        .child(col().w_full().pb(BELOW).child(card));
    col().w_full().grow(1.0).min_h(0.0).px(SIDE).child(area)
}
