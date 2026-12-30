//! Who is signed in on this phone. The session is kept in the system's safe place for secrets.

use std::{
    fs,
    path::{Path, PathBuf},
};

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use pinhole_api::SignedIn;
use rune::credentials::{CredentialError, Credentials};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const SERVICE: &str = "me.ascrazy.pinhole";
const ACCOUNT: &str = "session";
/// The address that opens the app after signing in. AndroidManifest.xml has it as well.
const BACK: &str = "me.ascrazy.pinhole://signed-in?";

/// Why signing in did not work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    Denied,
    Expired,
    /// With their name on OpenStreetMap.
    NotInvited(String),
    Failed(String),
}

/// What the browser says when it opens the app again: a code, or what went wrong.
pub fn read_link(link: &str) -> Option<Result<String, Trouble>> {
    let query = link.strip_prefix(BACK)?;
    let get = |wanted: &str| {
        let mut fields = query.split('&').filter_map(|field| field.split_once('='));
        fields
            .find(|(name, _)| *name == wanted)
            .and_then(|(_, value)| decode(value))
    };
    if let Some(code) = get("code") {
        return Some(Ok(code));
    }
    let trouble = match get("problem")?.as_str() {
        "denied" => Trouble::Denied,
        "expired" => Trouble::Expired,
        "not_invited" => Trouble::NotInvited(get("name").unwrap_or_default()),
        _ => Trouble::Failed("the server could not finish it".into()),
    };
    Some(Err(trouble))
}

/// The session in a link for development, such as `me.ascrazy.pinhole://signed-in?session=...`. Only
/// apps for a server without HTTPS know it, and never those that are published.
pub fn read_dev_link(server: &str, link: &str) -> Option<String> {
    let session = link.strip_prefix(BACK)?.strip_prefix("session=")?;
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

/// Proves that the app that ends a sign-in is the one that started it. Android may stop the app
/// while the browser is open, so it is a file.
#[derive(Clone)]
pub struct Proof(PathBuf);

impl Proof {
    pub fn new(files: &Path) -> Self {
        Self(files.join("signing-in"))
    }

    /// Makes a new secret, and returns its challenge.
    pub fn start(&self) -> std::io::Result<String> {
        let secret = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        if let Some(folder) = self.0.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::write(&self.0, &secret)?;
        Ok(BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(secret)))
    }

    /// None if this app is not signing in at all.
    pub fn secret(&self) -> Option<String> {
        fs::read_to_string(&self.0).ok()
    }

    pub fn end(&self) {
        #[expect(clippy::let_underscore_must_use, reason = "there may be none")]
        let _ = fs::remove_file(&self.0);
    }
}

/// The name of the folder for everything of one mapper.
pub fn folder(osm_id: i64) -> String {
    format!("user-{osm_id}")
}

pub fn load(credentials: &Credentials) -> Result<Option<SignedIn>, CredentialError> {
    // For development, where the browser cannot open the app: `pinhole dev-session`.
    #[cfg(not(target_os = "android"))]
    if let Ok(token) = std::env::var("PINHOLE_SESSION") {
        return Ok(Some(SignedIn {
            token,
            osm_id: 1,
            name: "Developer".into(),
        }));
    }
    let found = credentials.read(SERVICE)?;
    Ok(found.and_then(|found| serde_json::from_slice(found.secret()).ok()))
}

pub fn save(credentials: &Credentials, session: &SignedIn) -> Result<(), CredentialError> {
    let secret = serde_json::to_vec(session).unwrap_or_default();
    credentials.write(SERVICE, ACCOUNT, &secret)
}

pub fn forget(credentials: &Credentials) {
    #[expect(clippy::let_underscore_must_use, reason = "there may be none")]
    let _ = credentials.delete(SERVICE);
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn only_development_has_sessions_in_links() {
        let link = format!("{BACK}session=abc");
        let local = read_dev_link("http://10.0.2.2:8799", &link);
        assert_eq!(local.as_deref(), Some("abc"));
        assert_eq!(read_dev_link("https://pinhole.example", &link), None);
        assert_eq!(
            read_dev_link("http://10.0.2.2", &format!("{BACK}code=x")),
            None
        );
    }

    #[test]
    fn links_from_the_browser_are_understood() {
        let read = |rest: &str| read_link(&format!("{BACK}{rest}"));
        assert_eq!(read("code=abc"), Some(Ok("abc".into())));
        assert_eq!(read("problem=denied"), Some(Err(Trouble::Denied)));
        let tom = Trouble::NotInvited("Tom & Żaba".into());
        let link = "problem=not_invited&name=Tom%20%26%20%C5%BBaba";
        assert_eq!(read(link), Some(Err(tom)));
        assert_eq!(read("x=1"), None);
        assert_eq!(read_link("https://example.org/?code=abc"), None);
        assert_eq!(decode("%C5"), None);
        assert_eq!(decode("%4"), None);
    }
}
