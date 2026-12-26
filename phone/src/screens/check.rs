//! Checking a photo, one fact at a time: a strip of tabs with what is recorded, the open step with
//! all the room below it, and buttons that never move.

use osm_companion_api::{Change, Decision, HoursRule, Ticket, TicketState};
use pinhole_design::{
    BODY, CARD_RADIUS, INPUT, LARGE, NAME, SMALL, STEP, TIMES_WIDTH, Theme, button, disabled,
    field, half, menu_item, notice, option, plain_button, send_button, times_row,
};
use rune::{
    Color, El, ScrollSpec, Spring, SpringPair, TextEdit, Transition, Tx, Vec2, col, el, row, text,
};

use super::{choose, dots, menu, waiting};
use crate::{
    app::{Look, Menu, Point, State, Ui, tab_key},
    facts::Value,
    review::{
        Ask, Extra, Progress, Sorted, Step, check_note, compare_hours, key_title, kind_of, plain,
        sort, steps, to_check, warnings,
    },
    server::Act,
};

const TAB: f32 = 108.0;
/// The room below the main button.
const BELOW: f32 = 8.0;
/// How far a new step slides in.
const SLIDE: f32 = 28.0;

/// One tab for each step. Recorded ones can be opened again.
pub fn strip(s: &State, ui: &Ui, ticket: &Ticket, now: Option<&Step>) -> El {
    let t = &ui.theme;
    let mut tabs = row().px(16.0).gap(6.0);
    for step in steps(ticket, &s.draft(&ticket.id)) {
        let is_now = now.is_some_and(|now| now.id == step.id);
        let (above, below, color) = match step.progress {
            Progress::Recorded(_) => (format!("✓ {}", step.tab), step.value.clone(), t.text),
            _ if is_now => (step.tab.clone(), "now".into(), t.text),
            _ => (step.tab.clone(), "–".into(), t.text_secondary),
        };
        let mut tab = col()
            .key(tab_key(&ticket.id, &step.id))
            .label(format!("{above}: {below}"))
            .w(TAB)
            .min_h(50.0)
            .px(10.0)
            .py(6.0)
            .justify_center()
            .radius(12.0)
            .child(
                text(above)
                    .font(SMALL)
                    .color(t.text_secondary)
                    .w_full()
                    .truncate(),
            )
            .child(text(below).font(BODY).color(color).w_full().truncate());
        tab = if is_now {
            tab.fill(t.card).border(2.0, t.text)
        } else if step.is_recorded() {
            tab.fill(t.card)
        } else {
            tab.border(1.5, t.control_track)
        };
        if !is_now && step.progress != Progress::Later && to_check(ticket) {
            let (id, step) = (ticket.id.clone(), step.id);
            tab = tab
                .press_scale(0.97)
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_step(&id, &step, tx));
        }
        tabs = tabs.child(tab);
    }
    el().key(format!("strip-{}", ticket.id))
        .w_full()
        .scroll_x()
        // Shows some of the next tab as well.
        .scroll_margin(52.0)
        .child(tabs)
}

/// The open step, or everything that is recorded. It takes all the room there is.
pub fn card(s: &State, ui: &Ui, ticket: &Ticket, now: Option<&Step>) -> El {
    let t = &ui.theme;
    let draft = s.draft(&ticket.id);
    let is_new = ticket.place.as_ref().is_some_and(|p| p.object.is_none());
    let (key, content) = match now {
        Some(step) if step.ask == Ask::Place && ticket.location.is_none() => {
            ("where", choose::location(t))
        }
        Some(step) if step.ask == Ask::Place => return super::map::picker(s, ui, &ticket.id),
        Some(step) if step.ask == Ask::Kind && (step.changes.is_empty() || draft.all_kinds) => {
            ("kinds", choose::kinds(s, t, ticket, step))
        }
        Some(step) if !s.editing.is_empty() => ("edit", editor(s, t, ticket, step)),
        Some(step) => (step.id.as_str(), fact(t, ticket, step, is_new)),
        None if matches!(draft.sent, Some(crate::review::Sent::Place(..))) => {
            let later = "It is compared with the map once there is a connection.";
            ("sent", waiting(s, ui, "Comparing with the map…", later))
        }
        None => ("all", recorded(s, t, ticket)),
    };
    let content = content
        .key(format!("step-{}-{key}", ticket.id))
        .w_full()
        .padding(16.0);
    let area = col()
        .key(format!("area-{}-{key}", ticket.id))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .transition(appear(if key == "sent" { 0.0 } else { SLIDE }))
        .scroll(ScrollSpec::default());
    col().w_full().grow(1.0).min_h(0.0).px(16.0).child(
        col()
            .key("card")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .radius(CARD_RADIUS)
            .clip_rounded(CARD_RADIUS)
            .fill(t.card)
            .child(area.child(content)),
    )
}

