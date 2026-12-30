//! Signing in with ChatGPT. See developers.openai.com/siwc/token-sharing-open-source/sign-in.
//!
//! 1. The app opens OpenAI's page in the browser. The first time, that also registers the app for this
//!    mapper, so it needs neither a client ID nor a secret of its own.
//! 2. The browser comes back to a tiny server on this phone, with a code.
//! 3. The app exchanges the code for access, and checks whose it is.
//!
//! Android freezes an app soon after the browser covers it, and a frozen one cannot answer. So
//! `SignIn.kt` keeps it awake for as long as [`waits`] says.

use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        Condvar, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::openai::RESOURCE;
use crate::session::decode;

/// What the app wants to be allowed. The last one is the plan.
const SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
pub(super) const PLAN: &str = "chatgpt.tokens.use.direct";
/// Stands for an app that is not registered yet.
const NEW_CLIENT: &str = "dynamic_agent_client";
/// The name that OpenAI shows. The mapper can change it there.
const NAME: &str = "Pinhole";
/// Only the port may differ between two sign-ins.
const CALLBACK: &str = "/auth/callback";
/// Opens the app again. AndroidManifest.xml has it as well.
pub const BACK: &str = "me.ascrazy.pinhole://chatgpt";
/// How long someone can stay on OpenAI's pages, for example to look for a password.
const LONGEST: Duration = Duration::from_secs(15 * 60);
const STEP: Duration = Duration::from_millis(100);
const LONGEST_REQUEST: u64 = 16 * 1024;

/// Why no plan was connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// The mapper said no.
    Denied,
    /// They are signed in, but the app must not use the plan.
    WithoutPlan,
    /// It is not the account that they connected before.
    OtherAccount,
    TooLate,
    Unreachable,
    /// OpenAI did not do what it says it does.
    Failed,
}

/// What an earlier sign-in left.
#[derive(Clone)]
pub(super) struct Known {
    pub client_id: String,
    pub subject: Option<String>,
    /// OpenAI has to ask again, because the mapper did not allow the plan the last time.
    pub asks_again: bool,
}

/// One visit to OpenAI's pages.
pub(super) struct Attempt {
    /// Who wants to connect a plan, by their number on OpenStreetMap.
    pub osm_id: i64,
    pub known: Option<Known>,
    pub nonce: String,
    /// Proves that the app that ends the sign-in is the one that started it.
    pub verifier: String,
    pub redirect: String,
    state: String,
    listener: TcpListener,
    is_over: AtomicBool,
    is_taken: AtomicBool,
    /// From before the browser opens until it has got its answer.
    _awake: Awake,
}

/// With what the browser came back.
pub(super) struct Return {
    pub code: String,
    pub client_id: Option<String>,
}

fn secret() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

fn encode(text: &str) -> String {
    let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-._~".contains(&byte);
    let letter = |byte: u8| match is_plain(byte) {
        true => char::from(byte).to_string(),
        false => format!("%{byte:02X}"),
    };
    text.bytes().map(letter).collect()
}

