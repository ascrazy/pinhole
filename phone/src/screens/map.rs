//! The place picker and its full-screen map.

use osm_companion_api::{Location, ObjectType, Place, Ticket, kinds};
use rune::{
    Align, Color, Drag, El, GesturePhase, Icon, MagnifyEvent, Spring, SpringPair, TextStyle,
    Transition, Tx, Vec2, col, el, icon, row, text, tok::Theme,
};

use super::{BODY, NAME, SMALL, blue, button, floating};
use crate::{
    app::{Point, State, Ui},
    facts,
    map::{Tile, View},
    review::{place_details, place_hint, place_name, plain},
};

/// Size of a pin, and of the one that is marked.
const PIN: f32 = 30.0;
const MARKED: f32 = 42.0;
/// From here on, there is room for pins with icons. Farther out, places are dots.
const ICONS: f64 = 17.2;
const NAMES: f64 = 17.8;
const DOT: f32 = 14.0;
const LABEL: TextStyle = TextStyle::new(11.0, 600.0);
const LABEL_WIDTH: f32 = 88.0;
const CARD: f32 = 292.0;
/// Size of a button with only an icon.
const TOOL: f32 = 44.0;
/// Heights of the card's buttons.
const USE: f32 = 46.0;
const REPLACE: f32 = 56.0;
/// The map's own colour, until its pieces are there.
pub fn paper() -> Color {
    Color::srgb_u8(0xf2, 0xef, 0xe9)
}
/// Between the edge of the screen and what floats on the map.
const EDGE: f32 = 12.0;

/// What a marked place needs around it, so that its card fits above it: left, top, right, bottom.
pub fn room(place: &Place) -> [f32; 4] {
    const LINE: f32 = 20.0;
    /// The clock and the way back.
    const TOP: f32 = 116.0;
    let has = |keys: &[&str]| {
        keys.iter()
            .filter(|key| place.tags.contains_key(**key))
            .count()
    };
    let name = if place_name(place).chars().count() > 28 {
        2.0
    } else {
        1.0
    };
    let hours = match &place.hours {
        Some(rules) => rules.len().min(4),
        None => has(&["opening_hours"]),
    };
    let contact = has(&["phone", "contact:phone", "website", "contact:website"]).min(2);
    let hint = usize::from(place.same_hours.is_some());
    let lines = name + (2 + hours + hint + contact) as f32;
    let rules = usize::from(hours > 0) + usize::from(contact > 0);
    let replace = if can_replace(place) {
        REPLACE + 8.0
    } else {
        0.0
    };
    let card = 28.0 + 12.0 + USE + replace + lines * LINE + rules as f32 * 12.0;
    [48.0, TOP + card + MARKED / 2.0 + 12.0, 48.0, 90.0]
}

/// Only a point can be deleted, and not a building that also is a shop.
fn can_replace(place: &Place) -> bool {
    place.object.kind == ObjectType::Node
}

pub fn screen(s: &State, ui: &Ui, ticket_id: &str, what: Point) -> El {
    let t = &ui.theme;
    let draft = s.draft(ticket_id);
    let ticket = s.any_ticket(ticket_id);
    let sign = ticket.and_then(|ticket| facts::name(&ticket.facts));
    let hint = match (what, sign) {
        (Point::Photo, _) => "Where did you stand?".into(),
        (Point::Place, Some(name)) if draft.placing.is_some() => {
            format!("Where is the door of {name}?")
        }
        (Point::Place, None) if draft.placing.is_some() => "Where is its door?".into(),
        (Point::Place, Some(name)) => format!("Which place is {name}?"),
        (Point::Place, None) => "Which place is it?".into(),
    };
    let id = ticket_id.to_owned();
    let buttons = match what {
        Point::Photo => Some(
            row().child(
                floating(button(t, "use-position", "I was here"))
                    .on_press(move |s: &mut State, tx: &mut Tx| s.use_position(&id, tx)),
            ),
        ),
        Point::Place if draft.placing.is_some() => {
            let cancel = floating(plain_button(t, "stop-placing", "Cancel").px(22.0));
            let put = floating(
                button(t, "put-here", "Put it here")
                    .grow(1.0)
                    .flex_basis(0.0),
            );
            Some(
                row()
                    .child(cancel.on_press(|s: &mut State| s.stop_placing()))
                    .child(put.on_press(move |s: &mut State, tx: &mut Tx| s.put_here(&id, tx))),
            )
        }
        // The card has buttons of its own.
        Point::Place if draft.object.is_some() => None,
        Point::Place => Some(
            row().justify_center().child(
                floating(plain_button(t, "start-placing", "It's not on the map yet").px(24.0))
                    .on_press(move |s: &mut State, tx: &mut Tx| s.start_placing(&id, tx)),
            ),
        ),
    };
    el().w_full()
        .h_full()
        .child(map(s, ui, ticket_id, what, false))
        // The clock and the battery stay readable.
        .child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), None)
                .h(ui.top)
                .fill(t.bg.alpha(0.8)),
        )
        .child(top(ui, hint))
        .children(buttons.map(|buttons| {
            buttons
                .gap(8.0)
                .pin(Some(EDGE), None, Some(EDGE), Some(28.0))
        }))
}