/// The new step slides in, and the old one is gone at once, so that they never overlap.
fn appear(slide: f32) -> Transition {
    Transition::offset(slide, 0.0)
        .combined(Transition::opacity())
        .springs(SpringPair::new(Spring::new(0.25, 0.0), Spring::NONE))
}

/// What a step is about, and one word about it.
pub fn heading(t: &Theme, title: &str, word: &str) -> El {
    row()
        .w_full()
        .justify_between()
        .gap(8.0)
        .child(
            text(title.to_owned())
                .font(STEP)
                .color(t.text_secondary)
                .shrink()
                .truncate(),
        )
        .child(text(word.to_owned()).font(SMALL).color(t.text_secondary))
}

fn small(t: &Theme, words: impl Into<String>) -> El {
    text(words.into())
        .font(SMALL)
        .color(t.text_secondary)
        .w_full()
        .wrap()
}

fn large(t: &Theme, words: impl Into<String>) -> El {
    let words = text(words.into()).font(LARGE).color(t.text).w_full();
    words.wrap_anywhere()
}

fn line(t: &Theme) -> El {
    el().w_full().h(1.0).fill(t.control_track)
}

fn fact(t: &Theme, ticket: &Ticket, step: &Step, is_new: bool) -> El {
    let recorded;
    let word = match step.ask {
        Ask::Nothing => "same",
        // What the mapper decided before.
        _ if step.is_recorded() => {
            recorded = format!("✓ {}", word_of(step));
            &recorded
        }
        Ask::Old => "",
        _ if is_new => "new",
        _ if step.replaces() => "change",
        _ => "missing on the map",
    };
    let mut content = col().gap(10.0).child(heading(t, &step.title, word));
    match step.ask {
        Ask::Nothing => {
            for sign in &step.sign {
                content = content.child(match sign {
                    Value::Text(words) => large(t, words.clone()),
                    Value::Hours(lines) => {
                        let line = |(days, times): &(String, String)| {
                            times_row(t, days, None, times, true)
                        };
                        col().w_full().gap(6.0).children(lines.iter().map(line))
                    }
                });
            }
            return content.child(small(t, "The sign and the map agree."));
        }
        Ask::Old => return content.children(old_details(t, ticket, step)),
        Ask::Kind => {
            if let Some(kind) = kind_of(&step.changes, |change| change.value.as_ref()) {
                content = content.child(large(t, kind));
            }
            if let Some(Value::Text(words)) = step.sign.first() {
                content = content.child(small(t, format!("On the sign: {words}")));
            }
            let old = kind_of(&step.changes, |change| change.old.as_ref());
            content = content.children(old.map(|old| map_says(t, &old)));
        }
        _ => {
            for change in &step.changes {
                content = content.child(value(t, change, step.changes.len() > 1));
            }
        }
    }
    let is_guess = step.changes.iter().any(|change| {
        change.value == change.suggested && change.issues.iter().any(|issue| issue == "kind_guess")
    });
    content
        .children(is_guess.then(|| small(t, "Guessed from the sign.")))
        .children(warnings(step).map(|words| notice(t, words)))
}

