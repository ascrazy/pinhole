//! What a phone needs that keeps its photos, tickets and decisions itself: the AI, publishing, and once
//! everything that was here before.

use std::convert::Infallible;

use axum::{
    Json, Router,
    body::Body as Raw,
    extract::{Path, State},
    http::StatusCode,
    response::Response,
    routing::{get, post, put},
};
use pinhole_ai::cloudflare::Use;
use pinhole_core::edit::{AiOffer, Export, Fate, Handover, Servers};
use serde::Deserialize;
use tower_http::{compression::CompressionLayer, decompression::RequestDecompressionLayer};
use uuid::Uuid;

use super::{
    Shared,
    auth::{Viewer, not_signed_in},
    error::{Body, Params, Problem},
    work::{known, pass_on, wait_for},
};
use crate::{
    app::now,
    export, handover,
    relay::Question,
    store::{budgets, questions, users},
};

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
    let balance = budgets::balance_with(&mut tx, osm_id, &relay.budget, waiting).await?;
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

/// Asks the AI. Asking again with the same ID is safe, and gives the same answer.
async fn ask(
    State(context): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Params(asking): Params<Asking>,
    body: Raw,
) -> Result<Response, Problem> {
    let which = Question::Own {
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
    let which = Question::Own {
        osm_id,
        id: id.clone(),
        waiting: 0,
    };
    if let Some(flight) = context.relay.running_question(&which) {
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