/// Less prominent than the main button, and just as high.
fn plain_button(t: &Theme, key: &str, words: &str) -> El {
    el().key(key.to_owned())
        .label(words.to_owned())
        .h(52.0)
        .center()
        .radius(14.0)
        .fill(t.card)
        .press_scale(0.98)
        .child(text(words.to_owned()).font(BODY).color(t.text))
}

/// The way back, and what to do here.
fn top(ui: &Ui, hint: String) -> El {
    let t = &ui.theme;
    row()
        .pin(Some(EDGE), Some(ui.top + 6.0), Some(EDGE), None)
        .gap(8.0)
        .items_center()
        .child(
            floating(
                el().key("map-back")
                    .label("Back to the photo")
                    .size(46.0, 46.0)
                    .radius(23.0)
                    .center()
                    .fill(t.card),
            )
            .press_scale(0.95)
            .child(icon(&BACK, 22.0).color(t.text))
            .on_press(|s: &mut State, tx: &mut Tx| s.back(tx)),
        )
        .child(
            floating(
                row()
                    .h(46.0)
                    .px(18.0)
                    .shrink()
                    .items_center()
                    .radius(23.0)
                    .fill(t.card),
            )
            .child(text(hint).font(BODY).color(t.text).shrink().truncate()),
        )
}

pub fn picker(s: &State, ui: &Ui, id: &str) -> El {
    let area = col().w_full().grow(1.0).min_h(0.0).px(16.0);
    if !matches!(s.pages.top(), crate::app::Page::Photo {ticket_id, ..} if ticket_id == id) {
        return area;
    }
    area.child(map(s, ui, id, Point::Place, true))
}

pub fn preview_room((w, h): (f32, f32)) -> [f32; 4] {
    const ABOVE: f32 = 128.0;
    /// The marked pin stays clear of the buttons in the corner.
    const BELOW: f32 = EDGE + TOOL + MARKED / 2.0 + 4.0;
    let side = (CARD / 2.0 + EDGE).min(w / 2.0);
    let below = if h < ABOVE + BELOW { 40.0 } else { BELOW };
    [side, ABOVE.min((h - below).max(0.0)), side, below]
}

/// A button with only an icon. `words` say what it does to those who cannot see it.
fn tool(key: &str, words: &str, sign: &'static Icon, back: Color, front: Color) -> El {
    el().key(key.to_owned())
        .label(words.to_owned())
        .size(TOOL, TOOL)
        .center()
        .radius(13.0)
        .fill(back)
        .press_scale(0.94)
        .child(icon(sign, 22.0).color(front))
}

/// The buttons on the map below a photo: a new pin, and the whole screen. They are at the bottom
/// left, because cards open above their pins, and the bottom right names the map's authors.
fn tools(s: &State, t: &Theme, ticket_id: &str) -> El {
    let (new, expand) = (ticket_id.to_owned(), ticket_id.to_owned());
    // In the other colours as long as a new place is being put on the map. Another tap ends that.
    let pin = if s.draft(ticket_id).placing.is_some() {
        tool("cancel-pin", "Choose existing", &NEW_PIN, t.text, t.bg)
            .on_press(|s: &mut State| s.stop_placing())
    } else {
        tool("new-pin", "New pin", &NEW_PIN, t.card, t.text)
            .on_press(move |s: &mut State, tx: &mut Tx| s.start_placing(&new, tx))
    };
    let full = tool("on-map", "Full map", &EXPAND, t.card, t.text)
        .on_press(move |s: &mut State, tx: &mut Tx| s.expand_map(&expand, tx));
    row()
        .pin(Some(EDGE), None, None, Some(EDGE))
        .gap(8.0)
        .child(floating(pin))
        .child(floating(full))
}

