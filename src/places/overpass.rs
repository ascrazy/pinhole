//! Asks an Overpass server for all businesses around a walk's photos.

use std::time::Duration;

use serde::Deserialize;

use super::{Element, Point, distance};
use crate::{
    remote::{self, RemoteError},
    rules::kinds,
};
use osm_companion_api::{ObjectId, ObjectType, Tags};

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

impl Overpass {
    pub fn new(url: &str) -> anyhow::Result<Self> {
        Ok(Self {
            client: remote::client(Duration::from_secs(90))?,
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
}
