//! HTTP routes and JSON. No SQL here.

mod ai;
mod device;
mod download;
mod error;
mod site;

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
    routing::{any, get},
};
use pinhole_protocol::Servers;
use pinhole_protocol::{GENERATION, GENERATION_HEADER};
use serde::Serialize;

use crate::{
    activation::Activation,
    activity::Activity,
    budget::Budget,
    config::Config,
    gateway::Gateway,
    relay::Relay,
    store::{Store, backup},
};
use error::Problem;

pub struct Context {
    pub store: Arc<Store>,
    pub activation: Activation,
    /// The requests of phones that use Pinhole AI.
    pub activity: Arc<Activity>,
    /// Asks the AI for phones.
    pub relay: Relay,
    access: Access,
    allowed_origins: Vec<String>,
    app_dir: Option<PathBuf>,
    moved: bool,
    /// Whom phones ask about the map.
    servers: Servers,
    budget: Budget,
}

/// Who may use the service.
enum Access {
    /// Only listed devices, which Tailscale addresses make reliable, and under known names.
    Devices {
        clients: Vec<IpAddr>,
        hosts: Vec<String>,
    },
    /// The internet. Only a token counts.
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
        Ok(Self {
            activation: Activation::new(Arc::clone(&store), config)?,
            relay: Relay::new(Arc::clone(&store), Arc::clone(&activity), gateway, config)?,
            activity,
            access: Access::new(config),
            allowed_origins: lower(&config.allowed_origins),
            app_dir: config.app_dir.clone(),
            moved: config.moved,
            servers: Servers {
                overpass_url: config.overpass_url.clone(),
                tiles_url: config.tiles_url.clone(),
            },
            budget: config.budget()?,
            store,
        })
    }
}

pub type Shared = Arc<Context>;

pub fn router(context: Shared) -> Router {
    // The landing page leads to the app, so there is only one with the other.
    let app = context.app_dir.as_deref();
    let app = app.map(|folder| download::routes(folder).merge(site::routes()));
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
        let active = middleware::from_fn_with_state(context.clone(), device::guard);
        device::routes()
            .merge(ai::routes())
            .layer(active)
            .merge(device::public_routes())
            .merge(ai::public_routes())
            .merge(gone())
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

/// What the server did until phones kept and published everything themselves. Apps up to 0.2.156 still ask here if they
/// have something from before that. They cannot go on without the answer, and the next one can.
fn gone() -> Router<Shared> {
    ["/session", "/export", "/changesets", "/publish/{id}"]
        .into_iter()
        .fold(Router::new(), |router, path| {
            router.route(path, any(|| async { too_old() }))
        })
}

fn too_old() -> Problem {
    Problem::new(
        StatusCode::UPGRADE_REQUIRED,
        "app_too_old",
        "this version of the app is too old; update it",
    )
}

/// Lets a request in, or answers it with a refusal. The tokens of phones come after that.
async fn guard(State(context): State<Shared>, request: Request, next: Next) -> Response {
    if is_too_old(request.headers(), GENERATION) {
        return too_old().into_response();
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
    /// Only for known devices, because it is nobody else's business.
    #[serde(flatten)]
    disk: Option<Disk>,
}

#[derive(Serialize)]
struct Disk {
    last_backup_at: Option<String>,
    free_disk_bytes: Option<u64>,
}

async fn health(State(context): State<Shared>) -> Result<Json<Health>, Problem> {
    // Fails if the database does not answer.
    drop(context.store.read().await?);
    let disk = || {
        let disk = rustix::fs::statvfs(context.store.dir()).ok();
        Disk {
            last_backup_at: backup::last_backup(context.store.dir()).map(rfc3339),
            free_disk_bytes: disk.map(|disk| disk.f_bavail * disk.f_frsize),
        }
    };
    Ok(Json(Health {
        status: "ok",
        version: crate::VERSION,
        disk: matches!(context.access, Access::Devices { .. }).then(disk),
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
