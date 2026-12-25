//! The steps about the place itself: which one it is, where a new one goes, and what it is.

use osm_companion_api::{Place, Ticket, kinds};
use rune::{El, Tx, col, el, row, text, tok::Theme};

use super::{
    BODY, NAME, SMALL,
    check::heading,
    field,
    map::{ENTRANCE, map},
    option, soft,
};
use crate::{
    app::{Point, State, Ui},
    review::{
        Draft, List, NEW_PLACE, Step, find_kinds, likely, place_details, place_hint, place_name,
    },
};

/// How many entries of a long list are shown. The rest is found by typing.
const MOST: usize = 40;

fn question(t: &Theme, title: &str, words: &str) -> El {
    col().gap(8.0).child(heading(t, title, "")).child(
        text(words.to_owned())
            .font(NAME)
            .color(t.text)
            .w_full()
            .wrap(),
    )
}

/// One of several answers. Tapping it is enough.
fn answer(t: &Theme, key: String, words: &str, more: Vec<String>, chosen: bool) -> El {
    let mut lines = col().grow(1.0).min_w(0.0).gap(1.0).child(
        text(words.to_owned())
            .font(BODY)
            .color(t.text)
            .w_full()
            .wrap(),
    );
    for line in more {
        lines = lines.child(
            text(line)
                .font(SMALL)
                .color(t.text_secondary)
                .w_full()
                .wrap(),
        );
    }
    let (width, color) = if chosen {
        (2.0, t.text)
    } else {
        (1.0, t.control_track)
    };
    row()
        .key(key)
        .label(words.to_owned())
        .w_full()
        .min_h(52.0)
        .px(13.0)
        .py(9.0)
        .gap(10.0)
        .items_center()
        .radius(12.0)
        .border(width, color)
        .press_scale(0.99)
        .child(lines)
}

/// Marks what the app would answer.
fn guess(t: &Theme) -> El {
    el().px(9.0)
        .py(2.0)
        .radius(99.0)
        .border(1.0, t.text)
        .child(text("likely").font(SMALL).color(t.text))
}

/// A photo without a location.
pub fn location(t: &Theme) -> El {
    question(t, "Place", "Where did you take this photo?").child(soft(
        t,
        "It has no location, so the app can't look for the place on the map.",
    ))
}

fn place_answer(t: &Theme, ticket: &Ticket, place: &Place, is_guess: bool) -> El {
    let (id, object) = (ticket.id.clone(), place.object);
    let chosen = ticket.place.as_ref().and_then(|place| place.object) == Some(object);
    let mut more = vec![place_details(place)];
    more.extend(place_hint(place).map(str::to_owned));
    answer(
        t,
        format!("place-{object}"),
        &place_name(place),
        more,
        chosen,
    )
    .children(is_guess.then(|| guess(t)))
    .on_press(move |s: &mut State, tx: &mut Tx| s.choose_place(&id, object, tx))
}

/// Which place it is. "Not on the map yet" is one of the answers.
pub fn place(t: &Theme, ticket: &Ticket, draft: &Draft) -> El {
    let (places, is_new) = likely(ticket);
    let was_new = draft.new || ticket.place.as_ref().is_some_and(|p| p.object.is_none());
    let id = ticket.id.clone();
    let more = if is_new {
        vec!["No place nearby fits the sign well".to_owned()]
    } else {
        Vec::new()
    };
    let new = answer(t, "place-new".into(), NEW_PLACE, more, was_new)
        .children(is_new.then(|| guess(t)))
        .on_press(move |s: &mut State, tx: &mut Tx| s.say_new(&id, tx));
    let has_guess = ticket
        .suggestion
        .as_ref()
        .is_some_and(|s| s.answer.is_some());
    let listed = places
        .iter()
        .enumerate()
        .map(|(n, place)| place_answer(t, ticket, place, n == 0 && has_guess && !is_new));
    let mut list = question(t, "Place", "Which place is this?");
    // The likeliest answer comes first.
    list = if is_new {
        list.child(new).children(listed)
    } else {
        list.children(listed).child(new)
    };
    let id = ticket.id.clone();
    let words = if places.is_empty() {
        "A place nearby…"
    } else {
        "Another place nearby…"
    };
    list.child(
        answer(t, "all-places".into(), words, Vec::new(), false)
            .on_press(move |s: &mut State| s.open_list(&id, List::Places)),
    )
}

fn search(s: &State, t: &Theme, hint: &str) -> El {
    field(
        t,
        "filter",
        hint,
        &s.filter,
        |s| &mut s.filter,
        |_, tx| tx.blur(),
    )
}

pub fn all_places(s: &State, t: &Theme, ticket: &Ticket) -> El {
    let id = ticket.id.clone();
    let mut list =
        col()
            .gap(8.0)
            .child(heading(t, "All places nearby", ""))
            .child(row().child(
                option(t, "on-map".into(), "Show on the map", false).on_press(
                    move |s: &mut State, tx: &mut Tx| s.open_map(&id, Point::Existing, tx),
                ),
            ))
            .child(search(s, t, "Search by name or type"));
    let words = s.filter.text.trim().to_lowercase();
    let fits = |place: &&Place| {
        let kind = kinds::place_label(&place.tags).unwrap_or_default();
        place_name(place).to_lowercase().contains(&words) || kind.contains(&words)
    };
    let near = s.near.get(&ticket.id);
    let found: Vec<_> = near.into_iter().flatten().filter(fits).collect();
    if found.is_empty() {
        let words = if near.is_some() {
            "Nothing found."
        } else {
            "Loading…"
        };
        list = list.child(soft(t, words));
    }
    for place in found.iter().take(MOST) {
        list = list.child(place_answer(t, ticket, place, false));
    }
    more(t, list, found.len())
}

/// What kind of business it is.
pub fn kinds(s: &State, t: &Theme, ticket: &Ticket, step: &Step) -> El {
    let mut list =
        question(t, &step.title, "What is it?").child(search(s, t, "Search, for example bakery"));
    let found = find_kinds(&s.filter.text);
    for (kind, label, meaning) in found.iter().take(MOST) {
        let id = ticket.id.clone();
        let kind: &'static str = kind;
        let more = (!meaning.is_empty()).then(|| (*meaning).to_owned());
        list = list.child(
            answer(
                t,
                format!("kind-{kind}"),
                label,
                more.into_iter().collect(),
                false,
            )
            .on_press(move |s: &mut State, tx: &mut Tx| s.choose_kind(&id, kind, tx)),
        );
    }
    if found.is_empty() {
        list = list.child(soft(t, "Nothing found. Try another word."));
    }
    more(t, list, found.len())
}

fn more(t: &Theme, list: El, found: usize) -> El {
    if found <= MOST {
        return list;
    }
    let words = format!("{} more. Search to find them.", found - MOST);
    list.child(text(words).font(SMALL).color(t.text_secondary))
}

/// A map to move under a fixed mark. It fills the card.
pub fn position(s: &State, ui: &Ui, ticket: &Ticket) -> El {
    let t = &ui.theme;
    col()
        .gap(10.0)
        .child(
            col()
                .w_full()
                .px(16.0)
                .pt(16.0)
                .gap(4.0)
                .child(heading(t, "Position", ""))
                .child(
                    text(ENTRANCE)
                        .font(SMALL)
                        .color(t.text_secondary)
                        .w_full()
                        .wrap(),
                ),
        )
        .child(map(s, ui, &ticket.id, Point::NewPlace))
}
