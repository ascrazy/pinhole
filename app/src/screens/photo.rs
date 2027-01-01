//! One photo, and below it what the ticket needs: what was read so far, or the steps to check.
//!
//! Each number on the photo is where its fact was found.

use pinhole_core::data::{Area, ReadingState, Ticket, TicketState, Turn};
use pinhole_design::{
    BODY, BUTTON_HEIGHT, CARD_RADIUS, COMPACT_HEIGHT, HoursLook, INPUT, LABEL, LARGE, NAME,
    ROW_RADIUS, SMALL, STEP, Style, TOOL, TextSize, Theme, alert_height, button, centered, empty,
    hours,
    icons::{CHATGPT, CLOCK, EXPAND, LOGO, NO_PICTURE},
    map_tool, quiet_button, soft, warning,
};
use rune::{
    BackGestureEvent, Color, Drag, El, GesturePhase, MagnifyEvent, ScrollSpec, Spring, SpringPair,
    Transition, Tx, col, el, icon, row, text,
};
use rune_kit::Spinner;

use super::{back, check, countdown, map::EDGE, messages, problem, waiting};
use crate::{
    ai::Ai,
    app::{Look, Page, STILL, State, Ui},
    facts::{self, Row, Value, as_they_are},
    review::{Step, steps, title, to_check},
    sign::Sign,
    viewer::{Focus, Placement, around},
    worker::Command,
};

/// Height of what the photo says about the AI if nobody can tap it, and the size of the mark in it.
const NOTE: f32 = 22.0;
const NOTE_MARK: f32 = 12.0;
/// Height of the photo, as a share of the window's width.
const SMALLER: f32 = 0.56;
/// The same above the keyboard.
const LOW: f32 = 0.3;
/// Size of a number. It stays as it is with large text, because it covers the photo.
const PIN: f32 = 24.0;
/// The least height of a photo, as a share of the window's width. Below that, it shows nothing.
const LEAST: f32 = 0.2;
/// Where something beside the button on the photo begins.
const BESIDE: f32 = EDGE + TOOL + 8.0;
/// The height of the place of a photo that is not on this phone, as a share of the window's width.
const EMPTY: f32 = 0.3;
/// Between the parts of the page.
const GAP: f32 = check::PAGE_GAP;
/// Height of the row with the way back. The largest text still fits.
const TOP: f32 = 52.0;
/// Between the edge of the card and its words.
const INSIDE: f32 = 16.0;
const NOT_HERE: &str = "This photo is not on this phone.";
pub fn screen(s: &State, ui: &Ui, walk_id: &str, ticket_id: &str) -> El {
    let page = el().w_full().h_full();
    // While it slides away, nothing on it changes or can be tapped.
    if let Some(ticket) = s.leaving(ticket_id) {
        let finished = usize::from(to_check(ticket));
        return page
            .inert()
            .child(content(s, ui, Some(ticket), finished, None));
    }
    let ticket = s.ticket(walk_id, ticket_id);
    // Android's own way back leaves an open tag first, too.
    let is_on_top = matches!(s.pages.top(), Page::Photo { .. });
    let page = if is_on_top && ticket.is_some_and(|ticket| s.is_inside(ticket)) {
        page.on_back_gesture(|s: &mut State, event, tx: &mut Tx| {
            if matches!(event, BackGestureEvent::Committed) {
                s.go_on(tx);
            }
            true
        })
    } else {
        page
    };
    let sending = countdown(s, ui, "photo").filter(|_| ui.keyboard == 0.0);
    let notices = el()
        .pin(Some(24.0), Some(ui.top + 62.0), Some(24.0), None)
        .child(messages(s, ui, "photo", true));
    page.child(content(s, ui, ticket, 0, sending))
        .child(notices)
        .children(ticket.and_then(|ticket| check::toast(s, ui, ticket)))
        .children(ticket.map_or_else(Vec::new, |ticket| check::more(s, ui, ticket)))
        .children(ticket.map_or_else(Vec::new, |ticket| check::question(s, ui, ticket)))
}

/// How the parts of the page share its height while a photo is checked. This only depends on the
/// phone, on its text size and on why the photo is back, so that no step moves anything.
struct Shares {
    /// Height of the photo. Without one, the keyboard leaves no room for it.
    photo: Option<f32>,
    /// The most that the notice about the photo gets. It scrolls if it is longer.
    notice: f32,
}

