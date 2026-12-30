//! Requests to other services, whoever sends them, and what to do when they fail.

use std::{fmt::Display, future::Future, time::Duration};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
}

/// A request to OpenStreetMap.
pub struct Request {
    pub method: Method,
    pub url: String,
    /// Of the mapper in whose name it is.
    pub token: Option<String>,
    /// What it brings along, after its type.
    pub body: Option<(&'static str, String)>,
}

impl Request {
    pub fn get(url: String) -> Self {
        Self {
            method: Method::Get,
            url,
            token: None,
            body: None,
        }
    }
}

/// Whatever sends requests: the server does it with another library than the phone.
///
/// It must never send a request a second time by itself. See docs/publishing.md.
pub trait Web: Clone + Send + Sync {
    /// The whole answer, if it is a success.
    fn send(&self, request: Request) -> impl Future<Output = Result<Vec<u8>, RemoteError>> + Send;
}
