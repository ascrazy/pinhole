//! What the app shows of a mapper's edits, from a fake OpenStreetMap.
#![allow(clippy::unwrap_used)]

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use pinhole_core::data::{Deed, EditDetail};
use pinhole_core::{edits, osm::history::History, remote::RemoteError};
use pinhole_phone::osm::{Site, Wire, done};
use serde_json::{Value, json};
use tokio::{net::TcpListener, runtime::Runtime};

/// An account's number, and someone else's.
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
    fake: Fake,
    site: String,
    history: History<Wire>,
    _runtime: Runtime,
}

impl Service {
    fn new() -> Self {
        let fake = Fake::default();
        let routes = Router::new()
            .route("/api/0.6/changesets.json", get(changesets))
            .route("/api/0.6/changeset/{id}", get(one))
            .route("/api/0.6/changeset/{id}/download", get(download))
            .route("/api/0.6/nodes.json", get(nodes))
            .with_state(Arc::clone(&fake));
        let runtime = Runtime::new().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0");
        let listener = runtime.block_on(listener).unwrap();
        let site = format!("http://{}", listener.local_addr().unwrap());
        runtime.spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let history = Site {
            url: site.clone(),
            client_id: "client".into(),
        }
        .history();
        Self {
            fake,
            site,
            history,
            _runtime: runtime,
        }
    }

    fn detail(&self, id: i64) -> Result<Option<EditDetail>, RemoteError> {
        done(edits::detail(&self.history, &self.site, MINE, id))
    }
}

#[test]
fn all_edits_of_the_account_can_be_paged_through() {
    let service = Service::new();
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
    let (mut ids, mut before, mut pages) = (Vec::new(), None, 0);
    loop {
        let page = done(edits::page(&service.history, &service.site, MINE, before));
        let page = page.unwrap();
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
        before = Some(next.parse().unwrap());
    }
    // Everything of mine, except the one without a change.
    let expected: Vec<i64> = (1000..1120).rev().filter(|id| *id != 1005).collect();
    assert_eq!((ids, pages), (expected, 3));
}

#[test]
fn an_edit_shows_what_was_there_before() {
    let service = Service::new();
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
    let detail = service.detail(1).unwrap().unwrap();
    assert_eq!((detail.bare_points, detail.left_out), (1, 0));
    let [tea, florist] = &detail.objects[..] else {
        panic!("{:?}", detail.objects)
    };
    let hours = &tea.changes[..];
    assert_eq!((tea.deed, hours.len()), (Deed::Changed, 1));
    let close = |rules: &Option<Vec<pinhole_core::data::HoursRule>>| {
        rules.as_ref().unwrap()[0].intervals[0].close.clone()
    };
    assert_eq!(close(&hours[0].old_hours), "17:00");
    assert_eq!(close(&hours[0].new_hours), "19:00");
    assert_eq!(florist.deed, Deed::Deleted);
    assert_eq!(florist.tags["shop"], "florist");

    // An import is not even fetched.
    let import = service.detail(3).unwrap().unwrap();
    assert_eq!((import.objects.len(), import.left_out), (0, 9000));
    assert_eq!(import.edit.comment, None);

    // Someone else's, and one that does not exist.
    for id in [2, 4] {
        assert_eq!(service.detail(id).unwrap(), None);
    }
}

#[test]
fn trouble_at_openstreetmap_has_a_name() {
    let service = Service::new();
    service.fake.lock().unwrap().is_down = true;
    let error = done(edits::page(&service.history, &service.site, MINE, None));
    let error = error.unwrap_err();
    assert_eq!((error.status, error.code), (Some(502), "unavailable"));
}
