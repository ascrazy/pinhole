//! Errors as `application/problem+json`, each with a stable `code`.

use std::{fmt::Display, time::Duration};

use axum::{
    Json,
    extract::{
        FromRequest, FromRequestParts, Query, Request,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{HeaderValue, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
};
use serde::de::DeserializeOwned;
use serde_json::json;

use crate::{app, images::ImageError};

#[derive(Debug)]
pub(crate) struct Problem {
    status: StatusCode,
    code: &'static str,
    detail: String,
    current_revision: Option<i64>,
    /// How long to wait before another try, if that is known.
    wait: Option<Duration>,
}

impl Problem {
    pub(crate) fn new(status: StatusCode, code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            status,
            code,
            detail: detail.into(),
            current_revision: None,
            wait: None,
        }
    }

    pub(crate) fn after(self, wait: Option<Duration>) -> Self {
        Self { wait, ..self }
    }

    pub(crate) fn not_found(detail: &str) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", detail)
    }

    pub(crate) fn malformed(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "malformed_request", detail)
    }

    /// The details are for the log. They may quote stored data.
    pub(crate) fn internal(error: &impl Display) -> Self {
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
        if let Some(wait) = self.wait {
            let wait = super::work::retry_after(wait);
            response.headers_mut().insert(header::RETRY_AFTER, wait);
        }
        response
    }
}

impl From<app::Error> for Problem {
    fn from(error: app::Error) -> Self {
        let detail = error.to_string();
        match error {
            app::Error::NoWalk | app::Error::NoTicket => Self::not_found(&detail),
            app::Error::NoTask => Self::new(StatusCode::NOT_FOUND, "no_task", detail),
            app::Error::RevisionConflict { current, .. } => Self {
                current_revision: Some(current),
                ..Self::new(StatusCode::CONFLICT, "revision_conflict", detail)
            },
            app::Error::NoLocation => {
                Self::new(StatusCode::UNPROCESSABLE_ENTITY, "no_location", detail)
            }
            app::Error::InvalidValue(_) => {
                Self::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_value", detail)
            }
            app::Error::AlreadySent => Self::new(StatusCode::CONFLICT, "already_sent", detail),
            app::Error::NothingToRetry => {
                Self::new(StatusCode::CONFLICT, "nothing_to_retry", detail)
            }
            app::Error::WrongState(_) => Self::new(StatusCode::CONFLICT, "wrong_state", detail),
            app::Error::SentElsewhere => Self::new(StatusCode::CONFLICT, "sent_elsewhere", detail),
            app::Error::NoHandover => Self::new(StatusCode::NOT_FOUND, "no_handover", detail),
            app::Error::Sending => Self::new(StatusCode::CONFLICT, "sending", detail),
            app::Error::Undecided => Self::new(StatusCode::CONFLICT, "undecided", detail),
            app::Error::UnknownPlace => Self::new(StatusCode::CONFLICT, "unknown_place", detail),
            app::Error::Database(error) => error.into(),
        }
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
            ImageError::TooLarge => (StatusCode::UNPROCESSABLE_ENTITY, "photo_too_large"),
            ImageError::Damaged(_) => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_image"),
        };
        Self::new(status, code, error.to_string())
    }
}

/// A JSON body, with our error format if it is wrong.
pub(crate) struct Body<T>(pub T);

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
pub(crate) struct Params<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequestParts<S> for Params<T> {
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Problem> {
        Query::from_request_parts(parts, state)
            .await
            .map(|Query(params)| Self(params))
            .map_err(|error: QueryRejection| Problem::malformed(error.body_text()))
    }
}
