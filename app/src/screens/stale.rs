//! A map of the places around the mapper that nobody has changed for a while. The older one is, the wider
//! the halo around its pin.

use pinhole_core::{
    data::{Ticket, TicketState, address::own_address, kinds},
    osm::page,
    record::WITHOUT_PHOTO,
    words::is_other_account,
};
use pinhole_design::{
    Age, BODY, CARD_RADIUS, CHOSEN, CHOSEN_PIN, COMPACT_HEIGHT, DOT, LABEL, MARGIN, NAME,
    PlaceKind, ROW_RADIUS, SMALL, SMALL_PIN, Stop, TITLE, TOOL, TextSize, Theme, aged_pin, alert,
    alert_height, clear_drawer, drawer, half_of,
    icons::{DOWN, LOCATE, PENCIL},
    map_tool, menu_item, message_height, paper, raised, small, stops,
};
use rune::{Drag, El, GesturePhase, MagnifyEvent, ScrollSpec, Tx, col, el, icon, row, text};

use super::{
    MESSAGE_GAP, countdown,
    map::{
        ABOVE_CREDIT, ABOVE_PIN, CARD, EDGE, INSIDE, NAMES, behind_clock, below_top, blue_point,
        card_width, credit, hint_of, kind_of, label_beside, on_pin, popup, squares, top_with,
        visible,
    },
    messages,
};
use crate::{
    app::{Menu, State, Ui},
    labels::{clock, count},
    osm::Site,
    review::{name_of, problem_kind},
    scout::Why,
    stale::{Shown, Stale, Status},
};

/// From here on, pins have icons. They are smaller than on the other maps and begin farther out, so that they have them
/// when the page opens.
const ICONS: f64 = 16.2;

/// "3 months", "1 year".
fn least(age: Age) -> &'static str {
    match age {
        Age::Months => "3 months",
        Age::Years => "1 year",
        Age::Long => "3 years",
    }
}

fn or_more(age: Age) -> &'static str {
    match age {
        Age::Months => "3 months +",
        Age::Years => "1 year +",
        Age::Long => "3 years +",
    }
}

