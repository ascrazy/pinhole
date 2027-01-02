//! Home: the photos of all walks by day, in three lists. It opens with the inbox. The title is the
//! button that leads to the others.

use std::{f32::consts::PI, rc::Rc};

use pinhole_core::data::{Ticket, TicketState};
use pinhole_design::{
    BODY, HEADING, ICON_BUTTON, LABEL, MARGIN, NAME, SMALL, Style, TITLE, Theme, centered, filled,
    icon_button,
    icons::{CAMERA, CHATGPT, DOWN, LOGO, MAP_PIN, PLUS},
    link_row, menu_choice, small, title_menu,
};
use rune::{
    Color, El, FillRule, GrowthSpec, Icon, LineCap, ScrollSpec, Shape, SurfaceFit, Transition, Tx,
    Vec2, canvas_with, col, el, icon, row, text,
};
use rune_kit::Kit;

use super::{
    COPYRIGHT, anywhere, countdown, message_room, messages,
    new_photos::{self, Look, with_stage},
    photo::no_picture,
    selecting,
    settings::{opener, waiting_for_sign_in},
};
use crate::{
    ai::Ai,
    app::{Menu, Page, State, Ui, pick},
    batch::Stage,
    edits::today,
    home::{Line, Shot},
    labels::count,
    review::Tab,
};

/// Above the name of the list, and below it.
const ABOVE_HEADING: f32 = 16.0;
const BELOW_HEADING: f32 = 4.0;
/// Between what floats.
const GAP: f32 = 8.0;
/// Between photos.
const BETWEEN: f32 = 4.0;
/// The least width of a photo. A phone has three beside each other, and a tablet more.
const LEAST: f32 = 110.0;
const LEAST_COLUMNS: usize = 3;
/// How the state of a photo is drawn on it.
const LOOK: Look = Look {
    radius: 8.0,
    mark: 20.0,
    from_edge: 6.0,
    disc: 36.0,
};
/// The steps before the first photo. The last one is where the walk ends.
const STEPS_TITLE: &str = "How it works";
const STEPS: [(&Icon, &str); 3] = [
    (&CAMERA, "Photograph shop signs on a walk"),
    (&PLUS, "Add the photos with the + button"),
    (
        &MAP_PIN,
        "Check what changed, and publish it to OpenStreetMap",
    ),
];
/// Cambridge around the registered office of the OpenStreetMap Foundation, from OpenStreetMap: SVG paths of the
/// water, the wide streets and the narrow ones, a line each. `app/map/make.py` made it.
const MAP: &str = include_str!("../../map/cambridge.txt");
pub(crate) const MAP_SIZE: [f32; 2] = [1500.0, 3300.0];
/// Where the office is on it. The pin of the last step points there.
pub(crate) const OFFICE: [f32; 2] = [100.0, 1300.0];
/// How large the map is at least. A phone then shows about two kilometres.
const MAP_SCALE: f32 = 0.41;
/// How much of the map can be seen. It is only there for the mood.
const MAP_STRENGTH: f32 = 0.022;
/// How high the part is where it fades out.
const MAP_FADE: f32 = 160.0;
/// Where the pin ends, below the upper edge of its mark.
pub(crate) const PIN_TIP: f32 = 38.5;
/// Above the title of the steps, and below it.
const ABOVE_STEPS: f32 = 24.0;
/// The mark of a step, and the space beside and below it.
const STOP: f32 = 40.0;
const STOP_GAP: f32 = 14.0;
const BETWEEN_STEPS: f32 = 36.0;
/// The pin above "All checked".
const FINISHED_PIN: f32 = 64.0;
/// How much closer to the top the words of an empty list are than to what floats below them. The middle of what is
/// left then is a little above the middle of the page, where it looks centred.
const LIFT: f32 = 40.0;
/// The side of the photo on the button for the example.
const EXAMPLE: f32 = 56.0;
/// A dot between two steps, and from one to the next.
const DOT: f32 = 4.0;
const DOT_STEP: f32 = 9.0;
/// How many lines above and below a line get their photos together with it, so that they are there
/// before they are on the screen.
const ABOVE: usize = 4;
const BELOW: usize = 10;

