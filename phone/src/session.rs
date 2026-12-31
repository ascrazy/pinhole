//! Signing in with OpenStreetMap, and the token with which this phone uses Pinhole AI. See docs/publishing.md and
//! docs/activation.md.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use pinhole_api::{Activated, SignedIn};
use pinhole_core::osm::login::{Login, challenge};
use rune::credentials::{CredentialError, Credentials};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub use crate::osm::BACK;
use crate::{osm::Wire, owner::Owner};

const SERVICE: &str = "me.ascrazy.pinhole.ai";
/// Where the session was with which an older app used Pinhole AI, when that needed an account.
const OLD: &str = "me.ascrazy.pinhole";
/// Where a session is that only fetches what our server had before phones kept everything. See [`errand`].
const ERRANDS: &str = "me.ascrazy.pinhole.errand";
const ACCOUNT: &str = "session";
/// How long someone can take on OpenStreetMap's page before the app stops counting on it.
const LONGEST: Duration = Duration::from_secs(10 * 60);

/// Why signing in did not work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    Denied,
    Expired,
    Failed(String),
}

/// What the browser says when it opens the app again.
#[derive(Debug, PartialEq, Eq)]
pub struct Return {
    pub state: String,
    /// The code, or what went wrong.
    pub code: Result<String, Trouble>,
}

pub fn read_link(link: &str) -> Option<Return> {
    let query = link.strip_prefix(BACK)?.trim_start_matches('/');
    let query = query.strip_prefix('?')?;
    let get = |wanted: &str| {
        let mut fields = query.split('&').filter_map(|field| field.split_once('='));
        let found = fields.find(|(name, _)| *name == wanted);
        found.and_then(|(_, value)| decode(&value.replace('+', " ")))
    };
    let code = match (get("code"), get("error")) {
        (Some(code), None) => Ok(code),
        (_, Some(error)) if error == "access_denied" => Err(Trouble::Denied),
        (_, Some(error)) => Err(Trouble::Failed(get("error_description").unwrap_or(error))),
        (None, None) => return None,
    };
    Some(Return {
        state: get("state")?,
        code,
    })
}

/// The session in a link for development, such as `me.ascrazy.pinhole://openstreetmap?session=...`. Only
/// apps for a server without HTTPS know it, and never those that are published.
pub fn read_dev_link(server: &str, link: &str) -> Option<String> {
    let session = link.strip_prefix(BACK)?.strip_prefix("?session=")?;
    server.starts_with("http://").then(|| session.to_owned())
}

/// What percent signs stand for in an address.
pub(crate) fn decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        bytes.push(if byte == b'%' {
            let digits = [rest.next()?, rest.next()?];
            u8::from_str_radix(std::str::from_utf8(&digits).ok()?, 16).ok()?
        } else {
            byte
        });
    }
    String::from_utf8(bytes).ok()
}

/// 244 random bits.
fn secret() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// Someone who is signing in. Android may stop the app while the browser is open, so it is a file. Only the app that
/// started a sign-in can end it, because nobody else knows what is in there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)] // An older app also signed in for Pinhole AI, which gives no permission to edit.
pub struct Attempt {
    /// Comes back with the browser, so nobody else can make this app sign in.
    pub state: String,
    pub verifier: String,
    /// Its hash is in the note that says who they are, so nobody else can use that.
    pub secret: String,
    /// The ticket from which they signed in.
    pub ticket_id: Option<String>,
}

fn attempt_file(files: &Path) -> PathBuf {
    files.join("signing-in")
}

impl Attempt {
    pub fn start(files: &Path, ticket_id: Option<String>) -> io::Result<Self> {
        let attempt = Self {
            state: secret(),
            verifier: secret(),
            secret: secret(),
            ticket_id,
        };
        fs::create_dir_all(files)?;
        fs::write(attempt_file(files), serde_json::to_vec(&attempt)?)?;
        Ok(attempt)
    }

    /// None if this app is not signing in at all.
    pub fn load(files: &Path) -> Option<Self> {
        serde_json::from_slice(&fs::read(attempt_file(files)).ok()?).ok()
    }

    /// Whether someone is probably still in the browser.
    pub fn is_running(files: &Path) -> bool {
        let started = fs::metadata(attempt_file(files)).and_then(|file| file.modified());
        started.is_ok_and(|at| at.elapsed().is_ok_and(|age| age < LONGEST))
    }

    pub fn end(files: &Path) {
        #[expect(clippy::let_underscore_must_use, reason = "there may be none")]
        let _ = fs::remove_file(attempt_file(files));
    }

    pub fn page(&self, login: &Login<Wire>) -> String {
        login.page(&self.state, &self.verifier, &challenge(&self.secret))
    }
}

/// The name under which there is something of one mapper. Before there was one library for the phone, their folder
/// had it.
pub fn folder(osm_id: i64) -> String {
    format!("user-{osm_id}")
}

/// For development, where the browser cannot open the app: who is signed in from the start. `PINHOLE_SESSION` is
/// a token from `pinhole dev-token`, and `PINHOLE_PERMIT` a token for a stand-in.
#[cfg(not(target_os = "android"))]
pub fn developer() -> Option<Owner> {
    let is_set = |name| std::env::var_os(name).is_some();
    (is_set("PINHOLE_SESSION") || is_set("PINHOLE_PERMIT")).then(|| Owner {
        osm_id: 1,
        name: "Developer".into(),
    })
}