/// The map itself, as large as there is room.
fn map(s: &State, ui: &Ui, ticket_id: &str, what: Point, inline: bool) -> El {
    let size = s.map_size;
    let id = ticket_id.to_owned();
    let layout_id = id.clone();
    let map = el()
        .key(if inline { "place-map" } else { "map" })
        .label("Map")
        .w_full()
        .grow(1.0)
        .h_full()
        .min_h(0.0)
        .clip_rounded(if inline { 16.0 } else { 0.0 })
        .fill(paper())
        .on_layout(move |s: &mut State, [_, _, w, h]| {
            s.size_map(&layout_id, inline, (w, h));
        })
        .on_drag(move |s: &mut State, drag: &mut Drag, tx: &mut Tx| {
            s.touch_map(&id, what, drag, tx);
        })
        .on_magnify(|s: &mut State, pinch: MagnifyEvent, _: &mut Tx| {
            let is_over = pinch.phase == GesturePhase::Ended;
            s.pinch_map((!is_over).then_some((pinch.x, pinch.y)), pinch.delta);
            true
        });
    let mut map = map.children(squares(s, &s.map, size));
    let ticket = s.any_ticket(ticket_id);
    if let Some(at) = ticket.and_then(|ticket| visible(s, ticket.location?, 60.0)) {
        map = map.child(photo_point(at));
    }
    let has_mark = what == Point::Photo || s.draft(ticket_id).placing.is_some();
    map = map.children(places(s, ticket, ticket_id, what, has_mark));
    if has_mark {
        map = map.child(mark(size));
        if inline && size.1 > 190.0 {
            map = map.child(
                row()
                    .pin(Some(0.0), Some(8.0), Some(0.0), None)
                    .justify_center()
                    .child(
                        floating(el().px(12.0).py(6.0).radius(15.0).fill(ui.theme.card)).child(
                            text("Move the pin to the door")
                                .font(SMALL)
                                .color(ui.theme.text),
                        ),
                    ),
            );
        }
    } else if let Some(place) = marked(s, ticket_id) {
        map = map.children(card(s, ui, ticket_id, ticket, place, inline));
    }
    if inline {
        map = map.child(tools(s, &ui.theme, ticket_id));
    }
    map.child(credit())
}

/// The pieces of the map that are there already.
pub fn squares(s: &State, view: &View, size: (f32, f32)) -> Vec<El> {
    let square = |tile: Tile| {
        let square = el()
            .key(format!("tile-{}-{}-{}", tile.id.z, tile.id.x, tile.id.y))
            .absolute(tile.x, tile.y)
            // A little more, or thin lines show between the squares.
            .size(tile.side + 0.5, tile.side + 0.5);
        Some(square.pixels(s.tiles.get(&tile.id)?.pixels()))
    };
    let shown = s.shown_tiles(view, size).into_iter();
    shown.filter_map(square).collect()
}

/// Asked for by everyone who shows this map, with a way to its licence.
pub fn credit() -> El {
    el().key("map-authors")
        .label("© OpenStreetMap contributors")
        .pin(None, None, Some(0.0), Some(0.0))
        .px(6.0)
        .py(2.0)
        .fill(Color::WHITE.alpha(0.8))
        .child(
            text("© OpenStreetMap contributors")
                .font(TextStyle::new(11.0, 400.0))
                .color(Color::BLACK),
        )
        .on_press(|s: &mut State, tx: &mut Tx| s.browse(super::COPYRIGHT, tx))
}

/// Where a point is on the map's part of the screen, if it is there or close to it.
fn visible(s: &State, at: Location, margin: f32) -> Option<(f32, f32)> {
    let size = s.map_size;
    let (x, y) = s.map.position(size, at);
    let on = |at: f32, length: f32| (-margin..length + margin).contains(&at);
    (on(x, size.0) && on(y, size.1)).then_some((x, y))
}

/// Don't offer to accept a place the mapper has panned away from.
pub fn selection_visible(s: &State, id: &str) -> bool {
    marked(s, id).is_some_and(|place| visible(s, place.location, 0.0).is_some())
}