pub fn screen(s: &State, ui: &Ui) -> El {
    let t = &ui.theme;
    let has_batch = s.has_batch();
    // Then only the bar for them floats, beside what cannot wait.
    let is_selecting = s.is_selecting();
    let panel = (has_batch && !is_selecting).then(|| {
        let stages = s.stages();
        let view = s.batch.view(&stages, s.copying());
        if s.is_batch_finished() && s.left_out.photos == 0 {
            new_photos::good_news(t, &view)
        } else {
            new_photos::panel(s, ui, &view, bars_width(ui))
        }
    });
    let is_on_top = *s.pages.top() == Page::Home;
    // The panel says it itself.
    let says_offline = has_batch && !s.is_batch_finished();
    let page = col()
        .w_full()
        .h_full()
        .gap(BELOW_HEADING)
        .child(
            col().w_full().pt(ABOVE_HEADING).px(MARGIN).child(
                row()
                    .w_full()
                    .h(t.size.high(44.0, HEADING))
                    .gap(8.0)
                    .items_center()
                    .justify_between()
                    .child(heading(s, t))
                    .child(opener(t)),
            ),
        )
        .children(
            waiting_for_sign_in(s, t).map(|words| col().w_full().px(MARGIN).py(4.0).child(words)),
        )
        .child(content(s, ui));
    let countdown = countdown(s, ui, "home");
    // Nothing is beside the button. What says what goes on takes its place, and messages are above it.
    let add = (!is_selecting && !has_batch && countdown.is_none()).then(|| {
        row().w_full().justify_end().child(
            icon_button(t, "add", &PLUS, "Add photos")
                .transition(Transition::scale_anchor(0.6, Vec2::new(0.5, 0.5)))
                .on_press(|_: &mut State, tx: &mut Tx| pick(tx)),
        )
    });
    let bars = col()
        .pin(Some(MARGIN), None, Some(MARGIN), Some(MARGIN))
        .gap(GAP)
        .children((!is_selecting).then(|| messages(s, ui, "home", !says_offline)))
        // Nobody could take "Publish" back later.
        .children(countdown)
        .children(panel)
        .children(is_selecting.then(|| selecting::bar(s, ui)))
        .children(add);
    let has_town = is_first_visit(s) || is_finished(s);
    el().w_full()
        .h_full()
        .children(has_town.then(|| town(ui)))
        .child(page)
        .children(has_town.then(|| credit(t)))
        .child(bars)
        .children(lists(s, ui))
        // Another page on top of this one asks itself.
        .children(is_on_top.then(|| anywhere(s, ui)).into_iter().flatten())
}

/// Width of what floats.
fn bars_width(ui: &Ui) -> f32 {
    ui.width - 2.0 * MARGIN
}

/// The end of every list, so that nothing that floats covers a photo for good.
fn room(s: &State, ui: &Ui) -> f32 {
    let panel = if s.has_batch() {
        new_photos::panel_room(s, ui, bars_width(ui))
    } else {
        0.0
    };
    // The bar for selected photos counts all the time, so that nothing moves when the first one is selected.
    let lowest = panel
        .max(ICON_BUTTON + GAP)
        .max(selecting::height(ui) + GAP);
    MARGIN + lowest + message_room(ui)
}

