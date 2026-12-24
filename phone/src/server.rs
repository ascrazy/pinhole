//! Requests to the backend.

use std::time::Duration;

use osm_companion_api::{AddedPhoto, Problem, PutWalk, WalkDetail, Walks};
use serde::de::DeserializeOwned;
use ureq::{Agent, Body, http::Response};

/// Set when the app is built, for example `http://100.64.0.1:8700`.
pub const ADDRESS: &str = match option_env!("OSM_COMPANION_SERVER") {
    Some(address) => address,
    None => "http://127.0.0.1:8700",
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Worth trying again later: no connection, or the server has a problem.
    #[error("{0}")]
    Unavailable(String),
    /// The server will never accept this photo.
    #[error("{0}")]
    BadPhoto(String),
    /// Anything else the server refused.
    #[error("{0}")]
    Refused(String),
}

type Result<T> = std::result::Result<T, Error>;

pub struct Server {
    agent: Agent,
    address: String,
}

impl Server {
    pub fn new(address: &str) -> Self {
        let agent = Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(120)))
            .build()
            .into();
        Self {
            agent,
            address: format!("{}/api/v1", address.trim_end_matches('/')),
        }
    }

    pub fn walks(&self) -> Result<Walks> {
        json(self.agent.get(format!("{}/walks", self.address)).call())
    }

    pub fn walk(&self, id: &str) -> Result<WalkDetail> {
        json(
            self.agent
                .get(format!("{}/walks/{id}", self.address))
                .call(),
        )
    }

    /// Creates a walk. Safe to repeat.
    pub fn create_walk(&self, id: &str) -> Result<WalkDetail> {
        let body = serde_json::to_vec(&PutWalk::default()).map_err(unreadable)?;
        let request = self
            .agent
            .put(format!("{}/walks/{id}", self.address))
            .header("content-type", "application/json");
        json(request.send(body))
    }

    /// Adds a photo to a walk. Safe to repeat.
    pub fn add_photo(&self, walk_id: &str, photo: &[u8]) -> Result<AddedPhoto> {
        let request = self
            .agent
            .post(format!("{}/walks/{walk_id}/photos", self.address))
            .header("content-type", "application/octet-stream");
        json(request.send(photo))
    }

    pub fn thumbnail(&self, photo_id: &str) -> Result<Vec<u8>> {
        let url = format!("{}/photos/{photo_id}/thumbnail", self.address);
        bytes(self.agent.get(url).call())
    }

    /// A copy that fills the screen, also when zoomed in.
    pub fn large(&self, photo_id: &str) -> Result<Vec<u8>> {
        let url = format!("{}/photos/{photo_id}/large", self.address);
        bytes(self.agent.get(url).call())
    }

    /// Reads the photos of a ticket again after a failure.
    pub fn retry(&self, ticket_id: &str) -> Result<()> {
        let url = format!("{}/tickets/{ticket_id}/retry", self.address);
        bytes(self.agent.post(url).send_empty()).map(drop)
    }
}

fn unreadable(error: serde_json::Error) -> Error {
    Error::Refused(format!("unexpected answer: {error}"))
}

fn json<T: DeserializeOwned>(
    response: std::result::Result<Response<Body>, ureq::Error>,
) -> Result<T> {
    serde_json::from_slice(&bytes(response)?).map_err(unreadable)
}

fn bytes(response: std::result::Result<Response<Body>, ureq::Error>) -> Result<Vec<u8>> {
    let mut response = response.map_err(|error| Error::Unavailable(error.to_string()))?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_vec()
        .map_err(|error| Error::Unavailable(error.to_string()))?;
    if response.status().is_success() {
        return Ok(body);
    }
    let detail = match serde_json::from_slice::<Problem>(&body) {
        Ok(problem) => problem.detail,
        Err(_) => format!("the server answered {status}"),
    };
    Err(match status {
        413 | 415 | 422 => Error::BadPhoto(detail),
        500.. => Error::Unavailable(detail),
        _ => Error::Refused(detail),
    })
}
