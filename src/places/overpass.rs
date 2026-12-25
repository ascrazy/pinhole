//! Asks an Overpass server for all businesses around a walk's photos.

use std::time::Duration;

use serde::Deserialize;

use super::{Element, Point, distance};
use crate::remote::{self, RemoteError};
use osm_companion_api::{ObjectId, ObjectType, Tags, kinds};

/// Change the number with the query.
pub const QUERY_VERSION: i64 = 2;
/// Points closer together than this share one search.
const SHARED: f64 = 50.0;

#[derive(Clone)]
pub struct Overpass {
    client: reqwest::Client,
    url: String,
}

/// Every business within `radius` of each of the points.
#[derive(Debug, Clone)]
pub struct Area {
    pub points: Vec<Point>,
    pub radius: u32,
    /// The state of OpenStreetMap that was searched.
    pub as_of: Option<String>,
    pub places: Vec<Element>,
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

/// Leaves out who edited the object.
#[derive(Deserialize)]
struct Raw {
    #[serde(rename = "type")]
    kind: ObjectType,
    id: i64,
    version: i64,
    lat: Option<f64>,
    lon: Option<f64>,
    center: Option<Centre>,
    #[serde(default)]
    tags: Tags,
}

#[derive(Deserialize)]
struct Centre {
    lat: f64,
    lon: f64,
}

fn query(points: &[Point], radius: u32) -> String {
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
    let mut parts = String::new();
    for (lat, lon) in &centres {
        // One part per key takes a second. Matching all keys with one expression took 50.
        for key in kinds::KEYS {
            // Four decimals are about ten metres, which is enough here.
            parts += &format!("nwr(around:{reach:.0},{lat:.4},{lon:.4})[{key}];");
        }
    }
    format!("[out:json][timeout:60][maxsize:67108864];({parts});out meta center;")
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

    /// Adds what was found around other points. Of a place in both, the newer version counts.
    pub fn add(&mut self, other: Self) {
        self.points.extend(other.points);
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

impl Overpass {
    pub fn new(url: &str) -> anyhow::Result<Self> {
        Ok(Self {
            client: remote::osm_client(Duration::from_secs(90))?,
            url: url.to_owned(),
        })
    }

    pub async fn area(&self, points: &[Point], radius: u32) -> Result<Area, RemoteError> {
        let request = self.client.post(&self.url).body(query(points, radius));
        let answer = remote::bytes(request).await.and_then(|body| {
            let answer: Answer = serde_json::from_slice(&body)
                .map_err(|error| RemoteError::unavailable(format!("unusable answer: {error}")))?;
            match answer.remark {
                Some(remark) => Err(RemoteError::unavailable(remark)),
                None => Ok(answer),
            }
        });
        let answer = answer.map_err(|error| RemoteError {
            code: "osm_unavailable",
            ..error
        })?;
        let element = |raw: Raw| {
            let centre = raw.center.map(|centre| (centre.lat, centre.lon));
            let (lat, lon) = raw.lat.zip(raw.lon).or(centre)?;
            Some(Element {
                object: ObjectId {
                    kind: raw.kind,
                    id: raw.id,
                },
                version: raw.version,
                lat,
                lon,
                tags: raw.tags,
            })
        };
        Ok(Area {
            points: points.to_vec(),
            radius,
            as_of: answer.osm3s.timestamp_osm_base,
            places: answer.elements.into_iter().filter_map(element).collect(),
        })
    }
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
            query.ends_with("nwr(around:350,52.0100,21.0000)[tourism];);out meta center;"),
            "{query}"
        );
        assert_eq!(query.matches("[shop]").count(), 2);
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
    }
}