/// The name of the open list, which leads to the others.
fn heading(s: &State, t: &Theme) -> El {
    let number = s.number_in(s.tab);
    // Nobody should miss it, whichever list is open.
    let has_unsent = s.has_unsent();
    let unsent = if has_unsent { ", not all sent" } else { "" };
    row()
        .key("lists")
        .label(format!(
            "{}, {number}{unsent}. Show another list",
            s.tab.title()
        ))
        .h_full()
        .shrink()
        .gap(7.0)
        .items_center()
        .press_scale(0.97)
        .child(
            text(s.tab.title())
                .font(t.font(HEADING))
                .color(t.text)
                .shrink()
                .truncate(),
        )
        .children((number > 0).then(|| {
            text(number.to_string())
                .font(t.font(BODY))
                .color(t.text_secondary)
                .pt(6.0)
        }))
        .child(
            el().pt(4.0)
                .child(icon(&DOWN, 16.0).color(t.text_secondary)),
        )
        .children(has_unsent.then(|| dot(t)))
        .on_press(|s: &mut State| s.menu = Some(Menu::Lists))
}

fn dot(t: &Theme) -> El {
    el().size(8.0, 8.0).radius(4.0).fill(t.waiting)
}

fn lists(s: &State, ui: &Ui) -> Vec<El> {
    if s.menu != Some(Menu::Lists) {
        return Vec::new();
    }
    let t = &ui.theme;
    let choices = Tab::ALL.into_iter().enumerate().map(|(n, tab)| {
        let dot = (tab == Tab::Done && s.has_unsent()).then_some(t.waiting);
        let key = format!("list-{n}");
        menu_choice(t, &key, tab.title(), s.number_in(tab), tab == s.tab, dot).on_press(
            move |s: &mut State| {
                s.menu = None;
                s.tab = tab;
                s.selected.clear();
            },
        )
    });
    let top = ui.top + 16.0 + t.size.high(44.0, HEADING) + 6.0;
    let close = |s: &mut State, _: &mut Tx| s.menu = None;
    title_menu(t, ui.width, top, "Lists", close, choices.collect())
}

fn content(s: &State, ui: &Ui) -> El {
    let t = &ui.theme;
    let inside = ui.width - 2.0 * MARGIN;
    let columns = ((inside + BETWEEN) / (LEAST + BETWEEN)) as usize;
    let columns = columns.max(LEAST_COLUMNS);
    let lines = s.lines(s.tab, columns, today());
    if lines.is_empty() {
        return nothing(s, ui);
    }
    let side = (inside - BETWEEN * (columns - 1) as f32) / columns as f32;
    grid(t, &ui.kit, s.tab, lines, columns, side, room(s, ui))
}

/// Only the lines around the screen are built, however many photos there are.
fn grid(
    t: &Theme,
    kit: &Kit,
    tab: Tab,
    lines: Vec<Line>,
    columns: usize,
    side: f32,
    room: f32,
) -> El {
    let (t, kit) = (*t, kit.clone());
    let lines = Rc::new(lines);
    let (keys, heights) = (Rc::clone(&lines), Rc::clone(&lines));
    let day_height = t.size.line(NAME) + 22.0;
    let count = lines.len();
    let line = move |s: &State, n: usize| match &lines[n] {
        Line::Day { name, photos, .. } => day(&t, name, *photos),
        Line::Shots { shots, .. } => {
            let all = Rc::clone(&lines);
            let mut line = row()
                .w_full()
                .pb(BETWEEN)
                .gap(BETWEEN)
                .equal_columns(columns);
            for shot in shots {
                line = line.child(square(s, &t, &kit, shot));
            }
            line.on_visible(move |s: &mut State, is_visible, _| {
                if is_visible {
                    s.want_thumbnails(around(&all, n));
                }
            })
        }
    };
    col()
        // Each list keeps its own place.
        .key(format!("photos-{}", tab.title()))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(
            col()
                .key("lines")
                .w_full()
                .px(MARGIN)
                .pb(room)
                .growth(GrowthSpec::default())
                .virtual_rows(
                    count,
                    side + BETWEEN,
                    move |_: &State, n| keys[n].key().to_owned().into(),
                    line,
                )
                .virtual_row_estimates(move |_: &State, n| match &heights[n] {
                    Line::Day { .. } => day_height,
                    Line::Shots { .. } => side + BETWEEN,
                }),
        )
}

