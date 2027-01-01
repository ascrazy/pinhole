//! The place picker and its full-screen map.

use pinhole_core::data::{
    Location, ObjectId, ObjectType, Place, Tags, Ticket, address::PinAddress, kinds,
};
use pinhole_design::{
    BODY, CARD_RADIUS, CHOSEN, CHOSEN_PIN, COMPACT_HEIGHT, DOT, Hours, HoursLook, LABEL, NAME, PIN,
    PlaceKind, SMALL, Style, TOOL, TextSize, Theme, button, floating, hours, hours_lines,
    icons::{BACK, EXPAND, NEW_PIN},
    map_button, map_tool, message_height, paper, place_pin, plain_button, raised, shortened, small,
    warning,
};
use rune::{
    Align, Color, Drag, El, GesturePhase, MagnifyEvent, ScrollSpec, Spring, SpringPair, Transition,
    Tx, Vec2, col, el, icon, row, text,
};

use super::{MESSAGE_GAP, messages};
use crate::{
    app::{State, Ui},
    facts,
    map::{Tile, View},
    review::{address_words, place_details, place_hint, place_name},
};

/// From here on, there is room for pins with icons. Farther out, places are dots.
pub const ICONS: f64 = 17.2;
pub const NAMES: f64 = 17.8;
/// Width of a name on the map, and of a card, with normal text.
const LABEL_WIDTH: f32 = 88.0;
pub const CARD: f32 = 292.0;
/// Between the edge of a card and its words.
pub const INSIDE: f32 = 14.0;
/// Between the edge of the screen and what floats on the map.
pub const EDGE: f32 = 12.0;
/// What marks the end of a card's words, from the point that it is about.
pub const ABOVE_PIN: f32 = CHOSEN_PIN / 2.0 + 12.0;
/// Height of the pin that the mapper moves, and what is between it and its address.
const MARK: f32 = 52.0;
const ABOVE_MARK: f32 = 10.0;
/// Below the buttons. The line with the map's authors is there, which nothing may cover.
pub const ABOVE_CREDIT: f32 = 28.0;

/// Height of the row with the way back and the question. With large text, the question can always need
/// a second line, so that nothing moves with another question.
fn top_height(size: TextSize) -> f32 {
    if size.is_large() {
        (2.0 * size.line(BODY) + 10.0).max(46.0)
    } else {
        46.0
    }
}

/// Where messages begin, below the way back.
pub fn below_top(size: TextSize) -> f32 {
    14.0 + top_height(size)
}

pub fn card_width(size: TextSize, map: f32) -> f32 {
    let widest = (map - 2.0 * EDGE).max(0.0);
    size.wide(CARD, SMALL).min(widest)
}

/// What the card of a place says.
struct About {
    name: String,
    /// Or why it has none. None if that is not known.
    address: Option<Result<String, &'static str>>,
    what: Vec<String>,
    hours: Vec<Hours>,
    same_hours: Option<bool>,
    contact: Vec<String>,
}

impl About {
    fn new(place: &Place, address: Option<&PinAddress>) -> Self {
        let far = format!("{:.0} m from the photo", place.distance_m);
        let contact = ["phone", "contact:phone", "website", "contact:website"];
        let contact = contact.iter().filter_map(|key| place.tags.get(*key));
        Self {
            name: place_name(place),
            address: address.map(address_words),
            what: kinds::place_tag(&place.tags)
                .into_iter()
                .chain([far])
                .collect(),
            hours: hours_of(place),
            same_hours: place.same_hours,
            contact: contact.take(2).cloned().collect(),
        }
    }

    /// About how high the words are, without the lines between them.
    fn height(&self, size: TextSize, width: f32) -> f32 {
        let high = |words: &str, style| size.height_of(words, style, width);
        let name = high(&self.name, NAME).min(2.0 * size.line(NAME));
        let address = self.address.as_ref().map_or(0.0, |address| {
            let sign = if address.is_err() {
                SIGN + SIGN_GAP
            } else {
                0.0
            };
            let words = address.as_ref().map_or_else(|why| *why, String::as_str);
            size.height_of(words, SMALL, width - sign)
        });
        let what = self.what.iter().map(|words| high(words, SMALL));
        let hours = hours_lines(size, HoursLook::Small, &self.hours, width) as f32;
        let hint = self.same_hours.map(|same| high(hint_words(same), SMALL));
        let whole_lines = (hours + self.contact.len() as f32) * size.line(SMALL);
        name + address + what.chain(hint).sum::<f32>() + whole_lines
    }
}

