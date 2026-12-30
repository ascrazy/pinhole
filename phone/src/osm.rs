//! OpenStreetMap, as this phone asks it. What it asks is in `pinhole_core`. See docs/publishing.md.

use std::{
    future::Future,
    pin::pin,
    task::{Context, Poll, Waker},
    time::Duration,
};

use pinhole_core::{
    osm::{self, Osm, history::History, login::Login},
    remote::{Method, RemoteError, Request, Web},
    send,
};
use ureq::{Agent, Body, http::Response};

use crate::server::{self, IS_REAL, VERSION};

/// The address that opens the app after signing in. AndroidManifest.xml has it, and so has the application at
/// OpenStreetMap.
pub const BACK: &str = "me.ascrazy.pinhole://openstreetmap";
/// Pinhole's number at OpenStreetMap, which is no secret. Our server accepts nobody with another one: see
/// deploy/fly/pinhole.toml.
const CLIENT_ID: &str = "ugHFBvqABJYSV-Sj7eFpGZ4OUaJMGgLNPTq3VojmScE";
/// The download of a large edit is some megabytes.
const LARGEST: u64 = 64 * 1024 * 1024;

/// The end of something that never has to wait, because everything that a phone does in it is over when it
/// returns.
pub fn done<T>(work: impl Future<Output = T>) -> T {
    let mut work = pin!(work);
    let mut context = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(result) = work.as_mut().poll(&mut context) {
            return result;
        }
    }
}

/// Sends requests. It never repeats one.
#[derive(Clone)]
pub struct Wire(Agent);

impl Wire {
    fn new(timeout: Duration) -> Self {
        // Whoever runs OpenStreetMap wants to know which app it is, and where to find whoever makes it.
        let version = VERSION.unwrap_or("dev");
        let user_agent = format!("Pinhole/{version} (Android; +{})", server::ADDRESS);
        let agent = Agent::config_builder()
            .user_agent(user_agent)
            .http_status_as_error(false)
            // It could lead a token elsewhere.
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(timeout))
            .build();
        Self(agent.into())
    }
}

fn answered(answer: Result<Response<Body>, ureq::Error>) -> Result<Vec<u8>, RemoteError> {
    let mut answer = answer.map_err(RemoteError::unavailable)?;
    let wait = answer.headers().get("retry-after");
    let wait = wait.and_then(|wait| wait.to_str().ok()?.parse().ok());
    let body = answer.body_mut().with_config().limit(LARGEST).read_to_vec();
    let body = body.map_err(RemoteError::unavailable)?;
    let status = answer.status();
    if status.is_success() {
        return Ok(body);
    }
    let wait = wait.map(Duration::from_secs);
    Err(RemoteError::refused(status.as_u16(), status, wait, &body))
}

impl Web for Wire {
    async fn send(&self, request: Request) -> Result<Vec<u8>, RemoteError> {
        let Self(agent) = self;
        let Request {
            method,
            url,
            token,
            body,
        } = request;
        let bearer = token.map(|token| format!("Bearer {token}"));
        let mut sent = match method {
            Method::Get => {
                let mut sent = agent.get(url);
                if let Some(bearer) = bearer {
                    sent = sent.header("authorization", bearer);
                }
                return answered(sent.call());
            }
            Method::Post => agent.post(url),
            Method::Put => agent.put(url),
        };
        if let Some(bearer) = bearer {
            sent = sent.header("authorization", bearer);
        }
        answered(match body {
            Some((kind, body)) => sent.header("content-type", kind).send(body),
            None => sent.send_empty(),
        })
    }
}

/// Where this app edits: OpenStreetMap, or a stand-in.
#[derive(Debug, Clone)]
pub struct Site {
    pub url: String,
    pub client_id: String,
}

impl Site {
    /// For the app as it was built. Only one for a real server can reach the real map. All others use the stand-in
    /// of `scripts/dev`.
    pub fn of_this_app() -> Self {
        let (url, client_id) = if IS_REAL {
            (osm::LIVE.to_owned(), CLIENT_ID)
        } else {
            (server::stand_in(), "pinhole")
        };
        Self {
            url,
            client_id: client_id.to_owned(),
        }
    }

    pub fn login(&self) -> Login<Wire> {
        let wire = Wire::new(Duration::from_secs(20));
        Login::new(&self.url, &self.client_id, BACK, wire)
    }

    /// To edit in the name of whoever this token belongs to.
    pub fn editor(&self, token: &str) -> Osm<Wire> {
        Osm::new(&self.url, token, Wire::new(Duration::from_secs(60)))
    }

    /// What everyone can read.
    pub fn history(&self) -> History<Wire> {
        History::new(&self.url, Wire::new(Duration::from_secs(30)))
    }

    /// Someone's page.
    pub fn profile(&self, name: &str) -> String {
        format!("{}/user/{}", self.url, osm::login::encode(name))
    }
}

/// For pictures of the app without a phone: with `PINHOLE_BROWSER=none`, it plays the browser itself, which allows
/// everything. Returns the address that opens the app. That only works with a stand-in.
pub fn browse_alone(page: &str) -> Option<String> {
    if IS_REAL || std::env::var_os("PINHOLE_BROWSER").is_none_or(|browser| browser != "none") {
        return None;
    }
    let Wire(agent) = Wire::new(Duration::from_secs(5));
    let answer = agent.get(format!("{page}&allow=yes")).call().ok()?;
    let link = answer.headers().get("location")?;
    Some(link.to_str().ok()?.to_owned())
}

/// How this app signs its edits.
pub fn signature() -> String {
    send::signature(VERSION.unwrap_or("dev"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Our server only believes OpenStreetMap about people who signed in to the same application.
    #[test]
    fn the_server_expects_the_same_application() {
        let settings = include_str!("../../deploy/fly/pinhole.toml");
        assert!(settings.contains(&format!("osm_client_id = \"{CLIENT_ID}\"")));
        assert!(include_str!("../AndroidManifest.xml").contains("android:host=\"openstreetmap\""));
    }

    #[test]
    fn an_app_for_trying_things_out_never_reaches_the_real_map() {
        let site = Site::of_this_app();
        assert!(site.url.starts_with("http://127.0.0.1:"), "{}", site.url);
    }

    /// If the library sent an upload again by itself, a new place could be on the map twice.
    #[test]
    fn a_request_is_never_repeated() {
        use std::{io::Read, net::TcpListener, sync::mpsc::channel, thread};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (tell, told) = channel();
        thread::spawn(move || {
            for mut visitor in listener.incoming().flatten() {
                // Takes it, and hangs up without an answer.
                let read = visitor.read(&mut [0; 4096]).unwrap();
                tell.send(read).unwrap();
            }
        });
        let request = || Request {
            method: Method::Post,
            url: format!("http://{address}/upload"),
            token: Some("t".into()),
            body: Some(("text/xml", "<osmChange/>".into())),
        };
        let wire = Wire::new(Duration::from_secs(5));
        let error = done(wire.send(request())).unwrap_err();
        assert_eq!((error.status, error.code), (None, "unavailable"));
        assert!(told.recv_timeout(Duration::from_secs(1)).is_ok());
        let again = told.recv_timeout(Duration::from_millis(500));
        assert!(again.is_err(), "it was sent once more");
    }
}