/// The place whose card is open.
fn marked<'a>(s: &'a State, ticket_id: &str) -> Option<&'a Place> {
    let object = s.draft(ticket_id).object?;
    let mut near = s.map_places(ticket_id).iter();
    near.find(|place| place.object == object)
}

/// Pins for all places, and names for as many as there is room for.
fn places(
    s: &State,
    ticket: Option<&Ticket>,
    ticket_id: &str,
    what: Point,
    has_mark: bool,
) -> Vec<El> {
    let picks = what == Point::Place;
    let suggested = ticket.and_then(|ticket| ticket.suggestion.as_ref());
    let is_likely = |place: &Place| {
        let mut all = suggested.into_iter().flat_map(|all| &all.places);
        all.any(|known| {
            known.object == place.object && known.chance.is_some_and(|chance| chance >= 0.05)
        })
    };
    let known = || {
        let place = ticket?.place.as_ref()?;
        place.object.or(Some(place.replaces.as_ref()?.object))
    };
    let chosen = s.draft(ticket_id).object.or_else(known);
    let near = s.map_places(ticket_id).iter();
    let mut shown: Vec<_> = near
        .filter_map(|place| {
            let at = visible(s, place.location, 40.0)?;
            let is_chosen = picks && chosen == Some(place.object);
            Some((place, at, is_chosen, picks && is_likely(place)))
        })
        .collect();
    // The closest ones come first already.
    shown.sort_by_key(|(_, _, is_chosen, is_likely)| (!is_chosen, !is_likely));

    // When it is about the photo, the places only help to find the way.
    let has_icons = picks && s.map.zoom >= ICONS;
    let half = if has_icons { PIN / 2.0 } else { DOT / 2.0 };
    // What a name must not cover, as left, top, right and bottom.
    let mut taken: Vec<[f32; 4]> = shown
        .iter()
        .map(|(_, (x, y), ..)| [x - half, y - half, x + half, y + half])
        .collect();
    if has_mark {
        let (x, y) = (s.map_size.0 / 2.0, s.map_size.1 / 2.0);
        taken.push([x - 17.0, y - 52.0, x + 17.0, y]);
    }
    let mut pins = Vec::new();
    let mut names = Vec::new();
    for (place, (x, y), is_chosen, _) in &shown {
        pins.push(pin(place, (*x, *y), *is_chosen, has_icons));
        // The card has the name of the open one.
        let is_open = *is_chosen && s.draft(ticket_id).object.is_some();
        if s.map.zoom < NAMES || is_open {
            continue;
        }
        let name = match place.tags.get("name") {
            Some(name) => name.clone(),
            None => kinds::place_label(&place.tags).unwrap_or_default(),
        };
        if name.is_empty() {
            continue;
        }
        let half = if *is_chosen { MARKED / 2.0 } else { half };
        let overlaps = |area: &[f32; 4]| {
            let hits = |other: &[f32; 4]| {
                area[0] < other[2] && other[0] < area[2] && area[1] < other[3] && other[1] < area[3]
            };
            taken.iter().any(hits)
        };
        let free = label_areas((*x, *y), half, label_size(&name));
        if let Some(area) = free.into_iter().find(|area| !overlaps(area)) {
            taken.push(area);
            names.push(label(place, name, area));
        }
    }
    // The most important one is drawn last, above the others.
    names.extend(pins.into_iter().rev());
    names
}

/// About how much room a name takes, in one or two lines.
fn label_size(name: &str) -> (f32, f32) {
    let width = name.chars().count() as f32 * 6.0 + 6.0;
    if width <= LABEL_WIDTH {
        (width, 16.0)
    } else {
        (LABEL_WIDTH, 29.0)
    }
}

/// Where a name can go: below the pin, above it, or beside it.
fn label_areas((x, y): (f32, f32), half: f32, (w, h): (f32, f32)) -> [[f32; 4]; 4] {
    let gap = 2.0;
    let area = |left: f32, top: f32| [left, top, left + w, top + h];
    [
        area(x - w / 2.0, y + half + gap),
        area(x - w / 2.0, y - half - gap - h),
        area(x + half + gap, y - h / 2.0),
        area(x - half - gap - w, y - h / 2.0),
    ]
}

