//! HTTP routes and JSON. No SQL here.

mod auth;
mod download;
mod edits;
mod error;
mod map;
mod phone;
mod site;
mod tickets;
mod walks;
mod work;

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
use pinhole_api::{GENERATION, GENERATION_HEADER, ObjectId};
use pinhole_core::edit::Servers;
use serde::Serialize;
use tokio::sync::Notify;

use crate::{
    accounts::Accounts,
    activity::Activity,
    budget::Budget,
    config::Config,
    gateway::Gateway,
    osm::{self, history::History},
    overpass::Overpass,
    relay::Relay,
    store::{
        Store, backup,
        jobs::{self, QueueStatus},
    },
    surroundings::Surroundings,
    tiles::Tiles,
};
use error::Problem;

pub struct Context {
    pub store: Arc<Store>,
    pub accounts: Arc<Accounts>,
    /// Tells the courier that something can be sent.
    pub send: Arc<Notify>,
    tiles: Arc<Tiles>,
    /// The requests of people who are signed in.
    pub activity: Arc<Activity>,
    /// Asks the AI for phones.
    pub relay: Relay,
    /// What is around the photos of a walk.
    pub surroundings: Surroundings,
    access: Access,
    allowed_origins: Vec<String>,
    app_dir: Option<PathBuf>,
    moved: bool,
    osm_url: Option<String>,
    /// Whom phones ask about the map.
    servers: Servers,
    /// Of the same site.
    history: Option<History>,
    budget: Budget,
}

/// Who may use the service.
enum Access {
    /// Only listed devices, which Tailscale addresses make reliable, and under known names.
    Devices {
        clients: Vec<IpAddr>,
        hosts: Vec<String>,
    },
    /// The internet. Only signing in counts.
    Public,
}

impl Access {
    fn new(config: &Config) -> Self {
        if config.public {
            return Self::Public;
        }
        let local = ["localhost", "127.0.0.1", "[::1]"].map(str::to_owned);
        Self::Devices {
            clients: config.allowed_clients.clone(),
            hosts: [&local[..], &lower(&config.allowed_hosts)].concat(),
        }
    }
}

fn lower(names: &[String]) -> Vec<String> {
    names.iter().map(|name| name.to_lowercase()).collect()
}

impl Context {
    /// Without an AI service.
    pub fn new(store: Arc<Store>, config: &Config) -> anyhow::Result<Self> {
        Self::with_gateway(store, config, None)
    }

    pub fn with_gateway(
        store: Arc<Store>,
        config: &Config,
        gateway: Option<Gateway>,
    ) -> anyhow::Result<Self> {
        let activity = Arc::<Activity>::default();
        let tiles = Tiles::new(&config.tiles_url, store.dir().join("tiles"))?;
        Ok(Self {
            accounts: Arc::new(Accounts::new(Arc::clone(&store), config)?),
            tiles: Arc::new(tiles),
            send: Arc::default(),
            relay: Relay::new(Arc::clone(&store), Arc::clone(&activity), gateway, config)?,
            surroundings: Surroundings::new(
                Arc::clone(&store),
                Overpass::new(&config.overpass_url)?,
            ),
            activity,
            access: Access::new(config),
            allowed_origins: lower(&config.allowed_origins),
            app_dir: config.app_dir.clone(),
            moved: config.moved,
            history: config.osm_url.as_deref().map(History::new).transpose()?,
            osm_url: config.osm_url.clone(),
            servers: Servers {
                overpass_url: config.overpass_url.clone(),
                tiles_url: config.tiles_url.clone(),
            },
            budget: config.budget()?,
            store,
        })
    }
}

impl Context {
    /// Someone's page on OpenStreetMap.
    fn profile(&self, name: &str) -> Option<String> {
        let site = self.osm_url.as_deref()?.trim_end_matches('/');
        Some(format!("{site}/user/{}", osm::login::encode(name)))
    }

    fn page(&self, object: ObjectId) -> Option<String> {
        Some(osm::page(self.osm_url.as_deref()?, object))
    }
}

pub type Shared = Arc<Context>;

pub fn router(context: Shared) -> Router {
    // The landing page leads to the app, so there is only one with the other.
    let app = context.app_dir.as_deref();
    let app = app.map(|folder| download::routes(folder).merge(site::routes()));
    let session = middleware::from_fn_with_state(context.clone(), auth::guard);
    let (api, sign_in) = if context.moved {
        // The phone keeps what it could not send, until its next version knows the new address.
        let moved = Router::new().fallback(|| async {
            Problem::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "moved",
                "the service has moved; update the app",
            )
        });
        (moved, Router::new())
    } else {
        let api = walks::routes()
            .merge(tickets::routes())
            .merge(map::routes())
            .merge(work::routes())
            .merge(edits::routes())
            .merge(auth::routes())
            .merge(phone::routes())
            .layer(session.clone())
            .merge(phone::public_routes());
        (api, auth::public_routes())
    };
    let health = match context.access {
        Access::Devices { .. } => get(health),
        Access::Public => get(health).layer(session),
    };
    Router::new()
        .route("/healthz", health)
        .merge(app.unwrap_or_default())
        .merge(sign_in)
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

/// Lets a request in, or answers it with a refusal. Signing in comes after that.
async fn guard(State(context): State<Shared>, request: Request, next: Next) -> Response {
    if is_too_old(request.headers(), GENERATION) {
        return Problem::new(
            StatusCode::UPGRADE_REQUIRED,
            "app_too_old",
            "this version of the app is too old; update it",
        )
        .into_response();
    }
    let access = match &context.access {
        Access::Devices { clients, hosts } => from_known_device(&request, clients, hosts),
        Access::Public => Ok(()),
    };
    if let Err(problem) = access.and_then(|()| from_known_origin(&context, request.headers())) {
        return problem.into_response();
    }
    next.run(request).await
}

/// Whether an app says that it is of an older generation. Everything else says nothing.
fn is_too_old(headers: &HeaderMap, oldest: u32) -> bool {
    let number = |name| {
        let value = text(headers, header::HeaderName::from_static(name))?;
        value.rsplit('.').next()?.parse::<u32>().ok()
    };
    // Before there were generations, apps only sent their version. From 0.1.50 on, they can sign in.
    let generation = number(GENERATION_HEADER)
        .or_else(|| number("x-app-version").map(|version| u32::from(version >= 50)));
    generation.is_some_and(|generation| generation < oldest)
}

/// Web pages on a listed device are the other risk: checking `Host` stops DNS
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
        version: crate::VERSION,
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
        let too_old = |sent: &[(&'static str, &'static str)], oldest| {
            let headers = sent.iter().map(|(name, value)| {
                let name = header::HeaderName::from_static(name);
                (name, header::HeaderValue::from_static(value))
            });
            is_too_old(&headers.collect(), oldest)
        };
        let version = |version| [("x-app-version", version)];
        assert!(too_old(&version("0.1.49"), 1) && too_old(&version("0.1.9"), 1));
        assert!(!too_old(&version("0.1.50"), 1) && !too_old(&version("?"), 1));
        assert!(too_old(&version("0.1.53"), 2));
        // The version no longer counts once there is a generation.
        let both = [("x-app-version", "0.1.99"), (GENERATION_HEADER, "2")];
        assert!(!too_old(&both, 2) && too_old(&both, 3));
        assert!(!too_old(&[], 2));
    }

    #[test]
    fn times_are_utc() {
        assert_eq!(rfc3339(1_798_131_600_000), "2026-12-24T17:00:00.000Z");
    }
}
