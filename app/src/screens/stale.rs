//! A map of the places around the mapper that nobody has changed for a while. The older one is, the darker its pin.

use pinhole_core::{
    data::{address::own_address, kinds},
    osm::page,
    words::is_other_account,
};
use pinhole_design::{
    Age, BODY, CARD_RADIUS, CHOSEN_PIN, COMPACT_HEIGHT, DOT, LABEL, NAME, PIN, SMALL, TOOL,
    TextSize, Theme, aged_pin, alert, alert_height, half_of, icons::LOCATE, map_tool,
    message_height, raised, small,
};
use rune::{Color, Drag, El, GesturePhase, MagnifyEvent, Tx, col, el, row, text};

use super::{
    MESSAGE_GAP, countdown,
    map::{
        ABOVE_CREDIT, ABOVE_PIN, CARD, EDGE, ICONS, INSIDE, NAMES, behind_clock, below_top,
        blue_point, card_width, credit, kind_of, label_beside, on_pin, paper, popup, squares, top,
        visible,
    },
    messages,
};
use crate::{
    app::{State, Ui},
    labels::{clock, count},
    osm::Site,
    review::{name_of, problem_kind},
    scout::Why,
    stale::{Shown, Stale, Status},
};

/// What the map says at its top.
fn words(status: Status, shown: &Shown<'_>) -> String {
    match status {
        Status::Locating => "Finding where you are…".into(),
        Status::TooFar => "Zoom in to see places".into(),
        Status::Looking => "Looking for places…".into(),
        Status::Trouble(Why::NoConnection) => "No connection. Trying again…".into(),
        Status::Trouble(Why::Busy) => "The map is busy. Trying again soon…".into(),
        Status::Found if shown.all == 0 => "Nothing older than a month here".into(),
        Status::Found if shown.all > shown.places.len() => {
            format!("The {} oldest of {} places", shown.places.len(), shown.all)
        }
        Status::Found => format!("{} unchanged for a month", count(shown.all, "place")),
    }
}

/// Above what can be done with a place.
const ABOVE_BUTTON: f32 = 9.0;

/// What a place needs around it, so that its card fits above it: left, top, right, bottom.
/// `problem` is why it could not be removed yet.
pub fn room(size: TextSize, messages: &[&str], problem: Option<&str>) -> [f32; 4] {
    /// The clock, which is about as high on most phones.
    const CLOCK: f32 = 40.0;
    let floating = messages
        .iter()
        .map(|words| message_height(size, words, 300.0) + MESSAGE_GAP);
    let below = problem.map_or(0.0, |words| {
        // The colours don't matter.
        let t = Theme::new(false, size);
        alert_height(&t, words, CARD - 2.0 * INSIDE) + ABOVE_BUTTON
    }) + ABOVE_BUTTON
        + size.high(COMPACT_HEIGHT, BODY);
    let card = 2.0 * INSIDE + 2.0 * size.line(NAME) + 4.0 * size.line(SMALL) + 12.0 + below;
    let above = CLOCK + below_top(size) + floating.sum::<f32>() + card + ABOVE_PIN;
    [48.0, above, 48.0, ABOVE_CREDIT + TOOL + CHOSEN_PIN]
}

pub fn screen(s: &State, ui: &Ui) -> El {
    let t = &ui.theme;
    let size = t.size;
    let shown = s.shown_stale();
    let map = el()
        .key("stale-map")
        .label("Map")
        .w_full()
        .h_full()
        .clip_rounded(0.0)
        .fill(paper())
        .on_layout(|s: &mut State, [_, _, w, h]| s.size_stale((w, h)))
        .on_drag(move |s: &mut State, drag: &mut Drag, tx: &mut Tx| s.touch_stale(drag, size, tx))
        .on_magnify(|s: &mut State, pinch: MagnifyEvent, _: &mut Tx| {
            let is_over = pinch.phase == GesturePhase::Ended;
            s.pinch_stale((!is_over).then_some((pinch.x, pinch.y)), pinch.delta);
            true
        })
        .children(squares(s, &s.map, s.map_size))
        .children(here(s, t))
        .children(places(s, size, &shown))
        .children(card(s, t))
        .child(credit(size));
    let locate = map_tool(t, "locate", "Show where I am", &LOCATE, false)
        .on_press(|s: &mut State| s.show_here());
    // Nothing is beside it, as on the home screen.
    let undo = countdown(s, ui, "stale").filter(|_| s.is_last_a_removal());
    let bottom = undo.map_or_else(|| vec![legend(t), locate], |undo| vec![undo]);
    el().w_full()
        .h_full()
        .child(map)
        .child(behind_clock(ui))
        .child(top(
            ui,
            "stale-back",
            "Back to the settings",
            words(s.stale_status(), &shown),
        ))
        .child(
            col()
                .pin(Some(EDGE), Some(ui.top + below_top(size)), Some(EDGE), None)
                .child(messages(s, ui, "stale", false)),
        )
        .child(
            row()
                .pin(Some(EDGE), None, Some(EDGE), Some(ABOVE_CREDIT))
                .justify_between()
                .items_end()
                .children(bottom),
        )
}

/// Where the mapper is, as exactly as the phone knows it.
fn here(s: &State, t: &Theme) -> Option<El> {
    /// Larger than any screen, and still a circle that can be drawn.
    const LARGEST: f32 = 1500.0;
    let (location, accuracy_m) = s.survey.here?;
    let reach = (accuracy_m * s.map.per_metre()).clamp(24.0, LARGEST);
    let at = visible(s, location, reach)?;
    Some(blue_point(t, at, reach).key("here").label("You are here"))
}

