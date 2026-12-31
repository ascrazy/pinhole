//! OpenStreetMap's side of signing in: OAuth 2 with PKCE, for a public client. See docs/publishing.md.

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::api;
use crate::remote::{Method, RemoteError, Request, Web};

/// What the app asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// To send what they are done with. The note is for what our server may still have of theirs.
    Edit,
    /// Only to get a note that says who it is, and to know that as well.
    Identify,
}

impl Purpose {
    pub fn scope(self) -> &'static str {
        match self {
            Self::Edit => "openid read_prefs write_api",
            Self::Identify => "openid read_prefs",
        }
    }
}

pub struct Login<W> {
    web: W,
    site: String,
    client_id: String,
    /// Where OpenStreetMap sends people back to.
    redirect: String,
}

/// An OpenStreetMap account.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Mapper {
    pub id: i64,
    #[serde(rename = "display_name")]
    pub name: String,
}

#[derive(Deserialize)]
struct Details {
    user: Mapper,
}

/// What someone gets who has signed in.
#[derive(Clone, Deserialize)]
pub struct Tokens {
    /// With it, the app can edit in their name, if it asked for that.
    #[serde(rename = "access_token")]
    pub access: String,
    /// A signed note that says who they are, which is valid for two minutes. With it, nobody can do
    /// anything in their name.
    pub id_token: Option<String>,
}

/// For a form or an address.
pub fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

pub fn form(fields: &[(&str, &str)]) -> String {
    let field = |(name, value): &(&str, &str)| format!("{name}={}", encode(value));
    fields.iter().map(field).collect::<Vec<_>>().join("&")
}

/// The S256 challenge of a PKCE verifier.
pub fn challenge(verifier: &str) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(verifier))
}

fn unusable(error: &serde_json::Error) -> RemoteError {
    RemoteError::unavailable(format!("unusable answer: {error}"))
}

impl<W: Web> Login<W> {
    pub fn new(site: &str, client_id: &str, redirect: &str, web: W) -> Self {
        Self {
            web,
            site: site.trim_end_matches('/').to_owned(),
            client_id: client_id.to_owned(),
            redirect: redirect.to_owned(),
        }
    }

    /// The page on which the mapper allows what the app asks for. `nonce` is in the note afterwards.
    pub fn page(&self, purpose: Purpose, state: &str, verifier: &str, nonce: &str) -> String {
        let query = form(&[
            ("response_type", "code"),
            ("client_id", &self.client_id),
            ("redirect_uri", &self.redirect),
            ("scope", purpose.scope()),
            ("state", state),
            ("nonce", nonce),
            ("code_challenge", &challenge(verifier)),
            ("code_challenge_method", "S256"),
        ]);
        format!("{}/oauth2/authorize?{query}", self.site)
    }

    async fn post(&self, path: &str, fields: &[(&str, &str)]) -> Result<Vec<u8>, RemoteError> {
        let request = Request {
            method: Method::Post,
            url: format!("{}/oauth2/{path}", self.site),
            token: None,
            body: Some(("application/x-www-form-urlencoded", form(fields))),
        };
        self.web.send(request).await
    }

    /// Exchanges the code from that page. That works once.
    pub async fn tokens(&self, code: &str, verifier: &str) -> Result<Tokens, RemoteError> {
        let fields = [
            ("grant_type", "authorization_code"),
            ("code", code),
            ("client_id", &self.client_id),
            ("redirect_uri", &self.redirect),
            ("code_verifier", verifier),
        ];
        let answer = self.post("token", &fields).await?;
        serde_json::from_slice(&answer).map_err(|error| unusable(&error))
    }

    /// Whose token this is.
    pub async fn owner(&self, token: &str) -> Result<Mapper, RemoteError> {
        let request = Request {
            token: Some(token.to_owned()),
            ..Request::get(format!("{}/user/details.json", api(&self.site)))
        };
        let answer = self.web.send(request).await?;
        let details: Details = serde_json::from_slice(&answer).map_err(|error| unusable(&error))?;
        Ok(details.user)
    }

    /// Ends a token everywhere. OpenStreetMap gives all devices of one person the same one.
    pub async fn revoke(&self, token: &str) -> Result<(), RemoteError> {
        let fields = [("token", token), ("client_id", self.client_id.as_str())];
        self.post("revoke", &fields).await.map(drop)
    }
}
