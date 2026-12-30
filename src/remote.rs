//! Requests to other services, and what to do when they fail.

use std::{env, time::Duration};

use reqwest::{
    ClientBuilder, RequestBuilder, StatusCode,
    header::{HeaderMap, RETRY_AFTER},
};
use serde_json::Value;

pub use pinhole_core::remote::{RemoteError, Retry};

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
        return Err(RemoteError::refused(status.as_u16(), status, wait, &body));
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
