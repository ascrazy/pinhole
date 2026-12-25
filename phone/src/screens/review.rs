//! Checking a photo: what the sign says, what the map says, and what to change.

use osm_companion_api::{
    Change, Decision, Outcome, PlaceAnswer, Ticket, TicketPlace, TicketState, kinds,
};
use rune::{El, Tx, col, el, row, text, tok::Theme};

use super::{BODY, NAME, SMALL, button, field, option, photo::mark, pill, quiet_button, soft};
use crate::{
    app::{Look, State, Ui},
    facts::{Rows, Value},
    review::{ANSWERS, Choice, Item, Mark, check_note, explain, items, title},
    server::Act,
};

const NUMBER: f32 = 24.0;

pub fn body(s: &State, ui: &Ui, ticket: &Ticket, rows: &Rows) -> El {
    let t = &ui.theme;
    let mut list = col().w_full().px(16.0).pb(24.0).gap(8.0);
    // Next to the keyboard, there is only room for what is being corrected.
    if let Some(key) = s.editing.as_ref().filter(|_| ui.keyboard > 0.0) {
        for (n, item) in items(ticket).iter().enumerate() {
            if item.keys().contains(key) {
                list = list.child(card(s, t, ticket, n, item));
            }
        }
        return list;
    }
    if let Some(place) = &ticket.place {
        list = list.child(about_place(t, ticket, place));
    }
    for (n, item) in items(ticket).iter().enumerate() {
        list = list.child(card(s, t, ticket, n, item));
    }
    if let Some(note) = check_note(ticket) {
        list = list.child(soft(t, note).pt(4.0));
    }
    if !rows.unused.is_empty() {
        list = list.child(text("Not used").font(SMALL).color(t.text_secondary).pt(8.0));
        for row in &rows.unused {
            if let Value::Text(words) = &row.value {
                list = list.child(soft(t, format!("{}: {words}", row.label)));
            }
        }
    }
    list
}

/// Which place it is, and the way to choose another.
fn about_place(t: &Theme, ticket: &Ticket, place: &TicketPlace) -> El {
    let what = place
        .kind
        .as_deref()
        .map(kinds::kind_label)
        .or_else(|| kinds::place_label(&place.tags));
    let answer = ANSWERS
        .iter()
        .find(|(answer, _)| *answer == place.answer)
        .map_or("", |(_, words)| words);
    let name = match place.answer {
        PlaceAnswer::New => title(ticket),
        _ => place
            .tags
            .get("name")
            .cloned()
            .unwrap_or_else(|| "No name on the map".into()),
    };
    let line = match what {
        Some(what) => format!("{what} · {answer}"),
        None => answer.to_owned(),
    };
    let mut card = row()
        .key("about-place")
        .w_full()
        .items_center()
        .gap(12.0)
        .pb(4.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(text(name).font(NAME).color(t.text).w_full().wrap())
                .child(
                    text(line)
                        .font(SMALL)
                        .color(t.text_secondary)
                        .w_full()
                        .wrap(),
                ),
        );
    if ticket.state == TicketState::NeedsReview {
        let id = ticket.id.clone();
        card = card.child(
            option(t, "other-place".into(), "Not right?", false)
                .on_press(move |s: &mut State| s.choosing = Some(id.clone())),
        );
    }
    card
}

