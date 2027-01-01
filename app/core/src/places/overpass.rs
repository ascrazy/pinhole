//! What to ask an Overpass server for all businesses and houses around a walk's photos, or for the businesses on a
//! part of the map, and what its answers mean.

use serde::{Deserialize, Serialize};

use super::{Element, Point, distance};
use crate::data::{
    Bounds, Location, ObjectId, ObjectType, Tags,
    address::{AddressPoint, Building, Houses, Spot, house_address, spot},
    kinds,
};

/// Points closer together than this share one search.
const SHARED: f64 = 50.0;

/// Every business and house within `radius` of each of the points.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Area {
    pub points: Vec<Point>,
    pub radius: u32,
    /// The state of OpenStreetMap that was searched.
    pub as_of: Option<String>,
    pub places: Vec<Element>,
    /// None if this was read before the app asked for them.
    pub houses: Option<Houses>,
}

/// A business, and when somebody last changed it on OpenStreetMap.
#[derive(Debug, Clone, PartialEq)]
pub struct Dated {
    pub place: Element,
    pub changed_at: String,
}

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    osm3s: Base,
    elements: Vec<Raw>,
    /// Says why the answer is incomplete.
    remark: Option<String>,
}

#[derive(Default, Deserialize)]
struct Base {
    timestamp_osm_base: Option<String>,
}

/// Leaves out who edited the object. Businesses have a version, and houses do not. A building that is
/// also a business is in the answer twice.
#[derive(Deserialize)]
struct Raw {
    #[serde(rename = "type")]
    kind: ObjectType,
    id: i64,
    version: Option<i64>,
    /// Of this version.
    timestamp: Option<String>,
    lat: Option<f64>,
    lon: Option<f64>,
    center: Option<Centre>,
    /// Of a way.
    #[serde(default)]
    geometry: Vec<Location>,
    /// Of a relation.
    #[serde(default)]
    members: Vec<Member>,
    #[serde(default)]
    tags: Tags,
}

#[derive(Deserialize)]
struct Centre {
    lat: f64,
    lon: f64,
}

#[derive(Deserialize)]
struct Member {
    #[serde(default)]
    geometry: Vec<Location>,
}

impl Raw {
    /// None if it is a house, or has no position.
    fn element(self) -> Option<Element> {
        let centre = self.center.map(|centre| (centre.lat, centre.lon));
        let (lat, lon) = self.lat.zip(self.lon).or(centre)?;
        Some(Element {
            object: ObjectId {
                kind: self.kind,
                id: self.id,
            },
            version: self.version?,
            lat,
            lon,
            tags: self.tags,
        })
    }
}

/// The body of the request.
pub fn query(points: &[Point], radius: u32) -> String {
    let mut centres = Vec::<Point>::new();
    for point in points {
        if centres
            .iter()
            .all(|centre| distance(*centre, *point) > SHARED)
        {
            centres.push(*point);
        }
    }
    let reach = f64::from(radius) + SHARED;
    // The address of a business is only its own.
    let no_business: String = kinds::KEYS.iter().map(|key| format!("[!{key}]")).collect();
    let (mut parts, mut houses, mut complex) = (String::new(), String::new(), String::new());
    for (lat, lon) in &centres {
        // Four decimals are about ten metres, which is enough here.
        let around = format!("(around:{reach:.0},{lat:.4},{lon:.4})");
        // One part per key takes a second. Matching all keys with one expression took 50.
        for key in kinds::KEYS {
            parts += &format!("nwr{around}[{key}];");
        }
        houses += &format!("way{around}[building];");
        houses += &format!("node{around}[\"addr:housenumber\"]{no_business};");
        // Other relations have an outline that is a building itself.
        complex += &format!("relation{around}[building][type=multipolygon];");
    }
    format!(
        "[out:json][timeout:60][maxsize:67108864];({parts});out meta center;\
         ({houses});out tags geom;({complex});out geom;"
    )
}

/// The same for every business on a part of the map, without the houses.
pub fn query_within(area: Bounds) -> String {
    let Bounds {
        south,
        west,
        north,
        east,
    } = area;
    let parts: String = kinds::KEYS
        .iter()
        .map(|key| format!("nwr[{key}];"))
        .collect();
    format!(
        "[out:json][timeout:60][maxsize:67108864][bbox:{south:.5},{west:.5},{north:.5},{east:.5}];\
         ({parts});out meta center;"
    )
}

