//! Sending a walk to a fake OpenStreetMap that behaves like the real one, or worse.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use common::{PLACE, WALK};
use osm_companion::{
    app,
    osm::Osm,
    places::Element,
    review::{self, Answer},
    send::{SendError, Sent, send},
    store::{Store, places, readings, tickets},
    vision,
};
use osm_companion_api::{Decision, PlaceAnswer, TicketState};
use roxmltree::Document;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;

/// What goes wrong with the next upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Trouble {
    #[default]
    None,
    /// It is applied, but the answer gets lost.
    AnswerLost,
    /// It never arrives.
    RequestLost,
    /// Someone else changes every object right before.
    Overtaken,
    /// The account was disconnected.
    Refused,
    /// Neither the answer nor anything afterwards works.
    Offline,
}

#[derive(Default)]
struct World {
    /// Objects by name, as the API shows them.
    objects: BTreeMap<String, Value>,
    /// The upload in each changeset.
    changesets: Vec<Option<String>>,
    closed: Vec<bool>,
    comments: Vec<String>,
    trouble: Trouble,
    uploads: usize,
}

type Fake = Arc<Mutex<World>>;

async fn read(State(fake): State<Fake>, Path((kind, id)): Path<(String, String)>) -> Response {
    let name = format!("{kind}/{}", id.trim_end_matches(".json"));
    match fake.lock().unwrap().objects.get(&name) {
        Some(object) => Json(json!({ "elements": [object] })).into_response(),
        None => StatusCode::GONE.into_response(),
    }
}

async fn create(State(fake): State<Fake>, headers: HeaderMap, body: String) -> Response {
    assert_eq!(headers["authorization"], "Bearer t0ken");
    let mut world = fake.lock().unwrap();
    world.comments.push(body);
    world.changesets.push(None);
    world.closed.push(false);
    world.changesets.len().to_string().into_response()
}

async fn upload(State(fake): State<Fake>, Path(id): Path<usize>, body: String) -> Response {
    let mut world = fake.lock().unwrap();
    world.uploads += 1;
    let trouble = std::mem::take(&mut world.trouble);
    match trouble {
        Trouble::RequestLost => return StatusCode::BAD_GATEWAY.into_response(),
        Trouble::Refused => return StatusCode::UNAUTHORIZED.into_response(),
        Trouble::Overtaken => {
            for object in world.objects.values_mut() {
                object["version"] = json!(object["version"].as_i64().unwrap() + 1);
                object["tags"]["wheelchair"] = json!("yes");
            }
        }
        _ => {}
    }
    assert!(!world.closed[id - 1], "the changeset is closed");
    let document = Document::parse(&body).unwrap();
    let mut objects = world.objects.clone();
    let mut results = String::new();
    for block in document.root_element().children() {
        for node in block.children() {
            assert_eq!(node.attribute("changeset"), Some(id.to_string().as_str()));
            let kind = node.tag_name().name();
            let number: i64 = node.attribute("id").unwrap().parse().unwrap();
            let tags: BTreeMap<_, _> = node
                .children()
                .filter(|child| child.has_tag_name("tag"))
                .map(|tag| (tag.attribute("k").unwrap(), tag.attribute("v").unwrap()))
                .collect();
            let (new_id, version) = if number < 0 {
                (1000 + i64::try_from(objects.len()).unwrap(), 1)
            } else {
                let known = &objects[&format!("{kind}/{number}")];
                let version = known["version"].as_i64().unwrap();
                if node.attribute("version") != Some(version.to_string().as_str()) {
                    let text = format!("Version mismatch: Provided 1, server had: {version}");
                    return (StatusCode::CONFLICT, text).into_response();
                }
                (number, version + 1)
            };
            let nodes: Vec<i64> = node
                .children()
                .filter_map(|child| child.attribute("ref")?.parse().ok())
                .collect();
            let mut object =
                json!({ "type": kind, "id": new_id, "version": version, "tags": tags });
            for (key, value) in [
                ("lat", node.attribute("lat")),
                ("lon", node.attribute("lon")),
            ] {
                if let Some(value) = value {
                    object[key] = json!(value.parse::<f64>().unwrap());
                }
            }
            if !nodes.is_empty() {
                object["nodes"] = json!(nodes);
            }
            objects.insert(format!("{kind}/{new_id}"), object);
            results += &format!(
                "<{kind} old_id=\"{number}\" new_id=\"{new_id}\" new_version=\"{version}\"/>"
            );
        }
    }
    world.objects = objects;
    // The download shows the versions and IDs after the upload.
    let mut stored = body.clone();
    for result in Document::parse(&format!("<r>{results}</r>"))
        .unwrap()
        .root_element()
        .children()
    {
        let (old, new) = (
            result.attribute("old_id").unwrap(),
            result.attribute("new_id").unwrap(),
        );
        let version: i64 = result.attribute("new_version").unwrap().parse().unwrap();
        stored = stored.replace(
            &format!("id=\"{old}\" version=\"{}\"", version - 1),
            &format!("id=\"{new}\" version=\"{version}\""),
        );
    }
    world.changesets[id - 1] = Some(stored);
    if trouble == Trouble::Offline {
        world.trouble = Trouble::Offline;
    }
    if matches!(trouble, Trouble::AnswerLost | Trouble::Offline) {
        return StatusCode::GATEWAY_TIMEOUT.into_response();
    }
    format!("<diffResult version=\"0.6\">{results}</diffResult>").into_response()
}

