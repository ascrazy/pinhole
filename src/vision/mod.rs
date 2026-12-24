//! Reads a photo with a vision model through Cloudflare AI Gateway.

mod answer;

use base64::{Engine, prelude::BASE64_STANDARD};
use serde_json::{Value, json};

use crate::{
    gateway::Gateway,
    remote::{RemoteError, Retry},
};

pub use answer::{NewFact, facts};

/// Change the number with the prompt or the schema.
pub const PROMPT_VERSION: i64 = 2;
pub const SCHEMA_VERSION: i64 = 2;
const PROMPT: &str = include_str!("prompt-v2.md");
const QUESTION: &str = "Read this photo.";
const MAX_OUTPUT_TOKENS: u32 = 8000;

#[derive(Clone)]
pub struct Vision {
    gateway: Gateway,
    model: String,
}

/// A complete answer. The facts in it may still be unusable.
#[derive(Debug)]
pub struct Reply {
    pub raw: Value,
    pub request_id: Option<String>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub facts: Result<Vec<NewFact>, RemoteError>,
}

impl Vision {
    pub fn new(gateway: Gateway, model: &str) -> Self {
        Self {
            gateway,
            model: model.to_owned(),
        }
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
            return ("v1/messages", body);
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
        ("v1/chat/completions", body)
    }

    pub async fn read(&self, jpeg: &[u8]) -> Result<Reply, RemoteError> {
        let (path, body) = self.body(jpeg);
        Ok(self.reply(self.gateway.post(path, &body).await?))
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
            Some("length" | "max_tokens") => Err(RemoteError::new(
                "too_long",
                Retry::Once,
                "the answer was cut off",
            )),
            Some("refusal" | "content_filter") => Err(RemoteError::new(
                "refused",
                Retry::Never,
                "the model refused the photo",
            )),
            _ => facts(&text)
                .map_err(|error| RemoteError::bad_answer(format!("unusable answer: {error}"))),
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
