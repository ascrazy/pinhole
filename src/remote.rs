//! Requests to other services, and what to do when they fail.

use std::time::Duration;

use reqwest::{RequestBuilder, header::RETRY_AFTER};
use serde_json::Value;

pub use pinhole_core::remote::{RemoteError, Retry};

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
