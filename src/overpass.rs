//! Asks an Overpass server for all businesses and houses around a walk's photos.

use std::time::Duration;

use crate::{
    places::{
        Point,
        overpass::{Area, query, read},
    },
    remote::{self, RemoteError},
};

#[derive(Clone)]
pub struct Overpass {
    client: reqwest::Client,
    url: String,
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
        let answer = remote::bytes(request).await;
        let area =
            answer.and_then(|body| read(&body, points, radius).map_err(RemoteError::unavailable));
        area.map_err(|error| RemoteError {
            code: "osm_unavailable",
            ..error
        })
    }
}
