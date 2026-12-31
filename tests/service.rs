//! Who and what is served, and when the service stops.
#![allow(clippy::unwrap_used)]

mod common;

use std::{collections::HashSet, net::SocketAddr, sync::Arc, time::Duration};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::ConnectInfo,
    http::{HeaderMap, Request, StatusCode},
};
use http_body_util::BodyExt;
use pinhole::{
    activity,
    api::{self, Context},
    config::Config,
    export, forget,
    store::{backup, photos},
};
use pinhole_api::Problem;
use serde::de::DeserializeOwned;
use tempfile::TempDir;
use tower::ServiceExt;

struct Api {
    _dir: TempDir,
    context: Arc<Context>,
    router: Router,
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Bytes,
}

impl Reply {
    fn json<T: DeserializeOwned>(&self) -> T {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|error| panic!("{error}: {} {:?}", self.status, self.body))
    }

    /// The status and code of an error.
    fn problem(&self) -> (u16, String) {
        assert_eq!(self.headers["content-type"], "application/problem+json");
        (self.status.as_u16(), self.json::<Problem>().code)
    }
}

fn request(method: &str, path: &str, body: impl Into<Body>) -> Request<Body> {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "localhost:8700")
        .header("authorization", common::BEARER)
        .header("content-type", "application/json")
        .body(body.into())
        .unwrap();
    from(&mut request, "127.0.0.1");
    request
}

fn from(request: &mut Request<Body>, address: &str) {
    let address: SocketAddr = SocketAddr::new(address.parse().unwrap(), 50000);
    request.extensions_mut().insert(ConnectInfo(address));
}

impl Api {
    async fn new() -> Self {
        let (dir, store) = common::store().await;
        let config = Config {
            allowed_clients: vec!["100.64.0.2".parse().unwrap()],
            allowed_hosts: vec!["My-Server.example".into()],
            allowed_origins: vec!["https://app.example".into()],
            ..Config::default()
        };
        let context = Arc::new(Context::new(Arc::new(store), &config).unwrap());
        Self {
            _dir: dir,
            router: api::router(context.clone()),
            context,
        }
    }

    async fn send(&self, request: Request<Body>) -> Reply {
        let response = self.router.clone().oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        Reply {
            status: parts.status,
            headers: parts.headers,
            body: body.collect().await.unwrap().to_bytes(),
        }
    }
}

#[tokio::test]
async fn only_known_devices_hosts_and_origins_are_served() {
    let api = Api::new().await;
    for (address, host, origin, expected) in [
        ("127.0.0.1", "localhost:8700", None, None),
        ("::1", "[::1]:8700", None, None),
        (
            "100.64.0.2",
            "my-server.example",
            Some("https://app.example"),
            None,
        ),
        ("::ffff:100.64.0.2", "my-server.example", None, None),
        ("100.64.0.3", "localhost", None, Some("client_not_allowed")),
        ("192.168.1.9", "localhost", None, Some("client_not_allowed")),
        ("127.0.0.1", "evil.example", None, Some("host_not_allowed")),
        (
            "127.0.0.1",
            "localhost.evil.example",
            None,
            Some("host_not_allowed"),
        ),
        (
            "127.0.0.1",
            "localhost",
            Some("https://evil.example"),
            Some("origin_not_allowed"),
        ),
        (
            "127.0.0.1",
            "localhost",
            Some("null"),
            Some("origin_not_allowed"),
        ),
    ] {
        let mut request = request("GET", "/healthz", "");
        from(&mut request, address);
        request.headers_mut().insert("host", host.parse().unwrap());
        if let Some(origin) = origin {
            request
                .headers_mut()
                .insert("origin", origin.parse().unwrap());
        }
        let reply = api.send(request).await;
        match expected {
            None => assert!(reply.status.is_success(), "{address} {host} {origin:?}"),
            Some(code) => assert_eq!(reply.problem(), (403, code.into()), "{address} {host}"),
        }
    }
    let mut unknown = request("GET", "/healthz", "");
    unknown.extensions_mut().clear();
    assert_eq!(api.send(unknown).await.problem().1, "client_not_allowed");
}

#[tokio::test]
async fn behind_a_proxy_the_original_device_counts() {
    let api = Api::new().await;
    for (address, forwarded, allowed) in [
        ("127.0.0.1", &["100.64.0.2"][..], true),
        ("127.0.0.1", &["100.64.0.3"], false),
        ("127.0.0.1", &["100.64.0.2, 100.64.0.3"], false),
        ("127.0.0.1", &["100.64.0.2", "100.64.0.3"], false),
        ("127.0.0.1", &["someone"], false),
        ("127.0.0.1", &[""], false),
        // An unknown device cannot pretend to be a proxy.
        ("100.64.0.3", &["100.64.0.2"], false),
        ("100.64.0.3", &["127.0.0.1"], false),
    ] {
        let mut request = request("GET", "/healthz", "");
        from(&mut request, address);
        for value in forwarded {
            request
                .headers_mut()
                .append("x-forwarded-for", value.parse().unwrap());
        }
        let reply = api.send(request).await;
        assert_eq!(
            reply.status.is_success(),
            allowed,
            "{address} {forwarded:?}"
        );
    }
}

