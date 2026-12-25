//! Which place a photo shows, and what happened to it.

use osm_companion_api::{Place, PlaceAnswer, Ticket, kinds};
use rune::{El, Tx, col, el, row, text, tok::Theme};

use super::{SMALL, button, choice, field, heading, option, quiet_button, review::skip, soft};
use crate::{
    app::{Point, State, Ui},
    review::{ANSWERS, Draft, find_kinds, guess, place_details, place_name, title},
};

/// How many entries of a long list are shown. The rest is found by typing.
const MOST: usize = 40;

pub fn body(s: &State, ui: &Ui, ticket: &Ticket) -> El {
    let t = &ui.theme;
    let list = col().w_full().px(16.0).pb(24.0).gap(8.0);
    if ticket.location.is_none() {
        return list
            .child(heading(t, "Where did you take this photo?"))
            .child(soft(
                t,
                "It has no location, so the app can't look for the place on the map.",
            ));
    }
    let draft = s.draft(ticket);
    if draft.all_kinds {
        return kind_list(s, t, list, ticket, &draft);
    }
    if draft.all_places {
        return place_list(s, t, list, ticket, &draft);
    }
    let likely = ticket
        .suggestion
        .as_ref()
        .map(|suggestion| &suggestion.places[..])
        .unwrap_or_default();
    let guess = guess(ticket).map(|words| soft(t, words));
    let mut list = list
        .children(guess)
        .child(heading(t, "Which place is this?"));
    let mut shown = 0;
    for (n, place) in likely.iter().enumerate() {
        let chosen = draft.object == Some(place.object);
        // The likeliest ones, and the chosen one in any case.
        if n < 3 && (n == 0 || place.chance.is_none_or(|chance| chance >= 0.02)) || chosen {
            list = list.child(place_choice(t, ticket, place, chosen));
            shown += 1;
        }
    }
    let elsewhere = draft
        .object
        .filter(|object| !likely.iter().any(|place| place.object == *object))
        .and_then(|object| all(s, ticket).iter().find(|place| place.object == object));
    if let Some(place) = elsewhere {
        list = list.child(place_choice(t, ticket, place, true));
    }
    if shown == 0 {
        list = list.child(soft(t, "The map has nothing nearby."));
    }
    let (id, other) = (ticket.id.clone(), ticket.id.clone());
    list = list
        .child(
            row()
                .w_full()
                .gap(8.0)
                .py(4.0)
                .child(
                    option(t, "on-map".into(), "Show on the map", false).on_press(
                        move |s: &mut State, tx: &mut Tx| s.open_map(&id, Point::Existing, tx),
                    ),
                )
                .child(
                    option(t, "all-places".into(), "All places nearby", false).on_press(
                        move |s: &mut State| {
                            s.look_around(&other);
                            s.change_draft(&other, |draft| draft.all_places = true);
                        },
                    ),
                ),
        )
        .child(heading(t, "What happened here?"));
    for (answer, words) in ANSWERS {
        let id = ticket.id.clone();
        list = list.child(
            choice(
                t,
                format!("answer-{}", answer.as_str()),
                words,
                None,
                draft.answer == Some(answer),
            )
            .on_press(move |s: &mut State| s.change_draft(&id, |d| d.answer = Some(answer))),
        );
    }
    if draft.needs_kind() {
        let (id, kind) = (ticket.id.clone(), draft.kind.as_deref());
        let words = kind.map_or_else(|| "Choose…".into(), kinds::kind_label);
        list = list.child(heading(t, "What is it?")).child(
            choice(
                t,
                "kind".into(),
                &words,
                kind.map(|_| "Tap to change".into()),
                kind.is_some(),
            )
            .on_press(move |s: &mut State| s.change_draft(&id, |draft| draft.all_kinds = true)),
        );
    }
    let place = draft
        .object
        .and_then(|object| {
            let mut places = likely.iter().chain(all(s, ticket));
            places.find(|place| place.object == object)
        })
        .map(place_name);
    if let Some(effect) = draft.effect(&title_on_sign(ticket), place.as_deref()) {
        list = list.child(
            el().key("effect")
                .w_full()
                .padding(12.0)
                .radius(12.0)
                .border(1.0, t.control_track)
                .child(soft(t, effect)),
        );
    }
    list
}

