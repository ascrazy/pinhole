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
use tokio::sync::{Notify, Semaphore};

use crate::{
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
    allowed_clients: Vec<IpAddr>,
    allowed_hosts: Vec<String>,
    allowed_origins: Vec<String>,
    app_dir: Option<PathBuf>,
    osm_url: Option<String>,
}

impl Context {
    pub fn new(store: Arc<Store>, config: &Config) -> anyhow::Result<Self> {
        let local = ["localhost", "127.0.0.1", "[::1]"].map(str::to_owned);
        let lower = |names: &[String]| names.iter().map(|n| n.to_lowercase()).collect::<Vec<_>>();
        let tiles = Tiles::new(&config.tiles_url, store.dir().join("tiles"))?;
        Ok(Self {
            store,
            tiles,
            wake: Arc::default(),
            send: Arc::default(),
            images: Semaphore::new(1),
            allowed_clients: config.allowed_clients.clone(),
            allowed_hosts: [&local[..], &lower(&config.allowed_hosts)].concat(),
            allowed_origins: lower(&config.allowed_origins),
            app_dir: config.app_dir.clone(),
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
    Router::new()
        .route("/healthz", get(health))
        .merge(app.unwrap_or_default())
        .nest(
            "/api/v1",
            walks::routes()
                .merge(tickets::routes())
                .merge(map::routes()),
        )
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

/// There is no login. Only listed devices may connect, which Tailscale addresses make reliable.
/// Web pages on those devices are the other risk: checking `Host` stops DNS rebinding, and
/// checking `Origin` stops cross-site requests.
async fn guard(State(context): State<Shared>, request: Request, next: Next) -> Response {
    let known = |ip: IpAddr| ip.is_loopback() || context.allowed_clients.contains(&ip);
    let client = request.extensions().get::<ConnectInfo<SocketAddr>>();
    if !client.is_some_and(|info| known(info.0.ip().to_canonical()))
        || !forwarded_for(request.headers()).is_none_or(|all| all.into_iter().all(known))
    {
        return Problem::new(
            StatusCode::FORBIDDEN,
            "client_not_allowed",
            "add this device's address to allowed_clients to use it",
        )
        .into_response();
    }
    let headers = request.headers();
    let text = |name| {
        headers
            .get(name)
            .map(|value: &header::HeaderValue| value.to_str().unwrap_or_default().to_lowercase())
    };
    let host = text(header::HOST).unwrap_or_default();
    if !context
        .allowed_hosts
        .iter()
        .any(|h| h == without_port(&host))
    {
        return Problem::new(
            StatusCode::FORBIDDEN,
            "host_not_allowed",
            "add this host name to allowed_hosts to use it",
        )
        .into_response();
    }
    if let Some(origin) = text(header::ORIGIN)
        && !context.allowed_origins.contains(&origin)
    {
        return Problem::new(
            StatusCode::FORBIDDEN,
            "origin_not_allowed",
            "web pages from this origin may not use the API",
        )
        .into_response();
    }
    next.run(request).await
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
    fn times_are_utc() {
        assert_eq!(rfc3339(1_798_131_600_000), "2026-12-24T17:00:00.000Z");
    }
}