#[tokio::test]
async fn the_newest_app_is_offered() {
    let folder = tempfile::tempdir().unwrap();
    for (file, content) in [
        ("pinhole-0.1.9.apk", "old"),
        ("pinhole-0.1.10.apk", "the new app"),
        ("pinhole-0.1.11.apk.partial", ""),
        ("notes.txt", ""),
    ] {
        std::fs::write(folder.path().join(file), content).unwrap();
    }
    let (_dir, store) = common::store().await;
    let config = Config {
        app_dir: Some(folder.path().to_owned()),
        ..Config::default()
    };
    let router = api::router(Arc::new(Context::new(Arc::new(store), &config).unwrap()));
    let get = async |path: &str, range: Option<&str>| {
        let mut request = request("GET", path, "");
        if let Some(range) = range {
            request
                .headers_mut()
                .insert("range", range.parse().unwrap());
        }
        let response = router.clone().oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        (parts, body.collect().await.unwrap().to_bytes())
    };
    let (_, page) = get("/app/", None).await;
    let page = String::from_utf8(page.to_vec()).unwrap();
    assert_eq!(page.matches(".apk").count(), 1, "{page}");
    assert!(page.contains("href=\"/app/files/pinhole-0.1.10.apk\""));
    assert!(page.contains("obtainium://add/https://localhost:8700/app/"));
    assert!(page.contains("src=\"/app/logo.svg\""));
    assert!(!page.contains("{{"), "{page}");
    let (parts, body) = get("/app/logo.svg", None).await;
    assert_eq!(parts.headers["content-type"], "image/svg+xml");
    assert!(body.starts_with(b"<svg"));
    let (parts, body) = get("/app/files/pinhole-0.1.10.apk", None).await;
    assert_eq!(&body[..], b"the new app");
    assert_eq!(
        parts.headers["content-type"],
        "application/vnd.android.package-archive"
    );
    // Updaters read only the part with the version.
    let (parts, body) = get("/app/files/pinhole-0.1.10.apk", Some("bytes=4-6")).await;
    assert_eq!((parts.status.as_u16(), &body[..]), (206, &b"new"[..]));
    let (parts, _) = get("/app/files/../../data/pinhole.db", None).await;
    assert_eq!(parts.status, 404);
}

#[tokio::test]
async fn the_landing_page_has_all_that_it_loads() {
    let (dir, store) = common::store().await;
    let config = Config {
        app_dir: Some(dir.path().to_owned()),
        ..Config::default()
    };
    let router = api::router(Arc::new(Context::new(Arc::new(store), &config).unwrap()));
    let get = async |path: &str| {
        let response = router.clone().oneshot(request("GET", path, "")).await;
        let (parts, body) = response.unwrap().into_parts();
        assert_eq!(parts.status, 200, "{path}");
        let kind = parts.headers["content-type"].to_str().unwrap().to_owned();
        (kind, body.collect().await.unwrap().to_bytes())
    };
    let (kind, page) = get("/").await;
    assert_eq!(kind, "text/html; charset=utf-8");
    let page = String::from_utf8(page.to_vec()).unwrap();
    assert!(page.contains("href=\"/app/\""), "it leads to the app");
    let files: HashSet<_> = page
        .split(['"', '(', ')'])
        .filter(|part| part.starts_with('/') && !part.starts_with("/>"))
        .collect();
    assert!(files.len() > 5, "{files:?}");
    for file in files {
        let (kind, content) = get(file).await;
        let expected = match file.rsplit_once('.') {
            Some((_, "webp")) => "image/webp",
            Some((_, "woff2")) => "font/woff2",
            Some((_, "svg")) => "image/svg+xml",
            _ => "text/html; charset=utf-8",
        };
        assert_eq!(kind, expected, "{file}");
        assert!(!content.is_empty(), "{file}");
    }
}

