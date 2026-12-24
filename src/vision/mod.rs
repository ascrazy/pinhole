//! Reads a photo with a vision model through Cloudflare AI Gateway.

mod answer;

use std::{env, time::Duration};

use anyhow::Context;
use base64::{Engine, prelude::BASE64_STANDARD};
use reqwest::{StatusCode, header::RETRY_AFTER};
use serde_json::{Value, json};

pub use answer::{NewFact, facts};

/// Change the number with the prompt or the schema.
pub const PROMPT_VERSION: i64 = 2;
pub const SCHEMA_VERSION: i64 = 2;
const PROMPT: &str = include_str!("prompt-v2.md");
const QUESTION: &str = "Read this photo.";
const MAX_OUTPUT_TOKENS: u32 = 8000;

#[derive(Clone)]
pub struct Vision {
    client: reqwest::Client,
    url: String,
    token: String,
    gateway: String,
    model: String,
}

/// A complete answer. The facts in it may still be unusable.
#[derive(Debug)]
pub struct Reply {
    pub raw: Value,
    pub request_id: Option<String>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub facts: Result<Vec<NewFact>, VisionError>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisionError {
    /// Stored, and explained to the mapper by the API.
    pub code: &'static str,
    pub retry: Retry,
    /// For the log. Never contains the photo or the answer.
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retry {
    /// Try again later, or after at least this time.
    Later(Option<Duration>),
    /// The model's answer was unusable, which another try may fix.
    Once,
    Never,
}

impl VisionError {
    fn new(code: &'static str, retry: Retry, detail: impl ToString) -> Self {
        Self {
            code,
            retry,
            detail: detail.to_string(),
        }
    }
}

impl Vision {
    /// None if the environment has no gateway settings.
    pub fn from_env(model: &str) -> anyhow::Result<Option<Self>> {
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
        let url = format!("https://api.cloudflare.com/client/v4/accounts/{account}/ai/v1");
        Self::new(&url, &gateway, &token, model).map(Some)
    }

    pub fn new(url: &str, gateway: &str, token: &str, model: &str) -> anyhow::Result<Self> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(120))
            // A redirect could carry the photo and the token elsewhere.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .context("cannot prepare requests to the vision model")?;
        Ok(Self {
            client,
            url: url.to_owned(),
            token: token.trim().to_owned(),
            gateway: gateway.trim().to_owned(),
            model: model.to_owned(),
        })
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    /// Claude models take Anthropic's format, and all others OpenAI's.
    fn is_claude(&self) -> bool {
        self.model.starts_with("anthropic/")
    }

    fn body(&self, jpeg: &[u8]) -> (&'static str, Value) {
        let image = BASE64_STANDARD.encode(jpeg);
        if self.is_claude() {
            let body = json!({
                "model": self.model,
                "max_tokens": MAX_OUTPUT_TOKENS,
                "system": PROMPT,
                "output_config": {
                    "effort": "medium",
                    "format": { "type": "json_schema", "schema": answer::schema() },
                },
                "messages": [{ "role": "user", "content": [
                    { "type": "image", "source":
                        { "type": "base64", "media_type": "image/jpeg", "data": image } },
                    { "type": "text", "text": QUESTION },
                ] }],
            });
            return ("messages", body);
        }
        let body = json!({
            "model": self.model,
            "max_completion_tokens": MAX_OUTPUT_TOKENS,
            "reasoning_effort": "medium",
            "response_format": { "type": "json_schema", "json_schema":
                { "name": "facts", "strict": true, "schema": answer::schema() } },
            "messages": [
                { "role": "system", "content": PROMPT },
                { "role": "user", "content": [
                    { "type": "image_url", "image_url":
                        { "url": format!("data:image/jpeg;base64,{image}"), "detail": "high" } },
                    { "type": "text", "text": QUESTION },
                ] },
            ],
        });
        ("chat/completions", body)
    }

    pub async fn read(&self, jpeg: &[u8]) -> Result<Reply, VisionError> {
        let (path, body) = self.body(jpeg);
        let response = self
            .client
            .post(format!("{}/{path}", self.url))
            .bearer_auth(&self.token)
            .header("cf-aig-gateway-id", &self.gateway)
            // Neither the photo nor the answer belongs in the gateway's log.
            .header("cf-aig-collect-log-payload", "false")
            .header("cf-aig-skip-cache", "true")
            .json(&body)
            .send()
            .await
            .map_err(|error| {
                VisionError::new("unavailable", Retry::Later(None), error.without_url())
            })?;
        let status = response.status();
        let wait = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|value| value.to_str().ok()?.parse().ok())
            .map(Duration::from_secs);
        let bytes = response.bytes().await.map_err(|error| {
            VisionError::new("unavailable", Retry::Later(None), error.without_url())
        })?;
        if !status.is_success() {
            return Err(refused(status, wait, &bytes));
        }
        let raw: Value = serde_json::from_slice(&bytes).map_err(|error| {
            VisionError::new(
                "unavailable",
                Retry::Later(None),
                format!("not JSON: {error}"),
            )
        })?;
        Ok(self.reply(raw))
    }

    fn reply(&self, raw: Value) -> Reply {
        let (text, stopped, input, output) = if self.is_claude() {
            let text = raw["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|part| part["text"].as_str())
                .collect::<String>();
            let usage = &raw["usage"];
            (
                text,
                &raw["stop_reason"],
                &usage["input_tokens"],
                &usage["output_tokens"],
            )
        } else {
            let choice = &raw["choices"][0];
            let text = choice["message"]["content"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let usage = &raw["usage"];
            (
                text,
                &choice["finish_reason"],
                &usage["prompt_tokens"],
                &usage["completion_tokens"],
            )
        };
        let facts = match stopped.as_str() {
            Some("length" | "max_tokens") => Err(VisionError::new(
                "too_long",
                Retry::Once,
                "the answer was cut off",
            )),
            Some("refusal" | "content_filter") => Err(VisionError::new(
                "refused",
                Retry::Never,
                "the model refused the photo",
            )),
            _ => facts(&text).map_err(|error| {
                VisionError::new(
                    "bad_answer",
                    Retry::Once,
                    format!("unusable answer: {error}"),
                )
            }),
        };
        Reply {
            request_id: raw["id"].as_str().map(str::to_owned),
            input_tokens: input.as_i64(),
            output_tokens: output.as_i64(),
            facts,
            raw,
        }
    }
}

fn refused(status: StatusCode, wait: Option<Duration>, body: &[u8]) -> VisionError {
    let detail = format!(
        "{status}: {}",
        String::from_utf8_lossy(&body[..body.len().min(300)])
    );
    match status.as_u16() {
        // Also Cloudflare's answers for a spending limit or missing credits.
        401..=403 => VisionError::new("not_allowed", Retry::Later(wait), detail),
        429 => VisionError::new("limit", Retry::Later(wait), detail),
        408 | 500.. => VisionError::new("unavailable", Retry::Later(wait), detail),
        _ => VisionError::new("rejected", Retry::Never, detail),
    }
}