/// The new value, and below it what the map says now.
fn value(t: &Theme, change: &Change, titled: bool) -> El {
    let mut lines = col().w_full().gap(8.0);
    if titled && change.old.is_some() {
        lines = lines.child(small(t, key_title(&change.key)));
    }
    if let Some(new) = &change.new_hours {
        let edited = change.value != change.suggested;
        let old = change.old_hours.as_deref();
        lines = lines.child(hours(
            t,
            old,
            new,
            ["Map", if edited { "New" } else { "Sign" }],
        ));
        // What the app cannot put into the table.
        let unreadable = change.old.as_ref().filter(|_| change.old_hours.is_none());
        return lines.children(unreadable.map(|old| map_says(t, old)));
    }
    if let Some(new) = &change.value {
        lines = lines.child(large(t, plain(new)));
    }
    lines.children(change.old.as_ref().map(|old| map_says(t, old)))
}

fn map_says(t: &Theme, old: &str) -> El {
    col()
        .w_full()
        .gap(4.0)
        .pt(4.0)
        .child(line(t))
        .child(small(t, "The map says").pt(6.0))
        .child(
            text(plain(old).to_owned())
                .font(INPUT)
                .color(t.text_secondary)
                .w_full()
                .wrap_anywhere(),
        )
}

/// Days below each other, with what the map says and what is new, each with its title. Equal times
/// are not repeated.
pub fn hours(t: &Theme, old: Option<&[HoursRule]>, new: &[HoursRule], titles: [&str; 2]) -> El {
    let rows = compare_hours(old, new);
    let has_old = old.is_some();
    let mut table = col().w_full().gap(8.0);
    if has_old {
        let title = |words: &str| {
            row()
                .w(TIMES_WIDTH)
                .justify_end()
                .child(text(words.to_owned()).font(SMALL).color(t.text_secondary))
        };
        table = table.child(
            row()
                .w_full()
                .gap(8.0)
                .justify_end()
                .children(titles.map(title)),
        );
    }
    table.children(rows.iter().map(|row| {
        let is_new = !has_old || row.old.is_some();
        times_row(t, &row.days, row.old.as_deref(), &row.new, is_new)
    }))
}

fn old_details(t: &Theme, ticket: &Ticket, step: &Step) -> Vec<El> {
    let shown = step.changes.iter();
    let shown = shown.filter(|change| !change.key.starts_with("check_date"));
    let mut lines: Vec<_> = shown
        .map(|change| {
            let old = plain(change.old.as_deref().unwrap_or_default()).to_owned();
            col()
                .w_full()
                .gap(1.0)
                .child(small(t, key_title(&change.key)))
                .child(text(old).font(NAME).color(t.text).w_full().wrap_anywhere())
        })
        .collect();
    let place = ticket.place.as_ref();
    let name = place.and_then(|place| place.tags.get("name"));
    let whose = name.map_or("the old name", String::as_str);
    let why = format!("The map has this for {whose}. The sign doesn't show it.");
    lines.push(small(t, why));
    lines
}

const EDITS: [fn(&mut State) -> &mut TextEdit; 3] = [
    |s| &mut s.edits[0],
    |s| &mut s.edits[1],
    |s| &mut s.edits[2],
];

fn editor(s: &State, t: &Theme, ticket: &Ticket, step: &Step) -> El {
    let mut content = col().gap(10.0).child(heading(t, &step.title, ""));
    for (n, (key, lens)) in s.editing.iter().zip(EDITS).enumerate() {
        let title = key_title(key);
        if s.editing.len() > 1 {
            content = content.child(small(t, title.clone()));
        }
        let id = ticket.id.clone();
        let save = move |s: &mut State, tx: &mut Tx| s.save_edits(&id, tx);
        content = content.child(field(
            t,
            &format!("edit-{n}"),
            &title,
            &s.edits[n],
            lens,
            save,
        ));
    }
    if let Some(Value::Hours(lines)) = step.sign.first() {
        let line = |(days, times): &(String, String)| times_row(t, days, None, times, false);
        content = content
            .child(small(t, "On the sign").pt(4.0))
            .children(lines.iter().map(line));
    }
    content = content.children(warnings(step).map(|words| notice(t, words)));
    // Hours without days.
    if let Some(Value::Text(words)) = step.sign.first().filter(|_| step.id == "hours") {
        content = content.child(small(t, format!("On the sign: {words}")).pt(4.0));
    }
    content
}