fn title_on_sign(ticket: &Ticket) -> String {
    crate::facts::name(&ticket.facts).map_or_else(|| title(ticket), str::to_owned)
}

fn all<'a>(s: &'a State, ticket: &Ticket) -> &'a [Place] {
    s.near.get(&ticket.id).map_or(&[], Vec::as_slice)
}

fn place_choice(t: &Theme, ticket: &Ticket, place: &Place, chosen: bool) -> El {
    let (id, object) = (ticket.id.clone(), place.object);
    choice(
        t,
        format!("place-{object}"),
        &place_name(place),
        Some(place_details(place)),
        chosen,
    )
    .on_press(move |s: &mut State| s.choose_place(&id, object))
}

fn place_list(s: &State, t: &Theme, list: El, ticket: &Ticket, draft: &Draft) -> El {
    let mut list = list.child(heading(t, "All places nearby")).child(field(
        t,
        "filter",
        "Search by name or type",
        &s.filter,
        |s| &mut s.filter,
        |_, tx| tx.blur(),
    ));
    let words = s.filter.text.trim().to_lowercase();
    let fits = |place: &&Place| {
        let kind = kinds::place_label(&place.tags).unwrap_or_default();
        place_name(place).to_lowercase().contains(&words) || kind.contains(&words)
    };
    let found: Vec<_> = all(s, ticket).iter().filter(fits).collect();
    if found.is_empty() {
        let words = if s.near.contains_key(&ticket.id) {
            "Nothing found."
        } else {
            "Loading…"
        };
        list = list.child(soft(t, words));
    }
    for place in found.iter().take(MOST) {
        list = list.child(place_choice(
            t,
            ticket,
            place,
            draft.object == Some(place.object),
        ));
    }
    more(t, list, found.len())
}

fn kind_list(s: &State, t: &Theme, list: El, ticket: &Ticket, draft: &Draft) -> El {
    let mut list = list.child(heading(t, "What is it?")).child(field(
        t,
        "filter",
        "Search, for example bakery",
        &s.filter,
        |s| &mut s.filter,
        |_, tx| tx.blur(),
    ));
    let found = find_kinds(&s.filter.text);
    for (kind, label, meaning) in found.iter().take(MOST) {
        let id = ticket.id.clone();
        let kind: &'static str = kind;
        let more = (!meaning.is_empty()).then(|| (*meaning).to_owned());
        let chosen = draft.kind.as_deref() == Some(kind);
        list = list.child(
            choice(t, format!("kind-{kind}"), label, more, chosen).on_press(
                move |s: &mut State| {
                    s.change_draft(&id, |draft| {
                        draft.kind = Some(kind.to_owned());
                        draft.all_kinds = false;
                    });
                    s.filter = rune::TextEdit::default();
                },
            ),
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

pub fn footer(s: &State, ui: &Ui, ticket: &Ticket) -> El {
    let t = &ui.theme;
    let id = ticket.id.clone();
    let area = col().w_full().px(16.0).pb(8.0);
    if ticket.location.is_none() {
        return area
            .child(
                button(t, "locate", "Set it on the map")
                    .on_press(move |s: &mut State, tx: &mut Tx| s.open_map(&id, Point::Photo, tx)),
            )
            .child(skip(t, ticket));
    }
    let draft = s.draft(ticket);
    if draft.all_places || draft.all_kinds {
        return area.child(quiet_button(t, "close-list", "Cancel").on_press(
            move |s: &mut State| {
                s.change_draft(&id, |draft| {
                    draft.all_places = false;
                    draft.all_kinds = false;
                });
                s.filter = rune::TextEdit::default();
            },
        ));
    }
    let words = match draft.missing() {
        _ if s.is_saving(&ticket.id) => "Saving…",
        Some(missing) => missing,
        None if draft.answer == Some(PlaceAnswer::New) => "Set its position",
        None => "Continue",
    };
    let mut main = button(t, "continue", words);
    if draft.missing().is_some() || s.is_saving(&ticket.id) {
        main = main.opacity(0.35);
    }
    main = main.on_press(move |s: &mut State, tx: &mut Tx| s.answer(&id, tx));
    let area = area.child(main);
    if s.choosing.is_some() {
        return area.child(quiet_button(t, "keep-place", "Keep it as it is").on_press(
            |s: &mut State| {
                s.choosing = None;
                s.forget_draft();
            },
        ));
    }
    area.child(skip(t, ticket))
}