/// What floats at the top of the map: the clock, the way back and the messages.
fn top_room(messages: &[&str], size: TextSize, map: f32) -> f32 {
    /// The clock and the way back.
    const TOP: f32 = 116.0;
    let height = |words: &&str| message_height(size, words, map - 2.0 * EDGE) + MESSAGE_GAP;
    TOP + top_height(size) - 46.0 + messages.iter().map(height).sum::<f32>()
}

/// The most that a card gets, so that both the messages above it and its pin stay visible.
fn highest_card(messages: &[&str], size: TextSize, map: (f32, f32)) -> f32 {
    /// Between the pin and the lower edge.
    const LEFT: f32 = 60.0;
    (map.1 - top_room(messages, size, map.0) - ABOVE_PIN - LEFT).max(0.0)
}

/// What a marked place needs around it, so that its card fits above it and below the messages: left,
/// top, right, bottom.
pub fn room(
    place: &Place,
    address: Option<&PinAddress>,
    messages: &[&str],
    size: TextSize,
    map: (f32, f32),
) -> [f32; 4] {
    const LINE: f32 = 20.0;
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
    let hours = hours_lines(
        TextSize::NORMAL,
        HoursLook::Small,
        &hours_of(place),
        CARD - 2.0 * INSIDE,
    );
    let contact = has(&["phone", "contact:phone", "website", "contact:website"]).min(2);
    let hint = usize::from(place.same_hours.is_some());
    let address_line = usize::from(address.is_some());
    let lines = name + (2 + address_line + hours + hint + contact) as f32;
    let rules = usize::from(hours > 0) + usize::from(contact > 0);
    let replace = if can_replace(place) {
        COMPACT_HEIGHT + 8.0
    } else {
        0.0
    };
    let mut card =
        2.0 * INSIDE + 12.0 + COMPACT_HEIGHT + replace + lines * LINE + rules as f32 * 12.0;
    if size.is_large() {
        let about = About::new(place, address);
        let height = |size| about.height(size, card_width(size, map.0) - 2.0 * INSIDE);
        let button = size.high(COMPACT_HEIGHT, NAME) - COMPACT_HEIGHT;
        let buttons = if can_replace(place) { 2.0 } else { 1.0 };
        card += (height(size) - height(TextSize::NORMAL)).max(0.0) + buttons * button;
        card = card.min(highest_card(messages, size, map));
    }
    let top = top_room(messages, size, map.0);
    [48.0, top + card + ABOVE_PIN, 48.0, 90.0]
}

/// The hours on the card. More of them hardly ever help to recognise a place.
fn hours_of(place: &Place) -> Vec<Hours> {
    const LINES: usize = 4;
    const LETTERS: usize = 80;
    match (&place.hours, place.tags.get("opening_hours")) {
        (Some(rules), _) => {
            let mut all = facts::hours(rules);
            all.truncate(LINES);
            facts::as_they_are(&all)
        }
        // Not in an ordinary form, so as it is on the map.
        (None, Some(tag)) => {
            let mut words: String = tag.chars().take(LETTERS).collect();
            if words.len() < tag.len() {
                words.push('…');
            }
            vec![Hours::same(String::new(), words)]
        }
        (None, None) => Vec::new(),
    }
}

/// Only a point can be deleted, and not a building that also is a shop.
fn can_replace(place: &Place) -> bool {
    place.object.kind == ObjectType::Node
}