async fn close(State(fake): State<Fake>, Path(id): Path<usize>) -> StatusCode {
    let mut world = fake.lock().unwrap();
    if world.trouble == Trouble::Offline {
        return StatusCode::BAD_GATEWAY;
    }
    if std::mem::replace(&mut world.closed[id - 1], true) {
        StatusCode::CONFLICT
    } else {
        StatusCode::OK
    }
}

async fn download(State(fake): State<Fake>, Path(id): Path<usize>) -> String {
    let world = fake.lock().unwrap();
    let empty = || "<osmChange version=\"0.6\"/>".into();
    world.changesets[id - 1].clone().unwrap_or_else(empty)
}

struct Service {
    _dir: TempDir,
    store: Store,
    osm: Osm,
    fake: Fake,
}

fn shop(id: i64, name: &str) -> Value {
    json!({ "type": "node", "id": id, "version": 3, "lat": PLACE.0, "lon": PLACE.1,
            "tags": { "shop": "tea", "name": name, "phone": "+48 1" } })
}

impl Service {
    async fn new(objects: &[Value]) -> Self {
        let fake = Fake::default();
        for object in objects {
            let name = format!("{}/{}", object["type"].as_str().unwrap(), object["id"]);
            fake.lock().unwrap().objects.insert(name, object.clone());
        }
        let routes = Router::new()
            .route("/api/0.6/changeset/create", put(create))
            .route("/api/0.6/changeset/{id}/upload", post(upload))
            .route("/api/0.6/changeset/{id}/close", put(close))
            .route("/api/0.6/changeset/{id}/download", get(download))
            .route("/api/0.6/{kind}/{id}", get(read))
            .with_state(Arc::clone(&fake));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let (dir, store) = common::store().await;
        app::put_walk(&store, WALK, None, 1).await.unwrap();
        Self {
            _dir: dir,
            store,
            osm: Osm::new(&site, "t0ken").unwrap(),
            fake,
        }
    }