/// The photos of a line and of those around it.
fn around(lines: &[Line], n: usize) -> Vec<String> {
    let near = lines
        .iter()
        .skip(n.saturating_sub(ABOVE))
        .take(ABOVE + 1 + BELOW);
    let shots = near.filter_map(|line| match line {
        Line::Shots { shots, .. } => Some(shots),
        _ => None,
    });
    shots.flatten().map(|shot| shot.sha256.clone()).collect()
}

fn day(t: &Theme, name: &str, photos: usize) -> El {
    row()
        .label(format!("{name}, {}", count(photos, "photo")))
        .w_full()
        .pt(14.0)
        .pb(8.0)
        .gap(8.0)
        .items_center()
        .justify_between()
        .child(
            text(name.to_owned())
                .font(t.font(NAME))
                .color(t.text)
                .shrink()
                .wrap(),
        )
        .child(
            text(photos.to_string())
                .font(t.font(SMALL))
                .color(t.text_secondary),
        )
}

/// A photo is dark until its result is known. Then a tap opens it, and a long tap selects it.
fn square(s: &State, t: &Theme, kit: &Kit, shot: &Shot) -> El {
    let key = match &shot.ticket_id {
        Some(id) => format!("ticket-{id}"),
        None => format!("photo-{}", shot.sha256),
    };
    let ticket = shot.ticket_id.as_deref().and_then(|id| s.any_ticket(id));
    let can_select = ticket.is_some_and(|ticket| s.can_select(ticket));
    let is_selected = ticket.is_some_and(|ticket| s.selected.contains(&ticket.id));
    let place = el()
        .key(key)
        .label(s.words_of(shot))
        .w_full()
        .aspect_ratio(1.0)
        .radius(LOOK.radius);
    let inset = Some(if is_selected { selecting::INSET } else { 0.0 });
    let photo = el()
        .pin(inset, inset, inset, inset)
        .radius(LOOK.radius)
        .fill(t.control_track);
    let photo = match s.thumbnails.get(&shot.sha256) {
        Some(image) => photo.pixels_fit(image.pixels(), SurfaceFit::Fill),
        None if shot.is_missing => {
            let whole = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
            photo.child(whole.center().child(no_picture(t, 30.0)))
        }
        None => photo,
    };
    let photo = match shot.stage {
        // Nothing is dark that is not there.
        Stage::Elsewhere if shot.is_missing => photo,
        // The mapper sees by the list that it is ready.
        Stage::Done | Stage::Paused => photo,
        stage => with_stage(t, kit, photo, stage, &LOOK),
    };
    let read_by = shot.read_by.filter(|_| shot.stage == Stage::Done);
    let photo = photo.children(read_by.map(badge));
    let photo = photo.children(shot.is_example.then(|| example_sign(t)));
    let photo = photo.children(shot.is_unsent.then(|| {
        el().pin(None, None, Some(LOOK.from_edge), Some(LOOK.from_edge))
            .size(14.0, 14.0)
            .radius(7.0)
            .border(2.0, Color::WHITE)
            .fill(t.waiting)
    }));
    let place = if is_selected {
        place.fill(t.control_track)
    } else {
        place
    };
    let place = place.child(photo);
    let Some(id) = shot.ticket_id.clone() else {
        return place;
    };
    let (held, named) = (id.clone(), id.clone());
    let place = if !s.is_selecting() {
        place
    } else if can_select {
        place
            .role("checkbox")
            .checked(is_selected)
            .child(selecting::mark(t, is_selected))
    } else {
        // Nothing can be done with it now.
        return place;
    };
    let place = place
        .press_scale(0.97)
        .on_press(move |s: &mut State, tx: &mut Tx| s.tap_in_grid(&id, tx));
    if !can_select {
        return place;
    }
    let place = place.on_long_press(move |s: &mut State, _, tx: &mut Tx| s.hold_photo(&held, tx));
    if s.is_selecting() {
        return place;
    }
    // Not everyone can hold a finger on it.
    place.a11y_action("select", "Select", move |s: &mut State, tx: &mut Tx| {
        s.hold_photo(&named, tx);
    })
}

