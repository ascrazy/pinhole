//! What goes when a business is not there any more.

use crate::data::{ObjectId, ObjectType, Tags, kinds};

use super::edit::is_detail;

/// What an outline can be besides the business in it. Something has to be left, or there would be an outline of
/// nothing.
const STRUCTURE: [&str; 11] = [
    "barrier",
    "building",
    "building:part",
    "highway",
    "historic",
    "indoor",
    "landuse",
    "man_made",
    "natural",
    "place",
    "room",
];

/// Of a building, these mostly say something about the building itself.
const OF_BUILDING: [&str; 4] = ["image", "start_date", "wikidata", "wikipedia"];

/// The tags that go away with a business. A point goes with everything that the map says about it, and an outline
/// stays with what it is without the business. None if nothing would be left of an outline.
pub fn removed(object: ObjectId, tags: &Tags) -> Option<Vec<String>> {
    if object.kind == ObjectType::Node {
        return Some(tags.keys().cloned().collect());
    }
    let says_business = |key: &str| {
        // A building can also be a parking, which stays.
        let only = tags.get(key).map(|value| (key.to_owned(), value.clone()));
        kinds::business(&only.into_iter().collect()).is_some()
    };
    let goes = |key: &str| {
        if kinds::KEYS.contains(&key) {
            says_business(key)
        } else {
            is_detail(key) && !OF_BUILDING.contains(&key)
        }
    };
    let (gone, left): (Vec<_>, Vec<_>) = tags.keys().partition(|key| goes(key));
    let is_something =
        |key: &&&String| STRUCTURE.contains(&key.as_str()) || kinds::KEYS.contains(&key.as_str());
    left.iter().find(is_something)?;
    Some(gone.into_iter().cloned().collect())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn gone(object: &str, tags: &[(&str, &str)]) -> Option<Vec<String>> {
        let tags = tags.iter().map(|(k, v)| ((*k).into(), (*v).into()));
        removed(object.parse().unwrap(), &tags.collect())
    }

    #[test]
    fn a_point_goes_with_everything() {
        let tags = [("addr:street", "Sea Lane"), ("note", "?"), ("shop", "tea")];
        let all = gone("node/1", &tags).unwrap();
        assert_eq!(all, ["addr:street", "note", "shop"]);
    }

    #[test]
    fn a_building_stays_without_its_business() {
        let tags = [
            ("addr:street", "Sea Lane"),
            ("amenity", "parking"),
            ("brand:wikidata", "Q1"),
            ("building", "retail"),
            ("check_date:opening_hours", "2026-01-01"),
            ("name", "Tea"),
            ("opening_hours", "24/7"),
            ("shop", "tea"),
            ("start_date", "1905"),
            ("wheelchair", "yes"),
        ];
        let expected = [
            "brand:wikidata",
            "check_date:opening_hours",
            "name",
            "opening_hours",
            "shop",
        ];
        for object in ["way/1", "relation/1"] {
            assert_eq!(gone(object, &tags).unwrap(), expected);
        }
    }

    #[test]
    fn an_outline_of_nothing_is_never_left() {
        let tags = [
            ("amenity", "cafe"),
            ("name", "Tea"),
            ("addr:street", "Sea Lane"),
        ];
        assert_eq!(gone("way/1", &tags), None);
    }
}
