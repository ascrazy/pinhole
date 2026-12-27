//! The steps about the place itself: which one it is, and what kind of business.

use osm_companion_api::Ticket;
use pinhole_design::{BODY, INPUT, NAME, SMALL, Theme, field, soft};
use rune::{El, Tx, col, row, text};

use super::check::{heading, inside};
use crate::{
    app::{State, Ui},
    review::{Step, find_kinds},
};

/// How many entries of a long list are shown. The rest is found by typing.
const MOST: usize = 40;

fn question(t: &Theme, title: &str, words: &str) -> El {
    col().gap(8.0).child(heading(t, title, "")).child(
        text(words.to_owned())
            .font(t.font(NAME))
            .color(t.text)
            .w_full()
            .wrap(),
    )
}

/// One of several answers. Tapping it is enough.
fn answer(t: &Theme, key: String, words: &str, more: Option<&str>) -> El {
    let mut lines = col().grow(1.0).min_w(0.0).gap(1.0).child(
        text(words.to_owned())
            .font(t.font(BODY))
            .color(t.text)
            .w_full()
            .wrap(),
    );
    if let Some(line) = more {
        lines = lines.child(
            text(line.to_owned())
                .font(t.font(SMALL))
                .color(t.text_secondary)
                .w_full()
                .wrap(),
        );
    }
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
        .border(1.0, t.control_track)
        .press_scale(0.99)
        .child(lines)
}

/// A photo without a location.
pub(crate) fn location(t: &Theme) -> El {
    question(t, "Place", "Where did you take this photo?").child(soft(
        t,
        "It has no location, so the app can't look for the place on the map.",
    ))
}

fn search(s: &State, t: &Theme, hint: &str) -> El {
    field(
        t,
        "filter",
        hint,
        &s.filter,
        |s: &mut State| &mut s.filter,
        |_, tx| tx.blur(),
    )
}

/// What kind of business it is.
pub(crate) fn kinds(s: &State, ui: &Ui, ticket: &Ticket, step: &Step) -> El {
    let t = &ui.theme;
    let hint = "Search, for example bakery";
    let fits = t.size.width_of(hint, INPUT) <= inside(ui) - 24.0;
    let hint = if fits { hint } else { "Search" };
    let mut list = question(t, &step.title, "What is it?").child(search(s, t, hint));
    let found = find_kinds(&s.filter.text);
    for (kind, meaning) in found.iter().take(MOST) {
        let id = ticket.id.clone();
        let kind: &'static str = kind;
        let more = (!meaning.is_empty()).then_some(*meaning);
        list = list.child(
            answer(t, format!("kind-{kind}"), kind, more)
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
    list.child(
        text(words)
            .font(t.font(SMALL))
            .color(t.text_secondary)
            .w_full()
            .wrap(),
    )
}