/// Everything about the photo at once.
fn recorded(s: &State, t: &Theme, ticket: &Ticket) -> El {
    let all = steps(ticket, &s.draft(&ticket.id));
    let same = |step: &Step| matches!(step.progress, Progress::Recorded("same"));
    let title = match ticket.state {
        TicketState::Ready if ticket.problem.is_some() => "Not sent yet",
        TicketState::Ready => "Sending to OpenStreetMap…",
        TicketState::Sent => "Sent to OpenStreetMap",
        TicketState::Skipped => "Skipped",
        _ if all.iter().all(same) => "Everything is still correct",
        _ => "All recorded",
    };
    let mut list = col().gap(4.0).child(heading(t, title, "").pb(4.0));
    // As long as there is something to check, the page shows it above every step.
    let problem = ticket.problem.as_ref().filter(|_| !to_check(ticket));
    list = list.children(problem.map(|problem| notice(t, problem.clone())));
    for step in all.iter().filter(|step| step.progress != Progress::Later) {
        list = list.child(record(t, ticket, step));
    }
    let Sorted { extras, unused, .. } = sort(ticket);
    let shown = to_check(ticket) || extras.iter().any(|extra| extra.added);
    if shown && !extras.is_empty() {
        list = list
            .child(line(t))
            .child(small(t, "Also on the sign").pt(8.0));
        for (n, extra) in extras.iter().enumerate() {
            list = list.child(also(s, t, ticket, n, extra));
        }
    }
    if let Some(note) = check_note(ticket) {
        list = list.child(small(t, note).pt(8.0));
    }
    if !unused.is_empty() {
        list = list.child(small(t, format!("Not used: {}", unused.join("; "))).pt(8.0));
    }
    list
}

/// How a step was decided.
fn word_of(step: &Step) -> &'static str {
    match step.progress {
        Progress::Recorded(how) => how,
        _ => "open",
    }
}

fn record(t: &Theme, ticket: &Ticket, step: &Step) -> El {
    let how = word_of(step);
    let is_recorded = step.is_recorded();
    let (back, front) = if is_recorded {
        (t.text, t.bg)
    } else {
        (Color::TRANSPARENT, t.text_secondary)
    };
    let mark = el()
        .size(22.0, 22.0)
        .radius(11.0)
        .center()
        .fill(back)
        .border(
            1.5,
            if is_recorded {
                t.text
            } else {
                t.text_secondary
            },
        )
        .children(is_recorded.then(|| text("✓").font(SMALL).color(front)));
    let line = row()
        .key(format!("record-{}", step.id))
        .label(format!("{}: {}", step.title, step.value))
        .w_full()
        .min_h(46.0)
        .gap(12.0)
        .items_center()
        .child(mark)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(text(step.title.clone()).font(SMALL).color(t.text_secondary))
                .child(
                    text(step.value.clone())
                        .font(BODY)
                        .color(t.text)
                        .w_full()
                        .truncate(),
                ),
        )
        .child(text(how).font(SMALL).color(t.text_secondary));
    if !to_check(ticket) {
        return line;
    }
    let (id, step) = (ticket.id.clone(), step.id.clone());
    line.press_scale(0.99)
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_step(&id, &step, tx))
}

/// An extra, with a button to add it.
fn also(s: &State, t: &Theme, ticket: &Ticket, n: usize, extra: &Extra) -> El {
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .child(
            text(extra.title.clone())
                .font(SMALL)
                .color(t.text_secondary),
        )
        .child(
            text(extra.value.clone())
                .font(BODY)
                .color(t.text)
                .w_full()
                .wrap(),
        );
    let line = row()
        .key(format!("extra-{n}"))
        .w_full()
        .min_h(48.0)
        .gap(12.0)
        .items_center();
    if !to_check(ticket) {
        let how = if extra.added { "added" } else { "left out" };
        return line
            .child(words)
            .child(text(how).font(SMALL).color(t.text_secondary));
    }
    let (id, keys, added) = (ticket.id.clone(), extra.keys.clone(), extra.added);
    let (label, to) = if added {
        ("Added", Decision::Rejected)
    } else {
        ("Add", Decision::Accepted)
    };
    let add = option(t, format!("add-{n}"), label, added)
        .on_press(move |s: &mut State| s.decide(&id, &keys, to, None));
    let line = line.child(words).child(add);
    let Some(fact) = extra.fact else { return line };
    let is_shown = s.look == Look::Fact(fact);
    line.on_press(move |s: &mut State| {
        s.look_at(if is_shown {
            Look::Step
        } else {
            Look::Fact(fact)
        });
    })
}

