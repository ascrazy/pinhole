//! Requests to the backend.

use std::{
    io::{self, Read},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::Duration,
};

use flate2::{Compression, write::GzEncoder};
use pinhole_api::{
    AddedPhoto, AnswerPlace, AskForWork, AtRevision, COMMAND_HEADER, Decide, EditDetail, Edits,
    Failed, FinishSignIn, FoundPlace, GENERATION, GENERATION_HEADER, NO_LOCATION, NewReading,
    OWN_AI_HEADER, Places, Problem, PutWalk, REVISION_HEADER, SignedIn, Ticket, ToFind, WalkDetail,
    Walks, Work,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use ureq::{
    Agent, Body, SendBody,
    http::{HeaderValue, Request, Response},
    middleware::MiddlewareNext,
};

use crate::{decisions::Decided, map::TileId};

/// Such as `0.1.50`, for the server. Unknown in builds for development.
const VERSION: Option<&str> = option_env!("PINHOLE_APP_VERSION");

/// Whether this app is for a real server.
pub const IS_REAL: bool = VERSION.is_some();

/// Set when the app is built, for example `http://100.64.0.1:8700`.
pub const ADDRESS: &str = match option_env!("PINHOLE_SERVER") {
    Some(address) => address,
    None => "http://127.0.0.1:8700",
};

/// What the real server gets is published on OpenStreetMap, so an app for trying things out must not
/// be able to reach it. Only deploy/build-app.sh sets a version. An emulator reaches this computer
/// with `adb reverse`.
const _: () = assert!(
    VERSION.is_some() || is_this_computer(ADDRESS),
    "only deploy/build-app.sh builds apps for a real server: unset PINHOLE_SERVER, or set it to http://127.0.0.1:<port>"
);

/// Whether it is `http://127.0.0.1:` and a port, and nothing else.
const fn is_this_computer(address: &str) -> bool {
    let (address, start) = (address.as_bytes(), b"http://127.0.0.1:");
    if address.len() <= start.len() {
        return false;
    }
    let mut i = 0;
    while i < address.len() {
        let fits = if i < start.len() {
            address[i] == start[i]
        } else {
            address[i].is_ascii_digit()
        };
        if !fits {
            return false;
        }
        i += 1;
    }
    true
}

/// Where a newer app is.
pub fn download_page() -> String {
    format!("{}/app/", ADDRESS.trim_end_matches('/'))
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Worth trying again later: no connection, or the server has a problem.
    #[error("{0}")]
    Unavailable(String),
    /// The server will never accept this photo.
    #[error("{0}")]
    BadPhoto(String),
    /// It does not say where it was taken. True if there are only zeros instead.
    #[error("{NO_LOCATION}")]
    NoLocation(bool),
    #[error("this version of the app is too old for the server")]
    TooOld,
    /// The session is over.
    #[error("signed out")]
    SignedOut,
    /// The server is fine, but the one that draws the map is not.
    #[error("{0}")]
    NoMap(String),
    /// Anything else the server refused.
    #[error("{0}")]
    Refused(String),
}

/// Something the mapper decided about a ticket. The revision is filled in when it is sent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Act {
    Place(AnswerPlace),
    Decide(Decide),
    /// Sends the place to OpenStreetMap.
    Done,
    Skip,
    Reopen,
    /// Deletes the photo from the server.
    Remove,
}

impl Error {
    /// Whether it is not about this request, so that others would fail as well.
    pub fn is_general(&self) -> bool {
        matches!(self, Self::Unavailable(_) | Self::SignedOut | Self::TooOld)
    }
}

type Result<T> = std::result::Result<T, Error>;

pub struct Server {
    agent: Agent,
    /// Without the path of the API.
    root: String,
    address: String,
}

impl Server {
    /// With the token of a session, if there is one.
    pub fn new(address: &str, session: Option<&str>) -> Self {
        Self::with_timeout(address, session, Duration::from_secs(60))
    }