#[cfg(target_os = "android")]
pub fn developer() -> Option<Owner> {
    None
}

#[cfg(not(target_os = "android"))]
pub fn is_developer(osm_id: i64) -> bool {
    developer().is_some_and(|developer| developer.osm_id == osm_id)
}

/// The token for Pinhole AI, if it is on.
pub fn load(credentials: &Credentials) -> Result<Option<Activated>, CredentialError> {
    #[cfg(not(target_os = "android"))]
    if let Ok(token) = std::env::var("PINHOLE_SESSION") {
        return Ok(Some(Activated { token }));
    }
    let found = credentials.read(SERVICE)?;
    Ok(found.and_then(|found| serde_json::from_slice(found.secret()).ok()))
}

pub fn save(credentials: &Credentials, active: &Activated) -> Result<(), CredentialError> {
    let secret = serde_json::to_vec(active).unwrap_or_default();
    credentials.write(SERVICE, ACCOUNT, &secret)
}

pub fn forget(credentials: &Credentials) {
    #[expect(clippy::let_underscore_must_use, reason = "there may be none")]
    let _ = credentials.delete(SERVICE);
}

/// The session of an older app. It can only fetch what our server still has of someone.
pub mod old {
    use super::*;

    pub fn load(credentials: &Credentials) -> Option<SignedIn> {
        let found = credentials.read(OLD).ok()??;
        serde_json::from_slice(found.secret()).ok()
    }

    pub fn forget(credentials: &Credentials) {
        #[expect(clippy::let_underscore_must_use, reason = "there may be none")]
        let _ = credentials.delete(OLD);
    }
}

/// A session that only fetches once what our server still has of someone, and then ends. They have
/// connected OpenStreetMap, or used Pinhole AI when that needed an account.
pub mod errand {
    use super::*;

    pub fn load(credentials: &Credentials) -> Option<SignedIn> {
        let found = credentials.read(ERRANDS).ok()??;
        serde_json::from_slice(found.secret()).ok()
    }

    pub fn save(credentials: &Credentials, session: &SignedIn) -> Result<(), CredentialError> {
        let secret = serde_json::to_vec(session).unwrap_or_default();
        credentials.write(ERRANDS, ACCOUNT, &secret)
    }

    pub fn forget(credentials: &Credentials) {
        #[expect(clippy::let_underscore_must_use, reason = "there may be none")]
        let _ = credentials.delete(ERRANDS);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn only_development_has_sessions_in_links() {
        let link = format!("{BACK}?session=abc");
        let local = read_dev_link("http://10.0.2.2:8799", &link);
        assert_eq!(local.as_deref(), Some("abc"));
        assert_eq!(read_dev_link("https://pinhole.example", &link), None);
        assert_eq!(
            read_dev_link("http://10.0.2.2", &format!("{BACK}?code=x")),
            None
        );
    }

    #[test]
    fn links_from_the_browser_are_understood() {
        let read = |rest: &str| read_link(&format!("{BACK}{rest}"));
        let back = |code| {
            let state = "s".into();
            Some(Return { state, code })
        };
        assert_eq!(read("?code=a%20b&state=s"), back(Ok("a b".into())));
        assert_eq!(read("/?code=ab&state=s"), back(Ok("ab".into())));
        let denied = "?error=access_denied&error_description=No&state=s";
        assert_eq!(read(denied), back(Err(Trouble::Denied)));
        let scope = "?error=invalid_scope&error_description=The+scope+is+%C5%BBle&state=s";
        let words = Trouble::Failed("The scope is Żle".into());
        assert_eq!(read(scope), back(Err(words)));
        // Without it, it can be from anybody.
        assert_eq!(read("?code=ab"), None);
        assert_eq!(read("?x=1&state=s"), None);
        assert_eq!(read_link("https://example.org/?code=abc&state=s"), None);
        assert_eq!(decode("%C5"), None);
        assert_eq!(decode("%4"), None);
    }

    #[test]
    fn a_sign_in_survives_the_end_of_the_app() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(Attempt::load(folder.path()), None);
        // What an older app left is of no use any more.
        fs::write(attempt_file(folder.path()), "0123abc").unwrap();
        assert_eq!(Attempt::load(folder.path()), None);
        let ticket = Some("t".to_owned());
        let attempt = Attempt::start(folder.path(), ticket).unwrap();
        assert_eq!(Attempt::load(folder.path()), Some(attempt.clone()));
        Attempt::end(folder.path());
        assert_eq!(Attempt::load(folder.path()), None);
        // Neither secret is in the address, which Android's log shows.
        let page = attempt.page(&crate::osm::Site::of_this_app().login());
        assert!(!page.contains(&attempt.verifier) && !page.contains(&attempt.secret));
        assert!(page.contains(&attempt.state) && page.contains(&challenge(&attempt.secret)));
        assert!(page.contains("write_api"));
        // One that an older app began for Pinhole AI is over.
        let mut old = serde_json::to_value(&attempt).unwrap();
        old["for_pinhole"] = true.into();
        fs::write(attempt_file(folder.path()), old.to_string()).unwrap();
        assert_eq!(Attempt::load(folder.path()), None);
    }
}
