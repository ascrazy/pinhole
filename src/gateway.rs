//! Cloudflare AI Gateway, through which every AI request goes.

use std::{env, time::Duration};

use anyhow::Context;
use serde_json::Value;

use crate::remote::{self, RemoteError};

#[derive(Clone)]
pub struct Gateway {
    client: reqwest::Client,
    url: String,
    token: String,
    name: String,
}

impl Gateway {
    /// None if the environment has no gateway settings.
    pub fn from_env() -> anyhow::Result<Option<Self>> {
        let get = |name| {
            env::var(name)
                .ok()
                .filter(|value: &String| !value.trim().is_empty())
        };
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

    pub async fn post(&self, path: &str, body: &Value) -> Result<Value, RemoteError> {
        let request = self
            .client
            .post(format!("{}/{path}", self.url))
            .bearer_auth(&self.token)
            .header("cf-aig-gateway-id", &self.name)
            // Neither the question nor the answer belongs in the gateway's log.
            .header("cf-aig-collect-log-payload", "false")
            .header("cf-aig-skip-cache", "true")
            .json(body);
        remote::json(request).await
    }
}
