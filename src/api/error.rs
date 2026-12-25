//! Errors as `application/problem+json`, each with a stable `code`.

use std::fmt::Display;

use axum::{
    Json,
    extract::{
        FromRequest, FromRequestParts, Query, Request,
        rejection::{BytesRejection, JsonRejection, QueryRejection},
    },
    http::{HeaderValue, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
};
use serde::de::DeserializeOwned;
use serde_json::json;

use crate::{app, images::ImageError, send::SendError};

#[derive(Debug)]
pub struct Problem {
    status: StatusCode,
    code: &'static str,
    detail: String,
    current_revision: Option<i64>,
}

impl Problem {
    pub fn new(status: StatusCode, code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            status,
            code,
            detail: detail.into(),
            current_revision: None,
        }
    }

    pub fn not_found(detail: &str) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", detail)
    }

    pub fn malformed(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "malformed_request", detail)
    }

    /// The details are for the log. They may quote stored data.
    pub fn internal(error: &impl Display) -> Self {
        tracing::error!(%error, "internal error");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "something went wrong; see the service log",
        )
    }
}

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        let mut body = json!({
            "type": "about:blank",
            "title": self.status.canonical_reason(),
            "status": self.status.as_u16(),
            "code": self.code,
            "detail": self.detail,
        });
        if let Some(revision) = self.current_revision {
            body["current_revision"] = json!(revision);
        }
        let mut response = (self.status, Json(body)).into_response();
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/problem+json"),
        );
        response
    }
}

impl From<app::Error> for Problem {
    fn from(error: app::Error) -> Self {
        let detail = error.to_string();
        match error {
            app::Error::NoWalk | app::Error::NoTicket => Self::not_found(&detail),
            app::Error::RevisionConflict { current, .. } => Self {
                current_revision: Some(current),
                ..Self::new(StatusCode::CONFLICT, "revision_conflict", detail)
            },
            app::Error::InvalidValue(_) => {
                Self::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_value", detail)
            }
            app::Error::HasApprovals => Self::new(StatusCode::CONFLICT, "has_approvals", detail),
            app::Error::NothingToRetry => {
                Self::new(StatusCode::CONFLICT, "nothing_to_retry", detail)
            }
            app::Error::WrongState(_) => Self::new(StatusCode::CONFLICT, "wrong_state", detail),
            app::Error::Undecided => Self::new(StatusCode::CONFLICT, "undecided", detail),
            app::Error::UnknownPlace => Self::new(StatusCode::CONFLICT, "unknown_place", detail),
            app::Error::Database(error) => error.into(),
        }
    }
}

impl From<SendError> for Problem {
    fn from(error: SendError) -> Self {
        let detail = error.to_string();
        let remote = match error {
            SendError::NothingReady => {
                return Self::new(StatusCode::CONFLICT, "nothing_ready", detail);
            }
            SendError::Database(error) => return error.into(),
            SendError::Uncertain(remote) => {
                tracing::error!(detail = remote.detail, "an upload has no known end");
                let detail = format!("{detail}; send again to find out");
                return Self::new(StatusCode::BAD_GATEWAY, "uncertain", detail);
            }
            SendError::Remote(remote) => remote,
        };
        tracing::error!(detail = remote.detail, "could not send a walk");
        let why = match remote.code {
            "not_allowed" => "OpenStreetMap refused your account; connect it again",
            "limit" => "OpenStreetMap wants you to wait a while",
            "unavailable" => "OpenStreetMap did not answer; nothing was sent",
            _ => "OpenStreetMap did not accept it; see the service log",
        };
        Self::new(StatusCode::BAD_GATEWAY, "not_sent", why)
    }
}

impl From<sqlx::Error> for Problem {
    fn from(error: sqlx::Error) -> Self {
        Self::internal(&error)
    }
}

impl From<ImageError> for Problem {
    fn from(error: ImageError) -> Self {
        let (status, code) = match error {
            ImageError::Unsupported => (StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported_image"),
            ImageError::TooManyPixels | ImageError::Damaged(_) => {
                (StatusCode::UNPROCESSABLE_ENTITY, "invalid_image")
            }
        };
        Self::new(status, code, error.to_string())
    }
}

pub fn body_error(error: &BytesRejection) -> Problem {
    if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
        return Problem::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "photo_too_large",
            "a photo can have at most 25 MB",
        );
    }
    Problem::malformed(error.body_text())
}

/// A JSON body, with our error format if it is wrong.
pub struct Body<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for Body<T> {
    type Rejection = Problem;

    async fn from_request(request: Request, state: &S) -> Result<Self, Problem> {
        match Json::from_request(request, state).await {
            Ok(Json(body)) => Ok(Self(body)),
            Err(error) => Err(malformed_json(&error)),
        }
    }
}

fn malformed_json(error: &JsonRejection) -> Problem {
    Problem::malformed(error.body_text())
}

/// Query parameters, with our error format if they are wrong.
pub struct Params<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequestParts<S> for Params<T> {
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Problem> {
        Query::from_request_parts(parts, state)
            .await
            .map(|Query(params)| Self(params))
            .map_err(|error: QueryRejection| Problem::malformed(error.body_text()))
    }
}
