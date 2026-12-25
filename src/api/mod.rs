//! HTTP routes and JSON. No SQL here.

mod download;
mod error;
mod map;
mod tickets;
mod walks;

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::Arc,
    time::Instant,
};

use anyhow::ensure;
use axum::{
    Json, Router,
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use osm_companion_api::ObjectId;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, Semaphore};

use crate::{
    activity::Activity,
    config::Config,
    osm::{self, Osm},
    store::{
        Store, backup,
        jobs::{self, QueueStatus},
    },
    tiles::Tiles,
};
use error::Problem;

pub struct Context {
    pub store: Arc<Store>,
    /// Tells the reader about new jobs.
    pub wake: Arc<Notify>,
    /// Tells the courier that something can be sent.
    pub send: Arc<Notify>,
    tiles: Tiles,
    /// Held while a photo is decoded.
    images: Semaphore,
    /// The requests that were let in.
    pub activity: Activity,
    access: Access,
    allowed_origins: Vec<String>,
    app_dir: Option<PathBuf>,
    moved: bool,
    osm_url: Option<String>,
}

/// Who may use the service.
enum Access {
    /// Only listed devices, which Tailscale addresses make reliable, and under known names.
    Devices {
        clients: Vec<IpAddr>,
        hosts: Vec<String>,
    },
    /// Whoever knows the token with this SHA-256.
    Token([u8; 32]),
}

/// The number of the oldest app that works with this service: 50 for version 0.1.50. Raise it when
/// something changes that older apps cannot deal with. They then ask the mapper to update.
const OLDEST_APP: u32 = 48;

/// Shorter tokens could be guessed.
const SHORTEST_TOKEN: usize = 32;

impl Access {
    fn new(config: &Config, token: Option<&str>) -> anyhow::Result<Self> {
        if config.public {
            let token = token.unwrap_or_default();
            ensure!(
                token.len() >= SHORTEST_TOKEN,
                "a public service needs {TOKEN} with at least {SHORTEST_TOKEN} characters"
            );
            return Ok(Self::Token(Sha256::digest(token).into()));
        }
        let local = ["localhost", "127.0.0.1", "[::1]"].map(str::to_owned);
        Ok(Self::Devices {
            clients: config.allowed_clients.clone(),
            hosts: [&local[..], &lower(&config.allowed_hosts)].concat(),
        })
    }
}

/// The environment variable with the token of a public service.
pub const TOKEN: &str = "OSM_COMPANION_TOKEN";

fn lower(names: &[String]) -> Vec<String> {
    names.iter().map(|name| name.to_lowercase()).collect()
}

impl Context {
    pub fn new(store: Arc<Store>, config: &Config, token: Option<&str>) -> anyhow::Result<Self> {
        let tiles = Tiles::new(&config.tiles_url, store.dir().join("tiles"))?;
        Ok(Self {
            store,
            tiles,
            wake: Arc::default(),
            send: Arc::default(),
            images: Semaphore::new(1),
            activity: Activity::default(),
            access: Access::new(config, token)?,
            allowed_origins: lower(&config.allowed_origins),
            app_dir: config.app_dir.clone(),
            moved: config.moved,
            osm_url: config.osm_url.clone(),
        })
    }
}

impl Context {
    /// Whether an OpenStreetMap account is connected.
    fn is_connected(&self) -> bool {
        Osm::is_connected(self.osm_url.as_deref(), self.store.dir())
    }

    fn page(&self, object: ObjectId) -> Option<String> {
        Some(osm::page(self.osm_url.as_deref()?, object))
    }
}

pub type Shared = Arc<Context>;

pub fn router(context: Shared) -> Router {
    let app = context.app_dir.as_deref().map(download::routes);
    let api = if context.moved {
        // The phone keeps what it could not send, until its next version knows the new address.
        Router::new().fallback(|| async {
            Problem::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "moved",
                "the service has moved; update the app",
            )
        })
    } else {
        walks::routes()
            .merge(tickets::routes())
            .merge(map::routes())
    };
    Router::new()
        .route("/healthz", get(health))
        .merge(app.unwrap_or_default())
        .nest("/api/v1", api)
        .fallback(|| async { Problem::not_found("no such endpoint") })
        .method_not_allowed_fallback(|| async {
            Problem::new(
                StatusCode::METHOD_NOT_ALLOWED,
                "method_not_allowed",
                "this endpoint does not support that method",
            )
        })
        .layer(middleware::from_fn_with_state(context.clone(), guard))
        .layer(middleware::from_fn(log))
        .with_state(context)
}

/// Lets a request in, or answers it with a refusal.
async fn guard(State(context): State<Shared>, request: Request, next: Next) -> Response {
    if is_too_old(request.headers(), OLDEST_APP) {
        return Problem::new(
            StatusCode::UPGRADE_REQUIRED,
            "app_too_old",
            "this version of the app is too old; update it",
        )
        .into_response();
    }
    let access = match &context.access {
        Access::Devices { clients, hosts } => from_known_device(&request, clients, hosts),
        // The app is for everyone, and has nothing secret in it.
        Access::Token(_) if download::is_part(request.uri().path()) => Ok(()),
        Access::Token(token) => has_token(request.headers(), token),
    };
    if let Err(problem) = access.and_then(|()| from_known_origin(&context, request.headers())) {
        return problem.into_response();
    }
    // Others do not keep the service awake.
    let _running = context.activity.request();
    next.run(request).await
}