fn label(place: &Place, name: String, [left, top, right, _]: [f32; 4]) -> El {
    col()
        .key(format!("name-{}", place.object))
        .absolute(left, top)
        .w(right - left)
        .items_center()
        .child(
            el().px(3.0)
                .radius(4.0)
                .fill(Color::WHITE.alpha(0.92))
                .child(
                    text(name)
                        .font(LABEL)
                        .color(Color::srgb_u8(0x20, 0x21, 0x24))
                        .max_w(LABEL_WIDTH)
                        .align(Align::Center)
                        .wrap()
                        .max_lines(2),
                ),
        )
}

fn pin(place: &Place, (x, y): (f32, f32), is_chosen: bool, has_icon: bool) -> El {
    let (color, sign) = look(place);
    let side = match (is_chosen, has_icon) {
        (true, _) => MARKED,
        (_, true) => PIN,
        (_, false) => DOT,
    };
    let color = if is_chosen { Color::BLACK } else { color };
    let pin = el()
        .key(format!("dot-{}", place.object))
        .label(place_name(place))
        .absolute(x - side / 2.0, y - side / 2.0)
        .size(side, side)
        .radius(side / 2.0)
        .center()
        .fill(color)
        .border(if side < PIN { 2.0 } else { 2.5 }, Color::WHITE)
        .shadow(1.0, 4.0, Color::BLACK.alpha(0.35));
    if side < PIN {
        return pin;
    }
    pin.child(icon(sign, side * 0.54).color(Color::WHITE))
}

/// Where the photo says it was taken.
fn photo_point((x, y): (f32, f32)) -> El {
    let blue = blue();
    el().key("photo-point")
        .label("Where the photo was taken")
        .absolute(x - 24.0, y - 24.0)
        .size(48.0, 48.0)
        .radius(24.0)
        .center()
        .fill(blue.alpha(0.18))
        .child(
            el().size(18.0, 18.0)
                .radius(9.0)
                .fill(blue)
                .border(3.0, Color::WHITE),
        )
}

/// The mark in the middle. Its lower end is the position.
fn mark(size: (f32, f32)) -> El {
    let red = Color::srgb_u8(0xd9, 0x30, 0x25);
    let (x, y) = (size.0 / 2.0, size.1 / 2.0);
    col()
        .key("pin")
        .absolute(x - 17.0, y - 52.0)
        .size(34.0, 52.0)
        .items_center()
        .child(floating(el().size(34.0, 34.0).radius(17.0).fill(red)).border(4.0, Color::WHITE))
        .child(el().size(3.5, 18.0).fill(red))
}

/// Says what it does, because the old place is gone for everyone.
fn replace_button(t: &Theme) -> El {
    let words = "Replace this place";
    col()
        .key("replace-place")
        .label(words)
        .w_full()
        .h(REPLACE)
        .center()
        .gap(1.0)
        .radius(14.0)
        .fill(t.control_track)
        .press_scale(0.98)
        .child(text(words).font(BODY).color(t.text))
        .child(
            text("Deletes this pin and adds a new one")
                .font(SMALL)
                .color(t.text_secondary),
        )
}