    /// Photo `n` shows this business at 10:00 to 17:00. The mapper gives the answer, decides about
    /// what is open, and is done.
    async fn done(
        &self,
        n: usize,
        name: &str,
        answer: PlaceAnswer,
        object: Option<&str>,
    ) -> String {
        let added = common::add(&self.store, n, 1).await;
        let id = added.ticket_id;
        let frame = json!({ "left": 100, "top": 200, "right": 500, "bottom": 400 });
        let sign = json!({
            "name": { "value": name, "quote": name, "certainty": "clear", "box": frame },
            "category": "tea",
            "hours": { "quote": "x", "certainty": "clear", "box": frame, "not_representable": null,
                "rules": [{ "days": ["Mo"], "closed": false,
                            "intervals": [{ "open": "10:00", "close": "17:00" }] }] },
            "facts": [], "notices": [],
        });
        let mut tx = self.store.write().await.unwrap();
        let reading = format!("r{n}");
        sqlx::query(
            "INSERT INTO readings (id, photo_id, status, model, prompt_version, schema_version,
                 sent_sha256, sent_width, sent_height, started_at)
             VALUES (?1, ?2, 'succeeded', 'm', 1, 1, 'x', 1, 1, 1)",
        )
        .bind(&reading)
        .bind(&added.photo_id)
        .execute(&mut *tx)
        .await
        .unwrap();
        for (i, fact) in vision::facts(&sign.to_string()).unwrap().iter().enumerate() {
            let fact_id = format!("{reading}-{i}");
            readings::add_fact(&mut tx, &fact_id, &reading, fact)
                .await
                .unwrap();
        }
        tickets::set_state(&mut tx, &id, TicketState::NeedsChoice, 1)
            .await
            .unwrap();
        // What the search found.
        let elements: Vec<Element> = {
            let world = self.fake.lock().unwrap();
            let element = |(name, object): (&String, &Value)| Element {
                object: name.parse().unwrap(),
                version: object["version"].as_i64().unwrap(),
                lat: PLACE.0,
                lon: PLACE.1,
                tags: serde_json::from_value(object["tags"].clone()).unwrap(),
            };
            world.objects.iter().map(element).collect()
        };
        let area = osm_companion::places::overpass::Area {
            points: vec![PLACE],
            radius: 300,
            as_of: None,
            places: elements,
        };
        places::set_area(&mut tx, &app::new_id(), WALK, &area, 1)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let answer = Answer {
            answer,
            object: object.map(|object| object.parse().unwrap()),
            location: Some((52.5, 21.5)),
            kind: Some("shop=tea".into()),
        };
        let revision = self.ticket(&id).await.revision;
        review::answer_place(&self.store, &id, revision, &answer, 2)
            .await
            .unwrap();
        self.finish(&id).await;
        id
    }

    async fn finish(&self, id: &str) {
        let mut tx = self.store.read().await.unwrap();
        let changes = osm_companion::store::edits::changes_of_ticket(&mut tx, id)
            .await
            .unwrap();
        drop(tx);
        for (change, _) in changes {
            if change.decision == Decision::Pending {
                let revision = self.ticket(id).await.revision;
                let accept = Decision::Accepted;
                review::decide(&self.store, id, revision, &change.key, accept, None, 3)
                    .await
                    .unwrap();
            }
        }
        let revision = self.ticket(id).await.revision;
        review::done(&self.store, id, revision, 4).await.unwrap();
    }

    async fn ticket(&self, id: &str) -> tickets::Ticket {
        let mut tx = self.store.read().await.unwrap();
        tickets::get(&mut tx, id).await.unwrap().unwrap()
    }

    async fn send(&self) -> Result<Sent, SendError> {
        send(&self.store, &self.osm, WALK, "Survey").await
    }

    fn trouble(&self, trouble: Trouble) {
        self.fake.lock().unwrap().trouble = trouble;
    }

    fn object(&self, name: &str) -> Value {
        self.fake.lock().unwrap().objects[name].clone()
    }

    fn uploads(&self) -> usize {
        self.fake.lock().unwrap().uploads
    }

    async fn count(&self, table: &'static str) -> i64 {
        let mut tx = self.store.read().await.unwrap();
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
            .fetch_one(&mut *tx)
            .await
            .unwrap()
    }
}

use PlaceAnswer::{New, Same};

