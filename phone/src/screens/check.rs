//! Checking a photo, one fact at a time: a strip of tabs with what is recorded, the open step with
//! all the room below it, and buttons that never move.

use osm_companion_api::{Change, Decision, Deed, Ticket, TicketState};
use pinhole_design::{
    BODY, CARD_RADIUS, CHOSEN, Confirmation, Effect, Hours, HoursLook, INPUT, LARGE, MARGIN, NAME,
    SMALL, STEP, Theme, alert, breaking, button, disabled, field, half, hours, hours_label,
    loading, menu_item, option, plain_button, send_button, shortened, soft,
};
use rune::{
    Color, El, ScrollSpec, Spring, SpringPair, TextEdit, Transition, Tx, col, el, row, text,
};

use super::{
    choose, dots,
    edits::{gone, mark},
    menu, problem,
};
use crate::{
    app::{Ask as Confirm, Look, Me, Menu, Page, Point, State, Ui, tab_key},
    details::{Detail, Fate, details},
    facts::{Value, as_they_are},
    review::{
        Ask, Extra, Progress, Sorted, Step, compare_hours, hints, kind_of, sort, steps, title,
        to_check,
    },
    server::Act,
};

/// Wide enough for a ticked `opening_hours`, with normal text.
const TAB: f32 = 128.0;
/// Between the edges of the screen and the card, and between those of the card and its words.
const SIDE: f32 = 16.0;
/// The room below the main button. It is the same for all steps.
pub(crate) const BELOW: f32 = MARGIN;
/// The same above the keyboard. That is no edge of the screen, and what is being written needs the
/// room.
pub(crate) const ABOVE_KEYBOARD: f32 = 8.0;
/// How far a new step slides in.
const SLIDE: f32 = 28.0;
/// How far the colour behind a detail goes beyond its words.
const EDGE: f32 = 8.0;
/// Side of the mark that says what happens to a detail.
const MARK: f32 = 20.0;

