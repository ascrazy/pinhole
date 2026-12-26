//! What the app shows of a mapper's edits, from a fake OpenStreetMap.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, Path, Query, State},
    http::{Request, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use common::BEARER;
use http_body_util::BodyExt;
use osm_companion::{
    api::{self, Context},
    config::Config,
};
use osm_companion_api::{Deed, EditDetail, Edits, Problem};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tower::ServiceExt;

/// The account's number in [`common`], and someone else's.
const MINE: i64 = 7;
const OTHER: i64 = 8;

#[derive(Default)]
struct World {
    /// Oldest first.
    changesets: Vec<Value>,
    downloads: HashMap<i64, String>,
    /// Old versions of points, by names like `1v3`.
    versions: HashMap<String, Value>,
    is_down: bool,
}

type Fake = Arc<Mutex<World>>;

/// One a second, in one hour.
fn changeset(id: i64, uid: i64, second: usize, changes: u32, tags: Value) -> Value {
    json!({
        "id": id, "uid": uid, "open": false, "changes_count": changes, "tags": tags,
        "created_at": format!("2026-12-24T18:{:02}:{:02}Z", second / 60, second % 60),
        "min_lat": 52.0, "min_lon": 21.0, "max_lat": 52.1, "max_lon": 21.1,
    })
}

async fn changesets(
    State(fake): State<Fake>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let world = fake.lock().unwrap();
    if world.is_down {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    // Like the real one, which ignores the end without a start.
    let end = query.get("to").filter(|_| query.contains_key("from"));
    let found: Vec<_> = world
        .changesets
        .iter()
        .rev()
        .filter(|one| one["uid"].as_i64() == query["user"].parse().ok())
        .filter(|one| end.is_none_or(|end| one["created_at"].as_str().unwrap() < end.as_str()))
        .take(query["limit"].parse().unwrap())
        .collect();
    Json(json!({ "changesets": found })).into_response()
}

async fn one(State(fake): State<Fake>, Path(id): Path<String>) -> Response {
    let world = fake.lock().unwrap();
    let id = id.trim_end_matches(".json").parse().ok();
    let mut all = world.changesets.iter();
    match all.find(|one| one["id"].as_i64() == id) {
        Some(one) => Json(json!({ "changeset": one })).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn download(State(fake): State<Fake>, Path(id): Path<i64>) -> String {
    fake.lock().unwrap().downloads[&id].clone()
}

async fn nodes(
    State(fake): State<Fake>,
    Query(query): Query<HashMap<String, String>>,
) -> Json<Value> {
    let world = fake.lock().unwrap();
    let names = query["nodes"].split(',');
    let found: Vec<_> = names.map(|name| world.versions[name].clone()).collect();
    Json(json!({ "elements": found }))
}

struct Service {
    _dir: TempDir,
    router: Router,
    fake: Fake,
    site: String,
}

impl Service {
    async fn new() -> Self {
        let fake = Fake::default();
        let routes = Router::new()
            .route("/api/0.6/changesets.json", get(changesets))
            .route("/api/0.6/changeset/{id}", get(one))
            .route("/api/0.6/changeset/{id}/download", get(download))
            .route("/api/0.6/nodes.json", get(nodes))
            .with_state(Arc::clone(&fake));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let (dir, store) = common::store().await;
        let config = Config {
            osm_url: Some(site.clone()),
            ..Config::default()
        };
        let context = Context::new(Arc::new(store), &config).unwrap();
        Self {
            _dir: dir,
            router: api::router(Arc::new(context)),
            fake,
            site,
        }
    }

    async fn call<T: DeserializeOwned>(&self, path: &str) -> (u16, T) {
        let request = Request::get(format!("/api/v1/{path}"))
            .header("host", "localhost")
            .header("authorization", BEARER);
        let mut request = request.body(Body::empty()).unwrap();
        let address: SocketAddr = "127.0.0.1:1".parse().unwrap();
        request.extensions_mut().insert(ConnectInfo(address));
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status().as_u16();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8_lossy(&body).into_owned();
        let answer = serde_json::from_slice(&body);
        (status, answer.unwrap_or_else(|e| panic!("{e}: {text}")))
    }
}

#[tokio::test]
async fn all_edits_of_the_account_can_be_paged_through() {
    let service = Service::new().await;
    {
        let mut world = service.fake.lock().unwrap();
        for n in 0..120 {
            // Always three in the same second, so pages also end between those.
            let id = 1000 + i64::try_from(n).unwrap();
            let made_with = if n % 2 == 0 {
                "Pinhole 0.1.60"
            } else {
                "iD 2.43.1"
            };
            let tags = json!({ "comment": format!("Edit {n}"), "created_by": made_with });
            let changes = u32::from(n != 5);
            world
                .changesets
                .push(changeset(id, MINE, n / 3, changes, tags));
        }
        let other = changeset(5000, OTHER, 200, 1, json!({}));
        world.changesets.push(other);
    }
    let (mut ids, mut before, mut pages) = (Vec::new(), String::new(), 0);
    loop {
        let (status, page): (_, Edits) = service.call(&format!("edits{before}")).await;
        assert_eq!(status, 200);
        if pages == 0 {
            let newest = &page.edits[0];
            assert_eq!(newest.comment.as_deref(), Some("Edit 119"));
            assert_eq!(newest.made_with.as_deref(), Some("iD 2.43.1"));
            assert!(!newest.by_pinhole && page.edits[1].by_pinhole);
            assert_eq!(newest.url, format!("{}/changeset/1119", service.site));
            assert_eq!(newest.bounds.unwrap().north, 52.1);
        }
        for edit in page.edits {
            if !ids.contains(&edit.id) {
                ids.push(edit.id);
            }
        }
        pages += 1;
        let Some(next) = page.next else { break };
        before = format!("?before={next}");
    }
    // Everything of mine, except the one without a change.
    let expected: Vec<i64> = (1000..1120).rev().filter(|id| *id != 1005).collect();
    assert_eq!((ids, pages), (expected, 3));
}

#[tokio::test]
async fn an_edit_shows_what_was_there_before() {
    let service = Service::new().await;
    {
        let mut world = service.fake.lock().unwrap();
        let tags = json!({ "comment": "Tea is open longer", "created_by": "Pinhole 0.1.60" });
        world.changesets = vec![
            changeset(1, MINE, 0, 3, tags),
            changeset(2, OTHER, 1, 1, json!({})),
            changeset(3, MINE, 2, 9000, json!({ "comment": " " })),
        ];
        let download = r#"<osmChange version="0.6"><modify>
            <node id="1" version="4" lat="52.0" lon="21.0">
              <tag k="name" v="Tea"/><tag k="opening_hours" v="Mo-Fr 09:00-19:00"/></node>
            </modify><create><node id="2" version="1" lat="52.0" lon="21.0"/></create>
            <delete><node id="3" visible="false" version="2"/></delete></osmChange>"#;
        world.downloads.insert(1, download.into());
        for (name, version) in [
            (
                "1v3",
                json!({ "type": "node", "id": 1, "version": 3, "lat": 52.0, "lon": 21.0,
                    "tags": { "name": "Tea", "opening_hours": "Mo-Fr 09:00-17:00" } }),
            ),
            (
                "3v1",
                json!({ "type": "node", "id": 3, "version": 1, "lat": 52.0, "lon": 21.0,
                    "tags": { "shop": "florist" } }),
            ),
        ] {
            world.versions.insert(name.into(), version);
        }
    }
    let (status, detail): (_, EditDetail) = service.call("edits/1").await;
    assert_eq!((status, detail.bare_points, detail.left_out), (200, 1, 0));
    let [tea, florist] = &detail.objects[..] else {
        panic!("{:?}", detail.objects)
    };
    let hours = &tea.changes[..];
    assert_eq!((tea.deed, hours.len()), (Deed::Changed, 1));
    let close = |rules: &Option<Vec<osm_companion_api::HoursRule>>| {
        rules.as_ref().unwrap()[0].intervals[0].close.clone()
    };
    assert_eq!(close(&hours[0].old_hours), "17:00");
    assert_eq!(close(&hours[0].new_hours), "19:00");
    assert_eq!(florist.deed, Deed::Deleted);
    assert_eq!(florist.tags["shop"], "florist");

    // An import is not even fetched.
    let (_, import): (_, EditDetail) = service.call("edits/3").await;
    assert_eq!((import.objects.len(), import.left_out), (0, 9000));
    assert_eq!(import.edit.comment, None);

    for path in ["edits/2", "edits/4", "edits/x"] {
        let (status, problem): (_, Problem) = service.call(path).await;
        assert_eq!(
            (status, problem.code.as_str()),
            (404, "not_found"),
            "{path}"
        );
    }
}

#[tokio::test]
async fn trouble_at_openstreetmap_has_a_name() {
    let service = Service::new().await;
    service.fake.lock().unwrap().is_down = true;
    let (status, problem): (_, Problem) = service.call("edits").await;
    assert_eq!((status, problem.code.as_str()), (502, "edits_unavailable"));
    let (status, problem): (_, Problem) = service.call("edits?before=yesterday").await;
    assert_eq!((status, problem.code.as_str()), (400, "malformed_request"));
}