impl Shares {
    /// With large text, the photo leaves some of its height to the card.
    fn new(ui: &Ui, problem: Option<&str>) -> Self {
        let size = ui.theme.size;
        let usual = SMALLER * ui.width;
        if !size.is_large() {
            return Self {
                photo: Some(usual),
                notice: f32::INFINITY,
            };
        }
        let notice = problem.map_or(0.0, |problem| {
            alert_height(&ui.theme, problem, ui.width - 32.0) + GAP
        });
        let height = ui.height - ui.top - ui.bottom;
        let left = |size: TextSize| {
            let place = check::place_height(size);
            let buttons = size.high(COMPACT_HEIGHT, BODY) + size.high(BUTTON_HEIGHT, NAME) + GAP;
            height - TOP - place - buttons - check::BELOW - usual - 4.0 * GAP
        };
        // Its heading and three lines of the largest words, or what normal text gets on this phone.
        let wanted =
            |size: TextSize| 2.0 * INSIDE + size.line(STEP) + 10.0 + 3.0 * size.line(LARGE);
        let normal = TextSize::NORMAL;
        let card = wanted(normal).min(left(normal)) + wanted(size) - wanted(normal);
        let missing = (card + notice - left(size)).max(0.0);
        let least = if problem.is_some() { LEAST } else { LOW };
        let photo = (usual - missing).max(least * ui.width);
        let rest = left(size) + usual - photo;
        Self {
            photo: Some(photo),
            // The heading and a line of the card stay visible, and so does a line of the notice.
            notice: (rest - GAP - 2.0 * INSIDE - size.line(STEP) - 10.0 - size.line(LARGE))
                .max(size.line(BODY) + 20.0),
        }
    }

    /// The same above the keyboard, which leaves little room. What is being written needs it most.
    fn above_keyboard(ui: &Ui) -> Self {
        let size = ui.theme.size;
        let usual = LOW * ui.width;
        let photo = if size.is_large() {
            let height = ui.height - ui.top - ui.keyboard;
            let buttons = size.high(BUTTON_HEIGHT, NAME) + check::ABOVE_KEYBOARD;
            let field = size.line(INPUT).max(28.0) + 20.0;
            let card = 2.0 * INSIDE + size.line(STEP) + 10.0 + field;
            let left = height - TOP - buttons - card - 3.0 * GAP;
            (left >= LEAST * ui.width).then_some(left.min(usual))
        } else {
            Some(usual)
        };
        Self { photo, notice: 0.0 }
    }
}

