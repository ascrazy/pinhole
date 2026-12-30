//! Businesses in OpenStreetMap near a photo.

pub mod matcher;
pub mod overpass;

use overpass::Area;
use pinhole_api::{Nearby, ObjectId, Tags, kinds::business};
use serde::{Deserialize, Serialize};

/// Phones often reuse an old position, so look much further than a street is wide.
pub const REACH: f64 = 300.0;
/// What is read around each photo. The rest is for the doors next to it, which then need no request.
pub const RADIUS: u32 = 340;
/// What the model gets to choose from.
const NEAR: f64 = 250.0;
const MOST: usize = 120;

/// Latitude and longitude.
pub type Point = (f64, f64);

/// An object as it was when it was read from OpenStreetMap.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Element {
    pub object: ObjectId,
    pub version: i64,
    /// For ways and relations, the centre.
    pub lat: f64,
    pub lon: f64,
    pub tags: Tags,
}

/// Metres between two points that are not far apart.
pub fn distance(a: Point, b: Point) -> f64 {
    const DEGREE: f64 = 111_195.0;
    let north = (a.0 - b.0) * DEGREE;
    let east = (a.1 - b.1) * DEGREE * ((a.0 + b.0) / 2.0).to_radians().cos();
    north.hypot(east)
}

/// Businesses within a distance of a point, closest first.
pub fn near(all: &[Element], point: Point, radius: f64) -> Vec<(Element, f64)> {
    let mut found: Vec<_> = all
        .iter()
        .filter(|element| business(&element.tags).is_some())
        .map(|element| (element, distance(point, (element.lat, element.lon))))
        .filter(|(_, metres)| *metres <= radius)
        .map(|(element, metres)| (element.clone(), metres))
        .collect();
    found.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.object.cmp(&b.0.object)));
    found
}

/// The places that may be on a photo, closest first, and those that are too many for the model.
pub struct Near {
    pub places: Vec<(Element, f64)>,
    pub left_out: Vec<(Element, f64)>,
}

impl Near {
    pub fn of(area: &Area, point: Point) -> Self {
        let mut places = near(&area.places, point, NEAR);
        let left_out = places.split_off(places.len().min(MOST));
        Self { places, left_out }
    }

    /// As the model gets them.
    pub fn view(&self) -> Vec<Nearby> {
        let view = |(place, distance): &(Element, f64)| Nearby {
            object: place.object,
            tags: place.tags.clone(),
            distance_m: *distance,
        };
        self.places.iter().map(view).collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn element(id: i64, lat: f64, tags: &[(&str, &str)]) -> Element {
        Element {
            object: format!("node/{id}").parse().unwrap(),
            version: 1,
            lat,
            lon: 21.0,
            tags: tags
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect(),
        }
    }

    #[test]
    fn only_businesses_nearby_are_found_and_the_closest_is_first() {
        let all = [
            element(1, 52.002, &[("shop", "books")]),
            element(2, 52.001, &[("amenity", "cafe")]),
            element(3, 52.0, &[("amenity", "bench")]),
            element(4, 52.0, &[("amenity", "atm"), ("office", "insurance")]),
            element(5, 52.01, &[("shop", "books")]),
            // It has a sign with a name, and often opening hours.
            element(6, 52.0015, &[("amenity", "parcel_locker")]),
        ];
        let found = near(&all, (52.0, 21.0), 250.0);
        let ids: Vec<_> = found.iter().map(|(e, _)| e.object.id).collect();
        assert_eq!(ids, [4, 2, 6, 1]);
        assert!((found[1].1 - 111.2).abs() < 0.1);
        assert_eq!(business(&all[3].tags), Some(("office", "insurance")));
    }

    #[test]
    fn a_degree_of_longitude_is_shorter_in_the_north() {
        let metres = distance((52.0, 21.0), (52.0, 21.001));
        assert!((metres - 68.5).abs() < 0.2, "{metres}");
    }
}
