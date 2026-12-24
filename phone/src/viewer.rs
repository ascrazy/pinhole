//! Where to draw a photo so that a part of it fills the viewer.

use osm_companion_api::Area;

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

/// Places a photo of the given shape (width over height) in a viewer. Without a part, all of the
/// photo is visible.
pub fn place(viewer: (f32, f32), shape: f32, part: Option<Area>) -> Placement {
    let (vw, vh) = viewer;
    let whole = if vw / vh > shape {
        (vh * shape, vh)
    } else {
        (vw, vw / shape)
    };
    let centred = |w: f32, h: f32| Placement {
        x: (vw - w) / 2.0,
        y: (vh - h) / 2.0,
        w,
        h,
    };
    let Some(part) = part else {
        return centred(whole.0, whole.1);
    };
    let (x, y, w, h) = (part.x as f32, part.y as f32, part.w as f32, part.h as f32);
    let room = 1.0 + 2.0 * MARGIN;
    let zoom = (vw / (w * room * whole.0))
        .min(vh / (h * room * whole.1))
        .clamp(1.0, MOST_ZOOM);
    let (pw, ph) = (whole.0 * zoom, whole.1 * zoom);
    // Centre the part, but show no empty space beside the photo where the photo could be.
    let along = |view: f32, size: f32, middle: f32| {
        if size <= view {
            (view - size) / 2.0
        } else {
            (view / 2.0 - middle * size).clamp(view - size, 0.0)
        }
    };
    Placement {
        x: along(vw, pw, x + w / 2.0),
        y: along(vh, ph, y + h / 2.0),
        w: pw,
        h: ph,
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
            place(VIEWER, 0.75, None),
            Placement {
                x: 67.5,
                y: 0.0,
                w: 225.0,
                h: 300.0
            }
        );
        assert_eq!(
            place(VIEWER, 2.0, None),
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
                let p = place(VIEWER, shape, Some(Area { x, y, w, h }));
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
