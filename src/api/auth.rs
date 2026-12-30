//! Signing in, and who is asking.

use axum::{
    Json, Router,
    extract::{FromRequestParts, Path, Request, State},
    http::{StatusCode, header, request::Parts},
    middleware::Next,
    response::{Html, IntoResponse, Redirect, Response},
    routing::{delete, get, post},
};
use pinhole_api as json;
use serde::Deserialize;

use super::{
    Shared,
    error::{Body, Params, Problem},
};
use crate::{
    accounts::Error,
    app::now,
    osm::login::form,
    store::{
        Tx, budgets,
        users::{self, Thing},
    },
};

/// Opens the app, which alone knows what to do with the rest of the address.
const APP: &str = "me.ascrazy.pinhole://signed-in";

/// For those who are not signed in yet.
pub(crate) fn public_routes() -> Router<Shared> {
    Router::new()
        .route("/auth/start", get(start))
        .route("/auth/callback", get(callback))
        .route("/auth/logo.svg", get(super::download::logo))
        .route("/auth/session", post(finish))
}

pub(crate) fn routes() -> Router<Shared> {
    Router::new()
        .route("/account", get(account).delete(remove))
        .route("/session", delete(sign_out))
}

impl From<Error> for Problem {
    fn from(error: Error) -> Self {
        let detail = error.to_string();
        let (status, code) = match error {
            Error::NotSetUp => (StatusCode::SERVICE_UNAVAILABLE, "sign_in_not_set_up"),
            Error::Expired => (StatusCode::BAD_REQUEST, "sign_in_expired"),
            Error::Denied => (StatusCode::FORBIDDEN, "denied"),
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

/// Lets only signed-in users through.
pub(crate) async fn guard(
    State(context): State<Shared>,
    mut request: Request,
    next: Next,
) -> Result<Response, Problem> {
    let token = request.headers().get(header::AUTHORIZATION);
    let token = token
        .and_then(|value| value.to_str().ok()?.strip_prefix("Bearer "))
        .ok_or_else(not_signed_in)?
        .to_owned();
    let id = context.accounts.user(&token, now()).await?;
    let id = id.ok_or_else(not_signed_in)?;
    // Others do not keep the service awake.
    let _running = context.activity.request();
    request.extensions_mut().insert(Viewer { id, token });
    Ok(next.run(request).await)
}

async fn own(
    parts: &mut Parts,
    context: &Shared,
    thing: Thing,
    missing: &str,
) -> Result<String, Problem> {
    let viewer = Viewer::from_request_parts(parts, context).await?;
    let Path(id) = Path::<String>::from_request_parts(parts, context)
        .await
        .map_err(|_| Problem::not_found(missing))?;
    let mut tx = context.store.read().await?;
    if users::owns(&mut tx, &viewer.id, thing, &id).await? {
        Ok(id)
    } else {
        Err(Problem::not_found(missing))
    }
}

macro_rules! own {
    ($($name:ident: $thing:expr, $missing:literal;)+) => {$(
        /// The ID in the address, if it belongs to whoever is asking. For everyone else, there is
        /// no such thing.
        pub(crate) struct $name(pub String);

        impl FromRequestParts<Shared> for $name {
            type Rejection = Problem;

            async fn from_request_parts(
                parts: &mut Parts,
                context: &Shared,
            ) -> Result<Self, Problem> {
                own(parts, context, $thing, $missing).await.map(Self)
            }
        }
    )+};
}

own!(
    OwnWalk: Thing::Walk, "no such walk";
    OwnTicket: Thing::Ticket, "no such ticket";
    OwnPhoto: Thing::Photo, "no such photo";
);

#[derive(Deserialize)]
struct Start {
    challenge: String,
}

async fn start(
    State(context): State<Shared>,
    Params(start): Params<Start>,
) -> Result<Redirect, Problem> {
    // The base64 of a SHA-256.
    let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
    if start.challenge.len() != 43 || !start.challenge.bytes().all(is_plain) {
        return Err(Problem::malformed("not a challenge"));
    }
    let page = context.accounts.start(&start.challenge, now()).await?;
    Ok(Redirect::to(&page))
}

#[derive(Deserialize)]
struct Callback {
    #[serde(default)]
    state: String,
    code: Option<String>,
}

async fn callback(State(context): State<Shared>, Params(back): Params<Callback>) -> Response {
    let arrived = context
        .accounts
        .arrive(&back.state, back.code.as_deref(), now())
        .await;
    let (words, query) = match &arrived {
        Ok(code) => {
            // What waited for this can go to the map now.
            context.send.notify_one();
            ("You are signed in.", form(&[("code", code)]))
        }
        Err(Error::NotInvited(name)) => (
            "Pinhole is invite-only for now.",
            form(&[("problem", "not_invited"), ("name", name)]),
        ),
        Err(Error::Denied) => ("You did not allow access.", form(&[("problem", "denied")])),
        Err(Error::Expired) => (
            "This sign-in is not valid any more.",
            form(&[("problem", "expired")]),
        ),
        Err(error) => {
            tracing::error!(error = %error, detail = ?error, "a sign-in failed");
            ("Something went wrong.", form(&[("problem", "failed")]))
        }
    };
    way_back(words, &format!("{APP}?{query}"))
}

/// Browsers may not open an app without a tap, so there is also a button.
fn way_back(words: &str, address: &str) -> Response {
    let address = address.replace('&', "&amp;");
    let page = format!(
        "<!doctype html>\n<html lang=\"en\">\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width\">\n\
         <meta http-equiv=\"refresh\" content=\"0;url={address}\">\n<title>Pinhole</title>\n\
         <style>body {{ font: 18px system-ui; margin: 4rem 1.5rem; text-align: center; \
         background: #f0f1f4; color: #1b1c20 }} a {{ display: block; margin: 2rem auto; \
         max-width: 20rem; padding: 1rem; border-radius: 14px; background: #1b1c20; \
         color: #fff; font-weight: 600; text-decoration: none }}</style>\n\
         <img src=\"/auth/logo.svg\" width=\"96\" height=\"96\" alt=\"\">\n<p>{words}</p>\n\
         <a href=\"{address}\">Back to Pinhole</a>\n</html>\n"
    );
    let headers = [
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; img-src 'self'; style-src 'unsafe-inline'; frame-ancestors 'none'",
        ),
    ];
    (headers, Html(page)).into_response()
}

async fn finish(
    State(context): State<Shared>,
    Body(body): Body<json::FinishSignIn>,
) -> Result<Json<json::SignedIn>, Problem> {
    let accounts = &context.accounts;
    let session = accounts.finish(&body.code, &body.verifier, now()).await?;
    Ok(Json(json::SignedIn {
        token: session.token,
        osm_id: session.osm_id,
        name: session.name,
    }))
}

/// What the app shows about whoever is asking.
pub(crate) async fn view(
    context: &Shared,
    tx: &mut Tx,
    viewer: &Viewer,
) -> Result<json::Account, Problem> {
    let user = users::get(tx, &viewer.id).await?;
    let user = user.ok_or_else(not_signed_in)?;
    let balance = budgets::balance(tx, user.osm_id, &context.budget).await?;
    let left = balance.photos_left(&context.budget);
    let limit = context.budget.photos(balance.total);
    Ok(json::Account {
        profile_url: context.profile(&user.name),
        photos_read: limit.saturating_sub(left),
        photos_limit: limit,
        photos_left: Some(left),
        may_use_chatgpt: Some(user.may_use_chatgpt),
        can_send: user.can_send,
        osm_id: user.osm_id,
        name: user.name,
    })
}

async fn account(
    State(context): State<Shared>,
    viewer: Viewer,
) -> Result<Json<json::Account>, Problem> {
    let mut tx = context.store.read().await?;
    Ok(Json(view(&context, &mut tx, &viewer).await?))
}

async fn sign_out(State(context): State<Shared>, viewer: Viewer) -> Result<StatusCode, Problem> {
    context.accounts.sign_out(&viewer.token).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove(State(context): State<Shared>, viewer: Viewer) -> Result<StatusCode, Problem> {
    context.accounts.delete(&viewer.id).await?;
    Ok(StatusCode::NO_CONTENT)
}
