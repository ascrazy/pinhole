//! Cloudflare AI Gateway, through which every AI request goes.

use std::{env, time::Duration};

use anyhow::{Context, ensure};
use serde_json::Value;

use crate::remote::{self, RemoteError, Retry};

/// The code of errors after which a job waits until the gateway has money again.
pub const AI_LIMIT: &str = "ai_limit";

#[derive(Clone)]
pub struct Gateway {
    client: reqwest::Client,
    url: String,
    token: String,
    name: String,
}

impl Gateway {
    /// None if the environment has no gateway settings. For development, `PINHOLE_AI_STAND_IN` is the
    /// address of examples/world, which then answers instead.
    pub fn from_env() -> anyhow::Result<Option<Self>> {
        let get = |name| {
            env::var(name)
                .ok()
                .filter(|value: &String| !value.trim().is_empty())
        };
        // Costs nothing. Real photos and the real token must not go to just any address.
        if let Some(url) = get("PINHOLE_AI_STAND_IN") {
            ensure!(
                url.starts_with("http://127.0.0.1:"),
                "PINHOLE_AI_STAND_IN must be on this computer"
            );
            return Self::new(&url, "example", "example").map(Some);
        }
        let (Some(account), Some(gateway), Some(token)) = (
            get("CLOUDFLARE_ACCOUNT_ID"),
            get("CLOUDFLARE_GATEWAY_ID"),
            get("CLOUDFLARE_AI_GATEWAY_TOKEN"),
        ) else {
            return Ok(None);
        };
        let url = format!("https://api.cloudflare.com/client/v4/accounts/{account}/ai");
        Self::new(&url, &gateway, &token).map(Some)
    }

    pub fn new(url: &str, name: &str, token: &str) -> anyhow::Result<Self> {
        Ok(Self {
            client: remote::client(Duration::from_secs(120))
                .context("cannot prepare requests to the AI gateway")?,
            url: url.to_owned(),
            token: token.trim().to_owned(),
            name: name.trim().to_owned(),
        })
    }

    pub async fn post(&self, path: &str, question: Vec<u8>) -> Result<Value, RemoteError> {
        let request = self
            .client
            .post(format!("{}/{path}", self.url))
            .bearer_auth(&self.token)
            .header("cf-aig-gateway-id", &self.name)
            // Neither the question nor the answer belongs in the gateway's log.
            .header("cf-aig-collect-log-payload", "false")
            .header("cf-aig-skip-cache", "true")
            .header("content-type", "application/json")
            .body(question);
        remote::json(request).await.map_err(out_of_money)
    }
}

/// The gateway's own refusals for a spend cap, a rate limit or missing credits. They end by themselves
/// or once someone pays, however long that takes. A spend cap answers 429 with "Spending limit
/// exceeded", but Cloudflare's documentation shows several forms, so every 429 counts.
fn out_of_money(error: RemoteError) -> RemoteError {
    let is_refusal = match error.status {
        Some(402 | 429) => true,
        Some(403) => error.detail.to_lowercase().contains("insufficient balance"),
        _ => false,
    };
    match error.retry {
        Retry::Later(wait) if is_refusal => RemoteError {
            code: AI_LIMIT,
            retry: Retry::Wait(wait),
            ..error
        },
        _ => error,
    }
}
