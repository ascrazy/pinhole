//! Checking a photo on one page: the place, everything the map says about it, and a button for each
//! change, all in one block that scrolls. A tap on a change opens it with all the room there is, and its
//! main button never moves.

use std::f32::consts::{FRAC_PI_2, PI};

use pinhole_core::data::{Change, Decision, PlaceAnswer, Ticket, TicketState, kinds};
use pinhole_core::{
    rules::hours::{as_on_sign, is_valid},
    words,
};
use pinhole_design::{
    BODY, CARD_RADIUS, Confirmation, Effect, Hours, HoursLook, INNER_RADIUS, INPUT, LARGE, MARGIN,
    NAME, PIN, PlaceKind, SMALL, STEP, Style, TextSize, Theme, Tick, alert, breaking, button,
    disabled, field, filled, half, hours,
    icons::{PENCIL, PLUS},
    link_row_on, loading, locked_send_button, menu_item, place_pin, plain_button, quiet_row_on,
    send_button, shortened, small, tick,
};
use rune::{
    Color, El, ScrollSpec, Spring, SpringPair, TextEdit, Transition, Tx, col, el, icon, row, text,
};

use super::{
    TOAST_SIDE, TOAST_TOP, choose, dots, menu, problem,
    summary::{self, EDGE, MARK, mark},
};
use crate::{
    app::{Ask as Confirm, Look, Me, Menu, State, Ui},
    decisions::Act,
    details::{Fate, Line, details, lines},
    facts::{self, Value, as_they_are},
    map::Tile,
    review::{
        Ask, Extra, Progress, Sent, Sorted, Step, WRITE, by_hand, can_remove, can_write,
        compare_hours, hints, kind_of, name_of, new_place, open_steps, place_details, sort, steps,
        title, to_accept, to_check, to_write,
    },
};

/// Between the edges of the screen and the card, and between those of the card and its words.
pub(super) const SIDE: f32 = 16.0;
/// The room below the main button of a step, and below the block. It is the same for all steps.
pub(crate) const BELOW: f32 = MARGIN;
/// The same above the keyboard. That is no edge of the screen, and what is being written needs the
/// room.
pub(crate) const ABOVE_KEYBOARD: f32 = 8.0;
/// How much of the map behind the place fades out, at its sides and at its top and bottom.
const FADE: (f32, f32) = (40.0, 20.0);
/// How far a new step slides in.
const SLIDE: f32 = 28.0;
/// Between the parts of the page.
pub(crate) const PAGE_GAP: f32 = 8.0;

/// Which place it is, at the top of what the map says about it. A tap opens the map with all of them.
fn place(s: &State, t: &Theme, ticket: &Ticket) -> Option<El> {
    let sent = s.draft(&ticket.id).sent;
    let known = ticket.place.as_ref();
    let object = known.and_then(|place| place.object);
    let near = s.map_places(&ticket.id).iter();
    let near = near.into_iter().find(|place| Some(place.object) == object);
    let (name, about) = match (&sent, known) {
        (Some(Sent::Place(words, "new")), _) => (title(ticket), words.clone()),
        (Some(Sent::Place(name, _)), _) => (name.clone(), "Chosen on the map".into()),
        (_, None) => return None,
        (_, Some(place)) if place.answer == PlaceAnswer::New => {
            let replaced = place.replaces.as_ref().map(|old| &old.tags);
            (title(ticket), new_place(replaced))
        }
        (_, Some(place)) => {
            let about = near.map(|place| {
                let address = s.address_of(&ticket.id, place);
                place_details(place, address.as_ref(), "away")
            });
            let about = about.or_else(|| kinds::place_tag(&place.tags));
            (name_of(&place.tags), about.unwrap_or_default())
        }
    };
    if ticket.photos.is_empty()
        && let Some(place) = known
    {
        let tags = &place.tags;
        let about = [
            kinds::place_tag(tags),
            pinhole_core::data::address::own_address(tags),
        ];
        let about = about.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        return Some(place_row(s, t, ticket, name, about, false));
    }
    let can_change = to_check(ticket) && sent.is_none();
    Some(place_row(s, t, ticket, name, about, can_change))
}