/// Whose AI read a photo, in the corner that nothing else uses. White, so that it can be seen on any photo.
fn badge(ai: Ai) -> El {
    let logo = match ai {
        Ai::Pinhole => icon(&LOGO, 18.0),
        Ai::ChatGpt => icon(&CHATGPT, 14.0).color(Color::BLACK),
    };
    el().pin(None, None, None, Some(LOOK.from_edge))
        .ml(LOOK.from_edge)
        .size(18.0, 18.0)
        .radius(if ai == Ai::Pinhole { 4.0 } else { 9.0 })
        .center()
        .fill(Color::WHITE)
        .child(logo)
}

/// Says that a photo is the example, in the same corner.
fn example_sign(t: &Theme) -> El {
    el().pin(None, None, None, Some(LOOK.from_edge))
        .ml(LOOK.from_edge)
        .px(6.0)
        .py(2.0)
        .radius(5.0)
        .fill(Color::WHITE)
        .child(text("Example").font(t.font(LABEL)).color(Color::BLACK))
}

/// What an empty list says.
fn nothing(s: &State, ui: &Ui) -> El {
    let t = &ui.theme;
    let has_photos = s.all_tickets().next().is_some() || s.new_photos() > 0;
    // Not before it is certain, or it would flash up at every start.
    if !has_photos && !s.knows_walks && s.offline.is_none() {
        return el().w_full().grow(1.0);
    }
    if is_first_visit(s) {
        return welcome(s, ui);
    }
    let message = match s.tab {
        Tab::Inbox if is_finished(s) => finished(s, t),
        Tab::Inbox => centered(t, "Your photos appear here in a moment.", BODY),
        Tab::Done => centered(
            t,
            "What you finish goes to OpenStreetMap, and then appears here.",
            BODY,
        ),
        Tab::Skipped => centered(t, "Nothing skipped.", BODY),
    };
    let room = room(s, ui);
    col()
        .key("nothing")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        // Large text can need more than a screen.
        .scroll(ScrollSpec::default())
        .child(
            col()
                .w_full()
                .grow(1.0)
                .px(MARGIN)
                // Both change together, so nothing moves when something floats below.
                .pt(room - LIFT)
                .pb(room)
                .items_center()
                .justify_center()
                .child(message),
        )
}

/// Whether the inbox is empty because everything in it is checked.
fn is_finished(s: &State) -> bool {
    let is_in_inbox = |ticket: &Ticket| Tab::of(ticket) == Tab::Inbox;
    // Not before it is certain, as in `nothing`.
    let is_known = s.knows_walks || s.offline.is_some() || s.all_tickets().next().is_some();
    s.tab == Tab::Inbox
        && is_known
        && s.new_photos() == 0
        && !s.all_tickets().any(is_in_inbox)
        && !is_first_visit(s)
}

/// What the inbox says then, and where to go next.
fn finished(s: &State, t: &Theme) -> El {
    let title = text("All checked").font(t.font(TITLE)).color(t.text);
    let stale = (s.is_signed_in && s.has_own_photos()).then(|| {
        let words = "See out-of-date POIs around you";
        let button = filled(t, "inbox-stale", words, t.card, t.text)
            .px(24.0)
            .on_press(State::open_stale);
        el().pt(24.0).child(button)
    });
    col()
        .items_center()
        .child(icon(&MAP_PIN, FINISHED_PIN))
        .child(el().pt(12.0).pb(6.0).child(title))
        .child(centered(t, checked(s), BODY))
        .children(stale)
}