/// `finished` is how many photos the mapper finished since the page was open.
fn content(
    s: &State,
    ui: &Ui,
    ticket: Option<&Ticket>,
    finished: usize,
    sending: Option<El>,
) -> El {
    let t = &ui.theme;
    let left = s.left_to_check() + finished;
    let from_map = ticket.is_some_and(|ticket| ticket.photos.is_empty());
    let top = row().w_full().items_center().justify_between().child(
        match ticket.filter(|ticket| s.is_inside(ticket)) {
            // Out of a tag or the map, and not out of the photo.
            Some(ticket) => pinhole_design::back(t, "step-back", &title(ticket))
                .on_press(|s: &mut State, tx: &mut Tx| s.go_on(tx)),
            None if from_map => back(t, "photo", "Map"),
            None if s.is_from_edit() => back(t, "photo", "Changeset"),
            None => back(t, "photo", s.tab.title()),
        },
    );
    let menu = ticket.and_then(|ticket| check::menu_button(t, ticket));
    let mut right = row()
        .items_center()
        .gap(4.0)
        .pr(if menu.is_some() { 8.0 } else { 16.0 });
    if let Some(status) = sending {
        right = right.child(status);
    } else if !from_map && left > 0 && !s.is_from_edit() {
        right = right.child(
            text(format!("{left} to check"))
                .key("photo-remaining")
                .font(t.font(SMALL))
                .color(t.text_secondary)
                .pt(8.0),
        );
    }
    let top = top.child(right.children(menu));
    let page = col().w_full().h_full().gap(GAP).child(top);
    let empty_height = |height: f32| height.min(EMPTY * ui.width);
    let Some(ticket) = ticket else {
        return page.child(empty(t, None, "This photo is not on this phone."));
    };
    let rows = facts::rows(&ticket.facts);
    let photo = |pins: Vec<Pin>, area, height| {
        let has_picture = ticket.photos.first().is_some_and(|it| s.has_picture(it));
        let photo = if has_picture {
            viewer(s, ui, ticket, &rows.about, pins, area, height)
        } else {
            missing(&ui.theme, ticket, empty_height(height))
        };
        col().w_full().px(16.0).child(photo)
    };
    if ticket.state == TicketState::Working {
        let pins = rows.about.iter().enumerate().filter_map(|(n, row)| {
            Some(Pin {
                area: row.area?,
                words: row.number?.to_string(),
                chosen: s.look == Look::Fact(n),
            })
        });
        let facts = col()
            .key(format!("facts-{}", ticket.id))
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(below(s, ui, ticket, &rows));
        // As high as while it is checked, so that nothing moves once it is read.
        let height = Shares::new(ui, None).photo;
        return page
            .children(height.map(|height| photo(pins.collect(), None, height)))
            .child(facts);
    }
    let now = s.current_step(ticket);
    let now = now.as_ref();
    let pins = steps(ticket, &s.draft(&ticket.id));
    let pins = pins.iter().filter_map(|step| pin(step, now)).collect();
    let area = now.and_then(|step| step.area);
    let words = ticket.problem.as_deref().filter(|_| to_check(ticket));
    // Why it is back. It stays there for all steps, so that nothing moves.
    let shown = problem(&ui.theme, ticket).filter(|_| words.is_some());
    let shown = shown.map(|words| words.key("problem"));
    if from_map {
        return match now {
            None => page
                .child(check::block(s, ui, ticket, shown))
                .children(check::below_block(s, ui, ticket)),
            Some(step) => page.child(check::card(s, ui, ticket, step)).children(
                (ui.keyboard == 0.0 || !s.editing.is_empty())
                    .then(|| check::footer(s, ui, ticket, step)),
            ),
        };
    }
    let Some(step) = now else {
        let shares = Shares::new(ui, words);
        return page
            .children(shares.photo.map(|height| photo(pins, area, height)))
            .child(check::block(s, ui, ticket, shown))
            .children(check::below_block(s, ui, ticket));
    };
    let card = check::card(s, ui, ticket, step);
    if ui.keyboard == 0.0 {
        let shares = Shares::new(ui, words);
        return page
            .children(shares.photo.map(|height| photo(pins, area, height)))
            .children(shown.map(|words| {
                let place = el().key("problem-row").w_full().px(16.0);
                if !ui.theme.size.is_large() {
                    return place.child(words);
                }
                place.child(
                    col()
                        .key("problem-area")
                        .w_full()
                        .max_h(shares.notice)
                        .scroll(ScrollSpec::default())
                        .child(words),
                )
            }))
            .child(card)
            .child(check::footer(s, ui, ticket, step));
    }
    // The keyboard leaves little room. What is being corrected stays visible, though.
    if s.editing.is_empty() {
        return page.child(card);
    }
    let shares = Shares::above_keyboard(ui);
    page.children(shares.photo.map(|height| photo(pins, area, height)))
        .child(card)
        .child(check::footer(s, ui, ticket, step))
}

/// Whether only the small copy of the photo is there. That can be with those from an older version of the app.
fn is_blurred(s: &State, ticket: &Ticket) -> bool {
    let photo = ticket.photos.first();
    photo.is_some_and(|photo| s.has_picture(photo) && !s.has_sharp(&photo.sha256))
}

/// In the place of a photo that this phone does not have. It says whose sign it was, because that is needed to
/// find the place.
fn missing(t: &Theme, ticket: &Ticket, height: f32) -> El {
    let name = facts::name(&ticket.facts);
    col()
        .key("no-picture")
        .w_full()
        .min_h(height)
        .px(INSIDE)
        .py(10.0)
        .gap(6.0)
        .center()
        .radius(CARD_RADIUS)
        .fill(t.control_track)
        .child(no_picture(t, 34.0))
        .children(
            name.map(|name| centered(t, format!("The sign says “{name}”"), NAME).color(t.text)),
        )
        .child(centered(t, NOT_HERE, BODY))
}

/// The sign for a photo that this phone does not have.
pub fn no_picture(t: &Theme, size: f32) -> El {
    icon(&NO_PICTURE, size).color(t.text_secondary)
}

/// A mark on the photo.
struct Pin {
    area: Area,
    words: String,
    chosen: bool,
}

