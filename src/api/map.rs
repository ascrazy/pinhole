//! The map behind the phone's positions.

use axum::{
    Router,
    extract::{Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};

use super::{Shared, error::Problem};

pub fn routes() -> Router<Shared> {
    Router::new().route("/map/{z}/{x}/{y}", get(tile))
}

async fn tile(
    State(context): State<Shared>,
    Path((z, x, y)): Path<(u8, u32, u32)>,
) -> Result<Response, Problem> {
    let found = context.tiles.get(z, x, y).await.map_err(|error| {
        tracing::warn!(code = error.code, "cannot fetch a piece of the map");
        Problem::new(
            StatusCode::BAD_GATEWAY,
            "map_unavailable",
            "the map server did not answer",
        )
    })?;
    let bytes = found.ok_or_else(|| Problem::not_found("the map has no such piece"))?;
    let headers = [
        (header::CONTENT_TYPE, "image/png"),
        (header::CACHE_CONTROL, "private, max-age=604800"),
    ];
    Ok((headers, bytes).into_response())
}
