//! Where to draw the squares of a web map so that a point is in the middle.

use std::f64::consts::PI;

use pinhole_core::data::{Bounds, Location};

/// Side of a square in points, at its own zoom.
const TILE: f64 = 256.0;
/// The zooms for which there are squares.
const LEVELS: (u8, u8) = (0, 19);
/// Closer than the closest squares, which are drawn larger then. Doors stand further apart there.
pub const CLOSEST: f64 = 20.2;
/// How far out the mapper can go. Farther out, no door can be found.
pub const FARTHEST: f64 = 13.0;
/// The same where no door is looked for, but all that a changeset touched. It can be in several countries.
pub const WORLD: f64 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileId {
    pub z: u8,
    pub x: u32,
    pub y: u32,
}

impl TileId {
    /// The square that a point is in.
    pub fn of(at: Location, z: u8) -> Self {
        let most = f64::from((1u32 << z) - 1);
        let (x, y) = project(at, z.into());
        let index = |at: f64| (at / TILE).floor().clamp(0.0, most) as u32;
        Self {
            z,
            x: index(x),
            y: index(y),
        }
    }

    /// Its north-west corner, which the squares next to it share.
    pub fn corner(self) -> Location {
        let at = |index: u32| f64::from(index) * TILE;
        unproject((at(self.x), at(self.y)), self.z.into())
    }
}

/// A square to fetch, and how it will be drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    pub id: TileId,
    /// Without its colours, behind the place of a photo.
    pub is_quiet: bool,
}

impl Piece {
    pub fn colored(id: TileId) -> Self {
        let is_quiet = false;
        Self { id, is_quiet }
    }

    pub fn quiet(id: TileId) -> Self {
        let is_quiet = true;
        Self { id, is_quiet }
    }
}

/// A square and where it is on the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tile {
    pub id: TileId,
    pub x: f32,
    pub y: f32,
    pub side: f32,
}

/// The part of the map on the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub centre: Location,
    /// As in web maps: one more shows everything twice as large.
    pub zoom: f64,
}

/// Width of the world in points.
fn world(zoom: f64) -> f64 {
    TILE * zoom.exp2()
}

/// Points from the north-west corner of the world.
fn project(at: Location, zoom: f64) -> (f64, f64) {
    let lat = at.lat.clamp(-85.0, 85.0).to_radians();
    let x = (at.lon + 180.0) / 360.0;
    let y = (1.0 - (lat.tan() + 1.0 / lat.cos()).ln() / PI) / 2.0;
    (x * world(zoom), y * world(zoom))
}

fn unproject((x, y): (f64, f64), zoom: f64) -> Location {
    let (x, y) = (x / world(zoom), y / world(zoom));
    Location {
        lat: (PI * (1.0 - 2.0 * y)).sinh().atan().to_degrees(),
        lon: x * 360.0 - 180.0,
    }
}

impl Default for View {
    /// All of Warsaw's centre.
    fn default() -> Self {
        Self {
            centre: Location {
                lat: 52.23,
                lon: 21.01,
            },
            zoom: FARTHEST,
        }
    }
}

impl View {
    /// As close as possible with all of an area on the screen, but not closer than a few streets.
    pub fn fitting(area: Bounds, size: (f32, f32)) -> Self {
        const ROOM: f32 = 32.0;
        const STREETS: f64 = 17.0;
        let corner = |lat, lon| project(Location { lat, lon }, 0.0);
        let (left, top) = corner(area.north, area.west);
        let (right, bottom) = corner(area.south, area.east);
        // A single point has no size, and fits at any zoom.
        let fit =
            |length: f64, screen: f32| (f64::from(screen - 2.0 * ROOM).max(1.0) / length).log2();
        let zoom = fit(right - left, size.0).min(fit(bottom - top, size.1));
        Self {
            centre: unproject(((left + right) / 2.0, (top + bottom) / 2.0), 0.0),
            zoom: zoom.clamp(0.0, STREETS),
        }
    }

    /// Where a point is on a screen of this size, from its top left corner.
    pub fn position(&self, size: (f32, f32), at: Location) -> (f32, f32) {
        let (cx, cy) = project(self.centre, self.zoom);
        let (x, y) = project(at, self.zoom);
        (
            size.0 / 2.0 + (x - cx) as f32,
            size.1 / 2.0 + (y - cy) as f32,
        )
    }

    /// The point of the map that is here on the screen.
    pub fn location(&self, size: (f32, f32), at: (f32, f32)) -> Location {
        self.dragged(size.0 / 2.0 - at.0, size.1 / 2.0 - at.1)
            .centre
    }

    /// How many points on the screen a metre is.
    pub fn per_metre(&self) -> f32 {
        const AROUND_THE_WORLD: f64 = 40_075_017.0;
        let here = AROUND_THE_WORLD * self.centre.lat.to_radians().cos();
        (world(self.zoom) / here) as f32
    }