/// What is recorded has a tick instead of its number.
fn pin(step: &Step, now: Option<&Step>) -> Option<Pin> {
    let number = step.number?;
    Some(Pin {
        area: step.area?,
        words: if step.is_recorded() {
            "✓".into()
        } else {
            number.to_string()
        },
        chosen: now.is_some_and(|now| now.number == Some(number)),
    })
}

/// The photo, moved so that `area` fills the frame. Without one, all pins are visible. The mapper can
/// move it elsewhere with their fingers.
fn viewer(
    s: &State,
    ui: &Ui,
    ticket: &Ticket,
    rows: &[Row],
    pins: Vec<Pin>,
    area: Option<Area>,
    height: f32,
) -> El {
    let size = (ui.width - 32.0, height);
    let frame = el()
        .key("viewer")
        .w_full()
        .h(size.1)
        .radius(CARD_RADIUS)
        .clip_rounded(CARD_RADIUS)
        .fill(Color::BLACK);
    let Some(photo) = ticket.photos.first() else {
        return frame;
    };
    let chosen = match s.look {
        Look::Fact(n) => rows.get(n).and_then(|row| row.area),
        _ => area,
    };
    let part = match s.look {
        Look::Whole => None,
        _ => chosen.or_else(|| around(pins.iter().map(|pin| pin.area))),
    };
    let shape = photo.width as f32 / photo.height as f32;
    let shown = Focus::on(size, shape, part);
    let Placement { x, y, w, h } = s.by_hand.unwrap_or(shown).place(size, shape);
    let whole = el().key("viewer-photo").absolute(x, y).size(w, h);
    let mut whole = copies(s, &photo.sha256, whole);
    if let Some(area) = chosen {
        let (left, top) = (area.x as f32, area.y as f32);
        let (right, bottom) = (1.0 - left - area.w as f32, 1.0 - top - area.h as f32);
        whole = whole.child(
            el().key("viewer-frame")
                .pin_frac(Some(left), Some(top), Some(right), Some(bottom))
                .radius(4.0)
                .border(2.0, Color::WHITE),
        );
    }
    for (n, pin) in pins.iter().enumerate() {
        let (left, top) = (pin.area.x as f32, pin.area.y as f32);
        // Beside the text and not on it, as long as there is room on the photo.
        let beside = (left * w - PIN - 4.0).max(2.0);
        let middle = (top + pin.area.h as f32 / 2.0) * h - PIN / 2.0;
        whole = whole.child(
            el().key(format!("pin-{n}"))
                .absolute(beside, middle.clamp(2.0, (h - PIN - 2.0).max(2.0)))
                .child(mark(&pin.words, pin.chosen)),
        );
    }
    // With large text, the line about the connection needs the room.
    let has_room = !ui.theme.size.is_large() || s.offline.is_none();
    let has_hint = is_blurred(s, ticket) && has_room;
    let hint = has_hint.then(|| {
        let words = text("Only a small copy is on this phone.");
        el().key("small-copy")
            // Beside the button. The line about the connection covers the upper end of the photo.
            .pin(Some(BESIDE), None, None, Some(EDGE))
            .max_w(size.0 - BESIDE - EDGE)
            .px(10.0)
            .py(5.0)
            .radius(12.0)
            .fill(Color::BLACK.alpha(0.7))
            .child(
                words
                    .font(ui.theme.font(SMALL))
                    .color(Color::WHITE)
                    .shrink()
                    .wrap(),
            )
    });
    frame
        .label("Photo")
        .child(whole)
        .children(hint)
        .children(read_sign(s, ui, ticket))
        .click_slop(STILL)
        .on_press(State::tap_photo)
        .on_drag(move |s: &mut State, drag: &mut Drag, tx: &mut Tx| {
            s.drag_photo((size, shape), shown, drag, tx);
        })
        .on_magnify(move |s: &mut State, pinch: MagnifyEvent, _: &mut Tx| {
            let is_over = pinch.phase == GesturePhase::Ended;
            let at = (!is_over).then_some((pinch.x, pinch.y));
            s.pinch_photo((size, shape), shown, at, pinch.delta);
            true
        })
        .child(expand(&ui.theme, &photo.sha256))
}

