//! What phones do with the AI. See docs/reading.md.
//!
//! Slow requests are answered with 202 before a proxy gives up on them, and the phone asks again.

use std::{convert::Infallible, time::Duration};

use axum::{
    Json, Router,
    body::Body as Raw,
    extract::{DefaultBodyLimit, FromRequestParts, Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use http_body_util::{BodyExt, Limited};
use pinhole_ai::cloudflare::Use;
use pinhole_api as json;
use tokio::time::timeout;
use tower_http::{compression::CompressionLayer, decompression::RequestDecompressionLayer};

use super::{
    Shared,
    auth::Viewer,
    error::{Body, Problem},
};
use crate::{
    app::{self, millis, now},
    flights::Flight,
    relay::{Outcome, Question, Refusal, Relay},
    remote::{RemoteError, Retry},
    store::{
        answers,
        jobs::{self, JobKind},
        tickets,
    },
    work::{self, LEASE},
};

/// How long a request waits for a result. Cloudflare's proxy gives up after 100 seconds, and the phone
/// after 60.
const PATIENCE: Duration = Duration::from_secs(40);
/// A question has to arrive within this time.
const LONGEST: Duration = Duration::from_secs(280);
/// What a phone reports is much shorter.
const MAX_RESULT: usize = 1024 * 1024;

pub(crate) fn routes() -> Router<Shared> {
    let ask = post(ask)
        // Photos are text in a question, which is a third longer than they are. This makes up for it.
        .layer::<_, Infallible>(RequestDecompressionLayer::new());
    Router::new()
        .route("/work", post(hand_out))
        .route("/work/{id}/answer", ask.get(answer))
        .route("/work/{id}/reading", post(read))
        .route(
            "/work/{id}/places",
            get(places).layer(CompressionLayer::new()),
        )
        .route("/work/{id}/place", post(found))
        .route("/work/{id}/failed", post(failed))
        .layer(DefaultBodyLimit::max(MAX_RESULT))
}

/// A task of whoever is asking that is not over yet. The phone keeps it by asking about it.
struct OwnTask {
    id: String,
    ticket_id: String,
    kind: JobKind,
}

impl FromRequestParts<Shared> for OwnTask {
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, context: &Shared) -> Result<Self, Problem> {
        let viewer = Viewer::from_request_parts(parts, context).await?;
        let Path(id) = Path::<String>::from_request_parts(parts, context)
            .await
            .map_err(|_| Problem::not_found("no such task"))?;
        let mut tx = context.store.write().await?;
        let live = jobs::live(&mut tx, &viewer.id, &id).await?;
        let (ticket_id, kind) = live.ok_or(app::Error::NoTask)?;
        jobs::extend(&mut tx, &id, now() + millis(LEASE)).await?;
        tx.commit().await?;
        Ok(Self {
            id,
            ticket_id,
            kind,
        })
    }
}

fn not_yet() -> Response {
    StatusCode::ACCEPTED.into_response()
}

async fn hand_out(
    State(context): State<Shared>,
    viewer: Viewer,
    headers: HeaderMap,
    Body(ask): Body<json::AskForWork>,
) -> Result<Json<json::Work>, Problem> {
    let relay = &context.relay;
    let own_ai = headers.contains_key(json::OWN_AI_HEADER);
    if !relay.is_on() && !own_ai {
        return Ok(Json(json::Work::default()));
    }
    let models = relay.models.clone();
    let work = work::hand_out(
        &context.store,
        &viewer.id,
        &ask,
        &relay.budget,
        models,
        own_ai,
        now(),
    );
    let mut work = work.await?;
    for task in &mut work.tasks {
        task.asked |= relay.running(&task.id).is_some();
    }
    Ok(Json(work))
}

fn use_of(kind: JobKind) -> Result<Use, Problem> {
    match kind {
        JobKind::ReadPhotos => Ok(Use::ReadPhoto),
        JobKind::FindPlace => Ok(Use::FindPlace),
        JobKind::FetchObject => Err(app::Error::NoTask.into()),
    }
}

/// Asks the AI about a task. Asking again is safe, and gives the same answer.
async fn ask(State(context): State<Shared>, task: OwnTask, body: Raw) -> Result<Response, Problem> {
    let kind = use_of(task.kind)?;
    pass_on(&context, kind, Question::Task(task.id), body).await
}

/// Passes a question on if it is one that we want to pay for.
pub(super) async fn pass_on(
    context: &Shared,
    kind: Use,
    which: Question,
    body: Raw,
) -> Result<Response, Problem> {
    let relay = &context.relay;
    // Before reading it, so that the bytes stay on the way until there is memory for them.
    let room = relay.room(kind).await;
    let question = timeout(LONGEST, Limited::new(body, Relay::longest(kind)).collect());
    let question = question.await.map_err(|_| {
        let detail = "the question did not arrive in time";
        Problem::new(StatusCode::REQUEST_TIMEOUT, "upload_stalled", detail)
    })?;
    let question = question.map_err(|error| Problem::malformed(error.to_string()))?;
    let question = Vec::from(question.to_bytes());
    relay
        .check(kind, &question)
        .map_err(|why| Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_question", why))?;
    let mut flight = relay.ask(kind, which, question, room);
    flight.wait(PATIENCE).await.map_or(Ok(not_yet()), reply)
}

/// The answer to a question that was asked before.
async fn answer(State(context): State<Shared>, task: OwnTask) -> Result<Response, Problem> {
    if let Some(flight) = context.relay.running(&task.id) {
        return wait_for(flight).await;
    }
    known(answers::get(&mut *context.store.read().await?, &task.id).await?)
}

pub(super) async fn wait_for(mut flight: Flight<Outcome>) -> Result<Response, Problem> {
    flight.wait(PATIENCE).await.map_or(Ok(not_yet()), reply)
}

pub(super) fn known(answer: Option<String>) -> Result<Response, Problem> {
    let known = answer.ok_or_else(|| {
        let detail = "the AI was not asked about this, or did not answer";
        Problem::new(StatusCode::NOT_FOUND, "no_answer", detail)
    })?;
    reply(Ok(known.into()))
}

fn reply(outcome: Outcome) -> Result<Response, Problem> {
    let answer = outcome?;
    let kind = [(header::CONTENT_TYPE, "application/json")];
    Ok((kind, answer.to_string()).into_response())
}

impl From<Refusal> for Problem {
    fn from(refusal: Refusal) -> Self {
        let wait = refusal.wait();
        let problem = match refusal {
            Refusal::Gateway(error) => refused(&error),
            Refusal::Busy => Self::new(
                StatusCode::CONFLICT,
                "budget_busy",
                "your other photos need the rest of your AI budget right now",
            ),
            Refusal::UsedUp => Self::new(
                StatusCode::PAYMENT_REQUIRED,
                "budget_used_up",
                "your AI budget is used up",
            ),
            Refusal::NoGateway => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "no_ai",
                "this server has no AI service",
            ),
            Refusal::Internal => Self::internal(&"a question could not be passed on"),
        };
        problem.after(wait)
    }
}

/// A service behind this one did not do what it should. The status says whether another try can help.
fn refused(error: &RemoteError) -> Problem {
    let status = match error.retry {
        // Not 502, because a proxy can put a page of its own in the place of that.
        Retry::Later(_) | Retry::Wait(_) => StatusCode::FAILED_DEPENDENCY,
        Retry::Once | Retry::Never => StatusCode::UNPROCESSABLE_ENTITY,
    };
    // What the service said is in our log.
    Problem::new(status, error.code, "a service behind the server refused")
}

async fn read(
    State(context): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(reading): Body<json::NewReading>,
) -> Result<StatusCode, Problem> {
    work::read(&context.store, &viewer.id, &id, &reading, now()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// What is around the photo of a task, and what the photo shows.
async fn places(State(context): State<Shared>, task: OwnTask) -> Result<Response, Problem> {
    if task.kind != JobKind::FindPlace {
        return Err(app::Error::NoTask.into());
    }
    let ticket = tickets::get(&mut *context.store.read().await?, &task.ticket_id).await?;
    let ticket = ticket.ok_or(app::Error::NoTicket)?;
    let point = ticket.location.ok_or(app::Error::NoLocation)?;
    let surroundings = &context.surroundings;
    if surroundings.known(&ticket, point).await?.is_none() {
        let mut flight = surroundings.fetch(&ticket.walk_id);
        match flight.wait(PATIENCE).await {
            Some(landed) => landed.map_err(|error| refused(&error))?,
            None => return Ok(not_yet()),
        }
        // Another photo can have come while the map was read.
        if surroundings.known(&ticket, point).await?.is_none() {
            return Ok(not_yet());
        }
    }
    let to_find = work::to_find(&context.store, &task.ticket_id).await?;
    Ok(to_find.map_or_else(not_yet, |to_find| Json(to_find).into_response()))
}

async fn found(
    State(context): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(body): Body<json::FoundPlace>,
) -> Result<StatusCode, Problem> {
    work::found(&context.store, &viewer.id, &id, body.found.as_ref(), now()).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn failed(
    State(context): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(why): Body<json::Failed>,
) -> Result<StatusCode, Problem> {
    work::failed(&context.store, &viewer.id, &id, &why, now()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Says when it is worth to try again.
pub(super) fn retry_after(wait: Duration) -> HeaderValue {
    HeaderValue::from(wait.as_secs().max(1))
}
