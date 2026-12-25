//! Walks and photos through the HTTP API.
#![allow(clippy::unwrap_used)]

mod common;

use std::{io::Cursor, net::SocketAddr, sync::Arc, time::Duration};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::ConnectInfo,
    http::{HeaderMap, Request, StatusCode},
};
use common::WALK;
use http_body_util::BodyExt;
use osm_companion::{
    activity::{self, Works},
    api::{self, Context},
    config::Config,
    shrink,
};
use osm_companion_api::{AddedPhoto, Problem, TicketState, WalkDetail, Walks};
use serde::de::DeserializeOwned;
use sqlx::AssertSqlSafe;
use tempfile::TempDir;
use tower::ServiceExt;

const SIGN: &[u8] = include_bytes!("data/sign-rotated-gps.jpg");
const LATER: &str = "0193f0c2-0000-7000-8000-000000000002";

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

/// A plain picture, different for each `shade`.
fn png(shade: u8) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    image::RgbImage::from_pixel(8, 6, image::Rgb([shade, 0, 0]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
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
        let context = Arc::new(Context::new(Arc::new(store), &config, None).unwrap());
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

    async fn call(&self, method: &str, path: &str, body: impl Into<Body>) -> Reply {
        self.send(request(method, &format!("/api/v1{path}"), body))
            .await
    }

    async fn walk(&self, id: &str) -> WalkDetail {
        self.call("GET", &format!("/walks/{id}"), "").await.json()
    }

    async fn add(&self, walk: &str, photo: impl Into<Body>) -> Reply {
        let path = format!("/walks/{walk}/photos?name=PXL_1.jpg");
        self.call("POST", &path, photo).await
    }
}

#[tokio::test]
async fn a_photo_added_to_a_walk_appears_in_it() {
    let api = Api::new().await;
    let empty: WalkDetail = api
        .call("PUT", &format!("/walks/{WALK}"), "{}")
        .await
        .json();
    assert_eq!((empty.walk.photo_count, empty.tickets.len()), (0, 0));

    let reply = api.add(WALK, SIGN).await;
    assert_eq!(reply.status, StatusCode::CREATED);
    let added: AddedPhoto = reply.json();
    assert_eq!((added.walk_id.as_str(), added.duplicate), (WALK, false));

    let detail = api.walk(WALK).await;
    let ticket = &detail.tickets[0];
    assert_eq!(
        (&ticket.id, ticket.state),
        (&added.ticket_id, TicketState::Working)
    );
    assert!(ticket.location.is_some());
    assert_eq!(ticket.photos[0].id, added.photo_id);
    assert_eq!(
        detail.walk.first_captured_local,
        ticket.photos[0].captured_local
    );

    let home: Walks = api.call("GET", "/walks", "").await.json();
    assert_eq!(home.walks, [detail.walk]);
    let cover = &home.walks[0].covers[0];
    assert_eq!(
        (&cover.id, &cover.sha256),
        (&added.photo_id, &ticket.photos[0].sha256)
    );

    // The photo now waits to be read.
    let mut tx = api.context.store.read().await.unwrap();
    let jobs: Vec<(String, String)> = sqlx::query_as("SELECT kind, status FROM jobs")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(jobs, [("read_photos".into(), "queued".into())]);
}

#[tokio::test]
async fn images_come_back_and_can_be_kept_by_the_phone() {
    let api = Api::new().await;
    api.call("PUT", &format!("/walks/{WALK}"), "{}").await;
    let id = api.add(WALK, SIGN).await.json::<AddedPhoto>().photo_id;
    let original = api.call("GET", &format!("/photos/{id}/original"), "").await;
    assert_eq!(original.body, SIGN);
    let small = api
        .call("GET", &format!("/photos/{id}/thumbnail"), "")
        .await;
    assert!(small.body.len() < SIGN.len());
    for reply in [&original, &small] {
        assert_eq!(reply.headers["content-type"], "image/jpeg");
        assert!(
            reply.headers["cache-control"]
                .to_str()
                .unwrap()
                .contains("immutable")
        );
    }

    let mut tx = api.context.store.write().await.unwrap();
    sqlx::raw_sql("DELETE FROM photo_blobs")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let gone = api
        .call("GET", &format!("/photos/{id}/thumbnail"), "")
        .await;
    assert_eq!(gone.problem(), (410, "photo_purged".into()));
}

#[tokio::test]
async fn repeating_a_request_after_a_lost_answer_changes_nothing() {
    let api = Api::new().await;
    let path = format!("/walks/{WALK}");
    api.call("PUT", &path, r#"{"title":" Old town "}"#).await;
    let again: WalkDetail = api.call("PUT", &path, "{}").await.json();
    assert_eq!(again.walk.title.as_deref(), Some("Old town"));

    let first: AddedPhoto = api.add(WALK, SIGN).await.json();
    let reply = api.add(WALK, SIGN).await;
    assert_eq!(reply.status, StatusCode::OK);
    let second: AddedPhoto = reply.json();
    assert_eq!(
        second,
        AddedPhoto {
            duplicate: true,
            ..first.clone()
        }
    );

    // In another walk, it still points to where the photo already is.
    api.call("PUT", &format!("/walks/{LATER}"), "{}").await;
    let elsewhere: AddedPhoto = api.add(LATER, SIGN).await.json();
    assert_eq!(
        (elsewhere.walk_id.as_str(), elsewhere.duplicate),
        (WALK, true)
    );
    assert!(api.walk(LATER).await.tickets.is_empty());
}

#[tokio::test]
async fn walks_are_newest_first_and_show_a_few_covers() {
    let api = Api::new().await;
    const EMPTY: &str = "0193f0c2-0000-7000-8000-000000000003";
    for id in [WALK, LATER, EMPTY] {
        api.call("PUT", &format!("/walks/{id}"), "{}").await;
    }
    // The sign was taken before today, so its walk belongs below the one without a time.
    api.add(LATER, SIGN).await;
    api.add(WALK, png(100)).await;
    let order = async || -> Vec<(String, u32, usize)> {
        let home: Walks = api.call("GET", "/walks", "").await.json();
        let row = |w: osm_companion_api::Walk| {
            assert_eq!(w.unread_count, w.photo_count);
            (w.id, w.photo_count, w.covers.len())
        };
        home.walks.into_iter().map(row).collect()
    };
    let expected = [(WALK.into(), 1, 1), (LATER.into(), 1, 1)];
    assert_eq!(
        order().await,
        expected,
        "and a walk without photos is left out"
    );
    for shade in 0..8 {
        api.add(LATER, png(shade)).await;
    }
    assert_eq!(order().await[1], (LATER.into(), 9, 6));
    // Photos without a time come after those with one.
    let detail = api.walk(LATER).await;
    assert!(detail.tickets[0].photos[0].captured_local.is_some());
    assert_eq!(detail.tickets.len(), 9);
}

#[tokio::test]
async fn deleting_a_ticket_deletes_its_photo() {
    let api = Api::new().await;
    api.call("PUT", &format!("/walks/{WALK}"), "{}").await;
    let added: AddedPhoto = api.add(WALK, SIGN).await.json();
    let path = |revision| format!("/tickets/{}?expected_revision={revision}", added.ticket_id);
    let stale = api.call("DELETE", &path(9), "").await;
    assert_eq!(stale.problem(), (409, "revision_conflict".into()));
    assert_eq!(
        api.call("DELETE", &path(1), "").await.status,
        StatusCode::NO_CONTENT
    );
    let image = format!("/photos/{}/original", added.photo_id);
    assert_eq!(
        api.call("GET", &image, "").await.problem(),
        (404, "not_found".into())
    );
    assert!(!api.add(WALK, SIGN).await.json::<AddedPhoto>().duplicate);
}

#[tokio::test]
async fn errors_have_stable_codes() {
    let api = Api::new().await;
    api.call("PUT", &format!("/walks/{WALK}"), "{}").await;
    let photos = format!("/walks/{WALK}/photos");
    let long = format!(r#"{{"title":"{}"}}"#, "a".repeat(101));
    for (method, path, body, status, code) in [
        ("GET", "/nope", vec![], 404, "not_found"),
        ("GET", "/walks/nope", vec![], 404, "not_found"),
        (
            "POST",
            "/walks/nope/photos",
            SIGN.to_vec(),
            404,
            "not_found",
        ),
        (
            "DELETE",
            "/tickets/nope?expected_revision=1",
            vec![],
            404,
            "not_found",
        ),
        ("DELETE", "/walks", vec![], 405, "method_not_allowed"),
        ("PUT", "/walks/nope", b"{}".to_vec(), 422, "invalid_value"),
        (
            "PUT",
            "/walks/0193F0C2-0000-7000-8000-000000000001",
            b"{}".to_vec(),
            422,
            "invalid_value",
        ),
        (
            "PUT",
            &format!("/walks/{LATER}"),
            long.into_bytes(),
            422,
            "invalid_value",
        ),
        (
            "PUT",
            &format!("/walks/{LATER}"),
            b"{\"name\":1}".to_vec(),
            400,
            "malformed_request",
        ),
        (
            "POST",
            &format!("{photos}?nam=x"),
            SIGN.to_vec(),
            400,
            "malformed_request",
        ),
        ("POST", &photos, b"text".to_vec(), 415, "unsupported_image"),
        ("POST", &photos, SIGN[..500].to_vec(), 422, "invalid_image"),
        (
            "POST",
            &photos,
            vec![0; 26 * 1024 * 1024],
            413,
            "photo_too_large",
        ),
    ] {
        let reply = api.call(method, path, body).await;
        assert_eq!(reply.problem(), (status, code.into()), "{method} {path}");
    }
    assert!(api.walk(WALK).await.tickets.is_empty());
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
        ("osm-companion-0.1.9.apk", "old"),
        ("osm-companion-0.1.10.apk", "the new app"),
        ("osm-companion-0.1.11.apk.partial", ""),
        ("notes.txt", ""),
    ] {
        std::fs::write(folder.path().join(file), content).unwrap();
    }
    let (_dir, store) = common::store().await;
    let config = Config {
        app_dir: Some(folder.path().to_owned()),
        ..Config::default()
    };
    let router = api::router(Arc::new(
        Context::new(Arc::new(store), &config, None).unwrap(),
    ));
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
    assert!(page.contains("href=\"/app/files/osm-companion-0.1.10.apk\""));
    assert!(page.contains("obtainium://add/https://localhost:8700/app/"));
    assert!(page.contains("src=\"/app/logo.svg\""));
    let (parts, body) = get("/app/logo.svg", None).await;
    assert_eq!(parts.headers["content-type"], "image/svg+xml");
    assert!(body.starts_with(b"<svg"));
    let (parts, body) = get("/app/files/osm-companion-0.1.10.apk", None).await;
    assert_eq!(&body[..], b"the new app");
    assert_eq!(
        parts.headers["content-type"],
        "application/vnd.android.package-archive"
    );
    // Updaters read only the part with the version.
    let (parts, body) = get("/app/files/osm-companion-0.1.10.apk", Some("bytes=4-6")).await;
    assert_eq!((parts.status.as_u16(), &body[..]), (206, &b"new"[..]));
    let (parts, _) = get("/app/files/../../data/osm-companion.db", None).await;
    assert_eq!(parts.status, 404);
}

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

#[tokio::test]
async fn a_public_service_wants_its_token_for_everything() {
    let (dir, store) = common::store().await;
    let store = Arc::new(store);
    let config = Config {
        public: true,
        app_dir: Some(dir.path().to_owned()),
        // These say nothing about who comes from the internet.
        allowed_clients: vec!["100.64.0.2".parse().unwrap()],
        ..Config::default()
    };
    // Better no service than one that is open to everyone.
    for token in [None, Some(""), Some("too short")] {
        assert!(Context::new(store.clone(), &config, token).is_err());
    }
    let router = api::router(Arc::new(Context::new(store, &config, Some(TOKEN)).unwrap()));
    let status = async |path: &str, authorization: Option<String>| {
        let mut request = request("GET", path, "");
        let headers = request.headers_mut();
        headers.insert("host", "pinhole.example".parse().unwrap());
        if let Some(value) = authorization {
            headers.insert("authorization", value.parse().unwrap());
        }
        router.clone().oneshot(request).await.unwrap().status()
    };
    std::fs::write(dir.path().join("osm-companion-0.1.50.apk"), "the app").unwrap();
    for path in [
        "/app/",
        "/app/logo.svg",
        "/app/files/osm-companion-0.1.50.apk",
    ] {
        assert_eq!(status(path, None).await, 200, "{path} is for everyone");
    }
    for path in [
        "/api/v1/walks",
        "/healthz",
        "/nothing",
        "/apps",
        "//app/../healthz",
    ] {
        for wrong in [
            None,
            Some(TOKEN.to_owned()),
            Some("Bearer ".to_owned()),
            Some(format!("Basic {TOKEN}")),
            Some(format!("Bearer {TOKEN}0")),
            Some(format!("Bearer {}", TOKEN.to_uppercase())),
        ] {
            let text = format!("{path} {wrong:?}");
            assert_eq!(status(path, wrong).await, 401, "{text}");
        }
    }
    let right = Some(format!("Bearer {TOKEN}"));
    assert_eq!(status("/api/v1/walks", right.clone()).await, 200);
    assert_eq!(status("/nothing", right).await, 404);
}

#[tokio::test]
async fn an_unused_service_stops_only_after_its_work() {
    const AFTER: Duration = Duration::from_millis(40);
    let api = Api::new().await;
    let stops = async |reads: bool| {
        let works = Works { reads, site: None };
        let unused = activity::unused(&api.context.activity, &api.context.store, &works, AFTER);
        tokio::time::timeout(AFTER * 10, unused).await.is_ok()
    };
    assert!(stops(true).await);
    let running = api.context.activity.request();
    assert!(!stops(true).await, "a request is still running");
    drop(running);
    assert!(stops(true).await);

    api.call("PUT", &format!("/walks/{WALK}"), "{}").await;
    api.add(WALK, SIGN).await;
    assert!(!stops(true).await, "a photo waits to be read");
    assert!(stops(false).await, "nobody will read it");
}

#[tokio::test]
async fn originals_are_replaced_once_everything_on_them_is_on_the_map() {
    let api = Api::new().await;
    api.call("PUT", &format!("/walks/{WALK}"), "{}").await;
    let added = api.add(WALK, SIGN).await.json::<AddedPhoto>();
    let other = api.add(WALK, png(1)).await.json::<AddedPhoto>();
    let run = async |sql: String| {
        let mut tx = api.context.store.write().await.unwrap();
        sqlx::query(AssertSqlSafe(sql))
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    };
    let sent = async |ticket: &str| {
        run(format!(
            "UPDATE tickets SET state = 'sent', place_answer = 'same', place_answered_by = 'user',
                 target_type = 'node', target_id = 1 WHERE id = '{ticket}'"
        ))
        .await;
    };
    // A second business on the first photo.
    run(format!(
        "INSERT INTO ticket_photos VALUES ('{}', '{}', 1)",
        other.ticket_id, added.photo_id
    ))
    .await;
    let image = async |size: &str| {
        let path = format!("/photos/{}/{size}", added.photo_id);
        api.call("GET", &path, "").await
    };
    let shown = image("large").await.body;
    sent(&added.ticket_id).await;
    assert_eq!(shrink::all(&api.context.store).await.unwrap(), 0);
    assert_eq!(image("original").await.body, SIGN);

    sent(&other.ticket_id).await;
    assert_eq!(shrink::all(&api.context.store).await.unwrap(), 2);
    assert_eq!(shrink::all(&api.context.store).await.unwrap(), 0);
    let copy = image("original").await;
    assert_eq!(copy.headers["content-type"], "image/jpeg");
    assert!(copy.body == shown && image("large").await.body == shown);
    assert!(SIGN.windows(4).any(|part| part == b"Exif"));
    assert!(!shown.windows(4).any(|part| part == b"Exif"));

    // The photo is still known, by the hash of its original.
    let again = api.add(WALK, SIGN).await;
    assert_eq!(again.status, StatusCode::OK);
    assert_eq!(again.json::<AddedPhoto>().photo_id, added.photo_id);
}

#[tokio::test]
async fn a_service_that_moved_only_offers_the_app() {
    let (dir, store) = common::store().await;
    let config = Config {
        moved: true,
        app_dir: Some(dir.path().to_owned()),
        ..Config::default()
    };
    let context = Context::new(Arc::new(store), &config, None).unwrap();
    let router = api::router(Arc::new(context));
    for (method, path, expected) in [
        ("GET", "/app/", 200),
        ("GET", "/api/v1/walks", 503),
        ("PUT", &format!("/api/v1/walks/{WALK}"), 503),
        ("POST", &format!("/api/v1/walks/{WALK}/photos"), 503),
    ] {
        let response = router.clone().oneshot(request(method, path, "{}")).await;
        assert_eq!(response.unwrap().status(), expected, "{method} {path}");
    }
}
