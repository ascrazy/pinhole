//! Businesses in OpenStreetMap near a photo.

pub mod matcher;
pub mod overpass;

use osm_companion_api::{ObjectId, Tags, kinds};
use serde::{Deserialize, Serialize};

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

/// Things on the street that have the same keys as businesses.
const STREET: [&str; 53] = [
    "artwork",
    "atm",
    "bbq",
    "bench",
    "bicycle_parking",
    "bicycle_rental",
    "bicycle_repair_station",
    "car_sharing",
    "charging_station",
    "clock",
    "compressed_air",
    "device_charging_station",
    "dog_park",
    "drinking_water",
    "fitness_station",
    "fountain",
    "garden",
    "grit_bin",
    "hunting_stand",
    "information",
    "letter_box",
    "loading_dock",
    "lounger",
    "motorcycle_parking",
    "outdoor_seating",
    "park",
    "parcel_locker",
    "parking",
    "parking_entrance",
    "parking_space",
    "photo_booth",
    "picnic_table",
    "pitch",
    "playground",
    "post_box",
    "public_bookcase",
    "recycling",
    "schoolyard",
    "shelter",
    "smoking_area",
    "swimming_pool",
    "taxi",
    "telephone",
    "ticket_validator",
    "toilets",
    "track",
    "vending_machine",
    "viewpoint",
    "waste_basket",
    "waste_disposal",
    "water_point",
    "watering_place",
    "weighbridge",
];

/// What a place is, as the key and value of its most important tag.
pub fn kind(tags: &Tags) -> Option<(&'static str, &str)> {
    kinds::KEYS.iter().find_map(|key| {
        let value = tags.get(*key)?;
        (!STREET.contains(&value.as_str())).then_some((*key, value.as_str()))
    })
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
        .filter(|element| kind(&element.tags).is_some())
        .map(|element| (element, distance(point, (element.lat, element.lon))))
        .filter(|(_, metres)| *metres <= radius)
        .map(|(element, metres)| (element.clone(), metres))
        .collect();
    found.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.object.cmp(&b.0.object)));
    found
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
        ];
        let found = near(&all, (52.0, 21.0), 250.0);
        let ids: Vec<_> = found.iter().map(|(e, _)| e.object.id).collect();
        assert_eq!(ids, [4, 2, 1]);
        assert!((found[1].1 - 111.2).abs() < 0.1);
        assert_eq!(kind(&all[3].tags), Some(("office", "insurance")));
    }

    #[test]
    fn a_degree_of_longitude_is_shorter_in_the_north() {
        let metres = distance((52.0, 21.0), (52.0, 21.001));
        assert!((metres - 68.5).abs() < 0.2, "{metres}");
    }
}
