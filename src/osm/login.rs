//! OpenStreetMap's side of signing in: OAuth 2 with PKCE, for a public client.

use std::time::Duration;

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::api;
use crate::remote::{self, RemoteError};

/// To know who it is, and to send what they are done with.
const SCOPE: &str = "read_prefs write_api";

#[derive(Clone)]
pub struct Login {
    client: reqwest::Client,
    site: String,
    client_id: String,
    /// Our own page to which OpenStreetMap sends people back.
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

#[derive(Deserialize)]
struct Token {
    access_token: String,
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

/// Whose token this is.
pub async fn owner(site: &str, token: &str) -> Result<Mapper, RemoteError> {
    let client = remote::osm_client(Duration::from_secs(30)).map_err(RemoteError::unavailable)?;
    let site = site.trim_end_matches('/');
    let request = client
        .get(format!("{}/user/details.json", api(site)))
        .bearer_auth(token);
    let answer = remote::bytes(request).await?;
    let details: Details = serde_json::from_slice(&answer).map_err(|error| unusable(&error))?;
    Ok(details.user)
}

impl Login {
    pub fn new(site: &str, client_id: &str, redirect: String) -> reqwest::Result<Self> {
        Ok(Self {
            client: remote::osm_client(Duration::from_secs(30))?,
            site: site.trim_end_matches('/').to_owned(),
            client_id: client_id.trim().to_owned(),
            redirect,
        })
    }

    pub fn site(&self) -> &str {
        &self.site
    }

    /// The page on which the mapper allows this app to edit in their name.
    pub fn page(&self, state: &str, verifier: &str) -> String {
        let query = form(&[
            ("response_type", "code"),
            ("client_id", &self.client_id),
            ("redirect_uri", &self.redirect),
            ("scope", SCOPE),
            ("state", state),
            ("code_challenge", &challenge(verifier)),
            ("code_challenge_method", "S256"),
        ]);
        format!("{}/oauth2/authorize?{query}", self.site)
    }

    fn post(&self, path: &str, fields: &[(&str, &str)]) -> reqwest::RequestBuilder {
        self.client
            .post(format!("{}/oauth2/{path}", self.site))
            .header("content-type", "application/x-www-form-urlencoded")
            .body(form(fields))
    }

    /// Exchanges the code from that page for a token.
    pub async fn token(&self, code: &str, verifier: &str) -> Result<String, RemoteError> {
        let request = self.post(
            "token",
            &[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("client_id", &self.client_id),
                ("redirect_uri", &self.redirect),
                ("code_verifier", verifier),
            ],
        );
        let answer = remote::bytes(request).await?;
        let token: Token = serde_json::from_slice(&answer).map_err(|error| unusable(&error))?;
        Ok(token.access_token)
    }

    /// Ends a token everywhere. OpenStreetMap gives all devices of one person the same one.
    pub async fn revoke(&self, token: &str) -> Result<(), RemoteError> {
        let fields = [("token", token), ("client_id", &self.client_id)];
        remote::bytes(self.post("revoke", &fields)).await.map(drop)
    }
}
