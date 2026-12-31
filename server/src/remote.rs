//! Requests to other services, and what to do when they fail.

use std::{fmt::Display, time::Duration};

use reqwest::{RequestBuilder, header::RETRY_AFTER};
use serde_json::Value;

/// Why a service did not give us what we need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteError {
    /// Stored, and explained to the mapper.
    pub code: &'static str,
    pub retry: Retry,
    /// For the log. Never contains a photo or an answer.
    pub detail: String,
    /// What the service answered, or None if there was no complete answer.
    pub status: Option<u16>,
    /// Whether the request surely cost nothing, because it never arrived or was refused.
    pub is_free: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retry {
    /// Try again later, or after at least this time.
    Later(Option<Duration>),
    /// Like `Later`, but as often as it takes: nothing is wrong with the request.
    Wait(Option<Duration>),
    Never,
}

impl RemoteError {
    pub fn new(code: &'static str, retry: Retry, detail: impl ToString) -> Self {
        Self {
            code,
            retry,
            detail: detail.to_string(),
            status: None,
            is_free: false,
        }
    }

    pub fn unavailable(detail: impl ToString) -> Self {
        Self::new("unavailable", Retry::Later(None), detail)
    }

    /// The service answered with a status that is no success. `words` is how to show that in the log.
    pub fn refused(status: u16, words: impl Display, wait: Option<Duration>, body: &[u8]) -> Self {
        let body = String::from_utf8_lossy(&body[..body.len().min(300)]);
        let detail = format!("{words}: {body}");
        let (code, retry) = match status {
            // Also Cloudflare's answers for a spending limit or missing credits.
            401..=403 => ("not_allowed", Retry::Later(wait)),
            429 => ("limit", Retry::Later(wait)),
            408 | 500.. => ("unavailable", Retry::Later(wait)),
            _ => ("rejected", Retry::Never),
        };
        Self {
            status: Some(status),
            // After a timeout in between, the work may have been done.
            is_free: !matches!(status, 408 | 504 | 524),
            ..Self::new(code, retry, detail)
        }
    }
}

pub fn client(timeout: Duration) -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(format!("pinhole/{}", crate::VERSION))
        .connect_timeout(Duration::from_secs(10))
        .timeout(timeout)
        // A redirect could carry a photo or a token elsewhere.
        .redirect(reqwest::redirect::Policy::none())
        .build()
}

/// Sends a request and reads its whole answer.
pub async fn bytes(request: RequestBuilder) -> Result<Vec<u8>, RemoteError> {
    let failed = |error: reqwest::Error| RemoteError {
        is_free: error.is_connect(),
        ..RemoteError::unavailable(error.without_url())
    };
    let response = request.send().await.map_err(failed)?;
    let status = response.status();
    let wait = response
        .headers()
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok()?.parse().ok())
        .map(Duration::from_secs);
    let body = response.bytes().await.map_err(failed)?;
    if !status.is_success() {
        return Err(RemoteError::refused(status.as_u16(), status, wait, &body));
    }
    Ok(body.into())
}

pub async fn json(request: RequestBuilder) -> Result<Value, RemoteError> {
    let body = bytes(request).await?;
    serde_json::from_slice(&body)
        .map_err(|error| RemoteError::unavailable(format!("not JSON: {error}")))
}
