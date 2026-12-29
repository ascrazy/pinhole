//! Walks and their photos.

use axum::{
    Json, Router,
    body::Body as Raw,
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use pinhole_api as json;
use serde::Deserialize;

use super::{
    Shared,
    auth::{self, OwnPhoto, OwnWalk, Viewer},
    error::{Body, Params, Problem},
    rfc3339,
    upload::{self, Received},
};
use crate::{
    app,
    images::{self, ImageError, Turn},
    store::{
        photos::{self, ImageData, MimeType, Size},
        walks,
    },
};

pub(crate) fn routes() -> Router<Shared> {
    Router::new()
        .route("/walks", get(list))
        .route("/walks/{id}", put(put_walk).get(show))
        .route("/walks/{id}/photos", post(add_photo))
        .route("/photos/{id}/thumbnail", get(thumbnail))
        .route("/photos/{id}/large", get(large))
        .route("/photos/{id}/original", get(original))
        .route("/photos/{id}/for-reading", get(for_reading))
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
        sending_count: if walk.can_send { walk.sending_count } else { 0 },
        sent_count: walk.sent_count,
        covers: serde_json::from_str(&walk.covers).map_err(|error| Problem::internal(&error))?,
    })
}

async fn list(State(context): State<Shared>, viewer: Viewer) -> Result<Json<json::Walks>, Problem> {
    let mut tx = context.store.read().await?;
    let walks = walks::list(&mut tx, &viewer.id).await?;
    let walks = walks.into_iter().map(view);
    let walks = walks.collect::<Result<_, _>>()?;
    Ok(Json(json::Walks {
        account: Some(auth::view(&context, &mut tx, &viewer).await?),
        walks,
    }))
}

async fn put_walk(
    State(context): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(body): Body<json::PutWalk>,
) -> Result<Json<json::WalkDetail>, Problem> {
    let title = body.title.as_deref();
    app::put_walk(&context.store, &viewer.id, &id, title, app::now()).await?;
    detail(&context, &id).await
}

async fn show(
    State(context): State<Shared>,
    OwnWalk(id): OwnWalk,
) -> Result<Json<json::WalkDetail>, Problem> {
    detail(&context, &id).await
}

async fn detail(context: &Shared, id: &str) -> Result<Json<json::WalkDetail>, Problem> {
    let mut tx = context.store.read().await?;
    let walk = walks::get(&mut tx, id).await?.ok_or(app::Error::NoWalk)?;
    Ok(Json(json::WalkDetail {
        tickets: super::tickets::of_walk(context, &mut tx, id).await?,
        walk: view(walk)?,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Upload {
    /// The file's name on the phone.
    name: Option<String>,
}

async fn add_photo(
    State(context): State<Shared>,
    OwnWalk(walk_id): OwnWalk,
    Params(upload): Params<Upload>,
    headers: HeaderMap,
    body: Raw,
) -> Result<(StatusCode, Json<json::AddedPhoto>), Problem> {
    let Received { bytes, room } = upload::receive(&context.upload_room, &headers, body).await?;
    let (photo, held) = Turn::wait()
        .await
        .run(move || images::prepare(bytes, upload.name).map(|photo| (photo, room)))
        .await
        .map_err(|error| Problem::internal(&error))?;
    let (photo, room) = photo?;
    let added = app::add_photo(&context.store, &walk_id, &photo, app::now()).await?;
    // Storing it also takes memory, for copies of it in the database.
    drop((photo, held, room));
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

async fn thumbnail(context: State<Shared>, id: OwnPhoto) -> Result<Response, Problem> {
    image(context, id, Size::Thumbnail).await
}

async fn original(context: State<Shared>, id: OwnPhoto) -> Result<Response, Problem> {
    image(context, id, Size::Original).await
}

/// Made when asked for. The phone keeps its copy.
async fn large(State(context): State<Shared>, OwnPhoto(id): OwnPhoto) -> Result<Response, Problem> {
    // Before loading it, so that no more than one is in memory.
    let turn = Turn::wait().await;
    let (image, bytes) = load(&context, &id, Size::Original).await?;
    if image.shrunk {
        return Ok(serve(image.mime_type, bytes));
    }
    let (copy, _) = turn
        .run(move || images::large(&bytes))
        .await
        .map_err(|error| Problem::internal(&error))?;
    let bytes = match copy {
        // It was stored when larger ones were allowed. A small picture is better than none.
        Err(ImageError::TooLarge) => load(&context, &id, Size::Thumbnail).await?.1,
        copy => copy?,
    };
    Ok(serve(MimeType::Jpeg, bytes))
}

/// As the model gets it, for a phone that does not have the photo any more.
async fn for_reading(
    State(context): State<Shared>,
    OwnPhoto(id): OwnPhoto,
) -> Result<Response, Problem> {
    let turn = Turn::wait().await;
    let (_, bytes) = load(&context, &id, Size::Original).await?;
    let (copy, _) = turn
        .run(move || images::for_model(&bytes))
        .await
        .map_err(|error| Problem::internal(&error))?;
    Ok(serve(MimeType::Jpeg, copy?.jpeg))
}

async fn image(
    State(context): State<Shared>,
    OwnPhoto(id): OwnPhoto,
    size: Size,
) -> Result<Response, Problem> {
    let (image, bytes) = load(&context, &id, size).await?;
    Ok(serve(image.mime_type, bytes))
}

async fn load(context: &Shared, id: &str, size: Size) -> Result<(ImageData, Vec<u8>), Problem> {
    let mut tx = context.store.read().await?;
    let mut image = photos::image(&mut tx, id, size)
        .await?
        .ok_or_else(|| Problem::not_found("no such photo"))?;
    let bytes = image
        .bytes
        .take()
        .ok_or_else(|| Problem::new(StatusCode::GONE, "photo_purged", "the image was deleted"))?;
    Ok((image, bytes))
}

fn serve(mime_type: MimeType, bytes: Vec<u8>) -> Response {
    let headers = [
        (header::CONTENT_TYPE, mime_type.as_str()),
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
