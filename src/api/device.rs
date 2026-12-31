//! Turning Pinhole AI on and off on a phone. See docs/activation.md.

use axum::{
    Json, Router,
    extract::{FromRequestParts, Request, State},
    http::{HeaderMap, StatusCode, header, request::Parts},
    middleware::Next,
    response::Response,
    routing::{get, post},
};
use pinhole_protocol as json;

use super::{
    Shared,
    error::{Body, Problem},
};
use crate::{
    activation::Error,
    app::now,
    store::{budgets, devices},
};

/// For phones that do not use it yet.
pub(crate) fn public_routes() -> Router<Shared> {
    Router::new()
        .route("/device/challenge", get(challenge))
        .route("/device", post(activate))
}

pub(crate) fn routes() -> Router<Shared> {
    Router::new().route("/device", get(device).delete(deactivate))
}

impl From<Error> for Problem {
    fn from(error: Error) -> Self {
        let detail = error.to_string();
        let (status, code) = match error {
            Error::NotSetUp => (StatusCode::SERVICE_UNAVAILABLE, "activation_not_set_up"),
            Error::Late => (StatusCode::CONFLICT, "challenge_expired"),
            Error::Malformed => (StatusCode::BAD_REQUEST, "malformed_request"),
            Error::Flawed(_) => (StatusCode::FORBIDDEN, "phone_not_accepted"),
            // Not 502, because a proxy can put a page of its own in the place of that.
            Error::Unreachable => (StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
            Error::Internal(error) => return Self::internal(&format!("{error:#}")),
        };
        Self::new(status, code, detail)
    }
}

/// The phone that is asking. Only requests with a valid token get this far.
#[derive(Clone)]
pub(crate) struct Phone(pub devices::Device);

fn not_active() -> Problem {
    Problem::new(
        StatusCode::UNAUTHORIZED,
        "activation_needed",
        "turn Pinhole AI on first",
    )
}

impl FromRequestParts<Shared> for Phone {
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, _: &Shared) -> Result<Self, Problem> {
        parts
            .extensions
            .get::<Self>()
            .cloned()
            .ok_or_else(not_active)
    }
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?;
    value.to_str().ok()?.strip_prefix("Bearer ")
}

/// Lets only phones through that use Pinhole AI.
pub(crate) async fn guard(
    State(context): State<Shared>,
    mut request: Request,
    next: Next,
) -> Result<Response, Problem> {
    let token = bearer(request.headers()).ok_or_else(not_active)?;
    let device = context.activation.device(token).await?;
    let device = device.ok_or_else(not_active)?;
    // Others do not keep the service awake.
    let _running = context.activity.request();
    request.extensions_mut().insert(Phone(device));
    Ok(next.run(request).await)
}

async fn challenge(State(context): State<Shared>) -> Result<Json<json::Challenge>, Problem> {
    let challenge = context.activation.challenge(now());
    let challenge = challenge.map_err(|error| Problem::internal(&error))?;
    Ok(Json(json::Challenge { challenge }))
}

async fn activate(
    State(context): State<Shared>,
    Body(body): Body<json::Activate>,
) -> Result<Json<json::Activated>, Problem> {
    let token = context.activation.activate(&body, now()).await?;
    Ok(Json(json::Activated { token }))
}

async fn device(
    State(context): State<Shared>,
    Phone(device): Phone,
) -> Result<Json<json::Device>, Problem> {
    let mut tx = context.store.read().await?;
    let balance = budgets::balance(&mut tx, device.id, &context.budget, 0).await?;
    Ok(Json(json::Device {
        code: device.code(),
        photos_limit: context.budget.photos(balance.total),
        photos_left: balance.photos_left(&context.budget),
    }))
}

async fn deactivate(
    State(context): State<Shared>,
    Phone(device): Phone,
) -> Result<StatusCode, Problem> {
    let mut tx = context.store.write().await?;
    devices::deactivate(&mut tx, device.id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