/// Pins for all places, and names for as many as there is room for. The oldest ones come first.
fn places(s: &State, size: TextSize, shown: &Shown<'_>) -> Vec<El> {
    let side = if s.map.zoom >= ICONS { PIN } else { DOT };
    let half = side / 2.0;
    let mut taken: Vec<_> = shown
        .places
        .iter()
        .map(|(_, (x, y))| [x - half, y - half, x + half, y + half])
        .collect();
    let mut all = Vec::new();
    if s.map.zoom >= NAMES {
        for (place, at) in &shown.places {
            // The card has the name of the open one.
            if s.survey.chosen == Some(place.object) {
                continue;
            }
            let name = match place.tags.get("name") {
                Some(name) => name.clone(),
                None => on_pin(kinds::place_tag(&place.tags).unwrap_or_default()),
            };
            // The age stays on one line.
            let age = place.short_age().replace(' ', "\u{a0}");
            let name = format!("{name} ·\u{a0}{age}");
            all.extend(label_beside(
                size,
                place.object,
                name,
                (*at, half),
                &mut taken,
            ));
        }
    }
    let pins = shown.places.iter().rev();
    all.extend(pins.map(|(place, at)| {
        let pin = pin(place, *at, side, s.survey.chosen == Some(place.object));
        // It is still on the map, but not for long.
        if s.is_going(place.object) {
            pin.opacity(0.35)
        } else {
            pin
        }
    }));
    all
}

fn pin(place: &Stale, (x, y): (f32, f32), side: f32, is_chosen: bool) -> El {
    let side = if is_chosen { CHOSEN_PIN } else { side };
    aged_pin(kind_of(&place.tags), place.age(), side, is_chosen)
        .key(format!("stale-{}", place.object))
        .role("listitem")
        .a11y_selected(is_chosen)
        .label(format!(
            "{}, last changed {}",
            name_of(&place.tags),
            place.ago()
        ))
        .absolute(x - side / 2.0, y - side / 2.0)
}

/// What the open place is, and when somebody last changed it.
fn card(s: &State, t: &Theme) -> Vec<El> {
    let Some(place) = s.survey.chosen() else {
        return Vec::new();
    };
    let Some(at) = visible(s, place.location, CHOSEN_PIN) else {
        return Vec::new();
    };
    let width = card_width(t.size, s.map_size.0);
    let changed = match clock(&place.changed_at) {
        Some(time) => format!(
            "Last changed {}, on {}",
            place.ago(),
            time.format("%-d %b %Y")
        ),
        None => format!("Last changed {}", place.ago()),
    };
    let about = [own_address(&place.tags), kinds::place_tag(&place.tags)];
    let content = raised(
        t,
        col().w(width).padding(INSIDE).gap(3.0).radius(CARD_RADIUS),
    )
    .key("stale-card")
    .child(
        text(name_of(&place.tags))
            .font(t.font(NAME))
            .color(t.text)
            .w_full()
            .wrap()
            .max_lines(2),
    )
    .children(about.into_iter().flatten().map(|words| small(t, words)))
    .child(
        text(changed)
            .font(t.font(SMALL))
            .color(t.text)
            .w_full()
            .wrap(),
    )
    .children(actions(s, t, place))
    // A tap on the card is not a tap on the map.
    .on_press(|_: &mut State| {});
    popup(t, s.map_size, width, at, place.object, content)
}

/// What can be done with a place, or what becomes of it. There is room for editing it beside this one day.
fn actions(s: &State, t: &Theme, place: &Stale) -> Vec<El> {
    let row = || row().w_full().pt(ABOVE_BUTTON);
    let object = place.object;
    if let Some(ticket) = s.removal_of(object) {
        let words = match &ticket.problem {
            Some(words) => alert(t, problem_kind(ticket), words.clone()),
            None => small(t, "On its way off the map…"),
        };
        let is_other = ticket.problem.as_deref().is_some_and(is_other_account);
        let back = is_other.then(|| {
            let id = ticket.id.clone();
            half_of(t, "keep-place", "Take it back", t.text)
                .fill(t.bg)
                .on_press(move |s: &mut State| s.keep_place(&id))
        });
        let mut all = vec![row().child(words)];
        all.extend(back.map(|back| row().child(back)));
        return all;
    }
    if s.is_going(object) {
        return vec![row().child(small(t, "On its way off the map…"))];
    }
    let button = if place.can_be_removed() {
        half_of(t, "remove-place", "Remove this place", t.danger_text)
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_removal(object, tx))
    } else {
        // Without the business, an outline of nothing would be left.
        half_of(t, "remove-elsewhere", "Remove on openstreetmap.org", t.text).on_press(
            move |s: &mut State, tx: &mut Tx| {
                s.browse(&page(&Site::of_this_app().url, object), tx);
            },
        )
    };
    vec![row().child(button.fill(t.bg))]
}

/// What the colours mean.
fn legend(t: &Theme) -> El {
    let line = |age: Age| {
        let words = match age {
            Age::Months => "1 month +",
            Age::Years => "1 year +",
            Age::Long => "3 years +",
        };
        row()
            .gap(6.0)
            .items_center()
            .child(
                el().size(12.0, 12.0)
                    .radius(6.0)
                    .fill(age.color())
                    .border(1.5, Color::WHITE),
            )
            .child(text(words).font(t.size.on_map(LABEL)).color(t.text))
    };
    raised(t, col().px(10.0).py(8.0).gap(4.0).radius(12.0))
        .key("ages")
        .children(Age::ALL.map(line))
}