/// The same with these words.
pub(super) fn place_row(
    s: &State,
    t: &Theme,
    ticket: &Ticket,
    name: String,
    about: String,
    can_change: bool,
) -> El {
    let tags = ticket.place.as_ref().map(|place| &place.tags);
    let pin = place_pin(
        tags.map_or(PlaceKind::Other, super::map::kind_of),
        PIN,
        false,
    );
    let words = col()
        .gap(1.0)
        .child(
            text(name.clone())
                .font(t.font(NAME))
                .color(t.text)
                .w_full()
                .truncate(),
        )
        .child(
            text(about.clone())
                .font(t.font(SMALL))
                .color(t.text_secondary)
                .w_full()
                .truncate(),
        );
    let label = if can_change {
        format!("Place: {name}, {about}. Change it")
    } else {
        format!("Place: {name}, {about}")
    };
    let map = quiet_map(s, t, ticket);
    // Without a photo, nobody could have taken it for another place.
    let row_on = if ticket.photos.is_empty() {
        quiet_row_on
    } else {
        link_row_on
    };
    let mut block = row_on(t, "place", label, Some(map), Some(pin), words)
        .min_h(place_height(t.size))
        .py(8.0)
        // The card around it has the corners.
        .radius(0.0);
    if can_change {
        block = block.on_press(move |s: &mut State, tx: &mut Tx| s.open_step("place", tx));
    }
    let row = col().key("place-row").w_full();
    row.child(block).child(line(t))
}

/// The map behind the place, which is below the pin. The card looks fine without it, until it is there
/// or if there is no connection.
fn quiet_map(s: &State, t: &Theme, ticket: &Ticket) -> El {
    let tiles = s.shown_card_tiles(ticket);
    let has_map = !tiles.is_empty();
    // The map ends in the card's own colour. Where houses fill it, it is almost as grey as the page, and
    // the card would have no edge.
    let (w, h) = s.card_size;
    let fades = [(FRAC_PI_2, FADE.0 / w), (PI, FADE.1 / h)];
    let fades = fades.into_iter().filter(|_| has_map);
    let fade = |(angle, part): (f32, f32)| {
        // Slower towards both ends, so that no line shows where it begins.
        let steps = [
            (0.0, 1.0),
            (0.25, 0.84),
            (0.5, 0.5),
            (0.75, 0.16),
            (1.0, 0.0),
        ];
        let one = steps.map(|(at, alpha)| (at * part, t.card.alpha(alpha)));
        let other = steps.map(|(at, alpha)| (1.0 - at * part, t.card.alpha(alpha)));
        let stops: Vec<_> = one.into_iter().chain(other.into_iter().rev()).collect();
        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .linear_gradient(angle, stops)
    };
    // Short, so that it fits below the arrow. The whole name is on the map that a tap opens.
    let credit = has_map.then(|| {
        text("© OSM")
            .key("place-credit")
            .font(t.size.on_map(Style::new(9.0, 500.0)))
            .color(t.text_secondary)
            .pin(None, None, Some(9.0), Some(4.0))
            .transition(Transition::opacity())
    });
    let square = |(tile, image): (Tile, &rune::Image)| {
        el().key(format!("quiet-{}-{}", tile.id.x, tile.id.y))
            .absolute(tile.x, tile.y)
            .size(tile.side, tile.side)
            .pixels(image.pixels())
            .pixels_tint(t.map_ink)
            .transition(Transition::opacity())
    };
    el().key("place-back")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .clip_rounded(0.0)
        .on_layout(|s: &mut State, [_, _, w, h]| s.size_card((w, h)))
        .children(tiles.into_iter().map(square))
        .children(fades.map(fade))
        .children(credit)
}

/// Height of the block with the place.
pub(crate) fn place_height(size: TextSize) -> f32 {
    (size.line(NAME) + size.line(SMALL) + 17.0).max(64.0)
}