fn card(s: &State, t: &Theme, ticket: &Ticket, n: usize, item: &Item) -> El {
    let mut heading = row()
        .w_full()
        .justify_between()
        .items_center()
        .gap(8.0)
        .child(
            text(item.title.clone())
                .font(SMALL)
                .color(t.text_secondary)
                .shrink()
                .truncate(),
        );
    let tag = |words: &str| text(words.to_owned()).font(SMALL).color(t.text_secondary);
    heading = match (item.mark, item.pending()) {
        (_, true) => heading.child(pill(t, "decide")),
        (Mark::Same, _) => heading.child(tag("same")),
        (Mark::Extra, _) => heading.child(tag("extra")),
        (Mark::Note, _) => heading.child(tag("only a note")),
        (Mark::Change, _) => heading.child(tag("change")),
    };
    let mut content = col().grow(1.0).min_w(0.0).gap(6.0).child(heading);
    content = match (&item.choice, &item.changes[..]) {
        (Choice::Value, [change]) if s.editing.as_deref() == Some(&change.key) => {
            content.child(editor(s, t, ticket, item))
        }
        (Choice::Value | Choice::Removal, changes) => {
            let mut content = content;
            for change in changes {
                content = content.child(difference(t, change, item.sign.as_ref()));
            }
            content.child(buttons(t, ticket, n, item))
        }
        (Choice::Kind, changes) => content
            .child(kind(t, changes, item.sign.as_ref()))
            .child(buttons(t, ticket, n, item)),
        (Choice::Extra, changes) => {
            let tags: Vec<_> = changes
                .iter()
                .map(|c| format!("{}={}", c.key, c.value.as_deref().unwrap_or_default()))
                .collect();
            content
                .children(item.sign.as_ref().map(|sign| value(t, sign)))
                .child(code(t, &tags.join(", ")))
                .child(buttons(t, ticket, n, item))
        }
        (Choice::Nothing, _) => content.children(item.sign.as_ref().map(|sign| value(t, sign))),
    };
    let chosen = item.fact.is_some_and(|fact| s.look == Look::Fact(fact));
    let number = match item.number {
        Some(number) => mark(number, chosen),
        None => el().size(NUMBER, NUMBER),
    };
    let card = row()
        .key(format!("item-{n}"))
        .w_full()
        .padding(12.0)
        .gap(12.0)
        .items_start()
        .radius(14.0)
        .fill(t.card)
        .child(number)
        .child(content);
    match item.fact {
        Some(fact) if item.area.is_some() => card.on_press(move |s: &mut State| {
            s.look = if s.look == Look::Fact(fact) {
                Look::Facts
            } else {
                Look::Fact(fact)
            };
        }),
        _ => card,
    }
}

fn code(t: &Theme, words: &str) -> El {
    text(words.to_owned())
        .font(SMALL)
        .color(t.text_secondary)
        .w_full()
        .wrap()
}

fn struck(t: &Theme, words: &str) -> El {
    let words = words.to_owned();
    let end = words.len();
    text(words)
        .font(BODY)
        .color(t.text_secondary)
        .strike(0, end, None)
        .w_full()
        .wrap()
}

fn value(t: &Theme, value: &Value) -> El {
    match value {
        Value::Text(words) => text(words.clone()).font(BODY).color(t.text).w_full().wrap(),
        Value::Hours(lines) => {
            let mut list = col().w_full().gap(2.0);
            for (days, times) in lines {
                list = list.child(
                    row()
                        .w_full()
                        .justify_between()
                        .gap(12.0)
                        .child(text(days.clone()).font(BODY).color(t.text))
                        .child(text(times.clone()).font(NAME).color(t.text)),
                );
            }
            list
        }
    }
}

/// The old value struck out, the new one, and why to look twice.
fn difference(t: &Theme, change: &Change, sign: Option<&Value>) -> El {
    let mut lines = col().w_full().gap(4.0);
    if let Some(old) = &change.old {
        lines = lines.child(struck(t, old));
    }
    if let Some(new) = &change.value {
        lines = match sign {
            // Days and times are easier to check than the map's notation.
            Some(hours @ Value::Hours(_)) if change.value == change.suggested => {
                lines.child(value(t, hours)).child(code(t, new))
            }
            _ => lines.child(text(new.clone()).font(NAME).color(t.text).w_full().wrap()),
        };
    }
    for issue in change.issues.iter().filter_map(|issue| explain(issue)) {
        lines = lines.child(code(t, issue));
    }
    lines
}

fn kind(t: &Theme, changes: &[Change], sign: Option<&Value>) -> El {
    let label = |value: fn(&Change) -> Option<&String>| {
        let tag = changes
            .iter()
            .rev()
            .find_map(|change| Some((change.key.as_str(), value(change)?)))?;
        Some(kinds::label(tag.0, tag.1))
    };
    let mut lines = col().w_full().gap(4.0);
    let old = label(|change| change.old.as_ref());
    let new = label(|change| change.value.as_ref());
    if let Some(old) = old.filter(|old| Some(old) != new.as_ref()) {
        lines = lines.child(struck(t, &old));
    }
    if let Some(new) = new {
        lines = lines.child(text(new).font(NAME).color(t.text).w_full().wrap());
    }
    if let Some(Value::Text(words)) = sign {
        lines = lines.child(code(t, &format!("On the sign: {words}")));
    }
    lines
}