#[tokio::test]
async fn a_public_service_wants_a_session_for_all_but_the_app() {
    let (dir, store) = common::store().await;
    let config = Config {
        public: true,
        app_dir: Some(dir.path().to_owned()),
        // These say nothing about who comes from the internet.
        allowed_clients: vec!["100.64.0.2".parse().unwrap()],
        ..Config::default()
    };
    let context = Arc::new(Context::new(Arc::new(store), &config).unwrap());
    let router = api::router(Arc::clone(&context));
    let status = async |path: &str, bearer: Option<&str>| {
        let mut request = request("GET", path, "");
        from(&mut request, "203.0.113.5");
        let headers = request.headers_mut();
        headers.insert("host", "pinhole.example".parse().unwrap());
        headers.remove("authorization");
        if let Some(value) = bearer {
            headers.insert("authorization", value.parse().unwrap());
        }
        router.clone().oneshot(request).await.unwrap().status()
    };
    std::fs::write(dir.path().join("pinhole-0.1.50.apk"), "the app").unwrap();
    for path in [
        "/",
        "/app/",
        "/app/logo.svg",
        "/app/files/pinhole-0.1.50.apk",
    ] {
        assert_eq!(status(path, None).await, 200, "{path} is for everyone");
    }
    for path in ["/api/v1/export", "/api/v1/changesets", "/healthz"] {
        for wrong in [None, Some("my-session"), Some("Bearer "), Some("Bearer x")] {
            assert_eq!(status(path, wrong).await, 401, "{path} {wrong:?}");
        }
        assert_eq!(status(path, Some(common::BEARER)).await, 200, "{path}");
    }
    assert_eq!(status("/nothing", None).await, 404);
}

#[tokio::test]
async fn an_unused_service_stops_only_after_its_work() {
    const AFTER: Duration = Duration::from_millis(40);
    let api = Api::new().await;
    let stops = async || {
        let unused = activity::unused(&api.context.activity, &api.context.store, true, AFTER);
        tokio::time::timeout(AFTER * 10, unused).await.is_ok()
    };
    assert!(stops().await);
    let running = api.context.activity.request();
    assert!(!stops().await, "a request is still running");
    drop(running);
    let asking = Arc::clone(&api.context.activity).keep_awake();
    assert!(!stops().await, "the AI was asked, and nobody waits for it");
    drop(asking);
    // Phones do the work, so what was left of it before changes nothing. The place on its way waits until the
    // mapper has signed in again.
    common::before(&api.context.store, common::ME).await;
    assert!(stops().await);
}

#[tokio::test]
async fn uploaded_pictures_are_deleted_and_nothing_else() {
    let (_dir, store) = common::store().await;
    common::before(&store, common::ME).await;
    common::upload_all(&store, &[7; 500_000]).await;
    let export = async || export::of_user(&store, common::ME, None).await.unwrap();
    let before = export().await;
    let count = async || {
        let mut tx = store.read().await.unwrap();
        photos::pictures(&mut tx).await.unwrap()
    };
    let all = count().await;
    assert_eq!(
        (all.photos, all.mappers, all.unread, all.to_check),
        (6, 1, 1, 2)
    );
    let size = async || {
        let sql = "SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()";
        let mut tx = store.read().await.unwrap();
        sqlx::query_scalar::<_, i64>(sql)
            .fetch_one(&mut *tx)
            .await
            .unwrap()
    };
    assert!(size().await > 6_000_000);

    assert_eq!(forget::all(&store).await.unwrap(), 6);
    assert_eq!((count().await.photos, count().await.bytes), (0, 0));
    assert!(size().await < 1_000_000, "the disk has the space back");
    // Everything else about them stays, and a second start finds nothing to do.
    assert_eq!(export().await, before);
    assert_eq!(forget::all(&store).await.unwrap(), 0);
}

#[test]
fn old_copies_from_before_an_update_are_deleted() {
    let folder = tempfile::tempdir().unwrap();
    let day = Duration::from_secs(24 * 60 * 60);
    for (name, days) in [
        ("before-update-of-schema-7-old.db", 15),
        ("before-update-of-schema-8-new.db", 13),
        ("other.db", 99),
    ] {
        let file = std::fs::File::create(folder.path().join(name)).unwrap();
        file.set_modified(std::time::SystemTime::now() - day * days)
            .unwrap();
    }
    assert_eq!(backup::remove_older(folder.path(), 14 * day).unwrap(), 1);
    assert!(
        !folder
            .path()
            .join("before-update-of-schema-7-old.db")
            .exists()
    );
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 2);
    assert_eq!(
        backup::remove_older(&folder.path().join("none"), day).unwrap(),
        0
    );
}

#[tokio::test]
async fn a_service_that_moved_only_offers_the_app() {
    let (dir, store) = common::store().await;
    let config = Config {
        moved: true,
        app_dir: Some(dir.path().to_owned()),
        ..Config::default()
    };
    let context = Context::new(Arc::new(store), &config).unwrap();
    let router = api::router(Arc::new(context));
    for (method, path, expected) in [
        ("GET", "/app/", 200),
        ("GET", "/api/v1/export", 503),
        ("GET", "/api/v1/servers", 503),
        ("PUT", &format!("/api/v1/publish/{}", common::WALK), 503),
    ] {
        let response = router.clone().oneshot(request(method, path, "{}")).await;
        assert_eq!(response.unwrap().status(), expected, "{method} {path}");
    }
}
