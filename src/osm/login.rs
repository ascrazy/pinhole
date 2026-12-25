//! Connects the mapper's OpenStreetMap account, once.

use std::{fs, io::Write, os::unix::fs::OpenOptionsExt, path::Path, time::Duration};

use anyhow::{Context, bail};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{TOKEN_FILE, api};
use crate::remote;

/// Shows the code to the mapper instead of sending it to a web page.
const REDIRECT: &str = "urn:ietf:wg:oauth:2.0:oob";

pub struct Login {
    site: String,
    client_id: String,
    verifier: String,
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
}

/// For a form or an address.
fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

fn form(fields: &[(&str, &str)]) -> String {
    let field = |(name, value): &(&str, &str)| format!("{name}={}", encode(value));
    fields.iter().map(field).collect::<Vec<_>>().join("&")
}

impl Login {
    pub fn new(site: &str, client_id: &str) -> Self {
        Self {
            site: site.trim_end_matches('/').to_owned(),
            client_id: client_id.trim().to_owned(),
            // 244 random bits.
            verifier: format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple()),
        }
    }

    /// The page on which the mapper allows this app to edit in their name.
    pub fn page(&self) -> String {
        let challenge = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(&self.verifier));
        let query = form(&[
            ("response_type", "code"),
            ("client_id", &self.client_id),
            ("redirect_uri", REDIRECT),
            ("scope", "read_prefs write_api"),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ]);
        format!("{}/oauth2/authorize?{query}", self.site)
    }

    /// Exchanges the code from that page for a token, and returns whose account it is.
    pub async fn finish(&self, code: &str, data_dir: &Path) -> anyhow::Result<String> {
        let client = remote::client(Duration::from_secs(30))?;
        let body = form(&[
            ("grant_type", "authorization_code"),
            ("code", code.trim()),
            ("client_id", &self.client_id),
            ("redirect_uri", REDIRECT),
            ("code_verifier", &self.verifier),
        ]);
        let request = client
            .post(format!("{}/oauth2/token", self.site))
            .header("content-type", "application/x-www-form-urlencoded")
            .body(body);
        let answer = match remote::bytes(request).await {
            Ok(answer) => answer,
            Err(error) => bail!("OpenStreetMap did not accept the code: {}", error.detail),
        };
        let token: Token = serde_json::from_slice(&answer).context("no token in the answer")?;
        let request = client
            .get(format!("{}/user/details.json", api(&self.site)))
            .bearer_auth(&token.access_token);
        let details: Value = match remote::json(request).await {
            Ok(details) => details,
            Err(error) => bail!("the token does not work: {}", error.detail),
        };
        let name = details["user"]["display_name"]
            .as_str()
            .context("no user name in the answer")?;
        save(data_dir, &token.access_token)?;
        Ok(name.to_owned())
    }
}

fn save(data_dir: &Path, token: &str) -> anyhow::Result<()> {
    let path = data_dir.join(TOKEN_FILE);
    let partial = path.with_extension("partial");
    let _ = fs::remove_file(&partial);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&partial)
        .with_context(|| format!("cannot write {}", partial.display()))?;
    file.write_all(token.as_bytes())?;
    file.sync_all()?;
    fs::rename(partial, path)?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use axum::{
        Json, Router,
        http::HeaderMap,
        routing::{get, post},
    };
    use serde_json::json;

    use super::*;

    #[tokio::test]
    async fn a_code_becomes_a_private_token() {
        let routes = Router::new()
            .route(
                "/oauth2/token",
                post(async |body: String| {
                    assert!(body.contains("code=a%2Bb&") && body.contains("&code_verifier="));
                    Json(json!({ "access_token": "t0ken", "token_type": "Bearer" }))
                }),
            )
            .route(
                "/api/0.6/user/details.json",
                get(async |headers: HeaderMap| {
                    assert_eq!(headers["authorization"], "Bearer t0ken");
                    Json(json!({ "user": { "display_name": "Mapper" } }))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let login = Login::new(&site, " abc ");
        let page = login.page();
        assert!(page.contains("client_id=abc&redirect_uri=urn%3Aietf%3Awg%3Aoauth%3A2.0%3Aoob"));
        assert!(!page.contains(&login.verifier));
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(
            login.finish(" a+b\n", folder.path()).await.unwrap(),
            "Mapper"
        );
        let file = folder.path().join(TOKEN_FILE);
        assert_eq!(fs::read_to_string(&file).unwrap(), "t0ken");
        assert_eq!(
            fs::metadata(file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
