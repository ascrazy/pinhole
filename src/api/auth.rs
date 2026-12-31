//! Who had photos here before phones kept them, and is asking for them.

use axum::{
    Json, Router,
    extract::{FromRequestParts, Request, State},
    http::{HeaderMap, StatusCode, header, request::Parts},
    middleware::Next,
    response::Response,
    routing::{delete, post},
};
use pinhole_api as json;

use super::{
    Shared,
    error::{Body, Problem},
};
use crate::{accounts::Error, app::now};

/// For those who are not signed in yet.
pub(crate) fn public_routes() -> Router<Shared> {
    Router::new().route("/session", post(introduce))
}

pub(crate) fn routes() -> Router<Shared> {
    Router::new()
        .route("/account", delete(remove))
        .route("/session", delete(sign_out))
}

impl From<Error> for Problem {
    fn from(error: Error) -> Self {
        let detail = error.to_string();
        let (status, code) = match error {
            Error::NotSetUp => (StatusCode::SERVICE_UNAVAILABLE, "sign_in_not_set_up"),
            Error::Expired => (StatusCode::BAD_REQUEST, "sign_in_expired"),
            Error::NotInvited(_) => (StatusCode::FORBIDDEN, "not_invited"),
            Error::Remote(_) => (StatusCode::BAD_GATEWAY, "osm_unavailable"),
            Error::Internal(error) => return Self::internal(&format!("{error:#}")),
        };
        Self::new(status, code, detail)
    }
}

/// Who is asking. Only requests with a valid session get this far.
#[derive(Clone)]
pub(crate) struct Viewer {
    pub id: String,
    /// Of the session.
    token: String,
}

pub(crate) fn not_signed_in() -> Problem {
    Problem::new(
        StatusCode::UNAUTHORIZED,
        "sign_in_needed",
        "sign in with OpenStreetMap first",
    )
}

impl FromRequestParts<Shared> for Viewer {
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, _: &Shared) -> Result<Self, Problem> {
        parts
            .extensions
            .get::<Self>()
            .cloned()
            .ok_or_else(not_signed_in)
    }
}

pub(crate) fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?;
    value.to_str().ok()?.strip_prefix("Bearer ")
}

/// Lets only signed-in users through.
pub(crate) async fn guard(
    State(context): State<Shared>,
    mut request: Request,
    next: Next,
) -> Result<Response, Problem> {
    let token = bearer(request.headers())
        .ok_or_else(not_signed_in)?
        .to_owned();
    let id = context.accounts.user(&token, now()).await?;
    let id = id.ok_or_else(not_signed_in)?;
    // Others do not keep the service awake.
    let _running = context.activity.request();
    request.extensions_mut().insert(Viewer { id, token });
    Ok(next.run(request).await)
}

/// Who someone is, with a note that OpenStreetMap has signed. We get no permission from them.
async fn introduce(
    State(context): State<Shared>,
    Body(body): Body<json::Introduce>,
) -> Result<Json<json::SignedIn>, Problem> {
    let accounts = &context.accounts;
    let session = accounts.introduce(&body.id_token, &body.secret, now());
    let session = session.await?;
    Ok(Json(json::SignedIn {
        token: session.token,
        osm_id: session.osm_id,
        name: session.name,
    }))
}

async fn sign_out(State(context): State<Shared>, viewer: Viewer) -> Result<StatusCode, Problem> {
    context.accounts.sign_out(&viewer.token).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove(State(context): State<Shared>, viewer: Viewer) -> Result<StatusCode, Problem> {
    context.accounts.delete(&viewer.id).await?;
    Ok(StatusCode::NO_CONTENT)
}