/// All about the place in one block: which one it is, its tags, and what to do with them. The block
/// scrolls as a whole and ends where its content does, so the main button comes after the last tag.
/// The `notice` scrolls with it.
pub(crate) fn block(s: &State, ui: &Ui, ticket: &Ticket, notice: Option<El>) -> El {
    let t = &ui.theme;
    let (is_list, content) = if matches!(s.draft(&ticket.id).sent, Some(Sent::Place(..))) {
        (false, loading(t, &ui.kit, "Comparing with the map…"))
    } else if to_check(ticket) {
        (true, checking(s, t, ticket))
    } else {
        (true, recorded(s, t, ticket))
    };
    let keeps_button = keeps_button(s, ticket);
    let has_rows_first = is_list && to_check(ticket);
    let content = content
        .key("block-content")
        .w_full()
        .px(if is_list { 0.0 } else { SIDE - EDGE })
        // The rows of the list have space inside.
        .pt(if has_rows_first { 0.0 } else { SIDE - EDGE });
    let inside = col()
        .key("block-inside")
        .w_full()
        .padding(EDGE)
        .gap(EDGE)
        .child(content)
        .children(last(s, t, ticket).filter(|_| !keeps_button).map(|main| {
            // The corners of the rows above it.
            last_row(main.radius(INNER_RADIUS))
        }));
    let card = col()
        .key("card")
        .w_full()
        .radius(CARD_RADIUS)
        .clip_rounded(CARD_RADIUS)
        .fill(t.card)
        .children(place(s, t, ticket))
        .child(inside);
    let all = col()
        .key("block")
        .w_full()
        .pb(if keeps_button { 0.0 } else { BELOW })
        .gap(PAGE_GAP)
        .children(notice)
        .child(card);
    let area = col()
        .key(format!("area-{}-all", ticket.id))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        // What scrolls away ends below the gap after the photo, in the shape of the card. At the bottom, the
        // page goes on.
        .clip_corners([CARD_RADIUS, CARD_RADIUS, 0.0, 0.0])
        // Back from a tag, it comes from the other side.
        .transition(appear(-SLIDE))
        // What the toast is about must not be below it.
        .scroll_margin(if s.missing().is_some() {
            toast_room(ui)
        } else {
            8.0
        })
        .scroll(ScrollSpec::default())
        .child(all);
    col()
        .key("below")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(SIDE)
        .child(area)
}

/// The open tag. It takes all the room there is.
pub(crate) fn card(s: &State, ui: &Ui, ticket: &Ticket, step: &Step) -> El {
    let t = &ui.theme;
    let draft = s.draft(&ticket.id);
    let is_new = ticket.place.as_ref().is_some_and(|p| p.object.is_none());
    let (key, content) = match step.ask {
        Ask::Place => return super::map::picker(s, ui, &ticket.id),
        Ask::Kind if step.changes.is_empty() || draft.all_kinds => {
            ("kinds", choose::kinds(s, ui, ticket, step))
        }
        _ if !s.editing.is_empty() => ("edit", editor(s, ui, ticket, step)),
        _ => (step.id.as_str(), fact(t, ticket, step, is_new)),
    };
    let content = content
        .key(format!("step-{}-{key}", ticket.id))
        .w_full()
        .padding(SIDE);
    let area = col()
        .key(format!("area-{}-{key}", ticket.id))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .transition(appear(SLIDE))
        .scroll_margin(8.0)
        .scroll(ScrollSpec::default());
    // Everything on the page has a key, or it would be new whenever something above it comes or goes.
    col()
        .key("below")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(SIDE)
        .child(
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
    let is_written = step.id.starts_with(WRITE);
    if !is_written {
        content = content.children(alerts(t, step));
    } else if step.id.ends_with("opening_hours") {
        content = content.child(typed_hours(t, s.edits[0].text.trim()));
    }
    // Hours without days.
    if let Some(Value::Text(words)) = step.sign.first().filter(|_| step.id == "hours") {
        content = content.child(small(t, format!("On the sign: {words}")).pt(4.0));
    }
    content
}

/// What opening hours mean that are being written, or how to write them.
fn typed_hours(t: &Theme, tag: &str) -> El {
    let key = "typed-hours";
    if tag.is_empty() {
        return small(t, "Such as Mo-Fr 09:00-17:00; Sa 10:00-14:00").key(key);
    }
    match as_on_sign(tag) {
        Some(rules) => hours(t, HoursLook::Usual, &as_they_are(&facts::hours(&rules))).key(key),
        None if is_valid(tag) => small(t, "OpenStreetMap understands this.").key(key),
        None => small(t, "Not complete yet, such as Mo-Fr 09:00-17:00").key(key),
    }
}

/// Everything about the place, with a button for each change. Rows stay where they are, whatever the
/// answers are.
fn checking(s: &State, t: &Theme, ticket: &Ticket) -> El {
    // The answer about the type is on its way, which compares everything again.
    let is_sent = s.draft(&ticket.id).sent.is_some();
    let all = lines(ticket);
    let rows = all.iter().map(|each| {
        let Some(step) = each.step.as_ref().filter(|step| step.ask != Ask::Nothing) else {
            return maybe_written(t, ticket, each, is_sent);
        };
        // A value the mapper entered directly needs no second approval.
        let written = matches!(step.changes.as_slice(), [change] if change.source == "user");
        let button = (each.is_question()
            && !written
            && (!ticket.photos.is_empty() || step.progress == Progress::Open))
            .then(|| {
                let (id, step_id) = (ticket.id.clone(), step.id.clone());
                let what = &each.details[0].key;
                let (is, words) = if step.is_accepted() {
                    (Tick::Accepted, format!("Take back: {what}"))
                } else {
                    (Tick::Open, format!("Accept: {what}"))
                };
                let button = tick(t, &format!("tick-{}", step.id), &words, is);
                if is_sent {
                    return disabled(button);
                }
                button.on_press(move |s: &mut State, tx: &mut Tx| s.tick(&id, &step_id, tx))
            });
        let is_missing = s.missing() == Some(step.id.as_str());
        let line = summary::line(t, each, button, ticket.photos.is_empty())
            .key(each.key())
            .children(is_missing.then(|| outline(t)));
        if is_sent {
            return line;
        }
        if written {
            let (id, key) = (ticket.id.clone(), each.details[0].key.clone());
            return line
                .press_scale(0.99)
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_writing(&id, &key, tx));
        }
        let step = step.id.clone();
        line.press_scale(0.99)
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_step(&step, tx))
    });
    let list = summary::rows().children(rows);
    col()
        .gap(10.0)
        .child(list)
        .children(missing_details(t, ticket))
        .children(rest(s, t, ticket))
}