/// Gives a button as much of its row as the others.
fn share(button: El) -> El {
    button.grow(1.0).flex_basis(0.0).min_w(0.0)
}

/// The last row, with what to do next. Its key keeps it in place while one button follows another.
fn last_row(main: El) -> El {
    row().key("last-row").w_full().child(share(main))
}

/// Less common answers, above the main button.
fn other_row() -> El {
    row().key("other-row").w_full().gap(8.0)
}

/// Opens the menu of the photo. It is there as long as something in the menu can be done.
pub fn menu_button(t: &Theme, ticket: &Ticket) -> Option<El> {
    let is_open = to_check(ticket) || ticket.state == TicketState::Skipped;
    is_open.then(|| dots(t, Menu::Photo).size(44.0, 44.0).mt(8.0).radius(22.0))
}

/// The menu of the photo, below its button.
pub fn more(s: &State, ui: &Ui, ticket: &Ticket) -> Vec<El> {
    if s.menu != Some(Menu::Photo) {
        return Vec::new();
    }
    let t = &ui.theme;
    let act = |act: Act| {
        let id = ticket.id.clone();
        move |s: &mut State, tx: &mut Tx| s.finish(&id, act.clone(), tx)
    };
    let id = ticket.id.clone();
    let mut items = vec![
        menu_item("ask-chatgpt", "Ask in ChatGPT", t.text)
            .on_press(move |s: &mut State, tx: &mut Tx| s.ask_chatgpt(&id, tx)),
    ];
    if to_check(ticket) {
        items.push(menu_item("skip", "Skip this photo", t.text).on_press(act(Act::Skip)));
    }
    let remove = menu_item("remove", "Remove this photo", t.danger_text);
    items.push(remove.on_press(act(Act::Remove)));
    let place = |card: El| card.pin(None, Some(ui.top + 54.0), Some(16.0), None);
    menu(t, place, Vec2::new(1.0, 0.0), items)
}