/// Whether an app says that it is older than this. Everything else says nothing.
fn is_too_old(headers: &HeaderMap, oldest: u32) -> bool {
    let version = text(headers, header::HeaderName::from_static("x-app-version"));
    let number = version.and_then(|version| version.rsplit('.').next()?.parse::<u32>().ok());
    number.is_some_and(|number| number < oldest)
}

fn has_token(headers: &HeaderMap, expected: &[u8; 32]) -> Result<(), Problem> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.as_bytes().strip_prefix(b"Bearer "));
    // Comparing the hashes takes a different time for each guess, but says nothing about the token.
    if token.is_some_and(|token| <[u8; 32]>::from(Sha256::digest(token)) == *expected) {
        return Ok(());
    }
    Err(Problem::new(
        StatusCode::UNAUTHORIZED,
        "token_needed",
        "this service needs its token",
    ))
}

/// Without a token, web pages on a listed device are the other risk: checking `Host` stops DNS
/// rebinding, and checking `Origin` stops cross-site requests.
fn from_known_device(
    request: &Request,
    clients: &[IpAddr],
    hosts: &[String],
) -> Result<(), Problem> {
    let known = |ip: IpAddr| ip.is_loopback() || clients.contains(&ip);
    let client = request.extensions().get::<ConnectInfo<SocketAddr>>();
    if !client.is_some_and(|info| known(info.0.ip().to_canonical()))
        || !forwarded_for(request.headers()).is_none_or(|all| all.into_iter().all(known))
    {
        return Err(Problem::new(
            StatusCode::FORBIDDEN,
            "client_not_allowed",
            "add this device's address to allowed_clients to use it",
        ));
    }
    let host = text(request.headers(), header::HOST).unwrap_or_default();
    if !hosts.iter().any(|h| h == without_port(&host)) {
        return Err(Problem::new(
            StatusCode::FORBIDDEN,
            "host_not_allowed",
            "add this host name to allowed_hosts to use it",
        ));
    }
    Ok(())
}

fn from_known_origin(context: &Context, headers: &HeaderMap) -> Result<(), Problem> {
    match text(headers, header::ORIGIN) {
        Some(origin) if !context.allowed_origins.contains(&origin) => Err(Problem::new(
            StatusCode::FORBIDDEN,
            "origin_not_allowed",
            "web pages from this origin may not use the API",
        )),
        _ => Ok(()),
    }
}

/// A header in lower case. One that is not text counts as empty.
fn text(headers: &HeaderMap, name: header::HeaderName) -> Option<String> {
    let value = headers.get(name)?;
    Some(value.to_str().unwrap_or_default().to_lowercase())
}

/// The devices for which a proxy on this machine, such as `tailscale serve`, made the request.
/// Without looking at them, everyone who reaches the proxy would count as this machine. Something
/// that is no address counts as an unknown device.
fn forwarded_for(headers: &HeaderMap) -> Option<Vec<IpAddr>> {
    let mut all = headers.get_all("x-forwarded-for").iter().peekable();
    all.peek()?;
    let unknown = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
    Some(
        all.flat_map(|value| value.to_str().unwrap_or_default().split(','))
            .map(|ip| {
                ip.trim()
                    .parse()
                    .map_or(unknown, |ip: IpAddr| ip.to_canonical())
            })
            .collect(),
    )
}

fn without_port(host: &str) -> &str {
    match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    }
}

async fn log(request: Request, next: Next) -> Response {
    let (method, path) = (request.method().clone(), request.uri().path().to_owned());
    let started = Instant::now();
    let response = next.run(request).await;
    tracing::info!(
        %method,
        path,
        status = response.status().as_u16(),
        ms = started.elapsed().as_millis(),
        "request"
    );
    response
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
    version: &'static str,
    jobs: QueueStatus,
    oldest_due_at: Option<String>,
    last_backup_at: Option<String>,
    free_disk_bytes: Option<u64>,
}

async fn health(State(context): State<Shared>) -> Result<Json<Health>, Problem> {
    let mut tx = context.store.read().await?;
    let jobs = jobs::status(&mut tx).await?;
    let disk = rustix::fs::statvfs(context.store.dir()).ok();
    Ok(Json(Health {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
        oldest_due_at: jobs.oldest_due_at.map(rfc3339),
        jobs,
        last_backup_at: backup::last_backup(context.store.dir()).map(rfc3339),
        free_disk_bytes: disk.map(|disk| disk.f_bavail * disk.f_frsize),
    }))
}

/// Formats Unix milliseconds for the API.
fn rfc3339(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_are_ignored_in_host_names() {
        assert_eq!(without_port("localhost:8700"), "localhost");
        assert_eq!(without_port("localhost"), "localhost");
        assert_eq!(without_port("[::1]:8700"), "[::1]");
        assert_eq!(without_port("[::1]"), "[::1]");
    }

    #[test]
    fn only_old_apps_are_too_old() {
        let with = |version: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(
                "x-app-version",
                version
                    .parse()
                    .unwrap_or(header::HeaderValue::from_static("")),
            );
            is_too_old(&headers, 50)
        };
        assert!(with("0.1.49") && with("0.1.9"));
        assert!(!with("0.1.50") && !with("0.1.123") && !with("?"));
        assert!(!is_too_old(&HeaderMap::new(), 50));
    }

    #[test]
    fn times_are_utc() {
        assert_eq!(rfc3339(1_798_131_600_000), "2026-12-24T17:00:00.000Z");
    }
}
