//! Walks and their photos.

use std::sync::Arc;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use osm_companion_api as json;
use serde::Deserialize;

use super::{
    Shared,
    error::{Body, Params, Problem, body_error},
    rfc3339,
};
use crate::{
    app, images,
    send::{self, SendError},
    store::{
        photos::{self, Size},
        sending, walks,
    },
};

const MAX_PHOTO_BYTES: usize = 25 * 1024 * 1024;

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/walks", get(list))
        .route("/walks/{id}", put(put_walk).get(show))
        .route(
            "/walks/{id}/photos",
            post(add_photo).layer(DefaultBodyLimit::max(MAX_PHOTO_BYTES)),
        )
        .route("/walks/{id}/send", post(send_walk))
        .route("/photos/{id}/thumbnail", get(thumbnail))
        .route("/photos/{id}/large", get(large))
        .route("/photos/{id}/original", get(original))
}

fn view(walk: walks::Walk) -> Result<json::Walk, Problem> {
    Ok(json::Walk {
        id: walk.id,
        title: walk.title,
        created_at: rfc3339(walk.created_at),
        first_captured_local: walk.first_captured_local,
        photo_count: walk.photo_count,
        unread_count: walk.unread_count,
        to_check_count: walk.to_check_count,
        ready_count: walk.ready_count,
        sent_count: walk.sent_count,
        covers: serde_json::from_str(&walk.covers).map_err(|error| Problem::internal(&error))?,
    })
}

async fn list(State(context): State<Shared>) -> Result<Json<json::Walks>, Problem> {
    let mut tx = context.store.read().await?;
    let walks = walks::list(&mut tx).await?;
    let walks = walks.into_iter().map(view).collect::<Result<_, _>>()?;
    Ok(Json(json::Walks { walks }))
}

async fn put_walk(
    State(context): State<Shared>,
    Path(id): Path<String>,
    Body(body): Body<json::PutWalk>,
) -> Result<Json<json::WalkDetail>, Problem> {
    app::put_walk(&context.store, &id, body.title.as_deref(), app::now()).await?;
    detail(&context, &id).await
}

async fn show(
    State(context): State<Shared>,
    Path(id): Path<String>,
) -> Result<Json<json::WalkDetail>, Problem> {
    detail(&context, &id).await
}

async fn detail(context: &Shared, id: &str) -> Result<Json<json::WalkDetail>, Problem> {
    let mut tx = context.store.read().await?;
    let walk = walks::get(&mut tx, id).await?.ok_or(app::Error::NoWalk)?;
    let tickets = super::tickets::of_walk(&mut tx, id).await?;
    let ready = sending::ready(&mut tx, id).await?;
    Ok(Json(json::WalkDetail {
        walk: view(walk)?,
        can_send: context
            .osm()
            .map_err(|error| Problem::internal(&error))?
            .is_some(),
        comment: (!ready.is_empty()).then(|| send::default_comment(&ready)),
        tickets,
    }))
}

async fn send_walk(
    State(context): State<Shared>,
    Path(id): Path<String>,
    Body(body): Body<json::SendWalk>,
) -> Result<Json<json::Sent>, Problem> {
    let conflict = |code, detail: &str| Problem::new(StatusCode::CONFLICT, code, detail);
    let comment = body.comment.trim().to_owned();
    if comment.is_empty() || comment.chars().count() > 255 || comment.contains(char::is_control) {
        return Err(app::Error::InvalidValue("write a comment of up to 255 characters").into());
    }
    let osm = context.osm().map_err(|error| Problem::internal(&error))?;
    let osm = osm.ok_or_else(|| {
        conflict(
            "not_connected",
            "connect your OpenStreetMap account on the server first",
        )
    })?;
    let turn = Arc::clone(&context.sending)
        .try_lock_owned()
        .map_err(|_| conflict("already_sending", "a walk is being sent already"))?;
    // It goes on when the phone loses its connection.
    let task = tokio::spawn(async move {
        let _turn = turn;
        let sent = send::send(&context.store, &osm, &id, &comment).await?;
        Ok(json::Sent {
            sent: sent.sent,
            check_again: sent.check_again,
            changeset_url: sent.changeset.map(|id| osm.changeset_page(id)),
        })
    });
    let result: Result<_, SendError> = task.await.map_err(|error| Problem::internal(&error))?;
    Ok(Json(result?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Upload {
    /// The file's name on the phone.
    name: Option<String>,
}

async fn add_photo(
    State(context): State<Shared>,
    Path(walk_id): Path<String>,
    Params(upload): Params<Upload>,
    bytes: Result<Bytes, axum::extract::rejection::BytesRejection>,
) -> Result<(StatusCode, Json<json::AddedPhoto>), Problem> {
    let bytes = bytes.map_err(|error| body_error(&error))?;
    // Decoded photos are large, so prepare one at a time.
    let _turn = context.images.acquire().await;
    let photo = tokio::task::spawn_blocking(move || images::prepare(bytes.into(), upload.name))
        .await
        .map_err(|error| Problem::internal(&error))??;
    let added = app::add_photo(&context.store, &walk_id, &photo, app::now()).await?;
    context.wake.notify_waiters();
    let status = if added.duplicate {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((
        status,
        Json(json::AddedPhoto {
            photo_id: added.photo_id,
            ticket_id: added.ticket_id,
            walk_id: added.walk_id,
            duplicate: added.duplicate,
        }),
    ))
}

async fn thumbnail(context: State<Shared>, id: Path<String>) -> Result<Response, Problem> {
    image(context, id, Size::Thumbnail).await
}

async fn original(context: State<Shared>, id: Path<String>) -> Result<Response, Problem> {
    image(context, id, Size::Original).await
}

/// Made when asked for. The phone keeps its copy.
async fn large(State(context): State<Shared>, Path(id): Path<String>) -> Result<Response, Problem> {
    let original = load(&context, &id, Size::Original).await?.1;
    let _turn = context.images.acquire().await;
    let bytes = tokio::task::spawn_blocking(move || images::large(&original))
        .await
        .map_err(|error| Problem::internal(&error))??;
    Ok(serve("image/jpeg", bytes))
}

async fn image(
    State(context): State<Shared>,
    Path(id): Path<String>,
    size: Size,
) -> Result<Response, Problem> {
    let (mime_type, bytes) = load(&context, &id, size).await?;
    Ok(serve(mime_type, bytes))
}

async fn load(context: &Shared, id: &str, size: Size) -> Result<(&'static str, Vec<u8>), Problem> {
    let mut tx = context.store.read().await?;
    let image = photos::image(&mut tx, id, size)
        .await?
        .ok_or_else(|| Problem::not_found("no such photo"))?;
    let bytes = image
        .bytes
        .ok_or_else(|| Problem::new(StatusCode::GONE, "photo_purged", "the image was deleted"))?;
    Ok((image.mime_type.as_str(), bytes))
}

fn serve(mime_type: &'static str, bytes: Vec<u8>) -> Response {
    let headers = [
        (header::CONTENT_TYPE, mime_type),
        // A photo never changes, so clients can keep it.
        (
            header::CACHE_CONTROL,
            "private, max-age=31536000, immutable",
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ]
    .map(|(name, value)| (name, HeaderValue::from_static(value)));
    (headers, bytes).into_response()
}