    /// Photos have several megabytes, and the network is slow in some streets.
    pub fn for_uploads(address: &str, session: Option<&str>) -> Self {
        Self::with_timeout(address, session, Duration::from_secs(300))
    }

    fn with_timeout(address: &str, session: Option<&str>, timeout: Duration) -> Self {
        let bearer = session.and_then(|token| format!("Bearer {token}").parse().ok());
        let agent = Agent::config_builder()
            .middleware(
                move |mut request: Request<SendBody>, next: MiddlewareNext| {
                    if let Some(bearer) = &bearer {
                        let bearer: &HeaderValue = bearer;
                        request
                            .headers_mut()
                            .insert("authorization", bearer.clone());
                    }
                    let headers = request.headers_mut();
                    headers.insert(GENERATION_HEADER, HeaderValue::from(GENERATION));
                    if let Some(version) = VERSION {
                        let version = HeaderValue::from_static(version);
                        request.headers_mut().insert("x-app-version", version);
                    }
                    next.handle(request)
                },
            )
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(timeout))
            .build()
            .into();
        let root = address.trim_end_matches('/').to_owned();
        Self {
            agent,
            address: format!("{root}/api/v1"),
            root,
        }
    }

    /// The page on which signing in starts, for the browser.
    pub fn sign_in_page(&self, challenge: &str) -> String {
        format!("{}/auth/start?challenge={challenge}", self.root)
    }

    /// Exchanges the code from the browser for a session.
    pub fn finish_sign_in(&self, code: &str, verifier: &str) -> Result<SignedIn> {
        let body = serde_json::to_vec(&FinishSignIn {
            code: code.to_owned(),
            verifier: verifier.to_owned(),
        });
        let request = self
            .agent
            .post(format!("{}/auth/session", self.root))
            .header("content-type", "application/json");
        json(request.send(body.map_err(unreadable)?))
    }

    pub fn sign_out(&self) -> Result<()> {
        bytes(
            self.agent
                .delete(format!("{}/session", self.address))
                .call(),
        )
        .map(drop)
    }

    /// Deletes everything about whoever is signed in.
    pub fn delete_account(&self) -> Result<()> {
        bytes(
            self.agent
                .delete(format!("{}/account", self.address))
                .call(),
        )
        .map(drop)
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

    /// The same, but None if `gives_up` becomes true before half of it has arrived. That frees the
    /// connection for something else.
    pub fn large_unless(&self, photo_id: &str, gives_up: &AtomicBool) -> Result<Option<Vec<u8>>> {
        let url = format!("{}/photos/{photo_id}/large", self.address);
        let answer = self.agent.get(url).call();
        if !answer.as_ref().is_ok_and(|it| it.status().is_success()) {
            return bytes(answer).map(Some);
        }
        let mut answer = answer.map_err(|error| Error::Unavailable(error.to_string()))?;
        let length = answer.body().content_length().unwrap_or(0);
        let (mut body, mut part) = (Vec::new(), [0; 16 * 1024]);
        let mut reader = answer.body_mut().as_reader();
        loop {
            if gives_up.load(Ordering::Relaxed) && (body.len() as u64) * 2 < length {
                return Ok(None);
            }
            let read = reader.read(&mut part);
            match read.map_err(|error| Error::Unavailable(error.to_string()))? {
                0 => return Ok(Some(body)),
                n => body.extend_from_slice(&part[..n]),
            }
        }
    }

    /// Carries out what the mapper decided. Returns the ticket as it is then, if there still is one,
    /// and the revision that the decision led to. Safe to repeat.
    pub fn act(&self, decided: &Decided, expected_revision: i64) -> Result<Option<(Ticket, i64)>> {
        let plain = AtRevision { expected_revision };
        let ticket_id = &decided.ticket_id;
        let answer = match &decided.act {
            Act::Place(place) => {
                let mut place = place.clone();
                place.expected_revision = expected_revision;
                self.command(decided, "place", &place)
            }
            Act::Decide(decide) => {
                let mut decide = decide.clone();
                decide.expected_revision = expected_revision;
                self.command(decided, "decision", &decide)
            }
            Act::Done => self.command(decided, "done", &plain),
            Act::Skip => self.command(decided, "skip", &plain),
            Act::Reopen => self.command(decided, "reopen", &plain),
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
        answer.map(Some)
    }

    fn command(
        &self,
        decided: &Decided,
        name: &str,
        body: &impl Serialize,
    ) -> Result<(Ticket, i64)> {
        let body = serde_json::to_vec(body).map_err(unreadable)?;
        let url = format!("{}/tickets/{}/{name}", self.address, decided.ticket_id);
        let answer = self
            .agent
            .post(url)
            .header("content-type", "application/json")
            .header(COMMAND_HEADER, &decided.id)
            .send(body);
        let revision = answer.as_ref().ok().and_then(|answer| {
            let revision = answer.headers().get(REVISION_HEADER)?;
            revision.to_str().ok()?.parse().ok()
        });
        let ticket: Ticket = json(answer)?;
        // Older servers do not say it.
        let revision = revision.unwrap_or(ticket.revision);
        Ok((ticket, revision))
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

    /// The mapper's edits on OpenStreetMap: the newest ones, or those from before a time.
    pub fn edits(&self, before: Option<&str>) -> Result<Edits> {
        let before = before.map_or_else(String::new, |time| format!("?before={time}"));
        json(
            self.agent
                .get(format!("{}/edits{before}", self.address))
                .call(),
        )
    }

    /// What one of them changed.
    pub fn edit(&self, id: i64) -> Result<EditDetail> {
        json(
            self.agent
                .get(format!("{}/edits/{id}", self.address))
                .call(),
        )
    }

    /// Reads the photos of a ticket again after a failure.
    pub fn retry(&self, ticket_id: &str) -> Result<()> {
        let url = format!("{}/tickets/{ticket_id}/retry", self.address);
        bytes(self.agent.post(url).send_empty()).map(drop)
    }
}

/// Why a request about a task did not work. What it means depends on the provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// 0 if there was no answer.
    pub status: u16,
    /// Empty if it does not come from our server.
    pub code: String,
    pub detail: String,
    pub wait: Option<Duration>,
}

impl Refusal {
    fn unreachable(error: impl ToString) -> Self {
        Self {
            status: 0,
            code: String::new(),
            detail: error.to_string(),
            wait: None,
        }
    }
}

type Told<T> = std::result::Result<T, Refusal>;

/// Reading photos and finding their places. See docs/reading.md.
impl Server {
    fn tell(&self, path: &str, body: &impl Serialize) -> Told<Vec<u8>> {
        let body = serde_json::to_vec(body).map_err(Refusal::unreachable)?;
        let request = self
            .agent
            .post(format!("{}/work{path}", self.address))
            .header("content-type", "application/json");
        told(request.send(body)).map(|(_, body)| body)
    }

    /// Asks for something to do, and says what this phone still works on. With `own_ai`, the tasks are for
    /// an AI of the mapper's own, if the server allows that.
    pub fn work(&self, ask: &AskForWork, own_ai: bool) -> Told<Work> {
        let body = serde_json::to_vec(ask).map_err(Refusal::unreachable)?;
        let mut request = self
            .agent
            .post(format!("{}/work", self.address))
            .header("content-type", "application/json");
        if own_ai {
            request = request.header(OWN_AI_HEADER, "chatgpt");
        }
        parsed(&told(request.send(body))?.1)
    }

    /// Asks the AI. None if it needs longer: then [`Self::answer`] has the answer later.
    pub fn ask(&self, task: &str, question: &Value) -> Told<Option<Value>> {
        let mut body = GzEncoder::new(Vec::new(), Compression::fast());
        // Without this, a photo takes a third more data than it has bytes.
        serde_json::to_writer(&mut body, question).map_err(Refusal::unreachable)?;
        let body = body.finish().map_err(Refusal::unreachable)?;
        let request = self
            .agent
            .post(format!("{}/work/{task}/answer", self.address))
            .header("content-type", "application/json")
            .header("content-encoding", "gzip");
        if_there(told(request.send(body))?)
    }

    /// The answer to a question that was asked before.
    pub fn answer(&self, task: &str) -> Told<Option<Value>> {
        let url = format!("{}/work/{task}/answer", self.address);
        if_there(told(self.agent.get(url).call())?)
    }

    pub fn was_read(&self, task: &str, reading: &NewReading) -> Told<()> {
        self.tell(&format!("/{task}/reading"), reading).map(drop)
    }

    /// What is needed to find a place. None if the server still gets the map.
    pub fn to_find(&self, task: &str) -> Told<Option<ToFind>> {
        let url = format!("{}/work/{task}/places", self.address);
        if_there(told(self.agent.get(url).call())?)
    }

    pub fn was_found(&self, task: &str, found: &FoundPlace) -> Told<()> {
        self.tell(&format!("/{task}/place"), found).map(drop)
    }

    pub fn failed(&self, task: &str, why: &Failed) -> Told<()> {
        self.tell(&format!("/{task}/failed"), why).map(drop)
    }

    /// A photo that this phone does not have any more, as the model gets it.
    pub fn for_reading(&self, photo_id: &str) -> Told<Vec<u8>> {
        let url = format!("{}/photos/{photo_id}/for-reading", self.address);
        told(self.agent.get(url).call()).map(|(_, bytes)| bytes)
    }
}

fn parsed<T: DeserializeOwned>(body: &[u8]) -> Told<T> {
    serde_json::from_slice(body).map_err(Refusal::unreachable)
}

fn if_there<T: DeserializeOwned>((status, body): (u16, Vec<u8>)) -> Told<Option<T>> {
    if status == 202 {
        return Ok(None);
    }
    parsed(&body).map(Some)
}

fn told(response: std::result::Result<Response<Body>, ureq::Error>) -> Told<(u16, Vec<u8>)> {
    let mut response = response.map_err(Refusal::unreachable)?;
    let status = response.status();
    let wait = response.headers().get("retry-after");
    let wait = wait.and_then(|wait| wait.to_str().ok()?.parse().ok());
    let body = response.body_mut().read_to_vec();
    let body = body.map_err(Refusal::unreachable)?;
    if status.is_success() {
        return Ok((status.as_u16(), body));
    }
    let problem = serde_json::from_slice::<Problem>(&body).ok();
    let (code, detail) = problem.map_or_else(
        || (String::new(), format!("the server answered {status}")),
        |problem| (problem.code, problem.detail),
    );
    Err(Refusal {
        status: status.as_u16(),
        code,
        detail,
        wait: wait.map(Duration::from_secs),
    })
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
        Ok(problem) if problem.code == "map_unavailable" => {
            return Err(Error::NoMap(problem.detail));
        }
        // Our server works, but OpenStreetMap does not. Nothing else has to wait for that.
        Ok(problem) if problem.code == "edits_unavailable" => {
            return Err(Error::Refused(problem.detail));
        }
        Ok(problem) => problem.detail,
        Err(_) => format!("the server answered {status}"),
    };
    Err(match status {
        401 => Error::SignedOut,
        426 => Error::TooOld,
        413 | 415 | 422 => Error::BadPhoto(detail),
        500.. => Error::Unavailable(detail),
        _ => Error::Refused(detail),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_port_on_this_computer_is_for_trying_things_out() {
        assert!(is_this_computer("http://127.0.0.1:8700"));
        for other in [
            "https://pinhole.example",
            "https://127.0.0.1:8700",
            "http://127.0.0.1:",
            "http://127.0.0.1:8700/",
            "http://127.0.0.1:1@pinhole.example",
            "http://100.64.0.1:8700",
            "",
        ] {
            assert!(!is_this_computer(other), "{other}");
        }
    }
}