pub fn screen(s: &State, ui: &Ui, ticket_id: &str) -> El {
    let t = &ui.theme;
    let draft = s.draft(ticket_id);
    let ticket = s.any_ticket(ticket_id);
    let sign = ticket.and_then(|ticket| facts::name(&ticket.facts));
    let hint = match sign {
        Some(name) if draft.placing.is_some() => format!("Where is the door of {name}?"),
        None if draft.placing.is_some() => "Where is its door?".into(),
        Some(name) => format!("Which place is {name}?"),
        None => "Which place is it?".into(),
    };
    let id = ticket_id.to_owned();
    let buttons = if draft.placing.is_some() {
        let cancel = raised(t, plain_button(t, "stop-placing", "Cancel").px(22.0));
        let put = map_button(t, "put-here", "Put it here")
            .grow(1.0)
            .flex_basis(0.0);
        Some(
            row()
                .child(cancel.on_press(|s: &mut State| s.stop_placing()))
                .child(put.on_press(move |s: &mut State, tx: &mut Tx| s.put_here(&id, tx))),
        )
    } else if draft.object.is_some() {
        // The card has buttons of its own.
        None
    } else {
        Some(
            row().justify_center().child(
                raised(
                    t,
                    plain_button(t, "start-placing", "It's not on the map yet")
                        .px(24.0)
                        .max_w_full(),
                )
                .on_press(move |s: &mut State, tx: &mut Tx| s.start_placing(&id, tx)),
            ),
        )
    };
    el().w_full()
        .h_full()
        .child(map(s, ui, ticket_id, false))
        .child(behind_clock(ui))
        .child(top(ui, "map-back", "Back to the photo", hint))
        .child(
            col()
                .pin(
                    Some(EDGE),
                    Some(ui.top + below_top(t.size)),
                    Some(EDGE),
                    None,
                )
                .child(messages(s, ui, "map", true)),
        )
        .children(buttons.map(|buttons| {
            buttons
                .gap(8.0)
                .pin(Some(EDGE), None, Some(EDGE), Some(ABOVE_CREDIT))
        }))
}

/// Keeps the clock and the battery readable on a map that fills the screen.
pub fn behind_clock(ui: &Ui) -> El {
    el().pin(Some(0.0), Some(0.0), Some(0.0), None)
        .h(ui.top)
        .fill(ui.theme.bg.alpha(0.8))
}

/// The way back from what fills the whole screen.
pub fn round_back(t: &Theme, key: &str, words: &str) -> El {
    raised(
        t,
        el().key(key.to_owned())
            .label(words.to_owned())
            .size(46.0, 46.0)
            .radius(23.0)
            .center(),
    )
    .press_scale(0.95)
    .child(icon(&BACK, 22.0).color(t.text))
    .on_press(|s: &mut State, tx: &mut Tx| s.back(tx))
}

/// The way back, and what to do here or what there is to see.
pub fn top(ui: &Ui, key: &str, back: &str, hint: String) -> El {
    top_with(ui, key, back, hint_of(&ui.theme, hint))
}

/// What there is to do or to see, beside the way back.
pub fn hint_of(t: &Theme, words: String) -> El {
    raised(
        t,
        row()
            .min_h(46.0)
            .px(18.0)
            .py(5.0)
            .gap(8.0)
            .shrink()
            .items_center()
            .radius(23.0),
    )
    .child(shortened(
        t,
        text(words).font(t.font(BODY)).color(t.text).shrink(),
    ))
}

/// The way back, with this beside it.
pub fn top_with(ui: &Ui, key: &str, back: &str, hint: El) -> El {
    let t = &ui.theme;
    row()
        .pin(Some(EDGE), Some(ui.top + 6.0), Some(EDGE), None)
        .gap(8.0)
        .items_start()
        .child(round_back(t, key, back))
        .child(hint)
}

pub fn picker(s: &State, ui: &Ui, id: &str) -> El {
    let area = col().key("below").w_full().grow(1.0).min_h(0.0).px(16.0);
    if !matches!(s.page(), crate::app::Page::Photo {ticket_id, ..} if ticket_id == id) {
        return area;
    }
    area.child(map(s, ui, id, true))
}

/// How many lines the small card has below the name, on a map with this height.
fn preview_lines(size: TextSize, height: f32) -> usize {
    if !size.is_large() {
        return match height {
            230.0.. => 3,
            165.0.. => 2,
            _ => 1,
        };
    }
    // Below the name there have to be at least the pin and the space around the card.
    let left = height - 40.0 - ABOVE_PIN - 24.0 - size.line(NAME);
    (left / size.line(SMALL)).clamp(0.0, 3.0) as usize
}