#[tokio::test]
async fn a_walk_is_sent_as_one_changeset() {
    let building = json!({ "type": "way", "id": 2, "version": 5, "nodes": [7, 8, 9, 7],
        "tags": { "shop": "books", "name": "Lira", "building": "yes" } });
    let service = Service::new(&[shop(1, "Tea"), building]).await;
    let changed = service.done(1, "Tea", Same, Some("node/1")).await;
    let outlined = service.done(2, "Lira", Same, Some("way/2")).await;
    let added = service.done(3, "Coffee", New, None).await;
    let expected = Sent {
        sent: 3,
        check_again: 0,
        changeset: Some(1),
    };
    assert_eq!(service.send().await.unwrap(), expected);

    let tea = service.object("node/1");
    assert_eq!(
        (&tea["version"], &tea["tags"]["opening_hours"]),
        (&json!(4), &json!("Mo 10:00-17:00"))
    );
    assert_eq!(
        (&tea["tags"]["phone"], &tea["tags"]["check_date"]),
        (&json!("+48 1"), &json!("2026-12-20"))
    );
    let lira = service.object("way/2");
    assert_eq!(lira["tags"]["opening_hours"], "Mo 10:00-17:00");
    assert!(lira["tags"]["shop"] == "books" && lira["tags"]["building"] == "yes");
    assert_eq!(
        lira["nodes"],
        json!([7, 8, 9, 7]),
        "the outline must not get lost"
    );
    let coffee = service.object("node/1002");
    assert_eq!(
        (&coffee["lat"], &coffee["tags"]["shop"]),
        (&json!(52.5), &json!("tea"))
    );
    for id in [changed, outlined, added] {
        assert_eq!(service.ticket(&id).await.state, TicketState::Sent);
    }
    let comment = service.fake.lock().unwrap().comments[0].clone();
    assert!(comment.contains("k=\"comment\" v=\"Survey\"") && comment.contains("v=\"survey\""));
    assert!(service.fake.lock().unwrap().closed[0]);
    assert!(matches!(service.send().await, Err(SendError::NothingReady)));
}

#[tokio::test]
async fn a_lost_answer_is_looked_up_and_nothing_is_sent_twice() {
    let service = Service::new(&[shop(1, "Tea")]).await;
    let id = service.done(1, "Tea", Same, Some("node/1")).await;
    let new = service.done(2, "Coffee", New, None).await;
    service.trouble(Trouble::AnswerLost);
    let sent = service.send().await.unwrap();
    assert_eq!(
        (sent.sent, sent.changeset, service.uploads()),
        (2, Some(1), 1)
    );
    assert_eq!(service.ticket(&id).await.state, TicketState::Sent);
    assert_eq!(service.ticket(&new).await.state, TicketState::Sent);
    assert_eq!(service.fake.lock().unwrap().objects.len(), 2);
    assert_eq!(service.count("results WHERE osm_id IS NOT NULL").await, 2);
}

#[tokio::test]
async fn an_upload_that_never_arrived_is_sent_by_the_next_attempt() {
    let service = Service::new(&[shop(1, "Tea")]).await;
    let id = service.done(1, "Tea", Same, Some("node/1")).await;
    service.trouble(Trouble::RequestLost);
    assert!(matches!(service.send().await, Err(SendError::Remote(_))));
    assert_eq!(service.ticket(&id).await.state, TicketState::Ready);
    assert_eq!(service.object("node/1")["version"], 3);
    assert_eq!(service.send().await.unwrap().changeset, Some(2));
}

#[tokio::test]
async fn while_it_is_uncertain_nothing_else_is_sent() {
    let service = Service::new(&[shop(1, "Tea")]).await;
    service.done(1, "Coffee", New, None).await;
    service.trouble(Trouble::Offline);
    assert!(matches!(service.send().await, Err(SendError::Uncertain(_))));
    assert!(matches!(service.send().await, Err(SendError::Uncertain(_))));
    assert_eq!(service.uploads(), 1);
    // Back online, it turns out that the upload had arrived.
    service.trouble(Trouble::None);
    let sent = service.send().await.unwrap();
    assert_eq!(
        (sent.sent, sent.changeset, service.uploads()),
        (1, Some(1), 1)
    );
    assert_eq!(
        service.fake.lock().unwrap().objects.len(),
        2,
        "one shop was added, not two"
    );
}

#[tokio::test]
async fn edits_by_others_are_kept() {
    let service = Service::new(&[shop(1, "Tea")]).await;
    service.done(1, "Tea", Same, Some("node/1")).await;
    service.trouble(Trouble::Overtaken);
    assert_eq!(service.send().await.unwrap().sent, 1);
    let tea = service.object("node/1");
    assert_eq!((&tea["version"], service.uploads()), (&json!(5), 2));
    assert_eq!(tea["tags"]["wheelchair"], "yes");
    assert_eq!(tea["tags"]["opening_hours"], "Mo 10:00-17:00");
}

