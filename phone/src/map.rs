//! Where to draw the squares of a web map so that a point is in the middle.

use std::f64::consts::PI;

use osm_companion_api::Location;

/// Side of a square, in points.
const TILE: f64 = 256.0;
pub const CLOSEST: u8 = 19;
pub const FARTHEST: u8 = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileId {
    pub z: u8,
    pub x: u32,
    pub y: u32,
}

/// The part of the map on the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub centre: Location,
    pub zoom: u8,
}

fn world(zoom: u8) -> f64 {
    TILE * f64::from(1u32 << zoom.min(CLOSEST))
}

/// Points from the north-west corner of the world.
fn project(at: Location, zoom: u8) -> (f64, f64) {
    let lat = at.lat.clamp(-85.0, 85.0).to_radians();
    let x = (at.lon + 180.0) / 360.0;
    let y = (1.0 - (lat.tan() + 1.0 / lat.cos()).ln() / PI) / 2.0;
    (x * world(zoom), y * world(zoom))
}

fn unproject((x, y): (f64, f64), zoom: u8) -> Location {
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
    /// Where a point is on a screen of this size, from its top left corner.
    pub fn position(&self, size: (f32, f32), at: Location) -> (f32, f32) {
        let (cx, cy) = project(self.centre, self.zoom);
        let (x, y) = project(at, self.zoom);
        (
            size.0 / 2.0 + (x - cx) as f32,
            size.1 / 2.0 + (y - cy) as f32,
        )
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

    pub fn zoomed(&self, by: i8) -> Self {
        Self {
            zoom: self.zoom.saturating_add_signed(by).clamp(FARTHEST, CLOSEST),
            ..*self
        }
    }

    /// The squares that cover the screen, with the position of each, nearest to the middle first.
    pub fn tiles(&self, size: (f32, f32)) -> Vec<(TileId, f32, f32)> {
        let (cx, cy) = project(self.centre, self.zoom);
        let (left, top) = (cx - f64::from(size.0) / 2.0, cy - f64::from(size.1) / 2.0);
        let (right, bottom) = (left + f64::from(size.0), top + f64::from(size.1));
        let most = (1u32 << self.zoom) - 1;
        let range = |from: f64, to: f64| {
            let index = |at: f64| ((at / TILE).floor().max(0.0) as u32).min(most);
            index(from)..=index(to)
        };
        let mut tiles = Vec::new();
        for x in range(left, right) {
            for y in range(top, bottom) {
                let tile = TileId { z: self.zoom, x, y };
                let at = (f64::from(x) * TILE - left, f64::from(y) * TILE - top);
                tiles.push((tile, at.0 as f32, at.1 as f32));
            }
        }
        let away = |(_, x, y): &(TileId, f32, f32)| {
            let half = TILE as f32 / 2.0;
            (x + half - size.0 / 2.0).hypot(y + half - size.1 / 2.0)
        };
        tiles.sort_by(|a, b| away(a).total_cmp(&away(b)));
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

    #[test]
    fn squares_have_the_usual_numbers() {
        // From the formula in the OpenStreetMap wiki.
        let view = View {
            centre: HERE,
            zoom: 18,
        };
        let (tile, x, y) = view.tiles(SIZE)[0];
        assert_eq!(
            tile,
            TileId {
                z: 18,
                x: 146_372,
                y: 86_317
            }
        );
        assert!((-256.0..=180.0).contains(&x) && (-256.0..=250.0).contains(&y));
    }

    #[test]
    fn the_screen_is_covered() {
        for zoom in FARTHEST..=CLOSEST {
            let tiles = View { centre: HERE, zoom }.tiles(SIZE);
            let left = tiles.iter().map(|t| t.1).fold(f32::MAX, f32::min);
            let right = tiles.iter().map(|t| t.1 + 256.0).fold(f32::MIN, f32::max);
            let top = tiles.iter().map(|t| t.2).fold(f32::MAX, f32::min);
            let bottom = tiles.iter().map(|t| t.2 + 256.0).fold(f32::MIN, f32::max);
            assert!(left <= 0.0 && top <= 0.0 && right >= SIZE.0 && bottom >= SIZE.1);
            assert!(tiles.len() <= 12);
        }
    }

    #[test]
    fn dragging_moves_the_map_with_the_finger() {
        let view = View {
            centre: HERE,
            zoom: 19,
        };
        assert_eq!(view.position(SIZE, HERE), (180.0, 250.0));
        let moved = view.dragged(30.0, -40.0);
        let (x, y) = moved.position(SIZE, HERE);
        assert!(
            (x - 210.0).abs() < 0.1 && (y - 210.0).abs() < 0.1,
            "{x} {y}"
        );
        assert!(moved.centre.lon < HERE.lon && moved.centre.lat < HERE.lat);
        assert_eq!(view.zoomed(1), view, "it is as close as it gets");
        assert_eq!(view.zoomed(-9).zoom, FARTHEST);
    }
}