/// A pencil on the whole row. It needs no answer and has no separate button.
fn maybe_written(t: &Theme, ticket: &Ticket, each: &Line, is_sent: bool) -> El {
    let (id, key) = (ticket.id.clone(), each.details[0].key.clone());
    let is_kind = kinds::KEYS.contains(&key.as_str()) && by_hand(ticket, "type").is_some();
    let from_map = ticket.photos.is_empty();
    if (!is_kind && !can_write(ticket, &key)) || is_sent {
        return summary::line(t, each, None, from_map).key(each.key());
    }
    let pencil = (each.details[0].fate == Fate::Stays).then(|| {
        el().size(36.0, 32.0)
            .center()
            .child(icon(&PENCIL, 15.0).color(t.text_secondary))
    });
    let line = summary::line(t, each, pencil, from_map)
        .key(each.key())
        .press_scale(0.99);
    line.on_press(move |s: &mut State, tx: &mut Tx| {
        if is_kind {
            s.open_step("type", tx);
        } else {
            s.open_writing(&id, &key, tx);
        }
    })
}

/// What a sign often says and nobody has read. Each opens a line to write it.
fn missing_details(t: &Theme, ticket: &Ticket) -> Option<El> {
    let keys = to_write(ticket);
    if keys.is_empty() {
        return None;
    }
    let heading = small(
        t,
        if ticket.photos.is_empty() {
            "Add a tag"
        } else {
            "Is there more on the sign?"
        },
    )
    .pt(8.0);
    let rows = keys.into_iter().map(|key| {
        let id = ticket.id.clone();
        let words = text(key).font(t.font(BODY)).color(t.text);
        let plus = icon(&PLUS, 16.0).color(t.action_text);
        row()
            .key(format!("write-{key}"))
            .label(format!("Add {key}"))
            .w_full()
            .min_h(t.size.high(46.0, BODY))
            .px(EDGE)
            .gap(12.0)
            .items_center()
            .radius(INNER_RADIUS)
            .press_scale(0.99)
            .child(words.grow(1.0).min_w(0.0).truncate())
            .child(plus)
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_writing(&id, key, tx))
    });
    let all = col()
        .key("missing-details")
        .w_full()
        .px(EDGE)
        .pb(EDGE)
        .gap(2.0);
    Some(all.child(line(t)).child(heading).children(rows))
}