    /// The view after the map was dragged by this much.
    pub fn dragged(&self, dx: f32, dy: f32) -> Self {
        let (x, y) = project(self.centre, self.zoom);
        let centre = (x - f64::from(dx), y - f64::from(dy));
        Self {
            centre: unproject(centre, self.zoom),
            zoom: self.zoom,
        }
    }

    /// The view after zooming, not farther out than `farthest`. What was at this point of the screen stays
    /// there.
    pub fn zoomed(&self, size: (f32, f32), by: f64, at: (f32, f32), farthest: f64) -> Self {
        // It can start farther out, and then does not jump.
        let zoom = (self.zoom + by).clamp(farthest.min(self.zoom), CLOSEST);
        let from_centre = (size.0 / 2.0 - at.0, size.1 / 2.0 - at.1);
        let there = self.dragged(from_centre.0, from_centre.1).centre;
        Self {
            centre: there,
            zoom,
        }
        .dragged(-from_centre.0, -from_centre.1)
    }

    /// Moves the map so that a point has this much room around it: left, top, right and bottom.
    pub fn with_room(&self, size: (f32, f32), at: Location, room: [f32; 4]) -> Self {
        let (x, y) = self.position(size, at);
        let move_by = |at: f32, before: f32, after: f32, length: f32| {
            // On a small screen, the room before it counts.
            at.min(length - after).max(before) - at
        };
        self.dragged(
            move_by(x, room[0], room[2], size.0),
            move_by(y, room[1], room[3], size.1),
        )
    }

    /// The zoom whose squares are closest to their own size.
    fn level(&self) -> u8 {
        self.zoom.round().clamp(LEVELS.0.into(), LEVELS.1.into()) as u8
    }

    fn side(&self, level: u8) -> f64 {
        TILE * (self.zoom - f64::from(level)).exp2()
    }

    pub fn tile(&self, size: (f32, f32), id: TileId) -> Tile {
        let (cx, cy) = project(self.centre, self.zoom);
        let side = self.side(id.z);
        Tile {
            id,
            x: (f64::from(id.x) * side - cx + f64::from(size.0) / 2.0) as f32,
            y: (f64::from(id.y) * side - cy + f64::from(size.1) / 2.0) as f32,
            side: side as f32,
        }
    }

    /// The squares that cover the screen, nearest to the middle first.
    pub fn tiles(&self, size: (f32, f32)) -> Vec<Tile> {
        let (z, (cx, cy)) = (self.level(), project(self.centre, self.zoom));
        let side = self.side(z);
        let most = (1u32 << z) - 1;
        let range = |middle: f64, length: f32| {
            let index = |at: f64| ((at / side).floor().max(0.0) as u32).min(most);
            let half = f64::from(length) / 2.0;
            index(middle - half)..=index(middle + half)
        };
        let mut tiles = Vec::new();
        for x in range(cx, size.0) {
            for y in range(cy, size.1) {
                tiles.push(self.tile(size, TileId { z, x, y }));
            }
        }
        let away = |tile: &Tile| {
            let half = tile.side / 2.0;
            (tile.x + half - size.0 / 2.0).hypot(tile.y + half - size.1 / 2.0)
        };
        tiles.sort_by(|a, b| away(a).total_cmp(&away(b)));
        tiles
    }

    /// Squares of other zooms that cover a part of the screen, from coarse to fine. They stand in
    /// until the right ones are there.
    pub fn stand_ins(
        &self,
        size: (f32, f32),
        known: impl IntoIterator<Item = TileId>,
    ) -> Vec<Tile> {
        let level = self.level();
        let is_close = |id: &TileId| id.z != level && id.z + 3 >= level && id.z <= level + 1;
        let is_visible = |tile: &Tile| {
            let on = |at: f32, length: f32| at < length && at + tile.side > 0.0;
            on(tile.x, size.0) && on(tile.y, size.1)
        };
        let mut tiles: Vec<_> = known
            .into_iter()
            .filter(is_close)
            .map(|id| self.tile(size, id))
            .filter(is_visible)
            .collect();
        tiles.sort_by_key(|tile| (tile.id.z, tile.id.x, tile.id.y));
        tiles
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: Location = Location {
        lat: 52.2297,
        lon: 21.0122,
    };
    const SIZE: (f32, f32) = (360.0, 500.0);

    fn view(zoom: f64) -> View {
        View { centre: HERE, zoom }
    }

    fn close(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).hypot(a.1 - b.1) < 0.1
    }

    #[test]
    fn squares_have_the_usual_numbers() {
        // From the formula in the OpenStreetMap wiki.
        let tile = view(18.0).tiles(SIZE)[0];
        let id = TileId {
            z: 18,
            x: 146_372,
            y: 86_317,
        };
        assert_eq!((tile.id, tile.side), (id, 256.0));
        assert!((-256.0..=180.0).contains(&tile.x) && (-256.0..=250.0).contains(&tile.y));
    }