/// What a marked place needs around it on the map below a photo.
pub fn preview_room((w, h): (f32, f32), size: TextSize) -> [f32; 4] {
    /// With two lines below the name.
    const ABOVE: f32 = 128.0;
    /// The marked pin stays clear of the buttons in the corner.
    const BELOW: f32 = EDGE + TOOL + CHOSEN_PIN / 2.0 + 4.0;
    let side = (card_width(size, w) / 2.0 + EDGE).min(w / 2.0);
    let above = if size.is_large() {
        let lines = preview_lines(size, h) as f32;
        24.0 + size.line(NAME) + lines * size.line(SMALL) + ABOVE_PIN
    } else if preview_lines(size, h) > 2 {
        ABOVE + size.line(SMALL)
    } else {
        ABOVE
    };
    let below = if h < above + BELOW { 40.0 } else { BELOW };
    [side, above.min((h - below).max(0.0)), side, below]
}

/// The buttons on the map below a photo: the whole screen, and a new pin. They are at the bottom
/// left, because cards open above their pins, and the bottom right names the map's authors.
fn tools(s: &State, t: &Theme, ticket_id: &str) -> El {
    let (new, expand) = (ticket_id.to_owned(), ticket_id.to_owned());
    // In the other colours as long as a new place is being put on the map. Another tap ends that.
    let pin = if s.draft(ticket_id).placing.is_some() {
        map_tool(t, "cancel-pin", "Choose existing", &NEW_PIN, true)
            .on_press(|s: &mut State| s.stop_placing())
    } else {
        map_tool(t, "new-pin", "New pin", &NEW_PIN, false)
            .on_press(move |s: &mut State, tx: &mut Tx| s.start_placing(&new, tx))
    };
    let full = map_tool(t, "on-map", "Full map", &EXPAND, false)
        .on_press(move |s: &mut State, tx: &mut Tx| s.expand_map(&expand, tx));
    row()
        .pin(Some(EDGE), None, None, Some(EDGE))
        .gap(8.0)
        .child(full)
        .child(pin)
}

