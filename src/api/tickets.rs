//! Tickets: inbox, history, detail and the actions available so far.

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use super::{
    Shared,
    error::{Body, Params, Problem},
    rfc3339,
};
use crate::{
    app,
    domain::ticket::{self, Action, Activity, JobKind, JobStatus, Resolution},
    store::{
        Store,
        photos::{self, Photo},
        tickets::{self, Job, LocationSource, OsmType, Summary},
    },
};

const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 200;

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/tickets", get(list))
        .route("/tickets/{id}", get(show).delete(delete))
        .route("/tickets/{id}/events", get(events))
        .route("/tickets/{id}/location", post(set_location))
        .route("/tickets/{id}/close", post(close))
        .route("/tickets/{id}/reopen", post(reopen))
}

#[derive(Serialize)]
struct Location {
    lat: f64,
    lon: f64,
}

fn location(lat: Option<f64>, lon: Option<f64>) -> Option<Location> {
    lat.zip(lon).map(|(lat, lon)| Location { lat, lon })
}

#[derive(Serialize)]
struct ActivityView {
    status: Activity,
    error_code: Option<String>,
    next_attempt_at: Option<String>,
}

fn activity(
    state: ticket::State,
    job: Option<(JobStatus, i64)>,
    error_code: Option<String>,
    run_after: Option<i64>,
) -> ActivityView {
    let status = ticket::activity(state, job);
    let retrying = status == Activity::Retrying;
    ActivityView {
        status,
        error_code: error_code.filter(|_| retrying || status == Activity::Failed),
        next_attempt_at: run_after.filter(|_| retrying).map(rfc3339),
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum View {
    #[default]
    Inbox,
    History,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListParams {
    #[serde(default)]
    view: View,
    state: Option<ticket::State>,
    cursor: Option<String>,
    limit: Option<u32>,
}

#[derive(Serialize)]
struct ListView {
    tickets: Vec<SummaryView>,
    next_cursor: Option<String>,
}

#[derive(Serialize)]
struct SummaryView {
    id: String,
    state: ticket::State,
    resolution: Option<Resolution>,
    revision: i64,
    activity: ActivityView,
    photo_id: Option<String>,
    location: Option<Location>,
    created_at: String,
    updated_at: String,
}

impl From<Summary> for SummaryView {
    fn from(row: Summary) -> Self {
        Self {
            activity: activity(
                row.state,
                row.job_status.zip(row.job_attempts),
                row.job_error_code,
                row.job_run_after,
            ),
            id: row.id,
            state: row.state,
            resolution: row.resolution,
            revision: row.revision,
            photo_id: row.photo_id,
            location: location(row.lat, row.lon),
            created_at: rfc3339(row.created_at),
            updated_at: rfc3339(row.updated_at),
        }
    }
}

fn parse_cursor(cursor: &str) -> Option<(i64, &str)> {
    let (created_at, id) = cursor.split_once('_')?;
    Some((created_at.parse().ok()?, id))
}

async fn list(
    State(context): State<Shared>,
    Params(params): Params<ListParams>,
) -> Result<Json<ListView>, Problem> {
    let inbox = app::inbox_states();
    let states: Vec<_> = ticket::State::ALL
        .iter()
        .copied()
        .filter(|state| inbox.contains(state) == matches!(params.view, View::Inbox))
        .filter(|state| params.state.is_none_or(|wanted| wanted == *state))
        .collect();
    let limit = params.limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(Problem::malformed("limit must be from 1 to 200"));
    }
    let after = match &params.cursor {
        Some(cursor) => {
            Some(parse_cursor(cursor).ok_or_else(|| Problem::malformed("invalid cursor"))?)
        }
        None => None,
    };
    let limit = limit as usize;
    let mut tx = context.store.read().await?;
    // One extra row tells whether there is another page.
    let mut rows = tickets::list(&mut tx, &states, after, limit as i64 + 1).await?;
    let more = rows.len() > limit;
    rows.truncate(limit);
    let next_cursor = rows
        .last()
        .filter(|_| more)
        .map(|last| format!("{}_{}", last.created_at, last.id));
    Ok(Json(ListView {
        tickets: rows.into_iter().map(Into::into).collect(),
        next_cursor,
    }))
}

#[derive(Serialize)]
struct TicketView {
    id: String,
    state: ticket::State,
    resolution: Option<Resolution>,
    revision: i64,
    activity: ActivityView,
    job: Option<JobKind>,
    photos: Vec<PhotoView>,
    location: Option<TicketLocation>,
    target: Option<Target>,
    allowed_actions: Vec<Action>,
    created_at: String,
    updated_at: String,
    closed_at: Option<String>,
}

#[derive(Serialize)]
struct TicketLocation {
    #[serde(flatten)]
    point: Location,
    source: Option<LocationSource>,
}

#[derive(Serialize)]
struct Target {
    osm_type: OsmType,
    osm_id: i64,
    url: String,
}

#[derive(Serialize)]
struct PhotoView {
    id: String,
    mime_type: photos::MimeType,
    width: i64,
    height: i64,
    purged: bool,
    captured_local: Option<String>,
    captured_offset: Option<String>,
    captured_at: Option<String>,
    exif_location: Option<Location>,
}

impl From<Photo> for PhotoView {
    fn from(photo: Photo) -> Self {
        Self {
            id: photo.id,
            mime_type: photo.mime_type,
            width: photo.width,
            height: photo.height,
            purged: photo.purged_at.is_some(),
            captured_local: photo.captured_local,
            captured_offset: photo.captured_offset,
            captured_at: photo.captured_at.map(rfc3339),
            exif_location: location(photo.exif_lat, photo.exif_lon),
        }
    }
}

async fn view(store: &Store, id: &str) -> Result<Json<TicketView>, Problem> {
    let mut tx = store.read().await?;
    let ticket = tickets::get(&mut tx, id)
        .await?
        .ok_or(app::Error::NotFound)?;
    let job = tickets::latest_job(&mut tx, id).await?;
    let facts = tickets::facts(&mut tx, &ticket, job.as_ref()).await?;
    let photos = photos::of_ticket(&mut tx, id).await?;
    let Job {
        kind,
        status,
        attempts,
        run_after,
        error_code,
    } = match job {
        Some(job) => job,
        None => {
            return Ok(Json(ticket_view(
                ticket,
                &facts,
                photos,
                None,
                activity(facts.state, None, None, None),
            )));
        }
    };
    let activity = activity(
        facts.state,
        Some((status, attempts)),
        error_code,
        Some(run_after),
    );
    let kind = (activity.status != Activity::Idle).then_some(kind);
    Ok(Json(ticket_view(ticket, &facts, photos, kind, activity)))
}

fn ticket_view(
    ticket: tickets::Ticket,
    facts: &ticket::Facts,
    photos: Vec<Photo>,
    job: Option<JobKind>,
    activity: ActivityView,
) -> TicketView {
    TicketView {
        id: ticket.id,
        state: ticket.state,
        resolution: ticket.resolution,
        revision: ticket.revision,
        activity,
        job,
        photos: photos.into_iter().map(Into::into).collect(),
        location: location(ticket.lat, ticket.lon).map(|point| TicketLocation {
            point,
            source: ticket.location_source,
        }),
        target: ticket
            .target_type
            .zip(ticket.target_id)
            .map(|(osm_type, osm_id)| Target {
                osm_type,
                osm_id,
                url: format!("https://www.openstreetmap.org/{osm_type}/{osm_id}"),
            }),
        allowed_actions: ticket::allowed_actions(facts),
        created_at: rfc3339(ticket.created_at),
        updated_at: rfc3339(ticket.updated_at),
        closed_at: ticket.closed_at.map(rfc3339),
    }
}

async fn show(
    State(context): State<Shared>,
    Path(id): Path<String>,
) -> Result<Json<TicketView>, Problem> {
    view(&context.store, &id).await
}

#[derive(Serialize)]
struct EventView {
    id: i64,
    at: String,
    actor: tickets::Actor,
    kind: String,
    detail: Box<RawValue>,
}

async fn events(
    State(context): State<Shared>,
    Path(id): Path<String>,
) -> Result<Json<Vec<EventView>>, Problem> {
    let mut tx = context.store.read().await?;
    tickets::get(&mut tx, &id)
        .await?
        .ok_or(app::Error::NotFound)?;
    let events = tickets::events(&mut tx, &id).await?;
    Ok(Json(
        events
            .into_iter()
            .map(|event| EventView {
                id: event.id,
                at: rfc3339(event.at),
                actor: event.actor,
                kind: event.kind,
                // The database guarantees valid JSON.
                detail: RawValue::from_string(event.detail_json).unwrap_or_default(),
            })
            .collect(),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    expected_revision: i64,
}

async fn delete(
    State(context): State<Shared>,
    Path(id): Path<String>,
    Params(params): Params<Revision>,
) -> Result<StatusCode, Problem> {
    app::delete(&context.store, &id, params.expected_revision).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetLocation {
    expected_revision: i64,
    lat: f64,
    lon: f64,
}

async fn set_location(
    State(context): State<Shared>,
    Path(id): Path<String>,
    Body(body): Body<SetLocation>,
) -> Result<Json<TicketView>, Problem> {
    let store = &context.store;
    app::set_location(
        store,
        &id,
        body.expected_revision,
        body.lat,
        body.lon,
        app::now(),
    )
    .await?;
    view(store, &id).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Close {
    expected_revision: i64,
    resolution: Resolution,
}

async fn close(
    State(context): State<Shared>,
    Path(id): Path<String>,
    Body(body): Body<Close>,
) -> Result<Json<TicketView>, Problem> {
    let store = &context.store;
    app::close(
        store,
        &id,
        body.expected_revision,
        body.resolution,
        app::now(),
    )
    .await?;
    view(store, &id).await
}

async fn reopen(
    State(context): State<Shared>,
    Path(id): Path<String>,
    Body(body): Body<Revision>,
) -> Result<Json<TicketView>, Problem> {
    let store = &context.store;
    app::reopen(store, &id, body.expected_revision, app::now()).await?;
    view(store, &id).await
}
