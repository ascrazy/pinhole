//! Which address a pin has. A business often has none of its own. Those who use the map then give it
//! the address of the building around it, and none if there is no building. Nominatim, the search on
//! openstreetmap.org, does so as well.

use serde::{Deserialize, Serialize};

use crate::data::{Location, Tags};

/// Latitude and longitude in units of 0.0000001 degrees, as OpenStreetMap stores them.
pub type Spot = (i32, i32);

const DEGREE: f64 = 1e7;
/// Metres per unit from south to north.
const METRES: f64 = 111_195.0 / DEGREE;

/// The nearest whole unit. That fits, because there are only 180 degrees in each direction.
pub fn spot(at: Location) -> Spot {
    let units = |degrees: f64| (degrees * DEGREE).round() as i32;
    (units(at.lat), units(at.lon))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Building {
    /// Its walls. Those of a building with a courtyard, or whose outline has several parts, are in
    /// several lines, of which each may be open.
    pub walls: Vec<Vec<Spot>>,
    /// Of the building itself.
    pub address: Option<String>,
}

/// An address that is a point of its own, such as at one of several entrances.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressPoint {
    pub at: Spot,
    pub address: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Houses {
    pub buildings: Vec<Building>,
    pub points: Vec<AddressPoint>,
}

/// All houses around a photo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Addresses {
    pub around: Location,
    /// Farther away, houses may be missing.
    pub radius_m: f64,
    #[serde(flatten)]
    pub houses: Houses,
}

/// The address of a pin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinAddress {
    One(String),
    /// The building has this many, and this one is the closest to the pin.
    Nearest(String, usize),
    /// The map has none for this building.
    NotOnBuilding,
    Outside,
}

/// The address in an object's own tags, or as much of it as they have.
pub fn own_address(tags: &Tags) -> Option<String> {
    let tag = |key: &str| tags.get(key).map(String::as_str);
    let street = tag("addr:street").or_else(|| tag("addr:place"));
    match (street, tag("addr:housenumber")) {
        (Some(street), Some(number)) => Some(format!("{street} {number}")),
        (Some(street), None) => Some(street.to_owned()),
        // In a village without street names.
        (None, Some(number)) => Some(match tag("addr:city") {
            Some(village) => format!("{village} {number}"),
            None => number.to_owned(),
        }),
        (None, None) => None,
    }
}

/// An address that others can take over. A street alone is not enough.
pub fn house_address(tags: &Tags) -> Option<String> {
    tags.get("addr:housenumber")?;
    own_address(tags)
}

/// The way from a spot to others in metres, to the north and to the east.
fn ways_from(from: Spot) -> impl Fn(Spot) -> (f64, f64) {
    let narrow = (f64::from(from.0) / DEGREE).to_radians().cos();
    let part = |a: i32, b: i32| (f64::from(b) - f64::from(a)) * METRES;
    move |to| (part(from.0, to.0), part(from.1, to.1) * narrow)
}

fn metres((north, east): (f64, f64)) -> f64 {
    north.hypot(east)
}

impl Building {
    /// Whether the spot is inside, or at most `margin` metres from a wall.
    fn has(&self, at: Spot, margin: f64) -> bool {
        let way = ways_from(at);
        let mut is_inside = false;
        for wall in &self.walls {
            for ends in wall.windows(2) {
                let ((ay, ax), (by, bx)) = (way(ends[0]), way(ends[1]));
                // How often a line from here to the east crosses a wall.
                if (ay > 0.0) != (by > 0.0) && ax + (bx - ax) * ay / (ay - by) > 0.0 {
                    is_inside = !is_inside;
                }
                let (dy, dx) = (by - ay, bx - ax);
                let length = dy * dy + dx * dx;
                let along = if length > 0.0 {
                    (-(ay * dy + ax * dx) / length).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                if (ay + along * dy).hypot(ax + along * dx) <= margin {
                    return true;
                }
            }
        }
        is_inside
    }

    /// Metres to the rectangle around it, which is never farther away than the building.
    fn at_least_from(&self, at: Spot) -> f64 {
        let spots = || self.walls.iter().flatten();
        let away = |here: i32, all: &mut dyn Iterator<Item = i32>| {
            let (least, most) = all.fold((i32::MAX, i32::MIN), |(least, most), n| {
                (least.min(n), most.max(n))
            });
            // Not `clamp`, which panics if there are no walls.
            here.max(least).min(most)
        };
        let lat = away(at.0, &mut spots().map(|spot| spot.0));
        let lon = away(at.1, &mut spots().map(|spot| spot.1));
        metres(ways_from(at)((lat, lon)))
    }
}

impl Houses {
    /// Those that are at least partly within this many metres.
    pub fn near(&self, at: Location, radius_m: f64) -> Self {
        let at = spot(at);
        let way = ways_from(at);
        let is_near = |point: &&AddressPoint| metres(way(point.at)) <= radius_m;
        Self {
            buildings: self
                .buildings
                .iter()
                .filter(|building| building.at_least_from(at) <= radius_m)
                .cloned()
                .collect(),
            points: self.points.iter().filter(is_near).cloned().collect(),
        }
    }

