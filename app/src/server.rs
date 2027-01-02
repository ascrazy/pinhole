//! Requests to the backend.

use std::time::Duration;

use flate2::{Compression, write::GzEncoder};
use pinhole_core::record::Work;
use pinhole_protocol::{
    Activate, Activated, Challenge, Device, GENERATION, GENERATION_HEADER, Problem,
};
use pinhole_protocol::{AiOffer, Servers};
use serde::de::DeserializeOwned;
use serde_json::Value;
use ureq::{
    Agent, Body, SendBody,
    http::{HeaderValue, Request, Response},
    middleware::MiddlewareNext,
};

/// Such as `0.1.50`, for the server. Unknown in builds for development.
pub const VERSION: Option<&str> = option_env!("PINHOLE_APP_VERSION");

/// Whether this app is for a real server.
pub const IS_REAL: bool = VERSION.is_some();

/// Whether this is "Pinhole Trial", which can be on a phone next to the real app. `scripts/dev trial` builds it.
pub const IS_TRIAL: bool = option_env!("PINHOLE_TRIAL").is_some();
const _: () = assert!(
    !(IS_TRIAL && IS_REAL),
    "a trial is never for a real server: unset PINHOLE_TRIAL"
);

/// Where newer versions of the app are, and how others on the internet can find out what it is. Set when the app is
/// built, for example `http://100.64.0.1:8700`.
pub const ADDRESS: &str = match option_env!("PINHOLE_SERVER") {
    Some(address) => address,
    None => "http://127.0.0.1:8700",
};

/// Where Pinhole AI is, which every request in this file goes to. The same address, unless the app is built with
/// another one.
pub const AI: &str = match option_env!("PINHOLE_AI") {
    Some(address) => address,
    None => ADDRESS,
};

/// What an app for a real server publishes is on OpenStreetMap, so one for trying things out must not
/// be able to reach any. Only deploy/build-app.sh sets a version. An emulator reaches this computer
/// with `adb reverse`.
const _: () = assert!(
    VERSION.is_some() || is_this_computer(ADDRESS) && is_this_computer(AI),
    "only deploy/build-app.sh builds apps for a real server: unset PINHOLE_SERVER and PINHOLE_AI, or set them to http://127.0.0.1:<port>"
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

/// Where the stand-in of `scripts/dev` for everything else is: at the next port after the backend.
pub fn stand_in() -> String {
    let port = ADDRESS.rsplit(':').next();
    let port = port
        .and_then(|port| port.parse::<u16>().ok())
        .unwrap_or(8700);
    format!("http://127.0.0.1:{}", port.wrapping_add(1))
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
    #[error("this version of the app is too old for the server")]
    TooOld,
    /// Pinhole AI is not on for this phone any more.
    #[error("signed out")]
    SignedOut,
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
    /// With the token for Pinhole AI, if it is on.
    pub fn new(address: &str, token: Option<&str>) -> Self {
        Self::with_timeout(address, token, Duration::from_secs(60))
    }

    /// The AI gets photos with several megabytes, and the network is slow in some streets.
    pub fn for_reading(address: &str, token: Option<&str>) -> Self {
        Self::with_timeout(address, token, Duration::from_secs(300))
    }

    fn with_timeout(address: &str, token: Option<&str>, timeout: Duration) -> Self {
        let bearer = token.and_then(|token| format!("Bearer {token}").parse().ok());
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
        let address = format!("{}/api/v1", address.trim_end_matches('/'));
        Self { agent, address }
    }

    /// Turns Pinhole AI off for this phone, and deletes the answers that the server still has.
    pub fn deactivate(&self) -> Result<()> {
        bytes(self.agent.delete(format!("{}/device", self.address)).call()).map(drop)
    }
}

/// Why a request did not work. What it means depends on what it was about.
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

impl Refusal {
    /// Something on this phone does not work.
    pub(crate) fn here(code: &str) -> Self {
        Self {
            code: code.into(),
            ..Self::unreachable("")
        }
    }
}

type Told<T> = std::result::Result<T, Refusal>;

/// What a phone needs that keeps everything itself. See docs/local-first.md.
impl Server {
    /// While someone waits for it.
    pub fn for_activating(address: &str) -> Self {
        Self::with_timeout(address, None, Duration::from_secs(20))
    }

    /// For questions that hold up other things. Without an answer, the phone goes on with what it knows.
    pub fn quick(address: &str) -> Self {
        Self::with_timeout(address, None, Duration::from_secs(5))
    }

    /// Whom to ask about the map. Needs no account.
    pub fn servers(&self) -> Result<Servers> {
        json(self.agent.get(format!("{}/servers", self.address)).call())
    }

    /// What this phone's secure hardware has to sign.
    pub fn challenge(&self) -> Told<Challenge> {
        let url = format!("{}/device/challenge", self.address);
        parsed(&told(self.agent.get(url).call())?.1)
    }

    pub fn activate(&self, proof: &Activate) -> Told<Activated> {
        let body = serde_json::to_vec(proof).map_err(Refusal::unreachable)?;
        let request = self
            .agent
            .post(format!("{}/device", self.address))
            .header("content-type", "application/json");
        parsed(&told(request.send(body))?.1)
    }

    /// What is left for this phone.
    pub fn device(&self) -> Result<Device> {
        json(self.agent.get(format!("{}/device", self.address)).call())
    }

    /// The Pinhole AI for this phone. `waiting` photos were read and still need their place.
    pub fn offer(&self, waiting: usize) -> Told<AiOffer> {
        let url = format!("{}/ai?waiting={waiting}", self.address);
        parsed(&told(self.agent.get(url).call())?.1)
    }

    /// Asks the AI. Asking again with the same ID gives the same answer and costs nothing. None if it needs
    /// longer: then [`Self::answer`] has it later.
    pub fn ask(
        &self,
        id: &str,
        kind: Work,
        waiting: usize,
        question: &Value,
    ) -> Told<Option<Value>> {
        let mut body = GzEncoder::new(Vec::new(), Compression::fast());
        // Without this, a photo takes a third more data than it has bytes.
        serde_json::to_writer(&mut body, question).map_err(Refusal::unreachable)?;
        let body = body.finish().map_err(Refusal::unreachable)?;
        let kind = match kind {
            Work::Read => "read",
            Work::Find => "find",
        };
        let request = self
            .agent
            .post(format!(
                "{}/ai/{id}?kind={kind}&waiting={waiting}",
                self.address
            ))
            .header("content-type", "application/json")
            .header("content-encoding", "gzip");
        if_there(told(request.send(body))?)
    }

    /// The answer to a question that was asked before.
    pub fn answer(&self, id: &str) -> Told<Option<Value>> {
        let url = format!("{}/ai/{id}", self.address);
        if_there(told(self.agent.get(url).call())?)
    }

    /// The phone has saved what came of an answer.
    pub fn forget_answer(&self, id: &str) -> Told<()> {
        let url = format!("{}/ai/{id}", self.address);
        told(self.agent.delete(url).call()).map(drop)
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
        401 => Error::SignedOut,
        426 => Error::TooOld,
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