/// More about the marked place, with the buttons to use or replace it.
fn card(
    s: &State,
    ui: &Ui,
    ticket_id: &str,
    ticket: Option<&Ticket>,
    place: &Place,
    inline: bool,
) -> Vec<El> {
    let t = &ui.theme;
    let size = s.map_size;
    let Some((x, y)) = visible(s, place.location, MARKED) else {
        return Vec::new();
    };
    if inline {
        let expand = ticket_id.to_owned();
        let line = |words: String| {
            text(words)
                .font(SMALL)
                .color(t.text_secondary)
                .w_full()
                .truncate()
        };
        let likely = ticket.is_some_and(|t| {
            t.place.is_none() && crate::review::initial_object(t) == Some(place.object)
        });
        let preview = floating(
            col()
                .w(CARD.min((size.0 - EDGE * 2.0).max(0.0)))
                .px(12.0)
                .py(8.0)
                .radius(13.0)
                .fill(t.card),
        )
        .child(
            row()
                .w_full()
                .items_center()
                .gap(6.0)
                .child(
                    text(place_name(place))
                        .font(NAME)
                        .color(t.text)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .children(likely.then(|| text("likely").font(SMALL).color(t.text_secondary))),
        )
        .child(line(place_details(place)))
        .children(
            place_hint(place)
                .filter(|_| size.1 >= 165.0)
                .map(|hint| line(hint.to_owned())),
        )
        .key("preview")
        .label(format!("{}: more on the full map", place_name(place)))
        .on_press(move |s: &mut State, tx: &mut Tx| s.expand_map(&expand, tx));
        return popup(t, size, (x, y), place, preview);
    }
    let small = |words: String| {
        text(words)
            .font(SMALL)
            .color(t.text_secondary)
            .w_full()
            .wrap()
    };
    let street = place.tags.get("addr:street").map(|street| {
        let number = place.tags.get("addr:housenumber");
        number.map_or_else(|| street.clone(), |number| format!("{street} {number}"))
    });
    let what: Vec<_> = kinds::place_label(&place.tags)
        .into_iter()
        .chain(street)
        .collect();
    let mut lines = col().w_full().gap(3.0).child(
        text(place_name(place))
            .font(NAME)
            .color(t.text)
            .w_full()
            .wrap()
            .max_lines(2),
    );
    if !what.is_empty() {
        lines = lines.child(small(what.join(" · ")));
    }
    lines = lines.child(small(format!("{:.0} m from the photo", place.distance_m)));
    let hours = match (&place.hours, place.tags.get("opening_hours")) {
        (Some(rules), _) => facts::hours(rules),
        // Not in an ordinary form, so as it is on the map.
        (None, Some(tag)) => vec![(tag.clone(), String::new())],
        (None, None) => Vec::new(),
    };
    if !hours.is_empty() {
        lines = lines.child(line(t));
    }
    // More lines hardly ever help to recognise a place.
    for (days, times) in hours.into_iter().take(4) {
        lines = lines.child(
            row()
                .w_full()
                .gap(10.0)
                .justify_between()
                .child(text(days).font(SMALL).color(t.text).shrink().truncate())
                .child(text(times).font(SMALL).color(t.text)),
        );
    }
    lines = lines.children(place.same_hours.map(|same| hint(t, same)));
    let contact = ["phone", "contact:phone", "website", "contact:website"];
    let contact: Vec<_> = contact
        .iter()
        .filter_map(|key| place.tags.get(*key))
        .map(|value| plain(value).to_owned())
        .collect();
    if !contact.is_empty() {
        lines = lines.child(line(t));
        for value in contact.into_iter().take(2) {
            lines = lines.child(text(value).font(SMALL).color(t.text).w_full().truncate());
        }
    }
    let known = ticket.and_then(|ticket| ticket.place.as_ref()?.object);
    let id = ticket_id.to_owned();
    let (object, old) = (place.object, id.clone());
    let words = if known == Some(place.object) {
        "Keep this place"
    } else {
        "Use this place"
    };
    let content = floating(
        col()
            .w(CARD)
            .padding(14.0)
            .gap(12.0)
            .radius(18.0)
            .fill(t.card),
    )
    .child(lines)
    .child(
        col()
            .w_full()
            .gap(8.0)
            .child(
                button(t, "use-place", words)
                    .h(USE)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.use_place(&id, object, tx)),
            )
            .children(can_replace(place).then(|| {
                replace_button(t)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.replace_place(&old, object, tx))
            })),
    )
    // A tap on the card is not a tap on the map.
    .on_press(|_: &mut State| {});
    popup(t, size, (x, y), place, content)
}

fn popup(t: &Theme, size: (f32, f32), (x, y): (f32, f32), place: &Place, content: El) -> Vec<El> {
    let left = (x - CARD / 2.0).clamp(EDGE, (size.0 - CARD - EDGE).max(EDGE));
    let above = MARKED / 2.0 + 12.0;
    let tip = ((x - left) / CARD).clamp(0.0, 1.0);
    let arrow = el()
        .absolute(x - left - 8.0, 0.0)
        .size(16.0, 16.0)
        .rotate(std::f32::consts::FRAC_PI_4)
        .fill(t.card);
    vec![
        col()
            .key(format!("card-{}", place.object))
            .pin(Some(left), None, None, Some(size.1 - y + above))
            .transition(
                Transition::scale_anchor(0.92, Vec2::new(tip, 1.0))
                    .springs(SpringPair::new(Spring::new(0.22, 0.0), Spring::NONE)),
            )
            // The arrow is half behind the card.
            .child(el().pin(Some(0.0), None, None, Some(8.0)).child(arrow))
            .child(content),
    ]
}

fn line(t: &Theme) -> El {
    el().w_full().h(1.0).my(4.0).fill(t.control_track)
}