    /// Adds what was found elsewhere. The same house can be in both.
    pub fn add(&mut self, other: Self) {
        for building in other.buildings {
            if !self.buildings.contains(&building) {
                self.buildings.push(building);
            }
        }
        for point in other.points {
            if !self.points.contains(&point) {
                self.points.push(point);
            }
        }
    }

    fn at(&self, at: Spot) -> PinAddress {
        /// For a pin that is exactly on a wall, which rounding could move out.
        const ON_WALL: f64 = 0.05;
        /// Entrances are drawn on the wall, and some are a little beside it.
        const AT_DOOR: f64 = 0.5;
        let around = self.buildings.iter();
        let around: Vec<_> = around.filter(|house| house.has(at, ON_WALL)).collect();
        if around.is_empty() {
            return PinAddress::Outside;
        }
        if let Some(address) = around.iter().find_map(|house| house.address.as_ref()) {
            return PinAddress::One(address.clone());
        }
        let way = ways_from(at);
        let far = |point: &AddressPoint| metres(way(point.at));
        let points = self.points.iter();
        let mut inside: Vec<_> = points
            .filter(|point| around.iter().any(|house| house.has(point.at, AT_DOOR)))
            .collect();
        inside.sort_by(|a, b| far(a).total_cmp(&far(b)));
        let Some(nearest) = inside.first().map(|point| point.address.clone()) else {
            return PinAddress::NotOnBuilding;
        };
        // Each flat can have a point with the same address.
        let mut all: Vec<_> = inside.iter().map(|point| &point.address).collect();
        all.sort();
        all.dedup();
        match all.len() {
            1 => PinAddress::One(nearest),
            several => PinAddress::Nearest(nearest, several),
        }
    }
}

impl Addresses {
    /// The address of a pin without one of its own. None if it is too far away to know.
    pub fn at(&self, at: Location) -> Option<PinAddress> {
        let far = metres(ways_from(spot(self.around))(spot(at)));
        (far <= self.radius_m).then(|| self.houses.at(spot(at)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: Location = Location {
        lat: 52.0,
        lon: 21.0,
    };

    /// This many metres to the north and to the east.
    fn at(north: f64, east: f64) -> Location {
        Location {
            lat: HERE.lat + north / 111_195.0,
            lon: HERE.lon + east / (111_195.0 * HERE.lat.to_radians().cos()),
        }
    }

    fn wall(corners: &[(f64, f64)]) -> Vec<Spot> {
        let corners = corners.iter();
        corners
            .map(|(north, east)| spot(at(*north, *east)))
            .collect()
    }

    /// A square house whose south-west corner is there.
    fn house(north: f64, east: f64, side: f64, address: Option<&str>) -> Building {
        let (top, right) = (north + side, east + side);
        let corners = [
            (north, east),
            (top, east),
            (top, right),
            (north, right),
            (north, east),
        ];
        Building {
            walls: vec![wall(&corners)],
            address: address.map(str::to_owned),
        }
    }

    fn point(north: f64, east: f64, address: &str) -> AddressPoint {
        AddressPoint {
            at: spot(at(north, east)),
            address: address.into(),
        }
    }

    fn found(buildings: Vec<Building>, points: Vec<AddressPoint>, pin: (f64, f64)) -> PinAddress {
        let addresses = Addresses {
            around: HERE,
            radius_m: 100.0,
            houses: Houses { buildings, points },
        };
        addresses.at(at(pin.0, pin.1)).expect("near enough")
    }

    fn one(address: &str) -> PinAddress {
        PinAddress::One(address.into())
    }

    #[test]
    fn a_pin_has_the_address_of_the_building_around_it() {
        let houses = || {
            vec![
                house(0.0, 0.0, 10.0, Some("Long Street 1")),
                house(0.0, 10.0, 10.0, Some("Long Street 3")),
            ]
        };
        assert_eq!(found(houses(), vec![], (5.0, 5.0)), one("Long Street 1"));
        assert_eq!(found(houses(), vec![], (5.0, 10.5)), one("Long Street 3"));
        assert_eq!(found(houses(), vec![], (-0.5, 5.0)), PinAddress::Outside);
        assert_eq!(found(houses(), vec![], (5.0, 20.5)), PinAddress::Outside);
        // A door that is a part of the wall.
        for wall in [(0.0, 5.0), (10.0, 5.0), (5.0, 0.0)] {
            assert_eq!(found(houses(), vec![], wall), one("Long Street 1"));
        }
    }

    #[test]
    fn a_courtyard_is_outside() {
        let mut ring = house(0.0, 0.0, 30.0, Some("Long Street 1"));
        ring.walls.extend(house(10.0, 10.0, 10.0, None).walls);
        assert_eq!(
            found(vec![ring.clone()], vec![], (15.0, 15.0)),
            PinAddress::Outside
        );
        assert_eq!(found(vec![ring], vec![], (5.0, 15.0)), one("Long Street 1"));
    }

    #[test]
    fn an_outline_can_come_in_parts() {
        let halves = Building {
            walls: vec![
                wall(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]),
                wall(&[(0.0, 0.0), (0.0, 10.0), (10.0, 10.0)]),
            ],
            address: None,
        };
        assert_eq!(
            found(vec![halves.clone()], vec![], (2.0, 8.0)),
            PinAddress::NotOnBuilding
        );
        assert_eq!(
            found(vec![halves], vec![], (2.0, 11.0)),
            PinAddress::Outside
        );
    }

    #[test]
    fn points_in_a_building_count_if_it_has_no_address_itself() {
        let doors = || {
            vec![
                // On the wall, and a little outside.
                point(0.0, 2.0, "Long Street 1"),
                point(-0.3, 8.0, "Long Street 3"),
                point(5.0, 8.0, "Long Street 3"),
                point(5.0, 15.0, "Long Street 5"),
            ]
        };
        let plain = || vec![house(0.0, 0.0, 10.0, None)];
        let nearest = |address: &str| PinAddress::Nearest(address.into(), 2);
        assert_eq!(
            found(plain(), doors(), (1.0, 2.0)),
            nearest("Long Street 1")
        );
        assert_eq!(
            found(plain(), doors(), (4.0, 7.0)),
            nearest("Long Street 3")
        );
        assert_eq!(
            found(plain(), doors()[1..].to_vec(), (4.0, 1.0)),
            one("Long Street 3")
        );
        assert_eq!(
            found(plain(), doors()[3..].to_vec(), (4.0, 1.0)),
            PinAddress::NotOnBuilding
        );
        // Not from a point outside, however close.
        assert_eq!(found(plain(), doors(), (5.0, 14.9)), PinAddress::Outside);
        let known = vec![house(0.0, 0.0, 10.0, Some("Short Street 2"))];
        assert_eq!(found(known, doors(), (1.0, 2.0)), one("Short Street 2"));
    }

    #[test]
    fn nothing_is_said_about_what_is_far_away() {
        let addresses = Addresses {
            around: HERE,
            radius_m: 100.0,
            houses: Houses::default(),
        };
        assert_eq!(addresses.at(at(0.0, 99.0)), Some(PinAddress::Outside));
        assert_eq!(addresses.at(at(0.0, 101.0)), None);
    }

    #[test]
    fn a_large_building_is_near_if_a_part_of_it_is() {
        let houses = Houses {
            buildings: vec![
                house(-50.0, 90.0, 500.0, Some("far corners")),
                house(0.0, 101.0, 5.0, None),
                Building {
                    walls: vec![],
                    address: None,
                },
            ],
            points: vec![point(0.0, 99.0, "a"), point(0.0, 101.0, "b")],
        };
        let near = houses.near(HERE, 100.0);
        assert_eq!(near.buildings, houses.buildings[..1]);
        assert_eq!(near.points, houses.points[..1]);
        let mut all = near;
        all.add(houses.clone());
        assert_eq!((all.buildings.len(), all.points.len()), (3, 2));
    }

    #[test]
    fn an_address_needs_no_street() {
        let tags = |tags: &[(&str, &str)]| -> Tags {
            let tags = tags.iter();
            tags.map(|(key, value)| (format!("addr:{key}"), (*value).into()))
                .collect()
        };
        for (of, own, house) in [
            (
                &[("street", "A"), ("housenumber", "1")][..],
                Some("A 1"),
                true,
            ),
            (&[("place", "B"), ("housenumber", "2")], Some("B 2"), true),
            (&[("city", "C"), ("housenumber", "3")], Some("C 3"), true),
            (&[("housenumber", "4")], Some("4"), true),
            (&[("street", "A")], Some("A"), false),
            (&[("city", "C")], None, false),
        ] {
            let of = tags(of);
            assert_eq!(own_address(&of).as_deref(), own);
            assert_eq!(house_address(&of).is_some(), house, "{of:?}");
        }
    }
}