/// The map itself, as large as there is room.
fn map(s: &State, ui: &Ui, ticket_id: &str, inline: bool) -> El {
    let size = s.map_size;
    let id = ticket_id.to_owned();
    let layout_id = id.clone();
    let text_size = ui.theme.size;
    // The room for a card depends on the text size too. With another one, this is another element, so
    // that it tells its size again.
    let measured = el()
        .key(format!("map-size-{text_size:?}"))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .on_layout(move |s: &mut State, [_, _, w, h]| {
            s.size_map(&layout_id, inline, (w, h), text_size);
        });
    let map = el()
        .key(if inline { "place-map" } else { "map" })
        .label("Map")
        .w_full()
        .grow(1.0)
        .h_full()
        .min_h(0.0)
        .clip_rounded(if inline { CARD_RADIUS } else { 0.0 })
        .fill(paper())
        .on_drag(move |s: &mut State, drag: &mut Drag, tx: &mut Tx| {
            s.touch_map(&id, drag, tx);
        })
        .on_magnify(|s: &mut State, pinch: MagnifyEvent, _: &mut Tx| {
            let is_over = pinch.phase == GesturePhase::Ended;
            s.pinch_map((!is_over).then_some((pinch.x, pinch.y)), pinch.delta);
            true
        });
    let mut map = map.child(measured).children(squares(s, &s.map, size));
    let ticket = s.any_ticket(ticket_id);
    if let Some(at) = ticket.and_then(|ticket| visible(s, ticket.location?, 60.0)) {
        let point = blue_point(&ui.theme, at, 24.0);
        map = map.child(point.key("photo-point").label("Where the photo was taken"));
    }
    let has_mark = s.draft(ticket_id).placing.is_some();
    map = map.children(places(s, text_size, ticket, ticket_id, has_mark));
    if has_mark {
        map = map.child(mark(&ui.theme, size));
        const DOOR: &str = "Move the pin to the door";
        let width = size.0 - 40.0;
        // While the mapper moves the pin, only the words of its address change, and nothing else.
        let address = s.address_at(ticket_id, s.map.centre);
        let least = match &address {
            Some(_) => 2.0 * (46.0 + bubble_height(text_size) + ABOVE_MARK + MARK),
            None => 190.0,
        };
        map = map.children(address.map(|found| bubble(&ui.theme, size, &found)));
        if inline && size.1 > least + 2.0 * text_size.more(DOOR, SMALL, width) {
            map = map.child(
                row()
                    .pin(Some(0.0), Some(8.0), Some(0.0), None)
                    .justify_center()
                    .child(
                        raised(&ui.theme, el().px(12.0).py(6.0).radius(15.0)).child(
                            text(DOOR)
                                .font(ui.theme.font(SMALL))
                                .color(ui.theme.text)
                                .align(Align::Center)
                                .max_w(width)
                                .wrap(),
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
    map.child(credit(text_size))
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
pub fn credit(size: TextSize) -> El {
    el().key("map-authors")
        .label("© OpenStreetMap contributors")
        .pin(None, None, Some(0.0), Some(0.0))
        .px(6.0)
        .py(2.0)
        .fill(Color::WHITE.alpha(0.8))
        .child(
            text("© OpenStreetMap contributors")
                .font(size.on_map(Style::new(11.0, 400.0)))
                .color(Color::BLACK),
        )
        .on_press(|s: &mut State, tx: &mut Tx| s.browse(super::COPYRIGHT, tx))
}

/// Where a point is on the map's part of the screen, if it is there or close to it.
pub fn visible(s: &State, at: Location, margin: f32) -> Option<(f32, f32)> {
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
    size: TextSize,
    ticket: Option<&Ticket>,
    ticket_id: &str,
    has_mark: bool,
) -> Vec<El> {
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
            let is_chosen = chosen == Some(place.object);
            Some((place, at, is_chosen, is_likely(place)))
        })
        .collect();
    // The closest ones come first already.
    shown.sort_by_key(|(_, _, is_chosen, is_likely)| (!is_chosen, !is_likely));

    let has_icons = s.map.zoom >= ICONS;
    let half = if has_icons { PIN / 2.0 } else { DOT / 2.0 };
    // What a name must not cover, as left, top, right and bottom.
    let mut taken: Vec<[f32; 4]> = shown
        .iter()
        .map(|(_, (x, y), ..)| [x - half, y - half, x + half, y + half])
        .collect();
    if has_mark {
        let (x, y) = (s.map_size.0 / 2.0, s.map_size.1 / 2.0);
        taken.push([x - 17.0, y - MARK, x + 17.0, y]);
        if s.address_at(ticket_id, s.map.centre).is_some() {
            // As wide as most addresses, so that names don't come and go with each house.
            let (side, bottom) = (BUBBLE / 2.0, y - MARK - ABOVE_MARK);
            taken.push([x - side, bottom - bubble_height(size), x + side, bottom]);
        }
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
            None => on_pin(kinds::place_tag(&place.tags).unwrap_or_default()),
        };
        if name.is_empty() {
            continue;
        }
        let half = if *is_chosen { CHOSEN_PIN / 2.0 } else { half };
        names.extend(label_beside(
            size,
            place.object,
            name,
            ((*x, *y), half),
            &mut taken,
        ));
    }
    // The most important one is drawn last, above the others.
    names.extend(pins.into_iter().rev());
    names
}

/// A tag has no spaces, so a long one goes on below its key.
pub fn on_pin(tag: String) -> String {
    if label_size(TextSize::NORMAL, &tag).0 < LABEL_WIDTH {
        tag
    } else {
        tag.replacen('=', "=\n", 1)
    }
}

/// About how much room a name takes, in one or two lines.
fn label_size(size: TextSize, name: &str) -> (f32, f32) {
    let grown = label_growth(size);
    let width = name.chars().count() as f32 * 6.0 + 6.0;
    if width <= LABEL_WIDTH {
        (width * grown, 16.0 * grown)
    } else {
        (LABEL_WIDTH * grown, 29.0 * grown)
    }
}

fn label_growth(size: TextSize) -> f32 {
    (size.on_map(LABEL).size / LABEL.size).max(1.0)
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

/// The name of a place where it covers nothing that is `taken`, if there is such a spot.
pub fn label_beside(
    size: TextSize,
    object: ObjectId,
    name: String,
    (at, half): ((f32, f32), f32),
    taken: &mut Vec<[f32; 4]>,
) -> Option<El> {
    let overlaps = |area: &[f32; 4]| {
        let hits = |other: &[f32; 4]| {
            area[0] < other[2] && other[0] < area[2] && area[1] < other[3] && other[1] < area[3]
        };
        taken.iter().any(hits)
    };
    let free = label_areas(at, half, label_size(size, &name));
    let area = free.into_iter().find(|area| !overlaps(area))?;
    taken.push(area);
    Some(label(size, object, name, area))
}

fn label(size: TextSize, object: ObjectId, name: String, [left, top, right, _]: [f32; 4]) -> El {
    col()
        .key(format!("name-{object}"))
        .absolute(left, top)
        .w(right - left)
        .items_center()
        .child(
            el().px(3.0)
                .radius(4.0)
                .fill(Color::WHITE.alpha(0.92))
                .child(
                    text(name)
                        .font(size.on_map(LABEL))
                        .color(Color::srgb_u8(0x20, 0x21, 0x24))
                        .max_w(LABEL_WIDTH * label_growth(size))
                        .align(Align::Center)
                        .wrap()
                        .max_lines(2),
                ),
        )
}

fn pin(place: &Place, (x, y): (f32, f32), is_chosen: bool, has_icon: bool) -> El {
    let side = match (is_chosen, has_icon) {
        (true, _) => CHOSEN_PIN,
        (_, true) => PIN,
        (_, false) => DOT,
    };
    place_pin(kind_of(&place.tags), side, is_chosen)
        .key(format!("dot-{}", place.object))
        // Without a role like this one, Rune leaves out what is selected.
        .role("listitem")
        .a11y_selected(is_chosen)
        .label(place_name(place))
        .absolute(x - side / 2.0, y - side / 2.0)
}

/// Where the photo says it was taken, or where the mapper is. It is somewhere within `reach`.
pub fn blue_point(t: &Theme, (x, y): (f32, f32), reach: f32) -> El {
    let blue = t.photo_point;
    el().absolute(x - reach, y - reach)
        .size(2.0 * reach, 2.0 * reach)
        .radius(reach)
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
fn mark(t: &Theme, size: (f32, f32)) -> El {
    let red = t.moving_pin;
    let (x, y) = (size.0 / 2.0, size.1 / 2.0);
    col()
        .key("pin")
        .absolute(x - 17.0, y - MARK)
        .size(34.0, MARK)
        .items_center()
        .child(floating(el().size(34.0, 34.0).radius(17.0).fill(red)).border(4.0, Color::WHITE))
        .child(el().size(3.5, 18.0).fill(red))
}

/// About how wide the address of a new pin is, and the space around its words.
const BUBBLE: f32 = 150.0;
const BUBBLE_PADDING: (f32, f32) = (14.0, 7.0);
/// The sign of a warning on the map.
const SIGN: f32 = 16.0;
const SIGN_GAP: f32 = 5.0;

/// With both of its lines.
fn bubble_height(size: TextSize) -> f32 {
    2.0 * BUBBLE_PADDING.1 + size.line(CHOSEN) + size.line(SMALL)
}

/// The address that a new pin gets, right above it.
fn bubble(t: &Theme, map: (f32, f32), found: &PinAddress) -> El {
    let (first, second) = match found {
        PinAddress::One(address) => (address.clone(), None),
        PinAddress::Nearest(address, all) => {
            let second = format!("Nearest of {all} in this building");
            (address.clone(), Some(second))
        }
        PinAddress::NotOnBuilding => ("No address".into(), Some("This building has none".into())),
        PinAddress::Outside => ("No address".into(), Some("Outside a building".into())),
    };
    let is_missing = matches!(found, PinAddress::NotOnBuilding | PinAddress::Outside);
    let height = bubble_height(t.size);
    // On a small map, it covers the upper end of the pin.
    let bottom = (map.1 / 2.0 + MARK + ABOVE_MARK).min(map.1 - height - 4.0);
    let line = |words: String, font, color| {
        text(words)
            .font(t.font(font))
            .color(color)
            .align(Align::Center)
            .min_w(0.0)
            .truncate()
    };
    let first = row()
        .max_w_full()
        .items_center()
        .gap(SIGN_GAP)
        .children(is_missing.then(|| warning(t, SIGN)))
        .child(line(first, CHOSEN, t.text));
    let words = raised(t, col())
        .max_w((map.0 - 2.0 * EDGE).max(0.0))
        .px(BUBBLE_PADDING.0)
        .py(BUBBLE_PADDING.1)
        .radius(CARD_RADIUS)
        .items_center()
        .child(first)
        .children(second.map(|words| line(words, SMALL, t.text_secondary)));
    let arrow = row()
        .pin(Some(0.0), None, Some(0.0), Some(-6.0))
        .justify_center()
        .child(
            el().size(14.0, 14.0)
                .rotate(std::f32::consts::FRAC_PI_4)
                .fill(t.raised),
        );
    row()
        .pin(Some(0.0), None, Some(0.0), Some(bottom))
        .justify_center()
        .child(
            col()
                .key("pin-address")
                // The arrow is half behind it.
                .child(arrow)
                .child(words),
        )
}

/// The address on a card, or a warning that there is none.
fn address_line(t: &Theme, address: Result<String, &'static str>) -> El {
    let sign = address.is_err().then(|| warning(t, SIGN));
    let words = address.unwrap_or_else(str::to_owned);
    let words = text(words).font(t.font(SMALL)).color(t.text);
    row()
        .w_full()
        .items_center()
        .gap(SIGN_GAP)
        .children(sign)
        .child(words.grow(1.0).min_w(0.0).wrap())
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
    let width = card_width(t.size, size.0);
    let Some((x, y)) = visible(s, place.location, CHOSEN_PIN) else {
        return Vec::new();
    };
    let address = s.address_of(ticket_id, place);
    if inline {
        let expand = ticket_id.to_owned();
        let line = |words: String, color| {
            text(words)
                .font(t.font(SMALL))
                .color(color)
                .grow(1.0)
                .min_w(0.0)
                .truncate()
        };
        let most = preview_lines(t.size, size.1);
        // With little room, all of it shares a line.
        let about = place_details(
            place,
            address.as_ref().filter(|_| most < 3),
            "from the photo",
        );
        let missing = address
            .as_ref()
            .and_then(|found| address_words(found).err());
        let own_line = address.as_ref().filter(|_| most > 2 || missing.is_some());
        let own_line = own_line.map(|found| {
            row()
                .w_full()
                .items_center()
                .gap(SIGN_GAP)
                .children(missing.map(|_| warning(t, SIGN)))
                .child(line(
                    address_words(found).unwrap_or_else(str::to_owned),
                    t.text,
                ))
        });
        let plain = |words: String| row().w_full().child(line(words, t.text_secondary));
        let likely = ticket.is_some_and(|t| {
            t.place.is_none() && crate::review::initial_object(t) == Some(place.object)
        });
        let preview = raised(t, col().w(width).px(12.0).py(8.0).radius(CARD_RADIUS))
            .child(
                row()
                    .w_full()
                    .items_center()
                    .gap(6.0)
                    .child(
                        text(place_name(place))
                            .font(t.font(NAME))
                            .color(t.text)
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate(),
                    )
                    .children(
                        likely.then(|| text("likely").font(t.font(SMALL)).color(t.text_secondary)),
                    ),
            )
            .children(
                [
                    own_line,
                    Some(plain(about)),
                    place_hint(place).map(|words| plain(words.to_owned())),
                ]
                .into_iter()
                .flatten()
                .take(most),
            )
            .key("preview")
            .label(format!("{}: more on the full map", place_name(place)))
            .on_press(move |s: &mut State, tx: &mut Tx| s.expand_map(&expand, tx));
        return popup(t, size, width, (x, y), place.object, preview);
    }
    let about = About::new(place, address.as_ref());
    let mut lines = col().w_full().gap(3.0).child(
        text(about.name)
            .font(t.font(NAME))
            .color(t.text)
            .w_full()
            .wrap()
            .max_lines(2),
    );
    lines = lines.children(about.address.map(|address| address_line(t, address)));
    lines = lines.children(about.what.into_iter().map(|words| small(t, words)));
    if !about.hours.is_empty() {
        let hours = hours(t, HoursLook::Small, &about.hours);
        lines = lines.child(line(t)).child(hours);
    }
    lines = lines.children(about.same_hours.map(|same| hint(t, same)));
    if !about.contact.is_empty() {
        lines = lines.child(line(t));
        for value in about.contact {
            lines = lines.child(
                text(value)
                    .font(t.font(SMALL))
                    .color(t.text)
                    .w_full()
                    .truncate(),
            );
        }
    }
    let card = col().w(width).padding(INSIDE).gap(12.0).radius(CARD_RADIUS);
    // The buttons stay on the screen, however much there is to read.
    let (card, lines) = if t.size.is_large() {
        let most = highest_card(&s.messages(), t.size, size);
        let area = col()
            .key("card-words")
            .w_full()
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec::default());
        (card.max_h(most), area.child(lines))
    } else {
        (card, lines)
    };
    let known = ticket.and_then(|ticket| ticket.place.as_ref()?.object);
    let id = ticket_id.to_owned();
    let (object, old) = (place.object, id.clone());
    let words = if known == Some(place.object) {
        "Keep this place"
    } else {
        "Use this place"
    };
    let height = t.size.high(COMPACT_HEIGHT, NAME);
    let content = raised(t, card)
        .child(lines)
        .child(
            col()
                .w_full()
                .gap(8.0)
                .child(
                    button(t, "use-place", words)
                        .min_h(height)
                        .on_press(move |s: &mut State, tx: &mut Tx| s.use_place(&id, object, tx)),
                )
                .children(can_replace(place).then(|| {
                    plain_button(t, "replace-place", "Replace this place")
                        .w_full()
                        .min_h(height)
                        .fill(t.control_track)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            s.replace_place(&old, object, tx)
                        })
                })),
        )
        // A tap on the card is not a tap on the map.
        .on_press(|_: &mut State| {});
    popup(t, size, width, (x, y), place.object, content)
}

/// A card whose arrow points to what is at this point.
pub fn popup(
    t: &Theme,
    size: (f32, f32),
    width: f32,
    (x, y): (f32, f32),
    object: ObjectId,
    content: El,
) -> Vec<El> {
    let left = (x - width / 2.0).clamp(EDGE, (size.0 - width - EDGE).max(EDGE));
    let tip = ((x - left) / width).clamp(0.0, 1.0);
    let arrow = el()
        .absolute(x - left - 8.0, 0.0)
        .size(16.0, 16.0)
        .rotate(std::f32::consts::FRAC_PI_4)
        .fill(t.raised);
    vec![
        col()
            .key(format!("card-{object}"))
            .pin(Some(left), None, None, Some(size.1 - y + ABOVE_PIN))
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
fn hint_words(same: bool) -> &'static str {
    if same {
        "✓ Same hours as on the sign"
    } else {
        "Other hours than on the sign"
    }
}

fn hint(t: &Theme, same: bool) -> El {
    let color = if same { t.text } else { t.text_secondary };
    text(hint_words(same))
        .font(t.font(SMALL))
        .color(color)
        .pt(2.0)
        .w_full()
        .wrap()
}

/// Which pin a place gets.
pub fn kind_of(tags: &Tags) -> PlaceKind {
    let tag = |key: &str| tags.get(key).map_or("", String::as_str);
    let is_health = matches!(
        tag("amenity"),
        "clinic" | "dentist" | "doctors" | "hospital" | "pharmacy" | "veterinary"
    );
    if is_health || tags.contains_key("healthcare") {
        return PlaceKind::Health;
    }
    match (tag("amenity"), tag("shop")) {
        ("restaurant" | "cafe" | "fast_food" | "bar" | "pub" | "ice_cream" | "food_court", _)
        | (_, "bakery" | "pastry" | "confectionery" | "coffee" | "tea") => PlaceKind::Food,
        (_, "hairdresser" | "beauty" | "massage" | "cosmetics" | "tattoo") => PlaceKind::Beauty,
        (_, shop) if !shop.is_empty() => PlaceKind::Shop,
        ("bank" | "post_office", _) => PlaceKind::Office,
        _ if tags.contains_key("office") || tags.contains_key("craft") => PlaceKind::Office,
        _ => PlaceKind::Other,
    }
}
