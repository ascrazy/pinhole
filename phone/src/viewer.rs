//! Where to draw a photo so that a part of it fills the viewer, and how fingers move it.

use pinhole_core::data::Area;

/// Nobody needs to see single pixels.
const MOST_ZOOM: f32 = 8.0;
/// Room around the part, as a share of its size.
const MARGIN: f32 = 0.25;

/// Position and size of the whole photo, in points from the viewer's top left corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// What the viewer looks at. It stays the same part of the photo if the viewer changes its size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Focus {
    /// The point in the middle of the viewer, as a share of the photo.
    x: f32,
    y: f32,
    /// 1 shows the whole photo.
    zoom: f32,
}

/// Size of a photo of the given shape (width over height) of which everything is visible.
fn whole((vw, vh): (f32, f32), shape: f32) -> (f32, f32) {
    if vw / vh > shape {
        (vh * shape, vh)
    } else {
        (vw, vw / shape)
    }
}

impl Focus {
    const WHOLE: Self = Self {
        x: 0.5,
        y: 0.5,
        zoom: 1.0,
    };

    /// As close as possible to a part of the photo. Without one, all of the photo is visible.
    pub fn on(viewer: (f32, f32), shape: f32, part: Option<Area>) -> Self {
        let Some(part) = part else {
            return Self::WHOLE;
        };
        let (x, y, w, h) = (part.x as f32, part.y as f32, part.w as f32, part.h as f32);
        let whole = whole(viewer, shape);
        let room = 1.0 + 2.0 * MARGIN;
        Self {
            x: x + w / 2.0,
            y: y + h / 2.0,
            zoom: (viewer.0 / (w * room * whole.0))
                .min(viewer.1 / (h * room * whole.1))
                .clamp(1.0, MOST_ZOOM),
        }
    }

    /// Where the photo is then.
    pub fn place(self, viewer: (f32, f32), shape: f32) -> Placement {
        let whole = whole(viewer, shape);
        let (w, h) = (whole.0 * self.zoom, whole.1 * self.zoom);
        // Centre the point, but show no empty space beside the photo where the photo could be.
        let along = |view: f32, size: f32, middle: f32| {
            if size <= view {
                (view - size) / 2.0
            } else {
                (view / 2.0 - middle * size).clamp(view - size, 0.0)
            }
        };
        Placement {
            x: along(viewer.0, w, self.x),
            y: along(viewer.1, h, self.y),
            w,
            h,
        }
    }

    /// After fingers moved the photo by this much and made it `scale` times as large. What was at
    /// `at` stays between them, unless the photo ends there.
    pub fn moved(
        self,
        viewer: (f32, f32),
        shape: f32,
        by: (f32, f32),
        scale: f32,
        at: (f32, f32),
    ) -> Self {
        let from = self.place(viewer, shape);
        let zoom = (self.zoom * scale).clamp(1.0, MOST_ZOOM);
        let scale = zoom / self.zoom;
        let middle = |view: f32, start: f32, size: f32, by: f32, at: f32| {
            let start = at + (start + by - at) * scale;
            (view / 2.0 - start) / (size * scale)
        };
        let wanted = Self {
            x: middle(viewer.0, from.x, from.w, by.0, at.0),
            y: middle(viewer.1, from.y, from.h, by.1, at.1),
            zoom,
        };
        // Past the edge, the finger would have to come all the way back before anything moves.
        let to = wanted.place(viewer, shape);
        Self {
            x: (viewer.0 / 2.0 - to.x) / to.w,
            y: (viewer.1 / 2.0 - to.y) / to.h,
            zoom,
        }
    }
}