impl Attempt {
    pub(super) fn new(osm_id: i64, known: Option<Known>) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        Ok(Self {
            osm_id,
            known,
            nonce: secret(),
            verifier: secret(),
            redirect: format!("http://127.0.0.1:{port}{CALLBACK}"),
            state: secret(),
            listener,
            is_over: AtomicBool::new(false),
            is_taken: AtomicBool::new(false),
            _awake: Awake::new(),
        })
    }

    /// The page to open. `host` is the ID of this installation.
    pub(super) fn page(&self, auth: &str, host: &str) -> String {
        let challenge = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(&self.verifier));
        let host = format!("urn:uuid:{host}");
        let client = self.known.as_ref().map(|known| known.client_id.as_str());
        let mut fields = vec![
            ("client_id", client.unwrap_or(NEW_CLIENT)),
            ("ext_agent_host_id", &host),
            ("response_type", "code"),
            ("redirect_uri", &self.redirect),
            ("scope", SCOPE),
            ("resource", RESOURCE),
            ("state", &self.state),
            ("nonce", &self.nonce),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge),
        ];
        match &self.known {
            None => fields.push(("agent_name_hint", NAME)),
            Some(known) => {
                // Without the address of the account, because Android's log shows what opens the browser.
                fields.extend(known.asks_again.then_some(("prompt", "consent")));
            }
        }
        let fields = fields
            .iter()
            .map(|(name, value)| format!("{name}={}", encode(value)));
        let fields = fields.collect::<Vec<_>>().join("&");
        format!("{auth}/api/accounts/authorize?{fields}")
    }

    pub(super) fn end(&self) {
        self.is_over.store(true, Ordering::Relaxed);
    }

    pub(super) fn is_over(&self) -> bool {
        self.is_over.load(Ordering::Relaxed)
    }

    /// Waits for the browser, and shows there how `finish` went. None if the mapper gave up in the app.
    pub(super) fn wait(
        &self,
        finish: impl Fn(Return) -> Result<(), Problem> + Sync,
    ) -> Option<Result<(), Problem>> {
        let result = Mutex::new(None);
        let end = Instant::now() + LONGEST;
        thread::scope(|scope| {
            while !self.is_over() && Instant::now() < end {
                match self.listener.accept() {
                    // Browsers also open connections that they never use, so nobody waits for one.
                    Ok((visitor, _)) => {
                        scope.spawn(|| {
                            if let Ok(Some(end)) = self.receive(visitor, &finish) {
                                *result.lock().unwrap_or_else(PoisonError::into_inner) = Some(end);
                                self.end();
                            }
                        });
                    }
                    Err(_) => thread::sleep(STEP),
                }
            }
            // For threads that still wait for a browser.
            self.end();
        });
        let result = result.into_inner().unwrap_or_else(PoisonError::into_inner);
        result.or_else(|| (Instant::now() >= end).then_some(Err(Problem::TooLate)))
    }

    fn receive(
        &self,
        visitor: TcpStream,
        finish: &(impl Fn(Return) -> Result<(), Problem> + Sync),
    ) -> io::Result<Option<Result<(), Problem>>> {
        visitor.set_nonblocking(false)?;
        visitor.set_read_timeout(Some(Duration::from_secs(1)))?;
        visitor.set_write_timeout(Some(Duration::from_secs(5)))?;
        let mut request = BufReader::new((&visitor).take(LONGEST_REQUEST));
        let mut first = String::new();
        request.read_line(&mut first)?;
        let mut line = String::new();
        while request.read_line(&mut line)? > 2 {
            line.clear();
        }
        let path = first.split(' ').nth(1).unwrap_or_default();
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let get = |wanted: &str| {
            let mut fields = query.split('&').filter_map(|field| field.split_once('='));
            let (_, value) = fields.find(|(name, _)| *name == wanted)?;
            decode(&value.replace('+', " "))
        };
        // Any app on this phone can call this address, but only OpenAI's answer knows the state.
        if path != CALLBACK || get("state").as_deref() != Some(self.state.as_str()) {
            page(&visitor, "404 Not Found", "There is nothing here.", false)?;
            return Ok(None);
        }
        // Browsers can ask twice, and a code works once.
        if self.is_taken.swap(true, Ordering::Relaxed) {
            page(&visitor, "200 OK", "Go back to Pinhole.", true)?;
            return Ok(None);
        }
        let result = match (get("error").as_deref(), get("code")) {
            (Some("access_denied"), _) => Err(Problem::Denied),
            (None, Some(code)) => finish(Return {
                code,
                client_id: get("client_id"),
            }),
            _ => Err(Problem::Failed),
        };
        let words = match result {
            Ok(()) => "Your ChatGPT plan is connected.",
            Err(_) => "Your ChatGPT plan is not connected. Pinhole says why.",
        };
        #[expect(clippy::let_underscore_must_use, reason = "the app shows it as well")]
        let _ = page(&visitor, "200 OK", words, true);
        Ok(Some(result))
    }
}

/// Answers the browser. The page leads back to the app by itself, if the browser lets it.
fn page(mut visitor: &TcpStream, status: &str, words: &str, is_end: bool) -> io::Result<()> {
    let link = format!(
        "<p><a href=\"{BACK}\">Back to Pinhole</a></p><script>location.replace(\"{BACK}\")</script>"
    );
    let body = format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\"><title>Pinhole</title>\
         <style>body{{font:20px sans-serif;margin:2em;color-scheme:light dark}}</style>\
         <p>{words}</p>{}</html>",
        if is_end { &link } else { "" }
    );
    write!(
        visitor,
        "HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\
         Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    )?;
    visitor.flush()
}