    #[test]
    fn the_screen_is_covered_at_every_zoom() {
        let mut zoom = FARTHEST;
        while zoom <= CLOSEST {
            let tiles = view(zoom).tiles(SIZE);
            let edge = |of: fn(&Tile) -> f32, pick: fn(f32, f32) -> f32| {
                tiles.iter().map(of).reduce(pick).unwrap_or_default()
            };
            assert!(edge(|t| t.x, f32::min) <= 0.0 && edge(|t| t.y, f32::min) <= 0.0);
            assert!(edge(|t| t.x + t.side, f32::max) >= SIZE.0);
            assert!(edge(|t| t.y + t.side, f32::max) >= SIZE.1);
            assert!(tiles.len() <= 20, "{} at {zoom}", tiles.len());
            // Neither blurry nor tiny, as far as there are squares.
            let side = tiles[0].side;
            assert!(
                (181.0..=363.0).contains(&side) || zoom > 19.5,
                "{side} at {zoom}"
            );
            zoom += 0.25;
        }
    }

    #[test]
    fn dragging_moves_the_map_with_the_finger() {
        let start = view(19.0);
        assert_eq!(start.position(SIZE, HERE), (180.0, 250.0));
        let moved = start.dragged(30.0, -40.0);
        assert!(close(moved.position(SIZE, HERE), (210.0, 210.0)));
        assert!(moved.centre.lon < HERE.lon && moved.centre.lat < HERE.lat);
    }

    #[test]
    fn zooming_keeps_what_is_between_the_fingers() {
        let finger = (90.0, 400.0);
        let start = view(18.0);
        // What is under the finger is the centre after dragging it there.
        let there = start
            .dragged(SIZE.0 / 2.0 - finger.0, SIZE.1 / 2.0 - finger.1)
            .centre;
        for by in [0.4, 1.7, -2.0, 9.0, -9.0] {
            let zoomed = start.zoomed(SIZE, by, finger, FARTHEST);
            assert!(close(zoomed.position(SIZE, there), finger), "{by}");
            assert!((FARTHEST..=CLOSEST).contains(&zoomed.zoom));
        }
        // From farther out than that, the map comes closer without a jump.
        let zoom = |by| view(1.0).zoomed(SIZE, by, finger, WORLD).zoom;
        assert_eq!((zoom(0.5), zoom(-0.5)), (1.5, 1.0));
    }

    #[test]
    fn an_area_fits_on_the_screen() {
        let around = |degrees: f64| {
            let area = Bounds {
                south: HERE.lat - degrees,
                west: HERE.lon - degrees,
                north: HERE.lat + degrees,
                east: HERE.lon + degrees,
            };
            (View::fitting(area, SIZE), area)
        };
        assert_eq!(around(0.0).0.zoom, 17.0);
        for degrees in [0.001, 0.1, 20.0] {
            let (view, area) = around(degrees);
            let at = |lat, lon| view.position(SIZE, Location { lat, lon });
            let (left, top) = at(area.north, area.west);
            let (right, bottom) = at(area.south, area.east);
            assert!(left > 30.0 && top > 30.0, "{degrees}: {left} {top}");
            assert!(right < SIZE.0 - 30.0 && bottom < SIZE.1 - 30.0);
            assert!((1..=12).contains(&view.tiles(SIZE).len()));
        }
    }

    #[test]
    fn a_place_gets_room_for_what_is_shown_above_it() {
        let room = [40.0, 300.0, 40.0, 60.0];
        let start = view(19.0);
        let moved = start.with_room(SIZE, HERE, room);
        assert!(close(moved.position(SIZE, HERE), (180.0, 300.0)));
        // It does not move without need.
        let same = moved.with_room(SIZE, HERE, room);
        assert!(close(same.position(SIZE, HERE), (180.0, 300.0)));
        let right = start.dragged(170.0, 400.0).with_room(SIZE, HERE, room);
        assert!(close(right.position(SIZE, HERE), (320.0, 440.0)));
    }

    #[test]
    fn other_squares_stand_in_until_the_right_ones_are_there() {
        let known: Vec<_> = [16.0, 17.0, 18.0]
            .iter()
            .flat_map(|zoom| view(*zoom).tiles(SIZE))
            .map(|tile| tile.id)
            .collect();
        let now = view(18.0);
        let tiles = now.stand_ins(SIZE, known.iter().copied());
        assert!(!tiles.is_empty() && tiles.iter().all(|tile| tile.id.z < 18));
        assert_eq!(
            (tiles[0].id.z, tiles[0].side),
            (16, 1024.0),
            "coarse ones first"
        );
        // Four small squares are exactly where the large one is.
        let parent = tiles[0];
        let child = now.tile(
            SIZE,
            TileId {
                z: 17,
                x: parent.id.x * 2 + 1,
                y: parent.id.y * 2,
            },
        );
        assert!(close((child.x, child.y), (parent.x + 512.0, parent.y)));
    }
}