/// The smallest area that contains all of the given ones.
pub fn around(areas: impl IntoIterator<Item = Area>) -> Option<Area> {
    areas.into_iter().reduce(|a, b| {
        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
        Area {
            x,
            y,
            w: (a.x + a.w).max(b.x + b.w) - x,
            h: (a.y + a.h).max(b.y + b.h) - y,
        }
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const VIEWER: (f32, f32) = (360.0, 300.0);

    #[test]
    fn a_whole_photo_is_centred() {
        assert_eq!(
            Focus::on(VIEWER, 0.75, None).place(VIEWER, 0.75),
            Placement {
                x: 67.5,
                y: 0.0,
                w: 225.0,
                h: 300.0
            }
        );
        assert_eq!(
            Focus::on(VIEWER, 2.0, None).place(VIEWER, 2.0),
            Placement {
                x: 0.0,
                y: 60.0,
                w: 360.0,
                h: 180.0
            }
        );
    }

    #[test]
    fn a_part_is_completely_visible_and_the_photo_covers_the_viewer() {
        for (x, y, w, h) in [
            (0.4, 0.4, 0.2, 0.1),
            (0.0, 0.0, 0.3, 0.02),
            (0.9, 0.95, 0.1, 0.05),
            (0.0, 0.0, 1.0, 1.0),
            (0.5, 0.5, 0.001, 0.001),
        ] {
            for shape in [0.75, 1.0, 4.0 / 3.0] {
                let part = Some(Area { x, y, w, h });
                let p = Focus::on(VIEWER, shape, part).place(VIEWER, shape);
                let (left, top) = (p.x + x as f32 * p.w, p.y + y as f32 * p.h);
                let (right, bottom) = (left + w as f32 * p.w, top + h as f32 * p.h);
                assert!(left >= -0.1 && right <= VIEWER.0 + 0.1, "{p:?}");
                assert!(top >= -0.1 && bottom <= VIEWER.1 + 0.1, "{p:?}");
                assert!((p.w / p.h - shape).abs() < 0.001);
                if p.w > VIEWER.0 {
                    assert!(p.x <= 0.0 && p.x + p.w >= VIEWER.0 - 0.1);
                }
            }
        }
    }

    #[test]
    fn fingers_keep_what_is_between_them() {
        for shape in [0.75, 1.0, 4.0 / 3.0] {
            let start = Focus {
                x: 0.5,
                y: 0.5,
                zoom: 3.0,
            };
            let at = (200.0, 120.0);
            let share = |focus: Focus, (x, y): (f32, f32)| {
                let p = focus.place(VIEWER, shape);
                ((x - p.x) / p.w, (y - p.y) / p.h)
            };
            let closer = start.moved(VIEWER, shape, (0.0, 0.0), 1.5, at);
            let (a, b) = (share(start, at), share(closer, at));
            assert!((a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4);
            assert!((closer.zoom - 4.5).abs() < 1e-4);
            // The point goes with the finger.
            let moved = start.moved(VIEWER, shape, (-20.0, 10.0), 1.0, at);
            let b = share(moved, (180.0, 130.0));
            assert!((a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4);
        }
    }

    #[test]
    fn a_photo_can_not_be_lost() {
        let start = Focus::WHOLE;
        let move_by = |focus: Focus, by, scale| focus.moved(VIEWER, 0.75, by, scale, (0.0, 0.0));
        assert_eq!(move_by(start, (50.0, 50.0), 0.2), start, "it is whole");
        assert_eq!(move_by(start, (0.0, 0.0), 100.0).zoom, MOST_ZOOM);
        let corner = move_by(move_by(start, (0.0, 0.0), 4.0), (-9999.0, -9999.0), 1.0);
        let p = corner.place(VIEWER, 0.75);
        assert!((p.x + p.w - VIEWER.0).abs() < 0.1 && (p.y + p.h - VIEWER.1).abs() < 0.1);
        // It comes back with the finger at once.
        let back = move_by(corner, (10.0, 0.0), 1.0).place(VIEWER, 0.75);
        assert!((back.x - p.x - 10.0).abs() < 0.1);
    }

    #[test]
    fn areas_are_joined() {
        let a = Area {
            x: 0.1,
            y: 0.5,
            w: 0.2,
            h: 0.1,
        };
        let b = Area {
            x: 0.2,
            y: 0.2,
            w: 0.5,
            h: 0.1,
        };
        let both = around([a, b]).unwrap();
        assert!((both.x - 0.1).abs() < 1e-9 && (both.w - 0.6).abs() < 1e-9);
        assert!((both.y - 0.2).abs() < 1e-9 && (both.h - 0.4).abs() < 1e-9);
        assert_eq!(around([]), None);
    }
}
