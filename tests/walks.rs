//! Walks and photos through the HTTP API.
#![allow(clippy::unwrap_used)]

mod common;

use std::{collections::HashSet, net::SocketAddr, sync::Arc, time::Duration};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::ConnectInfo,
    http::{HeaderMap, Request, StatusCode},
};
use common::WALK;
use http_body_util::BodyExt;
use pinhole::{
    activity,
    api::{self, Context},
    app,
    config::Config,
    shrink,
    store::photos,
};
use pinhole_api::{AddedPhoto, Problem, TicketState, WalkDetail, Walks};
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

/// A plain picture, different for each `shade`.
fn png(shade: u8) -> Vec<u8> {
    let picture = image::RgbImage::from_pixel(8, 6, image::Rgb([shade, 0, 0]));
    common::png(&picture.into())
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

    async fn call(&self, method: &str, path: &str, body: impl Into<Body>) -> Reply {
        self.send(request(method, &format!("/api/v1{path}"), body))
            .await
    }

    async fn walk(&self, id: &str) -> WalkDetail {
        self.call("GET", &format!("/walks/{id}"), "").await.json()
    }

    async fn add(&self, walk: &str, photo: &[u8]) -> Reply {
        let path = format!("/walks/{walk}/photos");
        self.call("POST", &path, common::described(photo)).await
    }

    /// The same as older versions of the app did it, with the picture.
    async fn upload(&self, walk: &str, photo: &[u8]) -> AddedPhoto {
        let added: AddedPhoto = self.add(walk, photo).await.json();
        common::upload(&self.context.store, &added.photo_id, photo).await;
        added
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
    let size = (ticket.photos[0].width, ticket.photos[0].height);
    assert_eq!(size, (1600, 1200), "upright");
    // Only the phone has the picture.
    assert!(!ticket.photos[0].on_server);
    for copy in ["thumbnail", "large", "original", "for-reading"] {
        let path = format!("/photos/{}/{copy}", added.photo_id);
        let none = api.call("GET", &path, "").await;
        assert_eq!(none.problem(), (410, "photo_purged".into()), "{copy}");
    }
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
async fn pictures_from_before_are_still_there() {
    let api = Api::new().await;
    api.call("PUT", &format!("/walks/{WALK}"), "{}").await;
    let id = api.upload(WALK, SIGN).await.photo_id;
    assert!(api.walk(WALK).await.tickets[0].photos[0].on_server);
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
    api.add(WALK, &png(100)).await;
    let order = async || -> Vec<(String, u32, usize)> {
        let home: Walks = api.call("GET", "/walks", "").await.json();
        let row = |w: pinhole_api::Walk| {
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
        api.add(LATER, &png(shade)).await;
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
    let photo = |change: fn(&mut serde_json::Value)| {
        let mut photo = serde_json::from_str(&common::described(SIGN)).unwrap();
        change(&mut photo);
        photo.to_string().into_bytes()
    };
    let long = format!(r#"{{"title":"{}"}}"#, "a".repeat(101));
    for (method, path, body, status, code) in [
        ("GET", "/nope", vec![], 404, "not_found"),
        ("GET", "/walks/nope", vec![], 404, "not_found"),
        (
            "POST",
            "/walks/nope/photos",
            photo(|_| {}),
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
        ("POST", &photos, SIGN.to_vec(), 400, "malformed_request"),
        (
            "POST",
            &photos,
            photo(|p| p["name"] = 1.into()),
            400,
            "malformed_request",
        ),
        (
            "POST",
            &photos,
            photo(|p| p["mime_type"] = "image/gif".into()),
            400,
            "malformed_request",
        ),
        (
            "POST",
            &photos,
            photo(|p| p["sha256"] = "A".repeat(64).into()),
            422,
            "invalid_value",
        ),
        (
            "POST",
            &photos,
            photo(|p| p["width"] = 0.into()),
            422,
            "invalid_value",
        ),
        (
            "POST",
            &photos,
            photo(|p| p["location"]["lat"] = 91.into()),
            422,
            "invalid_value",
        ),
        (
            "POST",
            &photos,
            photo(|p| p["captured_local"] = "2026-1-2T3:4:5".into()),
            422,
            "invalid_value",
        ),
        (
            "POST",
            &photos,
            photo(|p| p["captured_offset"] = "noon".into()),
            422,
            "invalid_value",
        ),
    ] {
        let reply = api.call(method, path, body).await;
        assert_eq!(reply.problem(), (status, code.into()), "{method} {path}");
    }
    assert!(api.walk(WALK).await.tickets.is_empty());
}

/// A PNG that says it has this size, with 16 bits for each of red, green, blue and transparency.
fn deep_png(width: u32, height: u32) -> Vec<u8> {
    let mut png = common::png(&image::DynamicImage::new_rgba16(600, 400));
    png[16..20].copy_from_slice(&width.to_be_bytes());
    png[20..24].copy_from_slice(&height.to_be_bytes());
    let crc = png[12..29].iter().fold(u32::MAX, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xedb8_8320 * (crc & 1))
        })
    });
    png[29..33].copy_from_slice(&(!crc).to_be_bytes());
    png
}

#[tokio::test]
async fn a_stored_photo_that_is_too_large_now_can_still_be_seen() {
    let api = Api::new().await;
    let picture = deep_png(8000, 6000);
    app::put_walk(&api.context.store, common::ME, WALK, None, 1)
        .await
        .unwrap();
    let photo = common::photo(1, common::PLACE);
    let added = app::add_photo(&api.context.store, WALK, &photo, 1)
        .await
        .unwrap();
    common::upload(&api.context.store, &added.photo_id, &picture).await;
    let path = |copy: &str| format!("/photos/{}/{copy}", added.photo_id);
    let shown = api.call("GET", &path("large"), "").await;
    assert_eq!(shown.status, StatusCode::OK);
    let small = api.call("GET", &path("thumbnail"), "").await;
    assert_eq!(shown.body, small.body);

    let mut tx = api.context.store.write().await.unwrap();
    sqlx::query(
        "UPDATE tickets SET state = 'sent', place_answer = 'same', place_answered_by = 'user',
             target_type = 'node', target_id = 1",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let mut kept = HashSet::new();
    let shrunk = shrink::all(&api.context.store, &mut kept).await.unwrap();
    assert_eq!((shrunk, kept.contains(&added.photo_id)), (0, true));
    let original = api.call("GET", &path("original"), "").await;
    assert_eq!(original.body, picture);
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
    for path in ["/api/v1/walks", "/api/v1/account", "/healthz"] {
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
    // Phones read photos, so one that waits changes nothing here.
    api.call("PUT", &format!("/walks/{WALK}"), "{}").await;
    api.add(WALK, SIGN).await;
    assert!(stops().await);
}

#[tokio::test]
async fn originals_are_replaced_once_everything_on_them_is_on_the_map() {
    let api = Api::new().await;
    api.call("PUT", &format!("/walks/{WALK}"), "{}").await;
    let added = api.upload(WALK, SIGN).await;
    let other = api.upload(WALK, &png(1)).await;
    // Of this one, the server has nothing that it could make smaller.
    let phones = api.add(WALK, &png(2)).await.json::<AddedPhoto>();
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
        "INSERT INTO ticket_photos VALUES ('{}', '{}', 1, NULL)",
        other.ticket_id, added.photo_id
    ))
    .await;
    let image = async |size: &str| {
        let path = format!("/photos/{}/{size}", added.photo_id);
        api.call("GET", &path, "").await
    };
    let shown = image("large").await.body;
    let count = async || {
        let mut tx = api.context.store.read().await.unwrap();
        photos::pictures(&mut tx).await.unwrap()
    };
    let all = count().await;
    assert_eq!((all.photos, all.mappers), (2, 1));
    assert_eq!((all.unread, all.to_check), (2, 0));
    assert!(all.bytes as usize > SIGN.len());
    sent(&added.ticket_id).await;
    assert_eq!(
        shrink::all(&api.context.store, &mut HashSet::new())
            .await
            .unwrap(),
        0
    );
    assert_eq!(image("original").await.body, SIGN);

    sent(&other.ticket_id).await;
    sent(&phones.ticket_id).await;
    assert_eq!(
        shrink::all(&api.context.store, &mut HashSet::new())
            .await
            .unwrap(),
        2
    );
    assert_eq!(
        shrink::all(&api.context.store, &mut HashSet::new())
            .await
            .unwrap(),
        0
    );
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
    let context = Context::new(Arc::new(store), &config).unwrap();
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
