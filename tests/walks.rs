//! Walks and photos through the HTTP API.
#![allow(clippy::unwrap_used)]

mod common;

use std::{collections::HashSet, io::Cursor, net::SocketAddr, sync::Arc, time::Duration};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::ConnectInfo,
    http::{HeaderMap, Request, StatusCode},
};
use common::{WALK, jpeg_of_size};
use http_body_util::BodyExt;
use pinhole::{
    activity::{self, Works},
    api::{self, Context},
    app,
    config::Config,
    shrink,
};
use pinhole_api::{AddedPhoto, Problem, TicketState, WalkDetail, Walks};
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use sqlx::AssertSqlSafe;
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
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

/// Installed apps from before that rule still send them. They drop a photo that is refused with 422, and
/// say why. Everything else, they would send again and again.
#[tokio::test]
async fn a_photo_without_a_location_is_refused() {
    let api = Api::new().await;
    api.call("PUT", &format!("/walks/{WALK}"), "{}").await;
    let mut plain = Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(8, 6)
        .write_to(&mut plain, image::ImageFormat::Png)
        .unwrap();
    let plain = plain.into_inner();
    let reply = api.add(WALK, plain.clone()).await;
    assert_eq!(reply.problem(), (422, "no_location".into()));
    assert!(reply.json::<Problem>().detail.contains("camera app"));
    // Nothing waits to be read, and nothing is kept.
    let count = async |table: &str| -> i64 {
        let mut tx = api.context.store.read().await.unwrap();
        sqlx::query_scalar(AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
            .fetch_one(&mut *tx)
            .await
            .unwrap()
    };
    for table in ["photos", "tickets", "jobs"] {
        assert_eq!(count(table).await, 0, "{table}");
    }

    // One that the mapper placed on the map when that was possible is still known.
    let mut known = common::photo(1, Some(common::PLACE));
    known.sha256 = Sha256::digest(&plain)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    app::add_photo(&api.context.store, WALK, &known, 1)
        .await
        .unwrap();
    assert!(api.add(WALK, plain).await.json::<AddedPhoto>().duplicate);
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

/// A real connection to the service, on which the head of an upload was sent.
async fn upload(api: &Api, length: &str) -> TcpStream {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let service = api
        .router
        .clone()
        .into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    let mut connection = TcpStream::connect(address).await.unwrap();
    let head = format!(
        "POST /api/v1/walks/{WALK}/photos HTTP/1.1\r\nhost: localhost\r\nauthorization: {}\r\n\
         {length}\r\n\r\n",
        common::BEARER
    );
    connection.write_all(head.as_bytes()).await.unwrap();
    connection
}

async fn status(connection: &mut TcpStream) -> String {
    let mut answer = [0; 12];
    let read = connection.read_exact(&mut answer);
    timeout(Duration::from_secs(10), read)
        .await
        .expect("no answer")
        .unwrap();
    String::from_utf8(answer[9..].to_vec()).unwrap()
}

#[tokio::test]
async fn a_photo_that_says_it_is_too_large_is_refused_before_it_arrives() {
    let api = Api::new().await;
    api.call("PUT", &format!("/walks/{WALK}"), "{}").await;
    let length = 30 * 1024 * 1024;
    let mut early = upload(&api, &format!("content-length: {length}")).await;
    assert_eq!(status(&mut early).await, "413");

    // The phone only listens after it has sent everything.
    let mut late = upload(&api, &format!("content-length: {length}")).await;
    late.write_all(&vec![0; length]).await.unwrap();
    assert_eq!(status(&mut late).await, "413");
}

#[tokio::test]
async fn a_photo_is_refused_as_soon_as_its_start_says_enough() {
    let api = Api::new().await;
    api.call("PUT", &format!("/walks/{WALK}"), "{}").await;
    let part = 300 * 1024;
    for (mut start, expected) in [
        (jpeg_of_size(SIGN, 20_000, 20_000), "422"),
        (b"\0\0\0\x18ftypheic\0\0\0\0mif1heic".to_vec(), "415"),
    ] {
        start.resize(part, 0);
        // Without a length. The rest never comes.
        let mut connection = upload(&api, "transfer-encoding: chunked").await;
        let size = format!("{part:x}\r\n");
        connection.write_all(size.as_bytes()).await.unwrap();
        connection.write_all(&start).await.unwrap();
        assert_eq!(status(&mut connection).await, expected);
    }
}

#[tokio::test]
async fn bytes_are_counted_whatever_the_length_says() {
    let api = Api::new().await;
    api.call("PUT", &format!("/walks/{WALK}"), "{}").await;
    let path = format!("/api/v1/walks/{WALK}/photos");
    let huge = vec![0xff; 26 * 1024 * 1024];
    for length in [None, Some("10")] {
        let mut request = request("POST", &path, huge.clone());
        if let Some(length) = length {
            let headers = request.headers_mut();
            headers.insert("content-length", length.parse().unwrap());
        }
        let reply = api.send(request).await;
        assert_eq!(reply.problem(), (413, "photo_too_large".into()));
    }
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
async fn photos_that_need_too_much_memory_are_refused() {
    let api = Api::new().await;
    api.call("PUT", &format!("/walks/{WALK}"), "{}").await;
    for photo in [
        jpeg_of_size(SIGN, 15_000, 15_000),
        // Fewer pixels than many phones have, but eight bytes for each.
        deep_png(8000, 6000),
    ] {
        let reply = api.add(WALK, photo).await;
        assert_eq!(reply.problem(), (422, "photo_too_large".into()));
        let words = reply.json::<Problem>().detail;
        assert!(words.contains("lower resolution"), "{words}");
    }
    let added = api.add(WALK, deep_png(600, 400)).await;
    assert_eq!(added.status, StatusCode::CREATED);
    let path = format!("/photos/{}/large", added.json::<AddedPhoto>().photo_id);
    assert_eq!(api.call("GET", &path, "").await.status, StatusCode::OK);
    // Phones have such ones. It is damaged, but not refused for its size.
    let reply = api.add(WALK, jpeg_of_size(SIGN, 16_320, 12_240)).await;
    assert_ne!(reply.status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn a_stored_photo_that_is_too_large_now_can_still_be_seen() {
    let api = Api::new().await;
    let mut photo = common::photo(1, Some(common::PLACE));
    photo.original = deep_png(8000, 6000);
    app::put_walk(&api.context.store, common::ME, WALK, None, 1)
        .await
        .unwrap();
    let added = app::add_photo(&api.context.store, WALK, &photo, 1)
        .await
        .unwrap();
    let path = format!("/photos/{}/large", added.photo_id);
    let shown = api.call("GET", &path, "").await;
    assert_eq!(shown.status, StatusCode::OK);
    assert_eq!(shown.body, photo.thumbnail);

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
    let path = format!("/photos/{}/original", added.photo_id);
    assert_eq!(api.call("GET", &path, "").await.body, photo.original);
}

#[tokio::test]
async fn uploads_wait_when_the_memory_for_them_is_taken() {
    let api = Api::new().await;
    api.call("PUT", &format!("/walks/{WALK}"), "{}").await;
    let mut open = Vec::new();
    for _ in 0..3 {
        // One that arrives slowly.
        let mut connection = upload(&api, "content-length: 26214400").await;
        connection.write_all(&SIGN[..100]).await.unwrap();
        open.push(connection);
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut next = Box::pin(api.add(WALK, SIGN));
    assert!(
        timeout(Duration::from_millis(300), &mut next)
            .await
            .is_err()
    );
    drop(open.pop());
    let added = timeout(Duration::from_secs(10), next).await.unwrap();
    assert_eq!(added.status, StatusCode::CREATED);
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
    let budget = |dollars| {
        let config = Config {
            ai_budget_per_user: dollars,
            ..Config::default()
        };
        config.budget().unwrap()
    };
    let stops_with = async |reads| {
        let works = Works {
            reads,
            sends: false,
        };
        let unused = activity::unused(&api.context.activity, &api.context.store, &works, AFTER);
        tokio::time::timeout(AFTER * 10, unused).await.is_ok()
    };
    let stops = async |reads: bool| stops_with(reads.then(|| budget(1.0))).await;
    assert!(stops(true).await);
    let running = api.context.activity.request();
    assert!(!stops(true).await, "a request is still running");
    drop(running);
    assert!(stops(true).await);

    api.call("PUT", &format!("/walks/{WALK}"), "{}").await;
    api.add(WALK, SIGN).await;
    assert!(!stops(true).await, "a photo waits to be read");
    assert!(stops(false).await, "nobody will read it");
    // That may take forever.
    assert!(stops_with(Some(budget(0.0))).await, "the budget is used up");
    let limited = async |due: i64| {
        let mut tx = api.context.store.write().await.unwrap();
        sqlx::query("UPDATE jobs SET error_code = 'ai_limit', run_after = ?1")
            .bind(due)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    };
    limited(app::now() + 60_000).await;
    assert!(stops(true).await, "the gateway has no money");
    limited(app::now()).await;
    assert!(!stops(true).await, "it may have some again");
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
        "INSERT INTO ticket_photos VALUES ('{}', '{}', 1, NULL)",
        other.ticket_id, added.photo_id
    ))
    .await;
    let image = async |size: &str| {
        let path = format!("/photos/{}/{size}", added.photo_id);
        api.call("GET", &path, "").await
    };
    let shown = image("large").await.body;
    sent(&added.ticket_id).await;
    assert_eq!(
        shrink::all(&api.context.store, &mut HashSet::new())
            .await
            .unwrap(),
        0
    );
    assert_eq!(image("original").await.body, SIGN);

    sent(&other.ticket_id).await;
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
