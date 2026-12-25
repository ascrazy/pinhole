//! A map to move under a fixed mark, for the position of a new place or of a photo.

use osm_companion_api::{Location, kinds};
use rune::{Color, Drag, El, Phase, TextStyle, Tx, col, el, row, text};

use super::{SMALL, back, button, soft};
use crate::{
    app::{Point, State, Ui},
    review::place_name,
};

pub const ENTRANCE: &str = "Move the map until the entrance is under the mark.";
const DOT: f32 = 12.0;
/// From here on there is room for names.
const NAMES: u8 = 18;

pub fn screen(s: &State, ui: &Ui, ticket_id: &str, what: Point) -> El {
    let t = &ui.theme;
    let (hint, words) = match what {
        Point::NewPlace => (ENTRANCE, "Put it here"),
        Point::Photo => (
            "Move the map until the mark is where you stood.",
            "I was here",
        ),
        Point::Existing => ("Tap the place that is on the photo.", "Use this place"),
    };
    let use_it = button(t, "use-position", words);
    let use_it = if what == Point::Existing && s.draft(ticket_id).object.is_none() {
        use_it.opacity(0.35)
    } else {
        use_it.on_press(|s: &mut State, tx: &mut Tx| s.use_position(tx))
    };
    col()
        .w_full()
        .h_full()
        .gap(8.0)
        .child(back(t, "map", "Photo"))
        .child(col().w_full().px(16.0).child(soft(t, hint)))
        .child(map(s, ui, ticket_id, what))
        .child(col().w_full().px(16.0).pb(16.0).child(use_it))
}

/// The map itself, as large as there is room.
pub fn map(s: &State, ui: &Ui, ticket_id: &str, what: Point) -> El {
    let size = s.map_size;
    let mut map = el()
        .key("map")
        .label("Map")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .clip_rounded(0.0)
        .fill(ui.theme.control_track)
        .on_layout(|s: &mut State, [_, _, w, h]| {
            if s.map_size != (w, h) {
                s.map_size = (w, h);
                s.want_tiles();
            }
        })
        .on_drag(|s: &mut State, drag: &mut Drag, _: &mut Tx| {
            if drag.phase == Phase::Down {
                s.grabbed = s.map;
            }
            let view = s.grabbed.dragged(drag.dx, drag.dy);
            s.move_map(view);
        });
    for (tile, x, y) in s.map.tiles(size) {
        if let Some(image) = s.tiles.get(&tile) {
            let square = el()
                .key(format!("tile-{}-{}-{}", tile.z, tile.x, tile.y))
                .absolute(x, y)
                .size(256.0, 256.0);
            map = map.child(square.pixels(image.pixels()));
        }
    }
    let at = |location: Location| {
        let (x, y) = s.map.position(size, location);
        let visible = (-60.0..size.0 + 60.0).contains(&x) && (-20.0..size.1 + 20.0).contains(&y);
        visible.then_some((x, y))
    };
    let ticket = s.any_ticket(ticket_id);
    let likely: Vec<_> = ticket
        .and_then(|ticket| ticket.suggestion.as_ref())
        .filter(|_| what == Point::Existing)
        .into_iter()
        .flat_map(|suggestion| suggestion.places.iter().take(3))
        .map(|place| place.object)
        .collect();
    let known = || ticket?.place.as_ref()?.object;
    let marked = s.draft(ticket_id).object.or_else(known);
    let chosen = marked.filter(|_| what == Point::Existing);
    let mut near: Vec<_> = s.near.get(ticket_id).into_iter().flatten().collect();
    // The likely ones are drawn last, so a tap between two places finds them.
    near.sort_by_key(|place| likely.contains(&place.object));
    for place in near {
        let Some((x, y)) = at(place.location) else {
            continue;
        };
        let is_chosen = chosen == Some(place.object);
        let color = if is_chosen { mark() } else { Color::BLACK };
        map = map.child(dot(x, y, color));
        if what == Point::Existing {
            // A finger needs more room than the dot has.
            let (id, object) = (ticket_id.to_owned(), place.object);
            let target = el()
                .key(format!("dot-{object}"))
                .label(place_name(place))
                .absolute(x - 16.0, y - 16.0)
                .size(32.0, 32.0);
            map = map.child(target.on_press(move |s: &mut State| s.mark_place(&id, object)));
        }
        if s.map.zoom >= NAMES || is_chosen || likely.contains(&place.object) {
            let name = match place.tags.get("name") {
                Some(_) => place_name(place),
                None => kinds::place_label(&place.tags).unwrap_or_default(),
            };
            map = map.child(label(x, y, name));
        }
    }
    if let Some((x, y)) = ticket.and_then(|ticket| at(ticket.location?)) {
        map = map
            .child(dot(x, y, Color::srgb_u8(0x1a, 0x73, 0xe8)))
            .child(label(x, y, "photo".into()));
    }
    if what != Point::Existing {
        map = map.child(pin(size));
    }
    map.child(zoom(ui)).child(
        // Asked for by everyone who shows this map.
        el().pin(None, Some(0.0), Some(0.0), None)
            .px(6.0)
            .py(2.0)
            .fill(Color::WHITE.alpha(0.8))
            .child(
                text("© OpenStreetMap contributors")
                    .font(TextStyle::new(11.0, 400.0))
                    .color(Color::BLACK),
            ),
    )
}

/// The colour of what the mapper chooses.
fn mark() -> Color {
    Color::srgb_u8(0xd9, 0x30, 0x25)
}

fn dot(x: f32, y: f32, color: Color) -> El {
    el().absolute(x - DOT / 2.0, y - DOT / 2.0)
        .size(DOT, DOT)
        .radius(DOT / 2.0)
        .fill(color)
        .border(2.0, Color::WHITE)
}

fn label(x: f32, y: f32, words: String) -> El {
    el().absolute(x + DOT, y - 9.0)
        .px(4.0)
        .radius(4.0)
        .fill(Color::WHITE.alpha(0.85))
        .child(
            text(words)
                .font(TextStyle::new(11.0, 600.0))
                .color(Color::BLACK),
        )
}

/// The mark in the middle. Its lower end is the position.
fn pin(size: (f32, f32)) -> El {
    let (x, y) = (size.0 / 2.0, size.1 / 2.0);
    col()
        .key("pin")
        .absolute(x - 13.0, y - 40.0)
        .size(26.0, 40.0)
        .items_center()
        .child(
            el().size(26.0, 26.0)
                .radius(13.0)
                .fill(mark())
                .border(3.0, Color::WHITE),
        )
        .child(el().size(3.0, 14.0).fill(mark()))
}

fn zoom(ui: &Ui) -> El {
    let t = &ui.theme;
    let step = |key: &str, words: &str, by: i8| {
        el().key(key.to_owned())
            .label(if by > 0 { "Closer" } else { "Farther" })
            .size(44.0, 44.0)
            .center()
            .radius(12.0)
            .fill(t.bg)
            .child(
                text(words.to_owned())
                    .font(TextStyle::new(22.0, 600.0))
                    .color(t.text),
            )
            .on_press(move |s: &mut State| s.move_map(s.map.zoomed(by)))
    };
    row()
        .pin(None, Some(12.0), None, Some(12.0))
        .gap(8.0)
        .child(step("farther", "−", -1))
        .child(step("closer", "+", 1))
        .font(SMALL)
}
