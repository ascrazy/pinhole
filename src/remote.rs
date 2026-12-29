//! Requests to other services, and what to do when they fail.

use std::{env, time::Duration};

use pinhole_ai::Unusable;
use reqwest::{
    ClientBuilder, RequestBuilder, StatusCode,
    header::{HeaderMap, RETRY_AFTER},
};
use serde_json::Value;

/// Why a service did not give us what we need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteError {
    /// Stored, and explained to the mapper by the API.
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
    /// The answer was unusable, which another try may fix.
    Once,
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

    /// The answer was complete, but it says nothing that can be used.
    pub fn unusable(why: &Unusable) -> Self {
        let retry = if why.again { Retry::Once } else { Retry::Never };
        Self::new(why.code, retry, why)
    }

    fn refused(status: StatusCode, wait: Option<Duration>, body: &[u8]) -> Self {
        let body = String::from_utf8_lossy(&body[..body.len().min(300)]);
        let detail = format!("{status}: {body}");
        let (code, retry) = match status.as_u16() {
            // Also Cloudflare's answers for a spending limit or missing credits.
            401..=403 => ("not_allowed", Retry::Later(wait)),
            429 => ("limit", Retry::Later(wait)),
            408 | 500.. => ("unavailable", Retry::Later(wait)),
            _ => ("rejected", Retry::Never),
        };
        Self {
            status: Some(status.as_u16()),
            // After a timeout in between, the work may have been done.
            is_free: !matches!(status.as_u16(), 408 | 504 | 524),
            ..Self::new(code, retry, detail)
        }
    }
}

/// In the environment, because it can be someone's address.
pub const CONTACT: &str = "PINHOLE_CONTACT";

/// A web page or an email address, under which OpenStreetMap's volunteers reach whoever runs this
/// service.
pub fn contact() -> Option<String> {
    let contact = env::var(CONTACT).ok()?.trim().to_owned();
    (!contact.is_empty()).then_some(contact)
}

fn user_agent(contact: Option<&str>) -> String {
    let app = format!("pinhole/{}", crate::VERSION);
    match contact {
        Some(page) if page.starts_with("http") => format!("{app} (+{page})"),
        Some(address) => format!("{app} (contact: {address})"),
        None => app,
    }
}

/// For services that need not know who runs this one.
pub fn client(timeout: Duration) -> reqwest::Result<reqwest::Client> {
    builder(timeout).user_agent(user_agent(None)).build()
}

/// For OpenStreetMap's services, which want to reach someone before they block an app.
pub fn osm_client(timeout: Duration) -> reqwest::Result<reqwest::Client> {
    builder(timeout)
        .user_agent(user_agent(contact().as_deref()))
        .build()
}

fn builder(timeout: Duration) -> ClientBuilder {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(timeout)
        // A redirect could carry a photo or a token elsewhere.
        .redirect(reqwest::redirect::Policy::none())
}

pub struct Answer {
    /// Success, or "not modified" for a request with a condition.
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

/// Sends a request and reads its whole answer.
pub async fn bytes(request: RequestBuilder) -> Result<Vec<u8>, RemoteError> {
    Ok(answer(request).await?.body)
}

pub async fn answer(request: RequestBuilder) -> Result<Answer, RemoteError> {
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
    let headers = response.headers().clone();
    let body = response.bytes().await.map_err(failed)?;
    if !status.is_success() && status != StatusCode::NOT_MODIFIED {
        return Err(RemoteError::refused(status, wait, &body));
    }
    Ok(Answer {
        status,
        headers,
        body: body.into(),
    })
}

pub async fn json(request: RequestBuilder) -> Result<Value, RemoteError> {
    let body = bytes(request).await?;
    serde_json::from_slice(&body)
        .map_err(|error| RemoteError::unavailable(format!("not JSON: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osm_learns_whom_to_contact() {
        let app = format!("pinhole/{}", crate::VERSION);
        for (contact, expected) in [
            (None, app.clone()),
            (
                Some("https://example.org/pinhole"),
                format!("{app} (+https://example.org/pinhole)"),
            ),
            (
                Some("maps@example.org"),
                format!("{app} (contact: maps@example.org)"),
            ),
        ] {
            assert_eq!(user_agent(contact), expected);
        }
    }
}