/// What the photo says about the AI. It is on the photo, so it is in nobody's way. Only what can be tapped is as large
/// as a button, and it grows and shrinks between the two.
fn read_sign(s: &State, ui: &Ui, ticket: &Ticket) -> Option<El> {
    if ui.keyboard > 0.0 {
        return None;
    }
    let sign = s.sign(ticket)?;
    // The hint about the small copy needs the room.
    if matches!(sign, Sign::ReadBy(_) | Sign::Example) && is_blurred(s, ticket) {
        return None;
    }
    let t = &ui.theme;
    let is_button = sign.is_button();
    let (height, side, style) = if is_button {
        (t.size.high(TOOL, SMALL), 14.0, SMALL)
    } else {
        (t.size.high(NOTE, LABEL), 8.0, LABEL)
    };
    let (back, front) = if is_button {
        (t.card, t.text)
    } else {
        // As quiet as the hint about the small copy, on any photo.
        (Color::BLACK.alpha(0.7), Color::WHITE)
    };
    let mark = match &sign {
        Sign::Offer | Sign::Failed | Sign::Paused(_) | Sign::Example => None,
        Sign::Activating | Sign::Reading | Sign::FindingPlace => {
            let spinner = Spinner::new().size(NOTE_MARK).color(front);
            Some(spinner.build(&ui.kit))
        }
        Sign::NoConnection | Sign::InLine | Sign::Next => {
            Some(icon(&CLOCK, NOTE_MARK).color(front))
        }
        Sign::ReadBy(Ai::Pinhole) => Some(icon(&LOGO, NOTE_MARK)),
        Sign::ReadBy(Ai::ChatGpt) => Some(icon(&CHATGPT, NOTE_MARK).color(front)),
    };
    let words = sign.words();
    // New words are another element. The old ones are gone at once, or they would not fit while it shrinks.
    let fade = SpringPair::new(Spring::new(0.25, 0.0), Spring::NONE);
    let inside = row()
        .key(format!("read-sign-{words}"))
        .items_center()
        .gap(5.0)
        .transition(Transition::opacity().springs(fade))
        .children(mark)
        .child(
            text(words.clone())
                .font(t.font(style))
                .color(front)
                .shrink()
                .wrap(),
        );
    let place = el()
        .key("read-sign")
        .label(words)
        .pin(None, None, Some(EDGE), Some(EDGE))
        .min_h(height)
        .max_w(ui.width - 32.0 - BESIDE - EDGE)
        .px(side)
        .py(if is_button { 4.0 } else { 2.0 })
        .center()
        .radius(height / 2.0)
        .clip_rounded(height / 2.0)
        .fill(back)
        .child(inside);
    if !is_button {
        return Some(place);
    }
    let id = ticket.id.clone();
    let press = move |s: &mut State, tx: &mut Tx| s.read_sign(&id, tx);
    Some(place.press_scale(0.97).on_press(press))
}

/// The button at the bottom left of a photo that shows it on the whole screen, as on the map.
fn expand(t: &Theme, sha256: &str) -> El {
    let sha256 = sha256.to_owned();
    map_tool(t, "full-photo", "Full photo", &EXPAND, false)
        .pin(Some(EDGE), None, None, Some(EDGE))
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_picture(sha256.clone(), tx))
}

/// Fills `frame` with a photo. The small copy is there at once, and the large one covers it a moment
/// later.
pub fn copies(s: &State, sha256: &str, mut frame: El) -> El {
    if let Some(image) = s.thumbnails.get(sha256) {
        frame = frame.pixels(image.pixels());
    }
    let large = s.large.iter().find(|(known, _)| known == sha256);
    if let Some((_, image)) = large.filter(|(_, image)| image.size().is_some()) {
        let cover = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
        frame = frame.child(cover.pixels(image.pixels()));
    }
    frame
}

fn mark(words: &str, chosen: bool) -> El {
    let (back, front) = if chosen {
        (Color::BLACK, Color::WHITE)
    } else {
        (Color::WHITE, Color::BLACK)
    };
    el().size(PIN, PIN)
        .radius(PIN / 2.0)
        .center()
        .fill(back)
        .border(1.5, front)
        .child(
            text(words.to_owned())
                .font(Style::new(13.0, 700.0).fixed())
                .color(front),
        )
}