/// Whether the hours speak for this place.
fn hint(t: &Theme, same: bool) -> El {
    let (words, color) = if same {
        ("✓ Same hours as on the sign", t.text)
    } else {
        ("Other hours than on the sign", t.text_secondary)
    };
    text(words).font(SMALL).color(color).pt(2.0)
}

/// The colour and the icon of a place, by what it is.
fn look(place: &Place) -> (Color, &'static Icon) {
    let tag = |key: &str| place.tags.get(key).map_or("", String::as_str);
    let is_health = matches!(
        tag("amenity"),
        "clinic" | "dentist" | "doctors" | "hospital" | "pharmacy" | "veterinary"
    );
    if is_health || place.tags.contains_key("healthcare") {
        return (Color::srgb_u8(0xc2, 0x2f, 0x3d), &HEALTH);
    }
    match (tag("amenity"), tag("shop")) {
        ("restaurant" | "cafe" | "fast_food" | "bar" | "pub" | "ice_cream" | "food_court", _)
        | (_, "bakery" | "pastry" | "confectionery" | "coffee" | "tea") => {
            (Color::srgb_u8(0xc9, 0x62, 0x0c), &FOOD)
        }
        (_, "hairdresser" | "beauty" | "massage" | "cosmetics" | "tattoo") => {
            (Color::srgb_u8(0x9c, 0x36, 0xb5), &BEAUTY)
        }
        (_, shop) if !shop.is_empty() => (Color::srgb_u8(0x36, 0x4f, 0xc7), &SHOP),
        ("bank" | "post_office", _) => (Color::srgb_u8(0x49, 0x50, 0x57), &OFFICE),
        _ if place.tags.contains_key("office") || place.tags.contains_key("craft") => {
            (Color::srgb_u8(0x49, 0x50, 0x57), &OFFICE)
        }
        _ => (Color::srgb_u8(0x2b, 0x7a, 0x4b), &OTHER),
    }
}

static BACK: Icon = Icon {
    name: "back",
    view: 16.0,
    body: r#"<path d="M10 3L5 8L10 13" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static NEW_PIN: Icon = Icon {
    name: "new-pin",
    view: 16.0,
    body: r#"<path d="M8 14.4C8 14.4 3 10.2 3 6.6A5 5 0 0 1 13 6.6C13 10.2 8 14.4 8 14.4ZM8 4.5V8.7M5.9 6.6H10.1" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static EXPAND: Icon = Icon {
    name: "expand",
    view: 16.0,
    body: r#"<path d="M9.5 2.8H13.2V6.5M13.2 2.8L9.2 6.8M6.5 13.2H2.8V9.5M2.8 13.2L6.8 9.2" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static SHOP: Icon = Icon {
    name: "shop",
    view: 16.0,
    body: r#"<path d="M3.2 5.6H12.8L13.4 13.6H2.6Z" fill="currentColor" stroke="currentColor" stroke-width="1" stroke-linejoin="round"/><path d="M5.5 5.4V4.6A2.5 2.5 0 0 1 10.5 4.6V5.4" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};
static FOOD: Icon = Icon {
    name: "food",
    view: 16.0,
    body: r#"<path d="M5 7V13.8M3 2.2V5.2A2 2 0 0 0 7 5.2V2.2M5 2.2V6M11 13.8V2.4C9.3 3.4 8.8 6 9.1 9H11" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static HEALTH: Icon = Icon {
    name: "health",
    view: 16.0,
    body: r#"<path d="M8 3V13M3 8H13" fill="none" stroke="currentColor" stroke-width="3.2" stroke-linecap="round"/>"#,
};
static BEAUTY: Icon = Icon {
    name: "beauty",
    view: 16.0,
    body: r#"<circle cx="4" cy="4.2" r="1.8" fill="none" stroke="currentColor" stroke-width="1.5"/><circle cx="4" cy="11.8" r="1.8" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M5.5 5.3L13.4 11.6M5.5 10.7L13.4 4.4" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};
static OFFICE: Icon = Icon {
    name: "office",
    view: 16.0,
    body: r#"<path d="M2.6 5.4H13.4V12.8H2.6Z" fill="currentColor" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round"/><path d="M5.8 5V3.4H10.2V5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/>"#,
};
static OTHER: Icon = Icon {
    name: "other",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="3" fill="currentColor"/>"#,
};