/// What became of all photos, once none is left to check.
fn checked(s: &State) -> String {
    let has = |wanted| {
        // Nothing of the example is on the map.
        let is_wanted = |ticket: &&Ticket| ticket.state == wanted && !ticket.is_example;
        s.all_tickets().filter(is_wanted).count()
    };
    // "Publish" can still be taken back or fail, so only what has arrived is on the map.
    let (sent, unsent) = (has(TicketState::Sent), has(TicketState::Ready));
    let are = |n| if n == 1 { "is" } else { "are" };
    match (sent, unsent) {
        (0, 0) => "You skipped everything.".into(),
        (0, n) => format!("{} {} not sent yet.", count(n, "place"), are(n)),
        (n, 0) => format!("{} {} on the map.", count(n, "place"), are(n)),
        (n, unsent) => {
            let places = count(n, "place");
            format!("{places} {} on the map, {unsent} not sent yet.", are(n))
        }
    }
}

/// Whether nobody has added a photo of their own yet, which is not certain right after the start. Whoever is done with
/// the example comes back to the steps.
fn is_first_visit(s: &State) -> bool {
    let is_known = s.knows_walks || s.offline.is_some();
    s.tab == Tab::Inbox && !s.has_own_photos() && !s.shows_example() && is_known
}

/// Width of the words of a step.
fn step_width(ui: &Ui) -> f32 {
    ui.width - 2.0 * MARGIN - STOP - STOP_GAP
}

/// The first line is beside the middle of the mark, whatever the size of the text.
fn above_words(t: &Theme) -> f32 {
    ((STOP - t.size.line(NAME)) / 2.0).max(0.0)
}

/// From the top of a step to the next one.
fn step_height(ui: &Ui, words: &str) -> f32 {
    let t = &ui.theme;
    let words = t.size.height_of(words, NAME, step_width(ui));
    (above_words(t) + words).max(STOP) + BETWEEN_STEPS
}

/// Where the pin of the last step points, from the upper left corner of the screen, before anything is scrolled.
fn pin_tip(ui: &Ui) -> [f32; 2] {
    let size = ui.theme.size;
    let title = size.height_of(STEPS_TITLE, TITLE, ui.width - 2.0 * MARGIN);
    let steps = &STEPS[..STEPS.len() - 1];
    let steps: f32 = steps.iter().map(|(_, words)| step_height(ui, words)).sum();
    let top = ui.top + ABOVE_HEADING + size.high(44.0, HEADING) + BELOW_HEADING;
    let y = top + ABOVE_STEPS + title + ABOVE_STEPS + steps + PIN_TIP;
    [MARGIN + STOP / 2.0, y]
}

/// The start page before the first photo: how the app works, as stops of a walk that ends at a pin.
fn welcome(s: &State, ui: &Ui) -> El {
    let t = &ui.theme;
    let width = step_width(ui);
    let last = STEPS.len() - 1;
    let steps = STEPS.into_iter().enumerate().map(|(n, (sign, words))| {
        let mark = el().size(STOP, STOP).center();
        let mark = if n == last {
            mark.key("welcome-pin").child(icon(sign, STOP))
        } else {
            mark.radius(STOP / 2.0)
                .fill(t.brand)
                .child(icon(sign, 21.0).color(t.bg))
        };
        let way = (n != last).then(|| way(t, step_height(ui, words) - STOP));
        row()
            .label(format!("{}. {words}", n + 1))
            .w_full()
            .gap(STOP_GAP)
            .child(col().w(STOP).items_center().child(mark).children(way))
            .child(
                text(words)
                    .font(t.font(NAME))
                    .color(t.text)
                    .w(width)
                    .pt(above_words(t))
                    .wrap(),
            )
    });
    // It stays until the photo is there, so that nothing moves in between.
    let is_offered = !s.all_tickets().any(|ticket| ticket.is_example);
    col()
        .key("welcome")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        // Large text can need more than a screen.
        .scroll(ScrollSpec::default())
        .child(
            col()
                .w_full()
                .px(MARGIN)
                .pt(ABOVE_STEPS)
                .pb(room(s, ui))
                .child(
                    text(STEPS_TITLE)
                        .font(t.font(TITLE))
                        .color(t.text)
                        .pb(ABOVE_STEPS),
                )
                .children(steps)
                .children(is_offered.then(|| example(s, t).mt(BETWEEN_STEPS))),
        )
}

