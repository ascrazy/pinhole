//! Walks, their tickets and their photos.

use std::collections::HashMap;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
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
    store::{
        jobs,
        photos::{self, Size},
        readings, tickets, walks,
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
        .route("/tickets/{id}", delete(delete_ticket))
        .route("/tickets/{id}/retry", post(retry))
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
    let mut photos = HashMap::<String, Vec<json::Photo>>::new();
    for photo in photos::of_walk(&mut tx, id).await? {
        photos
            .entry(photo.ticket_id)
            .or_default()
            .push(json::Photo {
                id: photo.id,
                sha256: photo.sha256,
                width: photo.width,
                height: photo.height,
                captured_local: photo.captured_local,
                captured_offset: photo.captured_offset,
            });
    }
    let mut progress: HashMap<_, _> = jobs::readings_of_walk(&mut tx, id)
        .await?
        .into_iter()
        .map(|reading| (reading.ticket_id.clone(), reading))
        .collect();
    let mut facts = HashMap::<String, Vec<json::Fact>>::new();
    for (ticket_id, fact) in readings::facts_of_walk(&mut tx, id).await? {
        facts.entry(ticket_id).or_default().push(fact);
    }
    let tickets = tickets::of_walk(&mut tx, id)
        .await?
        .into_iter()
        .map(|ticket| json::Ticket {
            photos: photos.remove(&ticket.id).unwrap_or_default(),
            location: ticket
                .lat
                .zip(ticket.lon)
                .map(|(lat, lon)| json::Location { lat, lon }),
            reading: progress
                .get(&ticket.id)
                .map_or(json::ReadingState::Waiting, jobs::Reading::state),
            problem: progress
                .remove(&ticket.id)
                .and_then(|reading| reading.error_code)
                .map(|code| explain(&code).to_owned()),
            facts: facts.remove(&ticket.id).unwrap_or_default(),
            id: ticket.id,
            state: ticket.state,
            revision: ticket.revision,
        })
        .collect();
    Ok(Json(json::WalkDetail {
        walk: view(walk)?,
        tickets,
    }))
}

/// Why a photo was not read, in words for the mapper.
fn explain(code: &str) -> &'static str {
    match code {
        "unavailable" => "The AI service did not answer.",
        "limit" => "The AI service has reached a limit.",
        "not_allowed" => "The AI service refused access, or the budget is used up.",
        "too_long" | "bad_answer" => "The AI gave an unusable answer.",
        "refused" => "The AI refused to read this photo.",
        "photo_purged" => "The photo was deleted.",
        _ => "Something went wrong; see the service log.",
    }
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

async fn retry(
    State(context): State<Shared>,
    Path(id): Path<String>,
) -> Result<StatusCode, Problem> {
    app::retry(&context.store, &id, app::now()).await?;
    context.wake.notify_waiters();
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    expected_revision: i64,
}

async fn delete_ticket(
    State(context): State<Shared>,
    Path(id): Path<String>,
    Params(params): Params<Revision>,
) -> Result<StatusCode, Problem> {
    app::delete_ticket(&context.store, &id, params.expected_revision).await?;
    Ok(StatusCode::NO_CONTENT)
}