/// Around the row that has to be accepted before publishing.
fn outline(t: &Theme) -> El {
    el().key("missing")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(INNER_RADIUS)
        .border(2.0, t.waiting)
        .transition(Transition::opacity())
}

/// Between the edge of the card and the toast.
const TOAST_GAP: f32 = 8.0;

/// What the toast covers at the end of the page. The button after the list is about as high, so that the
/// last row can always be seen.
fn toast_room(ui: &Ui) -> f32 {
    let width = ui.width - 2.0 * (SIDE + TOAST_GAP + TOAST_SIDE);
    let words = ui.theme.size.height_of(&to_accept(88), BODY, width);
    BELOW + words + 2.0 * TOAST_TOP + TOAST_GAP
}

/// Says what has to be done before publishing, for a moment after a tap on the locked button.
pub(crate) fn toast(s: &State, ui: &Ui, ticket: &Ticket) -> Option<El> {
    s.missing()?;
    let open = open_steps(ticket, &s.draft(&ticket.id));
    if open == 0 || !to_check(ticket) {
        return None;
    }
    let t = &ui.theme;
    let side = Some(SIDE + TOAST_GAP);
    Some(super::toast(t, &to_accept(open)).pin(side, None, side, Some(BELOW)))
}

/// What else is on the sign, if anything.
fn rest(s: &State, t: &Theme, ticket: &Ticket) -> Option<El> {
    let Sorted { extras, unused, .. } = sort(ticket);
    let has_extras = to_check(ticket) && !extras.is_empty();
    if !has_extras && unused.is_empty() {
        return None;
    }
    let mut rest = col().w_full().px(EDGE).pb(EDGE).gap(4.0);
    if has_extras {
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
    Some(rest)
}

/// The place as it is after the edit, once the mapper is done with it.
fn recorded(s: &State, t: &Theme, ticket: &Ticket) -> El {
    // Nothing is sent of a skipped photo, and its place may be unknown.
    let is_edit = ticket.place.is_some() && ticket.state != TicketState::Skipped;
    let heading = match ticket.state {
        TicketState::Ready if ticket.problem.is_some() => "Not sent yet",
        TicketState::Ready => "Sending to OpenStreetMap…",
        TicketState::Sent if ticket.is_example => "Example, not published",
        TicketState::Sent => "Sent to OpenStreetMap",
        _ => "Skipped",
    };
    let heading = text(heading)
        .font(t.font(NAME))
        .color(t.text)
        .w_full()
        .wrap();
    let mut top = col().w_full().px(EDGE).gap(10.0).child(heading);
    top = top.children(problem(t, ticket));
    let mut list = summary::rows();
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
        list = list.children(shown.map(|each| summary::detail(t, each)));
    } else {
        let all = steps(ticket, &s.draft(&ticket.id));
        let known = all.iter().filter(|step| step.progress != Progress::Later);
        list = list.px(EDGE).children(known.map(|step| record(t, step)));
    }
    col()
        .gap(10.0)
        .child(top)
        .child(list)
        .children(rest(s, t, ticket))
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
        .checked(chosen)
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
        .child(small(t, extra.title.clone()))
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
    let (is, label, to) = if added {
        (Tick::Accepted, "Take back", Decision::Rejected)
    } else {
        (Tick::Optional, "Add", Decision::Accepted)
    };
    let label = format!("{label}: {}", extra.title);
    let add = tick(t, &format!("add-{n}"), &label, is)
        .on_press(move |s: &mut State| s.decide(&id, &keys, to, None))
        // In one column with those of the list.
        .mr(2.0 - EDGE);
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
pub(super) fn share(button: El) -> El {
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
    can_remove(ticket).then(|| dots(t, "photo-menu", Menu::Photo))
}

/// The menu of the photo, below its button.
pub(crate) fn more(s: &State, ui: &Ui, ticket: &Ticket) -> Vec<El> {
    if s.menu != Some(Menu::Photo) {
        return Vec::new();
    }
    let t = &ui.theme;
    let (id, skipped, removed) = (ticket.id.clone(), ticket.id.clone(), ticket.id.clone());
    let mut items = Vec::new();
    if ticket.photos.is_empty() {
        let discard = menu_item(t, "discard", "Discard edits", t.danger_text);
        items.push(discard.on_press(move |s: &mut State, tx: &mut Tx| s.remove(&removed, tx)));
        return menu(ui, items);
    }
    // What is on the map needs no advice any more, and nobody can find the example there.
    if ticket.state != TicketState::Sent && !ticket.is_example {
        let ask = menu_item(t, "ask-chatgpt", "Ask in ChatGPT", t.text);
        items.push(ask.on_press(move |s: &mut State, tx: &mut Tx| s.ask_chatgpt(&id, tx)));
    }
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
        Some(Confirm::Publish(id)) if *id == ticket.id => publishing(s, ticket),
        Some(Confirm::Example(id)) if *id == ticket.id => example(s),
        Some(Confirm::Remove(id)) if *id == ticket.id && ticket.photos.is_empty() => Confirmation {
            title: "Discard edits?",
            words: "Your changes to this place will be lost. The place stays on OpenStreetMap.".into(),
            confirm: "Discard edits",
            cancel: "Keep editing",
            effect: Effect::Destroy,
        },
        Some(Confirm::Remove(id)) if *id == ticket.id => Confirmation {
            title: "Remove this photo?",
            words: if ticket.state == TicketState::Sent && !ticket.is_example {
                "It is deleted from Pinhole. What you published stays on OpenStreetMap. This cannot be undone."
            } else {
                "It is deleted from Pinhole, with everything you decided about it. This cannot be undone."
            }
            .to_owned(),
            confirm: "Remove this photo",
            cancel: "Keep it",
            effect: Effect::Destroy,
        },
        Some(Confirm::SignIn(id)) if *id == ticket.id && s.can_remove_place(id) => Confirmation {
            title: "Sign in to remove this place",
            words: "It is taken off OpenStreetMap under your name, so you need your account there. Then you are back \
                    here."
                .to_owned(),
            confirm: "Sign in with OpenStreetMap",
            cancel: "Not now",
            effect: Effect::Plain,
        },
        Some(Confirm::SignIn(id)) if *id == ticket.id => Confirmation {
            title: "Sign in to publish",
            words: format!(
                "What you publish is on OpenStreetMap under your name, so you need your account there. Then you are back {}.",
                if ticket.photos.is_empty() { "here" } else { "at this photo" }
            ),
            confirm: "Sign in with OpenStreetMap",
            cancel: "Not now",
            effect: Effect::Plain,
        },
        Some(Confirm::Reader(id)) if *id == ticket.id => return super::ai::reader(ui, id),
        Some(Confirm::Paused(id)) if *id == ticket.id => return super::ai::why_paused(s, ui, id),
        _ => return super::anywhere(s, ui),
    };
    let ask = s.ask.as_ref();
    ask.map_or_else(Vec::new, |ask| super::ask(ui, ask, asked))
}