/// The buttons of the open step. The main one is always in the same place, and the others are above
/// it.
pub fn footer(s: &State, ui: &Ui, ticket: &Ticket, now: Option<&Step>, is_last: bool) -> El {
    let t = &ui.theme;
    let area = col().w_full().px(16.0).pb(BELOW).gap(8.0);
    let id = ticket.id.clone();
    if !to_check(ticket) {
        return area.children(finished(s, t, ticket));
    }
    let draft = s.draft(&ticket.id);
    if draft.sent.is_some() {
        let main = disabled(button(t, "saving", "Saving…"));
        return area.child(last_row(main));
    }
    let Some(step) = now else {
        let words = if is_last { "Done" } else { "Done, next photo" };
        let main = send_button(t, "done", words)
            .on_press(move |s: &mut State, tx: &mut Tx| s.finish(&id, Act::Done, tx));
        return area.child(last_row(main));
    };
    if !s.editing.is_empty() {
        let save = move |s: &mut State, tx: &mut Tx| s.save_edits(&id, tx);
        let main = button(t, "save-edit", "Save").on_press(save);
        let cancel = |look: El| look.on_press(|s: &mut State| s.editing.clear());
        // The keyboard leaves room for one row.
        if ui.keyboard > 0.0 {
            let cancel = cancel(plain_button(t, "cancel-edit", "Cancel"));
            let both = [cancel, main].map(share);
            return area.child(row().w_full().gap(8.0).children(both));
        }
        return area
            .child(other_row().child(cancel(half(t, "cancel-edit", "Cancel"))))
            .child(main);
    }
    if draft.all_kinds && !step.changes.is_empty() {
        let cancel = plain_button(t, "close-list", "Cancel");
        return area.child(last_row(cancel.on_press(|s: &mut State| s.close_kinds())));
    }
    let decide = |key: &str, to: Decision| {
        let (id, keys) = (ticket.id.clone(), step.keys());
        (key.to_owned(), move |s: &mut State, tx: &mut Tx| {
            s.record(&id, &keys, to, tx);
        })
    };
    match step.ask {
        Ask::Place if ticket.location.is_none() => {
            let main = button(t, "locate", "Set it on the map").on_press(
                move |s: &mut State, tx: &mut Tx| {
                    s.open_map(&id, Point::Photo, tx);
                },
            );
            area.child(last_row(main))
        }
        Ask::Place => {
            let main = if draft.placing.is_some() || super::map::selection_visible(s, &id) {
                let words = if draft.placing.is_some() {
                    "Put it here"
                } else {
                    "Use this place"
                };
                button(t, "accept", words)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.accept_place(&id, tx))
            } else {
                disabled(button(t, "pick-pin", "Tap a place on the map"))
            };
            area.child(last_row(main))
        }
        // Tapping a kind is the answer.
        Ask::Kind if step.changes.is_empty() => area,
        Ask::Nothing => {
            let main = button(t, "accept", "OK").on_press(|s: &mut State, tx: &mut Tx| s.go_on(tx));
            area.child(last_row(main))
        }
        Ask::Old => {
            let (yes, remove) = decide("accept", Decision::Accepted);
            let (no, keep) = decide("reject", Decision::Rejected);
            let main = button(t, &yes, "Remove").on_press(remove);
            let keep = half(t, &no, "Keep").on_press(keep);
            area.child(other_row().child(keep)).child(last_row(main))
        }
        Ask::Kind | Ask::Fact => {
            let (yes, accept) = decide("accept", Decision::Accepted);
            let (no, reject) = decide("reject", Decision::Rejected);
            // A value that is too long has to be shortened first.
            let has_values = step.changes.iter().all(|change| {
                change.value.is_some() || change.action == osm_companion_api::Action::Remove
            });
            let mut main = button(t, &yes, "Accept");
            main = if has_values {
                main.on_press(accept)
            } else {
                disabled(main)
            };
            let mut others = other_row();
            others = if step.ask == Ask::Kind {
                others.child(
                    half(t, "other-kind", "Choose another")
                        .on_press(move |s: &mut State| s.open_kinds(&id)),
                )
            } else {
                let step = step.clone();
                others.child(
                    half(t, "edit", "Edit")
                        .on_press(move |s: &mut State, tx: &mut Tx| s.start_editing(&step, tx)),
                )
            };
            let words = if step.replaces() {
                "Keep the map's"
            } else {
                "Leave out"
            };
            // A new place needs a type.
            let is_optional = step.ask != Ask::Kind || step.replaces();
            let reject = is_optional.then(|| half(t, &no, words).on_press(reject));
            area.child(others.children(reject)).child(last_row(main))
        }
    }
}

/// What can still be done with a photo that the mapper has finished. What is done is on its way to
/// the map, so nothing can be done with it until it is there.
fn finished(s: &State, t: &Theme, ticket: &Ticket) -> Option<El> {
    if let Some(url) = ticket.map_url.clone() {
        let look = plain_button(t, "open-map", "See it on OpenStreetMap").w_full();
        return Some(
            row()
                .w_full()
                .child(look.on_press(move |s: &mut State, tx: &mut Tx| {
                    if tx.open_url(&url).is_err() {
                        s.notice = Some(format!("No browser could open {url}"));
                    }
                })),
        );
    }
    if ticket.state != TicketState::Skipped {
        return None;
    }
    let words = "Check it after all";
    let id = ticket.id.clone();
    let words = if s.is_saving(&id) { "Saving…" } else { words };
    let main = plain_button(t, "reopen", words).on_press(move |s: &mut State| s.reopen(&id));
    Some(last_row(main))
}