#[tokio::test]
async fn a_conflict_goes_back_to_the_mapper_and_the_rest_is_sent() {
    let service = Service::new(&[shop(1, "Tea"), shop(2, "Lira"), shop(3, "Gone")]).await;
    let conflict = service.done(1, "Tea", Same, Some("node/1")).await;
    let fine = service.done(2, "Lira", Same, Some("node/2")).await;
    let deleted = service.done(3, "Gone", Same, Some("node/3")).await;
    {
        let mut world = service.fake.lock().unwrap();
        world.objects.remove("node/3");
        let tea = world.objects.get_mut("node/1").unwrap();
        tea["version"] = json!(4);
        tea["tags"]["opening_hours"] = json!("Mo-Fr 08:00-16:00");
    }
    let expected = Sent {
        sent: 1,
        check_again: 2,
        changeset: Some(1),
    };
    assert_eq!(service.send().await.unwrap(), expected);
    assert_eq!(service.ticket(&fine).await.state, TicketState::Sent);
    let ticket = service.ticket(&deleted).await;
    assert_eq!(
        (ticket.state, ticket.place),
        (TicketState::NeedsChoice, None)
    );

    // The mapper now sees what the other one wrote, and can still decide otherwise.
    assert_eq!(
        service.ticket(&conflict).await.state,
        TicketState::NeedsReview
    );
    let mut tx = service.store.read().await.unwrap();
    let changes = osm_companion::store::edits::changes_of_ticket(&mut tx, &conflict)
        .await
        .unwrap();
    drop(tx);
    let hours = changes
        .iter()
        .find(|(change, _)| change.key == "opening_hours")
        .unwrap();
    assert_eq!(hours.0.old.as_deref(), Some("Mo-Fr 08:00-16:00"));
    service.finish(&conflict).await;
    assert_eq!(service.send().await.unwrap().sent, 1);
    assert_eq!(
        service.object("node/1")["tags"]["opening_hours"],
        "Mo 10:00-17:00"
    );
}

#[tokio::test]
async fn what_someone_else_did_already_needs_no_edit() {
    let service = Service::new(&[shop(1, "Tea")]).await;
    let id = service.done(1, "Tea", Same, Some("node/1")).await;
    {
        let mut world = service.fake.lock().unwrap();
        let tags = &mut world.objects.get_mut("node/1").unwrap()["tags"];
        tags["opening_hours"] = json!("Mo 10:00-17:00");
        tags["check_date"] = json!("2026-12-24");
        tags["check_date:opening_hours"] = json!("2026-12-24");
    }
    let expected = Sent {
        sent: 1,
        check_again: 0,
        changeset: None,
    };
    assert_eq!(service.send().await.unwrap(), expected);
    assert_eq!(service.ticket(&id).await.state, TicketState::Sent);
    assert!(
        service.fake.lock().unwrap().comments.is_empty(),
        "no empty changeset"
    );
}

#[tokio::test]
async fn two_photos_of_one_place_become_one_edit() {
    let service = Service::new(&[shop(1, "Tea")]).await;
    service.done(1, "Tea", Same, Some("node/1")).await;
    service.done(2, "Tea", Same, Some("node/1")).await;
    let sent = service.send().await.unwrap();
    assert_eq!((sent.sent, sent.check_again), (2, 0));
    assert_eq!(service.object("node/1")["version"], 4);
    assert_eq!(service.uploads(), 1);
}

#[tokio::test]
async fn without_permission_everything_stays_ready() {
    let service = Service::new(&[shop(1, "Tea")]).await;
    let id = service.done(1, "Tea", Same, Some("node/1")).await;
    service.trouble(Trouble::Refused);
    let Err(SendError::Remote(error)) = service.send().await else {
        panic!("it was sent")
    };
    assert_eq!((error.code, service.uploads()), ("not_allowed", 1));
    assert_eq!(service.ticket(&id).await.state, TicketState::Ready);
}