/// Sorts the houses out of an answer.
fn houses(elements: &[Raw]) -> Houses {
    let mut houses = Houses::default();
    let line = |line: &[Location]| -> Vec<Spot> { line.iter().copied().map(spot).collect() };
    for raw in elements.iter().filter(|raw| raw.version.is_none()) {
        let address = house_address(&raw.tags);
        if raw.kind == ObjectType::Node {
            let at = raw.lat.zip(raw.lon);
            if let Some(((lat, lon), address)) = at.zip(address) {
                let at = spot(Location { lat, lon });
                houses.points.push(AddressPoint { at, address });
            }
            continue;
        }
        let members = raw.members.iter().map(|member| line(&member.geometry));
        let walls = std::iter::once(line(&raw.geometry)).chain(members);
        let walls: Vec<_> = walls.filter(|wall| !wall.is_empty()).collect();
        if !walls.is_empty() {
            houses.buildings.push(Building { walls, address });
        }
    }
    houses
}

impl Area {
    /// Whether every place within `radius` of the point is in here.
    pub fn covers(&self, point: Point, radius: f64) -> bool {
        /// Positions in a query are rounded to about this many metres.
        const ROUNDING: f64 = 10.0;
        let spare = f64::from(self.radius) - radius - ROUNDING;
        self.points
            .iter()
            .any(|known| distance(*known, point) <= spare.max(1.0))
    }

    /// Puts in what has changed on the map, so that nobody has to wait for the next query.
    pub fn change(&mut self, gone: Option<ObjectId>, now: Option<&Element>) {
        self.places.retain(|place| Some(place.object) != gone);
        let Some(now) = now else { return };
        let is_near = |point: &Point| distance(*point, (now.lat, now.lon)) < self.radius.into();
        if let Some(known) = self.places.iter_mut().find(|p| p.object == now.object) {
            known.clone_from(now);
        } else if self.points.iter().any(is_near) {
            self.places.push(now.clone());
        }
    }

    /// Adds what was found around other points. Of a place in both, the newer version counts.
    pub fn add(&mut self, other: Self) {
        self.points.extend(other.points);
        // Without those of one part, houses would seem to be missing there.
        self.houses = self.houses.take().zip(other.houses).map(|(mut all, more)| {
            all.add(more);
            all
        });
        for place in other.places {
            let known = self.places.iter_mut().find(|p| p.object == place.object);
            match known {
                Some(known) if known.version < place.version => *known = place,
                Some(_) => {}
                None => self.places.push(place),
            }
        }
    }
}

fn answer(body: &[u8]) -> Result<Answer, String> {
    let answer: Answer =
        serde_json::from_slice(body).map_err(|error| format!("unusable answer: {error}"))?;
    match answer.remark {
        Some(remark) => Err(remark),
        None => Ok(answer),
    }
}

/// What an answer to [`query_within`] says. Things on the street that are no business are left out.
pub fn read_within(body: &[u8]) -> Result<Vec<Dated>, String> {
    let dated = |mut raw: Raw| {
        kinds::business(&raw.tags)?;
        let changed_at = raw.timestamp.take()?;
        let place = raw.element()?;
        Some(Dated { place, changed_at })
    };
    let elements = answer(body)?.elements;
    Ok(elements.into_iter().filter_map(dated).collect())
}

