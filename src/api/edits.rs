//! What whoever is signed in has changed on OpenStreetMap.

use std::collections::HashMap;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};
use chrono::{DateTime, Utc};
use pinhole_api as json;
use serde::Deserialize;

use super::{
    Shared,
    auth::{Viewer, not_signed_in},
    error::{Params, Problem},
};
use pinhole_core::edits;

use crate::{
    osm::{Client, history::History},
    remote::RemoteError,
    store::{sending, users},
};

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
) -> Result<(&'a History<Client>, &'a str, i64), Problem> {
    let (Some(history), Some(site)) = (&context.history, &context.osm_url) else {
        return Err(Problem::not_found("this server knows no OpenStreetMap"));
    };
    let mut tx = context.store.read().await?;
    let user = users::get(&mut tx, &viewer.id).await?;
    let user = user.ok_or_else(not_signed_in)?;
    Ok((history, site, user.osm_id))
}

/// Adds which photos the edits came from.
async fn add_sources(
    context: &Shared,
    viewer: &Viewer,
    edits: &mut [json::Edit],
) -> Result<(), Problem> {
    let ours = edits.iter().filter(|edit| edit.by_pinhole);
    let ours: Vec<_> = ours.map(|edit| edit.id).collect();
    if ours.is_empty() {
        return Ok(());
    }
    let mut tx = context.store.read().await?;
    let sources = sending::sources(&mut tx, &viewer.id, &ours).await?;
    let mut sources: HashMap<_, _> = sources.into_iter().collect();
    for edit in edits {
        edit.source = sources.remove(&edit.id);
    }
    Ok(())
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
    let mut page = edits::page(history, site, user, before).await?;
    add_sources(&context, &viewer, &mut page.edits).await?;
    Ok(Json(page))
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
    let mut detail = detail.ok_or_else(missing)?;
    add_sources(&context, &viewer, std::slice::from_mut(&mut detail.edit)).await?;
    Ok(Json(detail))
}