/// Explains what would be published, at the end of the example.
fn example(s: &State) -> Confirmation<'static> {
    let how = if s.is_signed_in {
        "With your own photos,"
    } else {
        "With your own photos, you sign in with OpenStreetMap here. Then"
    };
    Confirmation {
        title: "This one stays off the map",
        words: format!(
            "The café is made up, so there is nothing to publish. {how} what you accepted goes on the map for \
             everyone, as a changeset under your name."
        ),
        confirm: "OK",
        cancel: "Keep looking",
        effect: Effect::Plain,
    }
}

/// Explains what publishing means.
fn publishing(s: &State, ticket: &Ticket) -> Confirmation<'static> {
    let name = match &s.me {
        Me::In(name) => format!(", {name}"),
        _ => String::new(),
    };
    if s.can_remove_place(&ticket.id) {
        return Confirmation {
            title: "Remove it from OpenStreetMap?",
            words: format!(
                "It goes away for everyone, as a changeset under your OpenStreetMap name{name}."
            ),
            confirm: "Remove",
            cancel: "Not now",
            effect: Effect::Destroy,
        };
    }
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
    col().key("footer").w_full().pb(BELOW - 8.0)
}

/// What to do next. Nothing, as long as an edit is on its way.
fn last(s: &State, t: &Theme, ticket: &Ticket) -> Option<El> {
    let id = ticket.id.clone();
    let main = if !to_check(ticket) {
        finished(s, t, ticket)?
    } else {
        let draft = s.draft(&id);
        let open = open_steps(ticket, &draft);
        if draft.sent.is_some() || ticket.photos.is_empty() && s.is_saving(&id) {
            disabled(button(t, "saving", "Saving…"))
        } else if ticket.photos.is_empty() && !crate::review::can_send_map_edit(ticket) && open == 0
        {
            disabled(send_button(t, "done", "Publish"))
        } else if open > 0 {
            let why = format!("{open} left to accept");
            locked_send_button(t, "locked", "Publish", &why)
                .on_press(move |s: &mut State, tx: &mut Tx| s.show_open(&id, tx))
        } else {
            send_button(t, "done", "Publish")
                .on_press(move |s: &mut State, tx: &mut Tx| s.publish(&id, tx))
        }
    };
    Some(main)
}

