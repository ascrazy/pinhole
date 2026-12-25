//! Requests to the backend.

use std::{
    io::{self, Read},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use osm_companion_api::{
    AddedPhoto, AnswerPlace, AtRevision, Decide, Places, Problem, PutWalk, SetLocation, Ticket,
    WalkDetail, Walks,
};
use serde::{Serialize, de::DeserializeOwned};
use ureq::{
    Agent, Body, SendBody,
    http::{HeaderValue, Request, Response, header::AUTHORIZATION},
    middleware::MiddlewareNext,
};

use crate::{access::Lock, map::TileId};

/// Where the backend is, and what it takes to get in.
#[derive(Clone)]
pub struct Backend {
    /// For example `http://100.64.0.1:8700`.
    pub address: String,
    /// Needed by a backend that the internet can reach.
    pub token: Option<String>,
}

/// Such as `0.1.50`, for the server. Unknown in builds for development.
const VERSION: Option<&str> = option_env!("PINHOLE_APP_VERSION");

impl Backend {
    /// The address that was set when the app was built. The token is not in the app.
    pub fn built_in() -> Self {
        let address = option_env!("OSM_COMPANION_SERVER").unwrap_or("http://127.0.0.1:8700");
        Self {
            address: address.into(),
            token: None,
        }
    }

    /// Whether it is clear without asking the server that a token is missing.
    pub fn lacks_token(&self) -> bool {
        self.token.is_none() && self.address.starts_with("https://")
    }

    /// Where a newer app is.
    pub fn download_page(&self) -> String {
        format!("{}/app/", self.address.trim_end_matches('/'))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Worth trying again later: no connection, or the server has a problem.
    #[error("{0}")]
    Unavailable(String),
    /// The server will never accept this photo.
    #[error("{0}")]
    BadPhoto(String),
    #[error("the server does not accept the token")]
    WrongToken,
    #[error("this version of the app is too old for the server")]
    TooOld,
    /// Anything else the server refused.
    #[error("{0}")]
    Refused(String),
}

impl Error {
    /// Whether it is not about this request, so that all others would fail as well.
    pub fn is_general(&self) -> bool {
        matches!(self, Self::Unavailable(_)) || self.lock().is_some()
    }

    /// What the mapper has to do before anything works again.
    pub fn lock(&self) -> Option<Lock> {
        match self {
            Self::WrongToken => Some(Lock::Token(Some(
                "The server does not accept this token.".into(),
            ))),
            Self::TooOld => Some(Lock::Update),
            _ => None,
        }
    }
}

/// Something the mapper decided about a ticket. The revision is filled in when it is sent.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    Place(AnswerPlace),
    Decide(Decide),
    Locate(SetLocation),
    /// Sends the place to OpenStreetMap.
    Done,
    Skip,
    Reopen,
    /// Deletes the photo from the server.
    Remove,
}

type Result<T> = std::result::Result<T, Error>;

pub struct Server {
    agent: Agent,
    address: String,
}

impl Server {
    pub fn new(backend: &Backend) -> Self {
        Self::with_timeout(backend, Duration::from_secs(60))
    }

    /// Photos have several megabytes, and the network is slow in some streets.
    pub fn for_uploads(backend: &Backend) -> Self {
        Self::with_timeout(backend, Duration::from_secs(300))
    }

    fn with_timeout(backend: &Backend, timeout: Duration) -> Self {
        let token = backend.token.as_ref();
        let token = token.and_then(|token| HeaderValue::from_str(&format!("Bearer {token}")).ok());
        let authorize = move |mut request: Request<SendBody>, next: MiddlewareNext| {
            if let Some(token) = &token {
                request.headers_mut().insert(AUTHORIZATION, token.clone());
            }
            if let Some(version) = VERSION {
                let version = HeaderValue::from_static(version);
                request.headers_mut().insert("x-app-version", version);
            }
            next.handle(request)
        };
        let agent = Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(timeout))
            .middleware(authorize)
            .build()
            .into();
        Self {
            agent,
            address: format!("{}/api/v1", backend.address.trim_end_matches('/')),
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

    /// Adds a photo to a walk, and counts the bytes that were sent. Safe to repeat.
    pub fn add_photo(&self, walk_id: &str, photo: &[u8], sent: &AtomicU64) -> Result<AddedPhoto> {
        let request = self
            .agent
            .post(format!("{}/walks/{walk_id}/photos", self.address))
            .header("content-type", "application/octet-stream")
            .header("content-length", photo.len().to_string());
        let mut photo = Counted { photo, sent };
        json(request.send(SendBody::from_reader(&mut photo)))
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

    /// Carries out what the mapper decided, and returns the ticket as it is then, if there still is
    /// one.
    pub fn act(
        &self,
        ticket_id: &str,
        expected_revision: i64,
        act: &Act,
    ) -> Result<Option<Ticket>> {
        let plain = AtRevision { expected_revision };
        let ticket = match act {
            Act::Place(place) => {
                let mut place = place.clone();
                place.expected_revision = expected_revision;
                self.command(ticket_id, "place", &place)
            }
            Act::Decide(decide) => {
                let mut decide = decide.clone();
                decide.expected_revision = expected_revision;
                self.command(ticket_id, "decision", &decide)
            }
            Act::Locate(place) => {
                let mut place = *place;
                place.expected_revision = expected_revision;
                let body = serde_json::to_vec(&place).map_err(unreadable)?;
                let url = format!("{}/tickets/{ticket_id}/location", self.address);
                let request = self.agent.put(url);
                json(
                    request
                        .header("content-type", "application/json")
                        .send(body),
                )
            }
            Act::Done => self.command(ticket_id, "done", &plain),
            Act::Skip => self.command(ticket_id, "skip", &plain),
            Act::Reopen => self.command(ticket_id, "reopen", &plain),
            Act::Remove => {
                let url = format!(
                    "{}/tickets/{ticket_id}?expected_revision={expected_revision}",
                    self.address
                );
                let answer = self.agent.delete(url).call();
                // If it is gone already, only the first answer got lost.
                if !answer.as_ref().is_ok_and(|answer| answer.status() == 404) {
                    bytes(answer)?;
                }
                return Ok(None);
            }
        };
        ticket.map(Some)
    }

    fn command(&self, ticket_id: &str, name: &str, body: &impl Serialize) -> Result<Ticket> {
        let body = serde_json::to_vec(body).map_err(unreadable)?;
        let url = format!("{}/tickets/{ticket_id}/{name}", self.address);
        let request = self.agent.post(url);
        json(
            request
                .header("content-type", "application/json")
                .send(body),
        )
    }

    /// Everything on the map around a ticket's photo.
    pub fn places(&self, ticket_id: &str) -> Result<Places> {
        let url = format!("{}/tickets/{ticket_id}/places", self.address);
        json(self.agent.get(url).call())
    }

    /// A square piece of the map, as an image.
    pub fn tile(&self, tile: TileId) -> Result<Vec<u8>> {
        let TileId { z, x, y } = tile;
        bytes(
            self.agent
                .get(format!("{}/map/{z}/{x}/{y}", self.address))
                .call(),
        )
    }

    /// Reads the photos of a ticket again after a failure.
    pub fn retry(&self, ticket_id: &str) -> Result<()> {
        let url = format!("{}/tickets/{ticket_id}/retry", self.address);
        bytes(self.agent.post(url).send_empty()).map(drop)
    }
}

/// Counts what is read from a photo.
struct Counted<'a> {
    photo: &'a [u8],
    sent: &'a AtomicU64,
}

impl Read for Counted<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let length = self.photo.read(buffer)?;
        self.sent.fetch_add(length as u64, Ordering::Relaxed);
        Ok(length)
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
        401 => Error::WrongToken,
        426 => Error::TooOld,
        413 | 415 | 422 => Error::BadPhoto(detail),
        500.. => Error::Unavailable(detail),
        _ => Error::Refused(detail),
    })
}