/// Shows what the app does, with a photo that is a part of it.
fn example(s: &State, t: &Theme) -> El {
    let photo = el().size(EXAMPLE, EXAMPLE).radius(LOOK.radius);
    let photo = match &s.example {
        Some(image) => photo.pixels_fit(image.pixels(), SurfaceFit::Fill),
        None => photo.fill(t.control_track),
    };
    let title = text("See it in action")
        .font(t.font(NAME))
        .color(t.text)
        .w_full()
        .wrap();
    let words = col()
        .gap(2.0)
        .child(title)
        .child(small(t, "With an example photo"));
    let label = "See it in action, with an example photo";
    link_row(t, "example", label, Some(photo), words).on_press(State::add_example)
}

/// The dots from one step to the next.
fn way(t: &Theme, length: f32) -> El {
    let dots = ((length - 2.0 * DOT) / DOT_STEP).round().max(1.0) as usize;
    let dot = || el().size(DOT, DOT).radius(DOT / 2.0).fill(t.brand);
    col()
        .h(length)
        .justify_center()
        .gap(DOT_STEP - DOT)
        .children((0..dots).map(|_| dot()))
}

/// The pale map behind the first steps and the finished inbox. Behind the steps, the office of the OpenStreetMap
/// Foundation is below the pin. The map is also behind the clock, and fades out towards Android's own buttons, where
/// the page ends.
fn town(ui: &Ui) -> El {
    let t = &ui.theme;
    let ink = t.text;
    let [width, height] = MAP_SIZE;
    let [x, y] = pin_tip(ui);
    // Large enough to reach every edge of the screen from the office, also on a tablet.
    let scale = [
        x / OFFICE[0],
        (ui.width - x) / (width - OFFICE[0]),
        y / OFFICE[1],
        (ui.height - y) / (height - OFFICE[1]),
    ];
    let scale = scale.into_iter().fold(MAP_SCALE, f32::max);
    let map = canvas_with(move |_, _| {
        let mut paths = MAP.lines();
        let mut next = || paths.next().unwrap_or_default();
        let (water, wide, narrow) = (next(), next(), next());
        let street = ink.alpha(0.5);
        Shape::new()
            .view_box(width, height)
            .fill_svg_with(water, FillRule::EvenOdd, ink)
            .stroke_svg(wide, 12.0, LineCap::Butt, street)
            .stroke_svg(narrow, 5.0, LineCap::Butt, street)
    });
    // Slower towards both ends, so that no line shows where it begins.
    let fade = [
        (0.0, 0.0),
        (0.25, 0.16),
        (0.5, 0.5),
        (0.75, 0.84),
        (1.0, 1.0),
    ];
    let fade = fade.map(|(at, alpha)| (at, t.bg.alpha(alpha)));
    // The space for the clock is inside the page, so this starts at the edge of the screen.
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .clip_rounded(0.0)
        .child(
            map.key("town")
                .absolute(x - OFFICE[0] * scale, y - OFFICE[1] * scale)
                .size(width * scale, height * scale)
                .a11y_hidden()
                .layer_opacity(MAP_STRENGTH),
        )
        .child(
            el().pin(Some(0.0), None, Some(0.0), Some(0.0))
                .h(MAP_FADE)
                .linear_gradient(PI, fade),
        )
}

/// Whose map that is, beside the button, with a way to its licence.
fn credit(t: &Theme) -> El {
    let words = "© OpenStreetMap contributors";
    el().key("map-credit")
        .label(words)
        .pin(Some(MARGIN - 6.0), None, None, Some(MARGIN - 6.0))
        .px(6.0)
        .py(6.0)
        .child(
            text(words)
                .font(t.size.on_map(Style::new(10.0, 500.0)))
                .color(t.text_secondary),
        )
        .on_press(|s: &mut State, tx: &mut Tx| s.browse(COPYRIGHT, tx))
}