fn below(s: &State, ui: &Ui, ticket: &Ticket, rows: &facts::Rows) -> El {
    let t = &ui.theme;
    let list = col().w_full().px(16.0).pb(24.0).gap(8.0);
    if ticket.stuck {
        let (id, removed) = (ticket.id.clone(), ticket.id.clone());
        // Only photos from before the app refused these. Another try would end in the same way.
        let is_lost = ticket.location.is_none();
        let what = match ticket.reading {
            _ if is_lost => "This photo can't be used",
            ReadingState::Done => "The place could not be looked up",
            _ => "This photo could not be read",
        };
        // This phone cannot read what it does not have.
        let can_retry = !is_lost && (ticket.reading == ReadingState::Done || s.can_read(ticket));
        return list
            .child(text(what).font(t.font(NAME)).color(t.text).w_full().wrap())
            .children(problem(t, ticket))
            .children(can_retry.then(|| {
                button(t, "retry", "Try again")
                    .on_press(move |s: &mut State| s.send(Command::Read(id.clone())))
            }))
            .child(
                quiet_button(t, "remove", "Remove this photo", t.danger_text).on_press(
                    move |s: &mut State, tx: &mut Tx| {
                        s.remove(&removed, tx);
                    },
                ),
            );
    }
    if s.is_elsewhere(ticket) {
        let id = ticket.id.clone();
        let words = "The photo itself is not on this phone. Add it again from your gallery, or remove this one.";
        return list
            .child(
                text("This photo is not read yet")
                    .font(t.font(NAME))
                    .color(t.text)
                    .w_full()
                    .wrap(),
            )
            .child(soft(t, words))
            .child(
                quiet_button(t, "remove", "Remove this photo", t.danger_text)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.remove(&id, tx)),
            );
    }
    let waiting = |doing| {
        let later = "What comes next appears here once there is a connection.";
        waiting(s, ui, doing, later)
    };
    match ticket.reading {
        ReadingState::Waiting | ReadingState::Reading | ReadingState::Failed => {
            let why = ticket.reading == ReadingState::Waiting;
            let doing = match ticket.turn {
                Turn::Next if ticket.reading == ReadingState::Waiting => {
                    "This photo is next in line…"
                }
                Turn::InLine if ticket.reading == ReadingState::Waiting => "This photo is in line…",
                _ => "Reading this photo…",
            };
            list.child(waiting(doing))
                .children(problem(t, ticket).filter(|_| why))
        }
        ReadingState::Done => {
            let mut list = list.child(waiting("Looking for this place on the map…"));
            for (n, row) in rows.about.iter().enumerate() {
                list = list.child(fact(s, ui, n, row));
            }
            if rows.about.is_empty() {
                list = list.child(soft(t, "Nothing about a business was found."));
            }
            if !rows.unused.is_empty() {
                list = list.child(
                    text("Not used")
                        .font(t.font(SMALL))
                        .color(t.text_secondary)
                        .pt(10.0),
                );
                for row in &rows.unused {
                    let Value::Text(words) = &row.value else {
                        continue;
                    };
                    list = list.child(soft(t, format!("{}: {words}", row.label)));
                }
            }
            list
        }
    }
}

fn fact(s: &State, ui: &Ui, n: usize, fact: &Row) -> El {
    let t = &ui.theme;
    let chosen = s.look == Look::Fact(n);
    let mut heading = row()
        .w_full()
        .justify_between()
        .child(text(fact.label).font(t.font(SMALL)).color(t.text_secondary));
    if !fact.certain {
        heading = heading.child(
            row()
                .gap(4.0)
                .items_center()
                .child(warning(t, 13.0))
                .child(text("not sure").font(t.font(SMALL)).color(t.text)),
        );
    }
    let mut words = col().grow(1.0).min_w(0.0).gap(2.0).child(heading);
    match &fact.value {
        Value::Text(value) => {
            words = words.child(
                text(value.clone())
                    .font(t.font(NAME))
                    .color(t.text)
                    .w_full()
                    .wrap(),
            );
        }
        Value::Hours(lines) => {
            words = words.child(hours(t, HoursLook::Usual, &as_they_are(lines)));
        }
    }
    let mark = match fact.number {
        Some(number) => mark(&number.to_string(), chosen),
        None => el().size(PIN, PIN),
    };
    let card = row()
        .key(format!("fact-{n}"))
        .w_full()
        .padding(12.0)
        .gap(12.0)
        .items_start()
        .radius(ROW_RADIUS)
        .fill(t.card)
        .child(mark)
        .child(words);
    if fact.area.is_none() {
        return card;
    }
    card.checked(chosen)
        .press_scale(0.99)
        .on_press(move |s: &mut State| {
            s.look_at(if s.look == Look::Fact(n) {
                Look::Step
            } else {
                Look::Fact(n)
            });
        })
}