fn editor(s: &State, t: &Theme, ticket: &Ticket, item: &Item) -> El {
    let (id, submitted) = (ticket.id.clone(), ticket.id.clone());
    let field = field(
        t,
        "edit-field",
        &item.title,
        &s.edit,
        |s| &mut s.edit,
        move |s, _| s.save_edit(&submitted),
    );
    let mut lines = col().w_full().gap(8.0);
    if let Some(sign) = &item.sign {
        lines = lines.child(value(t, sign));
    }
    lines.child(field).child(
        row()
            .gap(8.0)
            .child(
                option(t, "save-edit".into(), "Save", true)
                    .on_press(move |s: &mut State| s.save_edit(&id)),
            )
            .child(
                option(t, "cancel-edit".into(), "Cancel", false)
                    .on_press(|s: &mut State| s.editing = None),
            ),
    )
}

fn buttons(t: &Theme, ticket: &Ticket, n: usize, item: &Item) -> El {
    let decision = item.decision();
    if ticket.state != TicketState::NeedsReview {
        let words = match (item.choice, decision) {
            (Choice::Removal, Some(Decision::Rejected)) => "Kept",
            (_, Some(Decision::Rejected)) => "Left out",
            _ => return el(),
        };
        return code(t, words);
    }
    let decide = |name: &str, words: &str, to: Decision| {
        let (id, keys) = (ticket.id.clone(), item.keys());
        option(t, format!("{name}-{n}"), words, decision == Some(to))
            .on_press(move |s: &mut State| s.decide(&id, &keys, to, None))
    };
    let (yes, no) = match item.choice {
        Choice::Removal => ("Remove", "Keep"),
        Choice::Extra => ("Add", "Leave out"),
        _ => ("Accept", "Reject"),
    };
    let mut all = row()
        .gap(8.0)
        .pt(2.0)
        .child(decide("accept", yes, Decision::Accepted));
    match (item.choice, &item.changes[..]) {
        (Choice::Kind, _) => {
            let id = ticket.id.clone();
            return all.child(
                option(t, format!("kind-{n}"), "Choose another", false).on_press(
                    move |s: &mut State| {
                        s.choosing = Some(id.clone());
                        s.change_draft(&id, |draft| draft.all_kinds = true);
                    },
                ),
            );
        }
        (Choice::Value, [change]) => {
            let (change, fact) = (change.clone(), item.fact);
            all = all.child(option(t, format!("edit-{n}"), "Edit", false).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    s.start_editing(&change);
                    // The text on the photo, as large as possible.
                    s.look = fact.map_or(Look::Facts, Look::Fact);
                    tx.focus_when_shown("edit-field", false);
                },
            ));
        }
        _ => {}
    }
    all.child(decide("reject", no, Decision::Rejected))
}

/// What to do when everything is checked.
pub fn footer(s: &State, ui: &Ui, ticket: &Ticket, is_last: bool) -> El {
    let t = &ui.theme;
    let id = ticket.id.clone();
    let area = col().w_full().px(16.0).pb(8.0);
    match ticket.state {
        TicketState::NeedsReview => {
            let left = ticket.pending();
            let done = match (ticket.outcome(), left) {
                (_, 1..) => format!("{left} left to decide"),
                (Outcome::StillCorrect, _) if is_last => "Still correct".into(),
                (Outcome::StillCorrect, _) => "Still correct, next photo".into(),
                _ if is_last => "Done".into(),
                _ => "Done, next photo".into(),
            };
            let mut main = button(t, "done", &done);
            if left > 0 {
                main = main.opacity(0.35);
            } else {
                main = main.on_press(move |s: &mut State, tx: &mut Tx| {
                    s.finish(&id, Act::Done, tx);
                });
            }
            area.child(main).child(skip(t, ticket))
        }
        TicketState::Ready | TicketState::Skipped => {
            let words = if s.is_saving(&ticket.id) {
                "Saving…"
            } else {
                "Change my answer"
            };
            area.child(
                quiet_button(t, "reopen", words).on_press(move |s: &mut State| s.reopen(&id)),
            )
        }
        _ => area,
    }
}

pub fn skip(t: &Theme, ticket: &Ticket) -> El {
    let id = ticket.id.clone();
    quiet_button(t, "skip", "Leave this photo out")
        .on_press(move |s: &mut State, tx: &mut Tx| s.finish(&id, Act::Skip, tx))
}