/// What the map says at its top.
fn words(status: Status, shown: &Shown<'_>, from: Age) -> String {
    match status {
        Status::Locating => "Finding where you are…".into(),
        Status::TooFar => "Zoom in to see places".into(),
        Status::Looking => "Looking for places…".into(),
        Status::Trouble(Why::NoConnection) => "No connection. Trying again…".into(),
        Status::Trouble(Why::Busy) => "The map is busy. Trying again soon…".into(),
        Status::Found if shown.all == 0 => format!("Nothing older than {} here", least(from)),
        Status::Found if shown.all > shown.places.len() => {
            format!("The {} oldest of {} places", shown.places.len(), shown.all)
        }
        Status::Found => format!(
            "{} unchanged for {}",
            count(shown.all, "place"),
            least(from)
        ),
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
    let undo = countdown(s, ui, "stale").filter(|_| {
        s.held
            .last()
            .is_some_and(|h| h.done.walk_id == WITHOUT_PHOTO)
    });
    let drafts: Vec<_> = s
        .tickets(WITHOUT_PHOTO)
        .iter()
        .filter(|ticket| {
            ticket.state == TicketState::NeedsReview
                && (!ticket.changes.is_empty() || ticket.problem.is_some())
        })
        .collect();
    let bottom = undo.map_or_else(
        || {
            let mut buttons = vec![legend(t, s.oldness)];
            if !drafts.is_empty() {
                let words = count(drafts.len(), "draft");
                let button = el()
                    .key("drafts")
                    .label(words.clone())
                    .min_h(46.0)
                    .px(14.0)
                    .center()
                    .radius(23.0)
                    .child(text(words).font(t.font(BODY)).color(t.text))
                    .on_press(|s: &mut State| s.menu = Some(Menu::Drafts));
                buttons.push(raised(t, button));
            }
            buttons.push(locate);
            buttons
        },
        |undo| vec![undo],
    );
    el().w_full()
        .h_full()
        .child(map)
        .child(behind_clock(ui))
        .child(top_with(
            ui,
            "stale-back",
            "Back to the settings",
            hint_of(t, words(s.stale_status(), &shown, s.oldness))
                .key("open-ages")
                .press_scale(0.97)
                .child(icon(&DOWN, 16.0).color(t.text))
                .on_press(|s: &mut State| s.open_ages()),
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
        .children(draft_list(s, ui, &drafts))
        .children(ages(s, ui, &shown))
}

/// How old a place has to be to get a pin. The map stays bright behind it, because it changes at once.
fn ages(s: &State, ui: &Ui, shown: &Shown<'_>) -> Vec<El> {
    if s.menu != Some(Menu::Ages) {
        return Vec::new();
    }
    let t = &ui.theme;
    let status = s.stale_status();
    let found = if status == Status::Found {
        format!("{} of {} here", shown.all, count(shown.any_age, "place"))
    } else {
        words(status, shown, s.oldness)
    };
    let title = format!("Unchanged for {} or more", least(s.oldness));
    let head = col()
        .w_full()
        .gap(3.0)
        .child(
            text(title)
                .font(t.font(TITLE))
                .color(t.text)
                .w_full()
                .wrap(),
        )
        .child(small(t, found));
    let all = Age::ALL.map(|age| Stop {
        sign: aged_pin(PlaceKind::Food, age, SMALL_PIN, false),
        name: or_more(age),
    });
    let at = Age::ALL.iter().position(|age| *age == s.oldness);
    let bar = stops(
        t,
        "ages-bar",
        "How long nobody has changed a place",
        s.map_size.0 - 2.0 * MARGIN,
        at.unwrap_or_default(),
        all.into(),
        |s: &mut State, n, _| {
            if let Some(age) = Age::ALL.get(n) {
                s.show_from(*age);
            }
        },
    );
    clear_drawer(
        t,
        "ages-drawer",
        ui.bottom,
        "Age of the places",
        |s: &mut State, _| s.menu = None,
        vec![head, bar],
    )
    .into()
}

/// A draft stays within reach even if another mapper's update has taken its pin off this map.
fn draft_list(s: &State, ui: &Ui, drafts: &[&Ticket]) -> Vec<El> {
    if s.menu != Some(Menu::Drafts) {
        return Vec::new();
    }
    let t = &ui.theme;
    let items = drafts.iter().map(|ticket| {
        let id = ticket.id.clone();
        let name = crate::review::title(ticket);
        let about = ticket.place.as_ref().and_then(|p| own_address(&p.tags));
        let words = about.map_or_else(|| name.clone(), |address| format!("{name} · {address}"));
        menu_item(t, &format!("draft-{id}"), &words, t.text).on_press(
            move |s: &mut State, tx: &mut Tx| s.show_photo(WITHOUT_PHOTO.into(), id.clone(), tx),
        )
    });
    let head = text("Drafts").font(t.font(NAME)).color(t.text);
    let list = col()
        .w_full()
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .children(items);
    drawer(
        t,
        "draft-list",
        ui.bottom,
        "Drafts",
        |s: &mut State, _| s.menu = None,
        vec![head, list],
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
    let side = if s.map.zoom >= ICONS { SMALL_PIN } else { DOT };
    // With the halo.
    let half = |place: &Stale| side / 2.0 + place.age().halo(side);
    let mut taken: Vec<_> = shown
        .places
        .iter()
        .map(|(place, (x, y))| {
            let half = half(place);
            [x - half, y - half, x + half, y + half]
        })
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
                (*at, half(place)),
                &mut taken,
            ));
        }
    }
    let pins = shown.places.iter().rev();
    all.extend(pins.map(|(place, at)| {
        let pin = pin(place, *at, side, s.survey.chosen == Some(place.object));
        // Publishing makes the pin unavailable until the map refreshes.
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

/// What can be done with a place, or what becomes of it.
fn actions(s: &State, t: &Theme, place: &Stale) -> Vec<El> {
    let row = || row().w_full().pt(ABOVE_BUTTON);
    let object = place.object;
    let edit = s.map_edit(object);
    let sending = edit.filter(|ticket| ticket.state == TicketState::Ready);
    if let Some(ticket) = sending.or_else(|| s.removal_of(object)) {
        let words = match &ticket.problem {
            None if sending.is_some() => small(t, "Sending changes…"),
            Some(words) => alert(t, problem_kind(ticket), words.clone()),
            None => small(t, "On its way off the map…"),
        };
        let is_other = ticket.problem.as_deref().is_some_and(is_other_account);
        let back = is_other.then(|| {
            let id = ticket.id.clone();
            half_of(t, "keep-place", "Take it back", t.text)
                .fill(t.bg)
                .on_press(move |s: &mut State| {
                    if s.any_ticket(&id).is_some() {
                        s.take_back(&id)
                    } else {
                        s.keep_place(&id)
                    }
                })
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
    let label = if edit.is_some() {
        "Continue editing"
    } else {
        "Edit"
    };
    let start = rune::row()
        .key("edit-place")
        .label(label)
        .grow(if edit.is_some() { 1.0 } else { 0.7 })
        .flex_basis(0.0)
        .min_h(t.size.high(COMPACT_HEIGHT, BODY))
        .px(8.0)
        .py(6.0)
        .gap(6.0)
        .center()
        .radius(ROW_RADIUS)
        .fill(t.text)
        .press_scale(0.98)
        .child(icon(&PENCIL, 16.0).color(t.bg))
        .child(text(label).font(t.font(CHOSEN)).color(t.bg).shrink().wrap())
        .on_press(move |s: &mut State, tx: &mut Tx| s.edit_place(object, tx));
    let remove = edit.is_none().then(|| button.fill(t.bg));
    vec![row().gap(8.0).child(start).children(remove)]
}

/// What the halos mean. Ages that are not on the map are pale.
fn legend(t: &Theme, from: Age) -> El {
    let line = |age: Age| {
        row()
            .gap(6.0)
            .opacity(if age < from { 0.35 } else { 1.0 })
            .items_center()
            .child(
                el().size(DOT + 2.0 * Age::Long.halo(DOT), DOT + 6.0)
                    .center()
                    .child(aged_pin(PlaceKind::Office, age, DOT, false)),
            )
            .child(text(or_more(age)).font(t.size.on_map(LABEL)).color(t.text))
    };
    raised(t, col().px(10.0).py(8.0).gap(4.0).radius(12.0))
        .key("ages")
        .children(Age::ALL.map(line))
}