/// Whether a place was just chosen and nothing can be compared with it yet. The button on the map was at
/// the bottom of the page, so the next one stays there and does not move into the block.
fn keeps_button(s: &State, ticket: &Ticket) -> bool {
    let is_place = matches!(s.draft(&ticket.id).sent, Some(Sent::Place(..)));
    to_check(ticket) && is_place
}

/// The button below the block, if it is not at its end.
pub(crate) fn below_block(s: &State, ui: &Ui, ticket: &Ticket) -> Option<El> {
    let main = last(s, &ui.theme, ticket).filter(|_| keeps_button(s, ticket))?;
    let area = col().key("footer").w_full().px(MARGIN).pb(BELOW);
    Some(area.child(last_row(main)))
}

/// The buttons of the open step. The main one is always in the same place, and the others are above
/// it.
pub(crate) fn footer(s: &State, ui: &Ui, ticket: &Ticket, step: &Step) -> El {
    let t = &ui.theme;
    let below = if ui.keyboard > 0.0 {
        ABOVE_KEYBOARD
    } else {
        BELOW
    };
    let area = col().key("footer").w_full().px(MARGIN).pb(below).gap(8.0);
    let id = ticket.id.clone();
    let draft = s.draft(&ticket.id);
    if draft.sent.is_some() {
        let main = disabled(button(t, "saving", "Saving…"));
        return area.child(last_row(main));
    }
    if !s.editing.is_empty() {
        let save = move |s: &mut State, tx: &mut Tx| s.save_edits(&id, tx);
        let main = button(t, "save-edit", "Save").on_press(save);
        let cancel = |look: El| look.on_press(State::stop_editing);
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
            let mut main = button(t, &yes, "Accept");
            // A value that is too long has to be shortened first.
            main = if step.can_accept() {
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
    // The usual colour of such a button is that of the card.
    let quiet = |key, words| filled(t, key, words, t.bg, t.text);
    if let Some(url) = ticket.map_url.clone() {
        let look = quiet("open-map", "See it on OpenStreetMap");
        return Some(look.on_press(move |s: &mut State, tx: &mut Tx| {
            if tx.open_url(&url).is_err() {
                s.notice = Some(format!("No browser could open {url}"));
            }
        }));
    }
    if ticket.state == TicketState::Ready {
        // Only the mapper can change that.
        return match ticket.problem.as_deref() {
            Some(words::NOT_CONNECTED) => {
                let id = ticket.id.clone();
                let sign_in = quiet("sign-in-to-send", "Sign in with OpenStreetMap");
                Some(sign_in.on_press(move |s: &mut State| s.sign_in(Some(id.clone()))))
            }
            // Whoever published it may never come back.
            Some(problem) if words::is_other_account(problem) => {
                let id = ticket.id.clone();
                let words = if s.is_saving(&id) {
                    "Saving…"
                } else {
                    "Take it back"
                };
                let look = quiet("take-back", words);
                Some(look.on_press(move |s: &mut State| s.take_back(&id)))
            }
            Some(words::BLOCKED) => {
                let look = quiet("why-blocked", "Open OpenStreetMap");
                Some(look.on_press(|s: &mut State, tx: &mut Tx| s.browse(super::WEBSITE, tx)))
            }
            _ => None,
        };
    }
    if ticket.state != TicketState::Skipped {
        return None;
    }
    let words = "Check it after all";
    let id = ticket.id.clone();
    let words = if s.is_saving(&id) { "Saving…" } else { words };
    Some(quiet("reopen", words).on_press(move |s: &mut State| s.reopen(&id)))
}
