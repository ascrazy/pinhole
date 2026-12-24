//! Whole flows through the HTTP API.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use common::{PLACE, import, photo};
use http_body_util::BodyExt;
use osm_companion::{
    api::{self, Context},
    app,
    config::Config,
    store::Store,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

struct Api {
    _dir: TempDir,
    context: Arc<Context>,
    router: Router,
}

impl Api {
    async fn new() -> Self {
        let (dir, store) = common::store().await;
        let config = Config {
            allowed_hosts: vec!["My-Server.example".into()],
            allowed_origins: vec!["https://app.example".into()],
            ..Config::default()
        };
        let context = Arc::new(Context::new(store, &config));
        Self {
            _dir: dir,
            router: api::router(context.clone()),
            context,
        }
    }

    fn store(&self) -> &Store {
        &self.context.store
    }

    async fn send(&self, request: Request<Body>) -> (StatusCode, Value) {
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let kind = response.headers().get("content-type").cloned();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        if status.is_client_error() {
            assert_eq!(kind.unwrap(), "application/problem+json");
        }
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        (status, body)
    }

    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("host", "localhost:8700")
            .header("content-type", "application/json")
            .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
            .unwrap();
        self.send(request).await
    }

    async fn get(&self, path: &str) -> Value {
        let (status, body) = self.call("GET", path, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn post(&self, id: &str, action: &str, body: Value) -> (StatusCode, Value) {
        let path = format!("/api/v1/tickets/{id}/{action}");
        self.call("POST", &path, Some(body)).await
    }
}

fn ids(list: &Value) -> Vec<&str> {
    let tickets = list["tickets"].as_array().unwrap();
    tickets.iter().map(|t| t["id"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn a_photo_with_gps_starts_a_search_and_one_without_asks_for_a_location() {
    let api = Api::new().await;
    let with = import(api.store(), 1, 1000).await.ticket_id;
    let without = app::import(api.store(), &photo(2, None), 2000)
        .await
        .unwrap()
        .ticket_id;

    let ticket = api.get(&format!("/api/v1/tickets/{with}")).await;
    assert_eq!(ticket["state"], "matching");
    assert_eq!(ticket["activity"]["status"], "working");
    assert_eq!(ticket["job"], "search_nearby");
    assert_eq!(
        ticket["location"],
        json!({ "lat": PLACE.0, "lon": PLACE.1, "source": "exif" })
    );
    assert_eq!(ticket["allowed_actions"], json!(["location", "close"]));
    assert_eq!(ticket["photos"][0]["captured_local"], "2026-12-20T14:03:11");
    assert_eq!(ticket["photos"][0]["captured_at"], Value::Null);

    let ticket = api.get(&format!("/api/v1/tickets/{without}")).await;
    assert_eq!(ticket["state"], "needs_location");
    assert_eq!(ticket["activity"]["status"], "idle");
    assert_eq!(ticket["location"], Value::Null);

    let body = json!({ "expected_revision": 1, "lat": 48.1, "lon": 11.5 });
    let (status, ticket) = api.post(&without, "location", body).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ticket["state"], "matching");
    assert_eq!(ticket["revision"], 2);
    assert_eq!(ticket["location"]["source"], "user");
    assert_eq!(ticket["photos"][0]["exif_location"], Value::Null);
}

#[tokio::test]
async fn correcting_the_location_replaces_the_search_and_keeps_the_original_gps() {
    let api = Api::new().await;
    let id = import(api.store(), 1, 1000).await.ticket_id;
    let body = json!({ "expected_revision": 1, "lat": 48.1, "lon": 11.5 });
    let (_, ticket) = api.post(&id, "location", body).await;
    assert_eq!(ticket["photos"][0]["exif_location"]["lat"], PLACE.0);

    let mut tx = api.store().read().await.unwrap();
    let jobs: Vec<(String, i64, String)> =
        sqlx::query_as("SELECT status, generation, input_json FROM jobs ORDER BY id")
            .fetch_all(&mut *tx)
            .await
            .unwrap();
    assert_eq!((jobs[0].0.as_str(), jobs[0].1), ("cancelled", 1));
    assert_eq!((jobs[1].0.as_str(), jobs[1].1), ("queued", 2));
    let input: Value = serde_json::from_str(&jobs[1].2).unwrap();
    assert_eq!(input, json!({ "lat": 48.1, "lon": 11.5, "radius_m": 50 }));
}

#[tokio::test]
async fn closing_moves_a_ticket_to_history_and_reopening_brings_it_back() {
    let api = Api::new().await;
    let id = import(api.store(), 1, 1000).await.ticket_id;
    let body = json!({ "expected_revision": 1, "resolution": "skipped" });
    let (status, ticket) = api.post(&id, "close", body).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ticket["resolution"], "skipped");
    assert_eq!(ticket["allowed_actions"], json!(["reopen"]));
    assert!(ids(&api.get("/api/v1/tickets").await).is_empty());
    let history = api.get("/api/v1/tickets?view=history").await;
    assert_eq!(ids(&history), [id.as_str()]);

    let (_, ticket) = api
        .post(&id, "reopen", json!({ "expected_revision": 2 }))
        .await;
    assert_eq!(ticket["state"], "matching");
    assert_eq!(ticket["closed_at"], Value::Null);
    assert_eq!(ticket["activity"]["status"], "working");

    let events = api.get(&format!("/api/v1/tickets/{id}/events")).await;
    let kinds: Vec<_> = events
        .as_array()
        .unwrap()
        .iter()
        .map(|e| &e["kind"])
        .collect();
    assert_eq!(kinds, ["import", "close", "reopen"]);
    assert_eq!(
        events[1]["detail"],
        json!({ "from": "matching", "to": "closed", "resolution": "skipped" })
    );
}

#[tokio::test]
async fn a_stale_screen_cannot_overwrite_a_newer_change() {
    let api = Api::new().await;
    let id = import(api.store(), 1, 1000).await.ticket_id;
    let close = json!({ "expected_revision": 1, "resolution": "skipped" });
    let (first, second) = tokio::join!(
        api.post(&id, "close", close.clone()),
        api.post(&id, "close", close)
    );
    let mut results = [first, second];
    results.sort_by_key(|(status, _)| *status);
    assert_eq!(results[0].0, StatusCode::OK);
    assert_eq!(results[1].0, StatusCode::CONFLICT);
    assert_eq!(results[1].1["code"], "revision_conflict");
    assert_eq!(results[1].1["current_revision"], 2);
}

#[tokio::test]
async fn errors_have_stable_codes() {
    let api = Api::new().await;
    let id = import(api.store(), 1, 1000).await.ticket_id;
    let revision = json!({ "expected_revision": 1 });
    for (action, body, status, code) in [
        ("reopen", revision.clone(), 409, "invalid_transition"),
        (
            "close",
            json!({ "expected_revision": 1, "resolution": "applied_manually" }),
            409,
            "invalid_transition",
        ),
        (
            "close",
            json!({ "expected_revision": 1, "resolution": "bored" }),
            400,
            "malformed_request",
        ),
        ("close", revision, 400, "malformed_request"),
        (
            "location",
            json!({ "expected_revision": 1, "lat": 91, "lon": 0 }),
            422,
            "invalid_value",
        ),
    ] {
        let (got, body) = api.post(&id, action, body).await;
        assert_eq!(
            (got.as_u16(), &body["code"]),
            (status, &json!(code)),
            "{action}: {body}"
        );
    }
    for (method, path, status, code) in [
        ("GET", "/api/v1/tickets/nope", 404, "not_found"),
        ("GET", "/api/v1/tickets/nope/events", 404, "not_found"),
        ("GET", "/nope", 404, "not_found"),
        ("PUT", "/api/v1/tickets", 405, "method_not_allowed"),
        ("GET", "/api/v1/tickets?limit=0", 400, "malformed_request"),
        ("GET", "/api/v1/tickets?cursor=x", 400, "malformed_request"),
        (
            "GET",
            "/api/v1/tickets?veiw=history",
            400,
            "malformed_request",
        ),
    ] {
        let (got, body) = api.call(method, path, None).await;
        assert_eq!(
            (got.as_u16(), &body["code"]),
            (status, &json!(code)),
            "{path}"
        );
    }
    let ticket = api.get(&format!("/api/v1/tickets/{id}")).await;
    assert_eq!(
        ticket["revision"], 1,
        "a rejected command must change nothing"
    );
}

#[tokio::test]
async fn pages_cover_every_ticket_once_newest_first() {
    let api = Api::new().await;
    let mut expected = Vec::new();
    for n in 0..7 {
        // Several tickets share a creation time.
        expected.push(
            import(api.store(), n, 1000 + (n / 3) as i64)
                .await
                .ticket_id,
        );
    }
    let (mut seen, mut path) = (Vec::new(), "/api/v1/tickets?limit=3".to_owned());
    loop {
        let page = api.get(&path).await;
        seen.extend(ids(&page).into_iter().map(str::to_owned));
        let Some(cursor) = page["next_cursor"].as_str() else {
            break;
        };
        path = format!("/api/v1/tickets?limit=3&cursor={cursor}");
    }
    expected.reverse();
    assert_eq!(seen, expected);
}

#[tokio::test]
async fn deleting_keeps_a_photo_that_another_ticket_uses() {
    let api = Api::new().await;
    let id = import(api.store(), 1, 1000).await.ticket_id;
    let mut tx = api.store().write().await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO tickets (id, state, created_at, updated_at) VALUES ('other', 'needs_location', 1, 1);
         INSERT INTO ticket_photos SELECT 'other', id, 0 FROM photos;",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let photos = async || -> i64 {
        let mut tx = api.store().read().await.unwrap();
        sqlx::query_scalar("SELECT count(*) FROM photo_blobs")
            .fetch_one(&mut *tx)
            .await
            .unwrap()
    };

    let (status, _) = api
        .call(
            "DELETE",
            &format!("/api/v1/tickets/{id}?expected_revision=9"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = api
        .call(
            "DELETE",
            &format!("/api/v1/tickets/{id}?expected_revision=1"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(photos().await, 1);
    let (status, _) = api
        .call("DELETE", "/api/v1/tickets/other?expected_revision=1", None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(photos().await, 0);
}

#[tokio::test]
async fn only_known_hosts_and_origins_are_served() {
    let api = Api::new().await;
    for (host, origin, expected) in [
        (Some("localhost:8700"), None, None),
        (Some("127.0.0.1:8700"), None, None),
        (Some("[::1]:8700"), None, None),
        (Some("my-server.example"), Some("https://app.example"), None),
        (Some("evil.example"), None, Some("host_not_allowed")),
        (
            Some("localhost.evil.example"),
            None,
            Some("host_not_allowed"),
        ),
        (None, None, Some("host_not_allowed")),
        (
            Some("localhost"),
            Some("https://evil.example"),
            Some("origin_not_allowed"),
        ),
        (Some("localhost"), Some("null"), Some("origin_not_allowed")),
    ] {
        let mut request = Request::builder().uri("/healthz");
        if let Some(host) = host {
            request = request.header("host", host);
        }
        if let Some(origin) = origin {
            request = request.header("origin", origin);
        }
        let (status, body) = api.send(request.body(Body::empty()).unwrap()).await;
        assert_eq!(body["code"].as_str(), expected, "{host:?} {origin:?}");
        assert_eq!(status.is_success(), expected.is_none());
    }
}