/// One tab for each step. Recorded ones can be opened again.
pub(crate) fn strip(s: &State, ui: &Ui, ticket: &Ticket, now: Option<&Step>) -> El {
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
            .w(t.size.wide(TAB, BODY))
            .min_h(50.0)
            .px(10.0)
            .py(6.0)
            .justify_center()
            .radius(12.0)
            .child(
                text(above)
                    .font(t.font(SMALL))
                    .color(t.text_secondary)
                    .w_full()
                    .truncate(),
            )
            .child(
                text(below)
                    .font(t.font(BODY))
                    .color(color)
                    .w_full()
                    .truncate(),
            );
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
pub(crate) fn card(s: &State, ui: &Ui, ticket: &Ticket, now: Option<&Step>) -> El {
    let t = &ui.theme;
    let draft = s.draft(&ticket.id);
    let is_new = ticket.place.as_ref().is_some_and(|p| p.object.is_none());
    let (key, content) = match now {
        _ if s.waits(&ticket.id) => {
            let words = "Your answer is saved. This photo goes on once there is a connection.";
            ("sent", soft(t, words))
        }
        Some(step) if step.ask == Ask::Place && ticket.location.is_none() => {
            ("where", choose::location(t))
        }
        Some(step) if step.ask == Ask::Place => return super::map::picker(s, ui, &ticket.id),
        Some(step) if step.ask == Ask::Kind && (step.changes.is_empty() || draft.all_kinds) => {
            ("kinds", choose::kinds(s, ui, ticket, step))
        }
        Some(step) if !s.editing.is_empty() => ("edit", editor(s, ui, ticket, step)),
        Some(step) => (step.id.as_str(), fact(t, ticket, step, is_new)),
        None if matches!(draft.sent, Some(crate::review::Sent::Place(..))) => {
            ("sent", loading(t, &ui.kit, "Comparing with the map…"))
        }
        None => ("all", recorded(s, t, ticket)),
    };
    let content = content
        .key(format!("step-{}-{key}", ticket.id))
        .w_full()
        .px(if key == "all" { SIDE - EDGE } else { SIDE })
        .py(16.0);
    let area = col()
        .key(format!("area-{}-{key}", ticket.id))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .transition(appear(if key == "sent" { 0.0 } else { SLIDE }))
        .scroll(ScrollSpec::default());
    col().w_full().grow(1.0).min_h(0.0).px(SIDE).child(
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
pub(crate) fn heading(t: &Theme, title: &str, word: &str) -> El {
    breaking(t, row())
        .w_full()
        .justify_between()
        .gap(8.0)
        .child(
            text(title.to_owned())
                .font(t.font(STEP))
                .color(t.text_secondary)
                .shrink()
                .truncate(),
        )
        .child(
            text(word.to_owned())
                .font(t.font(SMALL))
                .color(t.text_secondary),
        )
}

fn small(t: &Theme, words: impl Into<String>) -> El {
    text(words.into())
        .font(t.font(SMALL))
        .color(t.text_secondary)
        .w_full()
        .wrap()
}

fn large(t: &Theme, words: impl Into<String>) -> El {
    let words = text(words.into())
        .font(t.font(LARGE))
        .color(t.text)
        .w_full();
    words.wrap_anywhere()
}

fn line(t: &Theme) -> El {
    el().w_full().h(1.0).fill(t.control_track)
}

/// Width of what is written on the card.
pub(crate) fn inside(ui: &Ui) -> f32 {
    ui.width - 4.0 * SIDE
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
                    Value::Hours(lines) => hours(t, HoursLook::Usual, &as_they_are(lines)),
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
        .children(alerts(t, step))
}

/// What is wrong with the suggestions, and why to look twice at them.
fn alerts(t: &Theme, step: &Step) -> impl Iterator<Item = El> {
    let all = hints(step).into_iter();
    all.map(|(kind, words)| alert(t, kind, words))
}

/// The new value, and below it what the map says now.
fn value(t: &Theme, change: &Change, titled: bool) -> El {
    let mut lines = col().w_full().gap(8.0);
    if titled && change.old.is_some() {
        lines = lines.child(small(t, change.key.clone()));
    }
    if let Some(new) = &change.new_hours {
        let old = change.old.as_deref();
        let old = old.map(|old| (old, change.old_hours.as_deref()));
        let tag = change.value.as_deref().unwrap_or_default();
        let all = compare_hours(old, Some((tag, Some(new))));
        let which = old.and_then(|_| which_is_the_map(&all));
        // Above, so that it is there on a small screen as well.
        return lines
            .children(which.map(|words| small(t, words)))
            .child(hours(t, HoursLook::Usual, &all));
    }
    if let Some(new) = &change.value {
        lines = lines.child(large(t, new.clone()));
    }
    lines.children(change.old.as_ref().map(|old| map_says(t, old)))
}

/// Which hours are the map's.
fn which_is_the_map(all: &[Hours]) -> Option<&'static str> {
    if all
        .iter()
        .any(|days| days.old.is_some() && days.old != days.new)
    {
        Some("Crossed out: what the map says now.")
    } else if all.iter().any(|days| days.old.is_none()) {
        Some("Bold: what the map doesn't say yet.")
    } else {
        None
    }
}

fn map_says(t: &Theme, old: &str) -> El {
    col()
        .w_full()
        .gap(4.0)
        .pt(4.0)
        .child(line(t))
        .child(small(t, "The map says").pt(6.0))
        .child(
            text(old.to_owned())
                .font(t.font(INPUT))
                .color(t.text_secondary)
                .w_full()
                .wrap_anywhere(),
        )
}

fn old_details(t: &Theme, ticket: &Ticket, step: &Step) -> Vec<El> {
    let shown = step.changes.iter();
    let shown = shown.filter(|change| !change.key.starts_with("check_date"));
    let mut lines: Vec<_> = shown
        .map(|change| {
            let old = change.old.clone().unwrap_or_default();
            col()
                .w_full()
                .gap(1.0)
                .child(small(t, change.key.clone()))
                .child(
                    text(old)
                        .font(t.font(NAME))
                        .color(t.text)
                        .w_full()
                        .wrap_anywhere(),
                )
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

fn editor(s: &State, ui: &Ui, ticket: &Ticket, step: &Step) -> El {
    let t = &ui.theme;
    let mut content = col().gap(10.0).child(heading(t, &step.title, ""));
    for (n, (key, lens)) in s.editing.iter().zip(EDITS).enumerate() {
        if s.editing.len() > 1 {
            content = content.child(small(t, key.clone()));
        }
        let id = ticket.id.clone();
        let save = move |s: &mut State, tx: &mut Tx| s.save_edits(&id, tx);
        content = content.child(field(t, &format!("edit-{n}"), key, &s.edits[n], lens, save));
    }
    if let Some(Value::Hours(lines)) = step.sign.first() {
        content = content.child(small(t, "On the sign").pt(4.0)).child(hours(
            t,
            HoursLook::Usual,
            &as_they_are(lines),
        ));
    }
    content = content.children(alerts(t, step));
    // Hours without days.
    if let Some(Value::Text(words)) = step.sign.first().filter(|_| step.id == "hours") {
        content = content.child(small(t, format!("On the sign: {words}")).pt(4.0));
    }
    content
}

/// The place as it will be: what the edit does to it, and what stays as it is.
fn recorded(s: &State, t: &Theme, ticket: &Ticket) -> El {
    // Nothing is sent of a skipped photo, and its place may be unknown.
    let is_edit = ticket.place.is_some() && ticket.state != TicketState::Skipped;
    let heading = match ticket.state {
        TicketState::Ready if ticket.problem.is_some() => "Not sent yet".into(),
        TicketState::Ready => "Sending to OpenStreetMap…".into(),
        TicketState::Sent => "Sent to OpenStreetMap".into(),
        TicketState::Skipped => "Skipped".into(),
        _ => format!("{}, after this edit", title(ticket)),
    };
    let heading = text(heading)
        .font(t.font(NAME))
        .color(t.text)
        .w_full()
        .wrap();
    let mut top = col().w_full().px(EDGE).gap(10.0).child(heading);
    // As long as there is something to check, the page shows it above every step.
    top = top.children(problem(t, ticket).filter(|_| !to_check(ticket)));
    let mut list = col().w_full().gap(3.0);
    if is_edit {
        let all = details(ticket);
        let count = |fate| all.iter().filter(|detail| detail.fate == fate).count();
        // The last one of its kind can go while only those are shown.
        let only = s.only.filter(|only| count(*only) > 0);
        let there = Fate::ALL.into_iter().filter(|fate| count(*fate) > 0);
        let counts = there.map(|fate| number_of(t, fate, count(fate), only == Some(fate)));
        top = top.child(row().w_full().flex_wrap().gap(6.0).children(counts));
        let shown = all
            .iter()
            .filter(|d| only.is_none_or(|only| d.fate == only));
        list = list.children(shown.map(|each| detail(t, ticket, each)));
    } else {
        let all = steps(ticket, &s.draft(&ticket.id));
        let known = all.iter().filter(|step| step.progress != Progress::Later);
        list = list.px(EDGE).children(known.map(|step| record(t, step)));
    }
    let Sorted { extras, unused, .. } = sort(ticket);
    let mut rest = col().w_full().px(EDGE).gap(4.0);
    if to_check(ticket) && !extras.is_empty() {
        rest = rest
            .child(line(t))
            .child(small(t, "Also on the sign").pt(8.0));
        for (n, extra) in extras.iter().enumerate() {
            rest = rest.child(also(s, t, ticket, n, extra));
        }
    }
    if !unused.is_empty() {
        let words = format!("Not used: {}", unused.join("; "));
        rest = rest.child(line(t)).child(small(t, words).pt(8.0));
    }
    col().gap(10.0).child(top).child(list).child(rest)
}

/// How many details have the same fate. A tap shows only those.
fn number_of(t: &Theme, fate: Fate, count: usize, chosen: bool) -> El {
    let word = match fate {
        Fate::Changed => "changed",
        Fate::Added => "added",
        Fate::Removed => "removed",
        Fate::Stays => "unchanged",
    };
    let words = format!("{count} {word}");
    let mark = fate.deed().map(|deed| mark(t, deed, MARK));
    let height = t.size.high(30.0, SMALL);
    row()
        .key(format!("only-{word}"))
        .label(words.clone())
        .h(height)
        .pl(if mark.is_some() { 5.0 } else { 10.0 })
        .pr(10.0)
        .gap(5.0)
        .items_center()
        .radius(height / 2.0)
        .fill(t.bg)
        .border(2.0, if chosen { t.text } else { Color::TRANSPARENT })
        .children(mark)
        .child(text(words).font(t.font(SMALL)).color(t.text))
        .press_scale(0.97)
        .on_press(move |s: &mut State| s.only = (!chosen).then_some(fate))
}

/// A detail of the place. Only what the edit touches has a mark, a colour and dark words.
fn detail(t: &Theme, ticket: &Ticket, detail: &Detail) -> El {
    let deed = detail.fate.deed();
    let (back, color, word) = match deed {
        Some(Deed::Changed) => (t.action_back, t.action_text, "Changed"),
        Some(Deed::Added) => (t.done_back, t.done_text, "Added"),
        Some(Deed::Deleted) => (t.danger_back, t.danger_text, "Removed"),
        None => (
            Color::TRANSPARENT,
            t.text_secondary,
            detail.note.unwrap_or_default(),
        ),
    };
    let title = text(detail.key.clone())
        .font(t.font(SMALL))
        .color(t.text_secondary)
        .shrink()
        .truncate();
    let top = breaking(t, row())
        .w_full()
        .justify_between()
        .gap(8.0)
        .child(title)
        .child(text(word).font(t.font(SMALL)).color(color));
    let (font, color) = match deed {
        Some(_) => (CHOSEN, t.text),
        None => (BODY, t.text_secondary),
    };
    let new = detail.new.as_ref().map(|new| {
        let words = text(new.clone()).font(t.font(font)).color(color);
        words.w_full().wrap_anywhere()
    });
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(top)
        .children(detail.old.as_ref().map(|old| gone(t, old)))
        .children((!detail.hours.is_empty()).then(|| {
            let look = if deed.is_some() {
                HoursLook::Usual
            } else {
                HoursLook::Quiet
            };
            hours(t, look, &detail.hours)
        }))
        .children(new);
    let mark = deed.map_or_else(|| el().size(MARK, MARK), |deed| mark(t, deed, MARK));
    let values = [&detail.old, &detail.new].into_iter().flatten();
    let values = values.cloned().chain(hours_label(&detail.hours));
    let values = values.collect::<Vec<_>>().join(", ");
    let line = row()
        .key(format!("detail-{}", detail.key))
        .label(format!("{}, {word}: {values}", detail.key))
        .w_full()
        .px(EDGE)
        .py(if deed.is_some() { 8.0 } else { 6.0 })
        .gap(10.0)
        .items_start()
        .radius(12.0)
        .fill(back)
        .child(mark)
        .child(words);
    let Some(step) = detail.step.clone().filter(|_| to_check(ticket)) else {
        return line;
    };
    let id = ticket.id.clone();
    line.press_scale(0.99)
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_step(&id, &step, tx))
}

/// How a step was decided.
fn word_of(step: &Step) -> &'static str {
    match step.progress {
        Progress::Recorded(how) => how,
        _ => "open",
    }
}

/// A step of a skipped photo.
fn record(t: &Theme, step: &Step) -> El {
    let title = text(step.title.clone())
        .font(t.font(SMALL))
        .color(t.text_secondary);
    let value = text(step.value.clone()).font(t.font(BODY)).color(t.text);
    row()
        .key(format!("record-{}", step.id))
        .label(format!("{}: {}", step.title, step.value))
        .w_full()
        .min_h(46.0)
        .gap(12.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(title)
                .child(shortened(t, value.w_full())),
        )
        .child(
            text(word_of(step))
                .font(t.font(SMALL))
                .color(t.text_secondary),
        )
}

/// An extra, with a button to add it.
fn also(s: &State, t: &Theme, ticket: &Ticket, n: usize, extra: &Extra) -> El {
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .child(
            text(extra.title.clone())
                .font(t.font(SMALL))
                .color(t.text_secondary)
                .w_full()
                .wrap(),
        )
        .child(
            text(extra.value.clone())
                .font(t.font(BODY))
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
pub(crate) fn menu_button(t: &Theme, ticket: &Ticket) -> Option<El> {
    let is_open = to_check(ticket) || ticket.state == TicketState::Skipped;
    is_open.then(|| dots(t, Menu::Photo))
}

/// The menu of the photo, below its button.
pub(crate) fn more(s: &State, ui: &Ui, ticket: &Ticket) -> Vec<El> {
    if s.menu != Some(Menu::Photo) {
        return Vec::new();
    }
    let t = &ui.theme;
    let (id, skipped, removed) = (ticket.id.clone(), ticket.id.clone(), ticket.id.clone());
    let mut items = vec![
        menu_item(t, "ask-chatgpt", "Ask in ChatGPT", t.text)
            .on_press(move |s: &mut State, tx: &mut Tx| s.ask_chatgpt(&id, tx)),
    ];
    if to_check(ticket) {
        let skip = menu_item(t, "skip", "Skip this photo", t.text);
        items.push(skip.on_press(move |s: &mut State, tx: &mut Tx| {
            s.finish(&skipped, Act::Skip, tx);
        }));
    }
    let remove = menu_item(t, "remove", "Remove this photo", t.danger_text);
    items.push(remove.on_press(move |s: &mut State, tx: &mut Tx| s.remove(&removed, tx)));
    menu(ui, items)
}

/// Asks before removing the photo, and before publishing for the first time.
pub(crate) fn question(s: &State, ui: &Ui, ticket: &Ticket) -> Vec<El> {
    let asked = match &s.ask {
        Some(Confirm::Publish(id)) if *id == ticket.id => publishing(s),
        Some(Confirm::Remove(id)) if *id == ticket.id => Confirmation {
            title: "Remove this photo?",
            words: "It is deleted from Pinhole, with everything you decided about it. This cannot be undone."
                .to_owned(),
            confirm: "Remove this photo",
            cancel: "Keep it",
            effect: Effect::Destroy,
        },
        _ => return Vec::new(),
    };
    let ask = s.ask.as_ref();
    ask.map_or_else(Vec::new, |ask| super::ask(ui, ask, asked))
}

/// Explains what publishing means.
fn publishing(s: &State) -> Confirmation<'static> {
    let name = match &s.me {
        Me::In(name) => format!(", {name}"),
        _ => String::new(),
    };
    let words = format!("Everyone will see it on the map, under your OpenStreetMap name{name}.");
    Confirmation {
        title: "Publish on OpenStreetMap?",
        words,
        confirm: "Publish",
        cancel: "Not now",
        effect: Effect::Send,
    }
}

/// Instead of buttons. The card ends where the main one would, and the page has a gap below it already.
fn no_buttons() -> El {
    col().w_full().pb(BELOW - 8.0)
}

/// The buttons of the open step. The main one is always in the same place, and the others are above
/// it.
pub(crate) fn footer(s: &State, ui: &Ui, ticket: &Ticket, now: Option<&Step>) -> El {
    let t = &ui.theme;
    let below = if ui.keyboard > 0.0 {
        ABOVE_KEYBOARD
    } else {
        BELOW
    };
    let area = col().w_full().px(MARGIN).pb(below).gap(8.0);
    let id = ticket.id.clone();
    if !to_check(ticket) {
        return finished(s, t, ticket).map_or_else(no_buttons, |main| area.child(main));
    }
    let draft = s.draft(&ticket.id);
    if s.waits(&ticket.id) {
        return area.child(go_on(s, t, &ticket.id));
    }
    if draft.sent.is_some() {
        let main = disabled(button(t, "saving", "Saving…"));
        return area.child(last_row(main));
    }
    let Some(step) = now else {
        let main = send_button(t, "done", "Publish")
            .on_press(move |s: &mut State, tx: &mut Tx| s.publish(&id, tx));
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
                // A second line would move the map as soon as a place is tapped.
                let words = "Tap a place on the map";
                let fits = t.size.width_of(words, NAME) <= inside(ui) + 2.0 * SIDE - 16.0;
                let words = if fits { words } else { "Tap a place" };
                disabled(button(t, "pick-pin", words))
            };
            area.child(last_row(main))
        }
        // Tapping a kind is the answer.
        Ask::Kind if step.changes.is_empty() => no_buttons(),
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

/// Leaves a photo that waits for a connection.
fn go_on(s: &State, t: &Theme, ticket_id: &str) -> El {
    let is_last = match s.pages.top() {
        Page::Photo { walk_id, .. } => s.after(walk_id, ticket_id).is_none(),
        _ => true,
    };
    let words = if is_last {
        "Back to the walk"
    } else {
        "Next photo"
    };
    let main = button(t, "next-photo", words);
    last_row(main.on_press(|s: &mut State, tx: &mut Tx| s.next_photo(tx)))
}

/// The same below a photo without steps, whose place the server looks for.
pub(crate) fn wait_elsewhere(s: &State, ui: &Ui, ticket: &Ticket) -> Option<El> {
    let waits = s.offline.is_some() && s.is_saving(&ticket.id);
    let area = col().w_full().px(MARGIN).pb(BELOW);
    waits.then(|| area.child(go_on(s, &ui.theme, &ticket.id)))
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