/// What an answer to [`query`] says. If it is of no use, or incomplete, says why.
pub fn read(body: &[u8], points: &[Point], radius: u32) -> Result<Area, String> {
    let answer = answer(body)?;
    Ok(Area {
        points: points.to_vec(),
        radius,
        as_of: answer.osm3s.timestamp_osm_base,
        houses: Some(houses(&answer.elements)),
        places: answer
            .elements
            .into_iter()
            .filter_map(Raw::element)
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_query_covers_all_photos() {
        let query = query(&[(52.0, 21.0), (52.0001, 21.0), (52.01, 21.0)], 300);
        assert!(query.starts_with(
            "[out:json][timeout:60][maxsize:67108864];(nwr(around:350,52.0000,21.0000)[shop];"
        ));
        assert!(
            query.contains("nwr(around:350,52.0100,21.0000)[tourism];);out meta center;(way"),
            "{query}"
        );
        assert_eq!(query.matches("[building];").count(), 2);
        assert_eq!(query.matches("[shop]").count(), 2);
    }

    #[test]
    fn businesses_on_a_part_of_the_map_say_when_they_were_changed() {
        let query = query_within(Bounds {
            south: 53.9,
            west: 27.55,
            north: 53.91,
            east: 27.57,
        });
        assert!(
            query.contains("[bbox:53.90000,27.55000,53.91000,27.57000];(nwr[shop];nwr[amenity];"),
            "{query}"
        );
        assert!(query.ends_with("nwr[tourism];);out meta center;"));
        let answer = br#"{"elements":[
            {"type":"way","id":1,"version":3,"timestamp":"2024-11-15T04:59:15Z",
             "center":{"lat":53.9,"lon":27.56},"tags":{"shop":"tea"}},
            {"type":"node","id":2,"version":1,"timestamp":"2024-11-15T04:59:15Z",
             "lat":53.9,"lon":27.56,"tags":{"amenity":"bench"}}]}"#;
        let places = read_within(answer).expect("an answer");
        assert_eq!(places.len(), 1, "a bench is no business");
        assert_eq!(places[0].changed_at, "2024-11-15T04:59:15Z");
        assert_eq!(places[0].place.lat, 53.9);
        assert!(read_within(br#"{"elements":[],"remark":"runtime error"}"#).is_err());
    }

    #[test]
    fn houses_are_told_from_businesses() {
        let answer = r#"[
            { "type": "way", "id": 1, "version": 3, "center": { "lat": 52.0, "lon": 21.0 },
              "tags": { "building": "yes", "shop": "tea" } },
            { "type": "way", "id": 1, "geometry": [{ "lat": 52.0, "lon": 21.0 },
              { "lat": 52.1, "lon": 21.0 }], "tags": { "building": "yes", "shop": "tea",
              "addr:street": "A", "addr:housenumber": "1" } },
            { "type": "relation", "id": 2, "tags": { "building": "yes" }, "members": [
              { "type": "way", "ref": 3, "role": "outer", "geometry": [{ "lat": 1, "lon": 2 }] },
              { "type": "node", "ref": 4, "role": "", "lat": 1, "lon": 2 }] },
            { "type": "node", "id": 5, "lat": 52.0, "lon": 21.0,
              "tags": { "addr:place": "B", "addr:housenumber": "2" } }]"#;
        let elements: Vec<Raw> = serde_json::from_str(answer).expect("an answer");
        let houses = houses(&elements);
        let addresses: Vec<_> = houses
            .buildings
            .iter()
            .map(|b| b.address.as_deref())
            .collect();
        assert_eq!(addresses, [Some("A 1"), None]);
        assert_eq!(houses.buildings[1].walls, [[(10_000_000, 20_000_000)]]);
        assert_eq!(houses.points.len(), 1);
        assert_eq!(houses.points[0].address, "B 2");
    }

    #[test]
    fn what_is_found_later_is_added() {
        let place = |id, version| Element {
            object: ObjectId {
                kind: ObjectType::Node,
                id,
            },
            version,
            lat: 52.0,
            lon: 21.0,
            tags: Tags::new(),
        };
        let area = |lat, places| Area {
            points: vec![(lat, 21.0)],
            radius: 300,
            as_of: None,
            places,
            houses: Some(Houses::default()),
        };
        let mut all = area(52.0, vec![place(1, 5), place(2, 5)]);
        // 0.0003 degrees are 33 metres.
        assert!(all.covers((52.0003, 21.0), 250.0) && !all.covers((52.0005, 21.0), 250.0));
        assert!(all.covers((52.0, 21.0), 300.0) && !all.covers((52.0003, 21.0), 300.0));
        // Overpass can be behind what was sent a moment ago.
        all.add(area(52.001, vec![place(1, 6), place(2, 4), place(3, 1)]));
        let versions: Vec<_> = all
            .places
            .iter()
            .map(|p| (p.object.id, p.version))
            .collect();
        assert_eq!(versions, [(1, 6), (2, 5), (3, 1)]);
        assert!(all.covers((52.001, 21.0), 250.0));
        assert!(all.houses.is_some());
        all.add(Area {
            houses: None,
            ..area(52.002, vec![])
        });
        assert_eq!(all.houses, None, "some are missing");
    }
}
