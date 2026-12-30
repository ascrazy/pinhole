//! What a phone needs, which keeps its photos, tickets and decisions itself: the AI, publishing, and once
//! everything that was here before. See docs/reading.md.
//!
//! Slow questions are answered with 202 before a proxy gives up on them, and the phone asks again.

use std::{convert::Infallible, time::Duration};

use axum::{
    Json, Router,
    body::Body as Raw,
    extract::{Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use http_body_util::{BodyExt, Limited};
use pinhole_ai::cloudflare::Use;
use pinhole_core::edit::{AiOffer, Export, Fate, Handover, Servers};
use serde::Deserialize;
use tokio::time::timeout;
use tower_http::{compression::CompressionLayer, decompression::RequestDecompressionLayer};
use uuid::Uuid;

use super::{
    Shared,
    auth::{Viewer, not_signed_in},
    error::{Body, Params, Problem},
};
use crate::{
    app::now,
    export,
    flights::Flight,
    handover,
    relay::{Outcome, Question, Refusal, Relay},
    remote::{RemoteError, Retry},
    store::{budgets, questions, users},
};

/// How long a request waits for a result. Cloudflare's proxy gives up after 100 seconds, and the phone
/// after 60.
const PATIENCE: Duration = Duration::from_secs(40);
/// A question has to arrive within this time.
const LONGEST: Duration = Duration::from_secs(280);
/// More photos than this never wait for their place. The number only keeps budget back.
const MOST_WAITING: u32 = 1000;

pub(crate) fn routes() -> Router<Shared> {
    let ask = post(ask)
        // Photos are text in a question, which is a third longer than they are. This makes up for it.
        .layer::<_, Infallible>(RequestDecompressionLayer::new());
    Router::new()
        .route("/ai", get(offer))
        .route("/ai/{id}", ask.get(answer).delete(forget))
        .route("/publish/{id}", put(hand_over).get(fate))
        .route("/export", get(everything).layer(CompressionLayer::new()))
}

/// For everyone, also without an account. There is nothing in it about anybody.
pub(crate) fn public_routes() -> Router<Shared> {
    Router::new().route("/servers", get(servers))
}

async fn servers(State(context): State<Shared>) -> Json<Servers> {
    Json(context.servers.clone())
}

async fn osm_id(context: &Shared, viewer: &Viewer) -> Result<i64, Problem> {
    let mut tx = context.store.read().await?;
    let user = users::get(&mut tx, &viewer.id).await?;
    Ok(user.ok_or_else(not_signed_in)?.osm_id)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Waiting {
    #[serde(default)]
    waiting: u32,
}

async fn offer(
    State(context): State<Shared>,
    viewer: Viewer,
    Params(params): Params<Waiting>,
) -> Result<Json<AiOffer>, Problem> {
    let (relay, osm_id) = (&context.relay, osm_id(&context, &viewer).await?);
    let waiting = i64::from(params.waiting.min(MOST_WAITING));
    let mut tx = context.store.read().await?;
    let balance = budgets::balance(&mut tx, osm_id, &relay.budget, waiting).await?;
    Ok(Json(AiOffer {
        models: relay.is_on().then(|| relay.models.clone()),
        photos_left: balance.photos_left(&relay.budget),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Read,
    Find,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asking {
    kind: Kind,
    #[serde(default)]
    waiting: u32,
}

fn valid(id: &str) -> Result<String, Problem> {
    let id = Uuid::parse_str(id).map(|id| id.to_string());
    id.map_err(|_| Problem::malformed("the ID of a question must be a UUID"))
}

fn not_yet() -> Response {
    StatusCode::ACCEPTED.into_response()
}

/// Passes a question on if it is one that we want to pay for.
async fn pass_on(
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

async fn wait_for(mut flight: Flight<Outcome>) -> Result<Response, Problem> {
    flight.wait(PATIENCE).await.map_or(Ok(not_yet()), reply)
}

fn known(answer: Option<String>) -> Result<Response, Problem> {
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

/// Asks the AI. Asking again with the same ID is safe, and gives the same answer.
async fn ask(
    State(context): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Params(asking): Params<Asking>,
    body: Raw,
) -> Result<Response, Problem> {
    let which = Question {
        osm_id: osm_id(&context, &viewer).await?,
        id: valid(&id)?,
        waiting: asking.waiting.min(MOST_WAITING),
    };
    let kind = match asking.kind {
        Kind::Read => Use::ReadPhoto,
        Kind::Find => Use::FindPlace,
    };
    pass_on(&context, kind, which, body).await
}

/// The answer to a question that was asked before.
async fn answer(
    State(context): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<Response, Problem> {
    let (osm_id, id) = (osm_id(&context, &viewer).await?, valid(&id)?);
    let which = Question {
        osm_id,
        id: id.clone(),
        waiting: 0,
    };
    if let Some(flight) = context.relay.running(&which) {
        return wait_for(flight).await;
    }
    known(questions::get(&mut *context.store.read().await?, osm_id, &id).await?)
}

async fn forget(
    State(context): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<StatusCode, Problem> {
    let osm_id = osm_id(&context, &viewer).await?;
    let mut tx = context.store.write().await?;
    questions::delete(&mut tx, osm_id, &valid(&id)?).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn hand_over(
    State(context): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(body): Body<Handover>,
) -> Result<Json<Fate>, Problem> {
    let site = context.osm_url.as_deref();
    let fate = handover::take(&context.store, &viewer.id, &id, &body, site, now()).await?;
    context.send.notify_one();
    Ok(Json(fate))
}

async fn fate(
    State(context): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<Json<Fate>, Problem> {
    let site = context.osm_url.as_deref();
    Ok(Json(
        handover::fate(&context.store, &viewer.id, &id, site).await?,
    ))
}

async fn everything(
    State(context): State<Shared>,
    viewer: Viewer,
) -> Result<Json<Export>, Problem> {
    let site = context.osm_url.as_deref();
    Ok(Json(
        export::of_user(&context.store, &viewer.id, site).await?,
    ))
}
