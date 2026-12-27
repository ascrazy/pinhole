//! What whoever is signed in has changed on OpenStreetMap.

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};
use chrono::{DateTime, Utc};
use osm_companion_api as json;
use serde::Deserialize;

use super::{
    Shared,
    auth::{Viewer, not_signed_in},
    error::{Params, Problem},
};
use crate::{edits, osm::history::History, remote::RemoteError, store::users};

pub(crate) fn routes() -> Router<Shared> {
    Router::new()
        .route("/edits", get(list))
        .route("/edits/{id}", get(show))
}

impl From<RemoteError> for Problem {
    /// The app does not try again by itself, unlike when it cannot reach this service.
    fn from(error: RemoteError) -> Self {
        tracing::warn!(
            code = error.code,
            detail = error.detail,
            "cannot read edits"
        );
        Self::new(
            StatusCode::BAD_GATEWAY,
            "edits_unavailable",
            "OpenStreetMap did not answer.",
        )
    }
}

/// Where to look, and the account's number there.
async fn source<'a>(
    context: &'a Shared,
    viewer: &Viewer,
) -> Result<(&'a History, &'a str, i64), Problem> {
    let (Some(history), Some(site)) = (&context.history, &context.osm_url) else {
        return Err(Problem::not_found("this server knows no OpenStreetMap"));
    };
    let mut tx = context.store.read().await?;
    let user = users::get(&mut tx, &viewer.id).await?;
    let user = user.ok_or_else(not_signed_in)?;
    Ok((history, site, user.osm_id))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Older {
    before: Option<String>,
}

async fn list(
    State(context): State<Shared>,
    viewer: Viewer,
    Params(older): Params<Older>,
) -> Result<Json<json::Edits>, Problem> {
    let before: Option<DateTime<Utc>> = older
        .before
        .map(|time| time.parse())
        .transpose()
        .map_err(|_| Problem::malformed("before is not a time"))?;
    let (history, site, user) = source(&context, &viewer).await?;
    Ok(Json(edits::page(history, site, user, before).await?))
}

async fn show(
    State(context): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<Json<json::EditDetail>, Problem> {
    let missing = || Problem::not_found("no such edit");
    let id = id.parse().map_err(|_| missing())?;
    let (history, site, user) = source(&context, &viewer).await?;
    let detail = edits::detail(history, site, user, id).await?;
    detail.map(Json).ok_or_else(missing)
}