/// How many sign-ins wait for the browser, for `SignIn.kt`.
static WAITING: Mutex<usize> = Mutex::new(0);
static CHANGED: Condvar = Condvar::new();

struct Awake;

impl Awake {
    fn new() -> Self {
        *WAITING.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        Self
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        *WAITING.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        CHANGED.notify_all();
    }
}

/// Whether a sign-in waits for the browser.
pub fn waits() -> bool {
    *WAITING.lock().unwrap_or_else(PoisonError::into_inner) > 0
}

/// Returns once none does any more.
pub fn wait_until_over() {
    let waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    drop(CHANGED.wait_while(waiting, |waiting| *waiting > 0));
}

/// What `SignIn.kt` calls. Nothing goes in, and at most a number comes out.
#[cfg(target_os = "android")]
#[allow(unsafe_code)] // The names have to be visible to Android.
mod kotlin {
    use std::ffi::c_void;

    #[unsafe(no_mangle)]
    extern "system" fn Java_me_ascrazy_pinhole_SignIn_waits(
        _env: *mut c_void,
        _this: *mut c_void,
    ) -> u8 {
        super::waits().into()
    }

    #[unsafe(no_mangle)]
    extern "system" fn Java_me_ascrazy_pinhole_SignIn_waitUntilOver(
        _env: *mut c_void,
        _this: *mut c_void,
    ) {
        super::wait_until_over();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn visit(attempt: &Attempt, path: &str) -> String {
        let address = attempt.listener.local_addr().unwrap();
        let mut stream = TcpStream::connect(address).unwrap();
        write!(stream, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        answer
    }

    #[test]
    fn only_the_right_visitor_ends_a_sign_in() {
        let attempt = Attempt::new(1, None).unwrap();
        let state = attempt.state.clone();
        let (result, answers) = thread::scope(|scope| {
            let waits = scope.spawn(|| {
                attempt.wait(|back| {
                    assert_eq!(
                        (back.code.as_str(), back.client_id.as_deref()),
                        ("a b", Some("c"))
                    );
                    Ok(())
                })
            });
            // One that never says anything does not hold up the others.
            let _silent = TcpStream::connect(attempt.listener.local_addr().unwrap()).unwrap();
            let answers = [
                visit(&attempt, "/favicon.ico"),
                visit(&attempt, "/auth/callback?code=x&state=guessed"),
                visit(
                    &attempt,
                    &format!("/auth/callback?code=a+b&client_id=c&state={state}"),
                ),
            ];
            (waits.join().unwrap(), answers)
        });
        assert_eq!(result, Some(Ok(())));
        assert!(answers[0].contains("404") && answers[1].contains("404"));
        assert!(answers[2].contains("is connected") && answers[2].contains(BACK));
    }

    #[test]
    fn a_sign_in_can_be_refused_or_given_up() {
        let refused = Attempt::new(1, None).unwrap();
        let path = format!("/auth/callback?error=access_denied&state={}", refused.state);
        let result = thread::scope(|scope| {
            let waits = scope.spawn(|| refused.wait(|_| panic!("there is no code")));
            visit(&refused, &path);
            waits.join().unwrap()
        });
        assert_eq!(result, Some(Err(Problem::Denied)));
        let given_up = Attempt::new(1, None).unwrap();
        given_up.end();
        assert_eq!(given_up.wait(|_| Ok(())), None);
    }

    #[test]
    fn the_first_page_registers_the_app_and_later_ones_do_not() {
        let new = Attempt::new(1, None)
            .unwrap()
            .page("https://auth.example", "id");
        assert!(new.starts_with("https://auth.example/api/accounts/authorize?client_id=dynamic_"));
        assert!(new.contains("&redirect_uri=http%3A%2F%2F127.0.0.1%3A"));
        assert!(new.contains("&agent_name_hint=Pinhole"));
        let known = Known {
            client_id: "oaiapp_1".into(),
            subject: None,
            asks_again: false,
        };
        let again = Attempt::new(1, Some(known))
            .unwrap()
            .page("https://auth.example", "id");
        assert!(again.contains("client_id=oaiapp_1&") && !again.contains("agent_name_hint"));
        assert!(!again.contains("prompt=") && !again.contains("login_hint"));
    }
}
