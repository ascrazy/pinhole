//! From a read sign to a checked edit, with a fake map server and a fake decision model.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{Json, Router, body::Body, extract::ConnectInfo, http::Request, routing::post};
use common::{PLACE, WALK};
use http_body_util::BodyExt;
use pinhole::{
    api::{self, Context},
    app,
    config::Config,
    finder::Finder,
    gateway::Gateway,
    places::{matcher::Matcher, overpass::Overpass},
    queue::Queue,
    review,
    store::{Store, jobs, tickets},
    vision,
};
use pinhole_api::{
    COMMAND_HEADER, Decision, HoursRule, Outcome, PlaceAnswer, Places, REVISION_HEADER, Ticket,
    TicketState, WalkDetail, address::PinAddress,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{net::TcpListener, sync::Notify, task::JoinSet, time::sleep};
use tower::ServiceExt;

/// The fakes' answers, and what they were asked.
#[derive(Default)]
struct World {
    map: Mutex<Value>,
    chances: Mutex<Value>,
    relation: Mutex<&'static str>,
    queries: Mutex<Vec<String>>,
    questions: Mutex<Vec<Value>>,
}

struct Service {
    _dir: TempDir,
    store: Arc<Store>,
    router: Router,
    wake: Arc<Notify>,
    world: Arc<World>,
    _tasks: JoinSet<()>,
}

fn place(id: i64, north: f64, tags: Value) -> Value {
    json!({ "type": "node", "id": id, "version": 3, "lat": PLACE.0 + north, "lon": PLACE.1,
            "user": "someone", "uid": 7, "tags": tags })
}

impl Service {
    /// `chances` are for the nearby places by distance: `p001`, `p002`, ..., and `none`.
    async fn new(places: &[Value], chances: Value, relation: &'static str) -> Self {
        let world = Arc::new(World::default());
        *world.map.lock().unwrap() = json!({
            "osm3s": { "timestamp_osm_base": "2026-12-24T10:00:00Z" }, "elements": places });
        *world.chances.lock().unwrap() = chances;
        *world.relation.lock().unwrap() = relation;
        let (map, model) = (Arc::clone(&world), Arc::clone(&world));
        let routes = Router::new()
            .route(
                "/map",
                post(async move |query: String| {
                    map.queries.lock().unwrap().push(query);
                    Json(map.map.lock().unwrap().clone())
                }),
            )
            .route(
                "/run",
                post(async move |Json(body): Json<Value>| {
                    model.questions.lock().unwrap().push(body);
                    let answers = json!({
                        "place": { "probabilities": *model.chances.lock().unwrap() },
                        "relation": { "choice": *model.relation.lock().unwrap() },
                        "kind": { "choice": "shop=massage" },
                    });
                    Json(json!({ "result": { "result": {
                        "answers": answers, "usage": { "input_tokens": 9000 } } } }))
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let mut tasks = JoinSet::new();
        tasks.spawn(async move { axum::serve(listener, routes).await.unwrap() });

        let (dir, store) = common::store().await;
        let store = Arc::new(store);
        let context = Arc::new(Context::new(Arc::clone(&store), &Config::default()).unwrap());
        let wake = Arc::clone(&context.wake);
        let gateway = Gateway::new(&url, "gw", "secret").unwrap();
        let queue = Queue {
            store: Arc::clone(&store),
            work: Finder {
                store: Arc::clone(&store),
                overpass: Overpass::new(&format!("{url}/map")).unwrap(),
                matcher: Matcher::new(gateway, "typesafe/jev-1.14.0"),
                budget: Config::default().budget().unwrap(),
            },
            wake: Arc::clone(&wake),
            pauses: vec![Duration::from_millis(20); 3],
            rest: Duration::from_millis(20),
        };
        tasks.spawn(queue.run());
        Self {
            _dir: dir,
            router: api::router(context),
            store,
            wake,
            world,
            _tasks: tasks,
        }
    }

    /// Adds photo `n`, taken a bit further north each time, that has already been read.
    async fn add(&self, n: usize, sign: &Value) -> String {
        self.add_at(n, n as f64 * 0.001, sign).await
    }

    async fn add_at(&self, n: usize, north: f64, sign: &Value) -> String {
        app::put_walk(&self.store, common::ME, WALK, None, 1)
            .await
            .unwrap();
        let photo = common::photo(n, Some((PLACE.0 + north, PLACE.1)));
        let added = app::add_photo(&self.store, WALK, &photo, 1).await.unwrap();
        let facts = vision::facts(&sign.to_string()).unwrap();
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
        for (i, fact) in facts.iter().enumerate() {
            let id = format!("{reading}-{i}");
            pinhole::store::readings::add_fact(&mut tx, &id, &reading, fact)
                .await
                .unwrap();
        }
        // As the reader does when it is done.
        let job = jobs::claim(&mut tx, jobs::JobKind::ReadPhotos, &[], 1)
            .await
            .unwrap()
            .unwrap();
        assert!(jobs::succeed(&mut tx, &job.id, 1).await.unwrap());
        let kind = jobs::JobKind::FindPlace;
        jobs::enqueue(
            &mut tx,
            &app::new_id(),
            &added.ticket_id,
            kind,
            &json!({}),
            2,
        )
        .await
        .unwrap();
        tickets::set_state(&mut tx, &added.ticket_id, TicketState::Working, 2)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        self.wake.notify_waiters();
        added.ticket_id
    }

    async fn call(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let (status, _, body) = self.send(method, path, body, None).await;
        (status, body)
    }

    /// With the ID that the phone gave a decision. Also returns the revision that it led to.
    async fn send(
        &self,
        method: &str,
        path: &str,
        body: &Value,
        command: Option<&str>,
    ) -> (u16, Option<i64>, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"))
            .header("host", "localhost")
            .header("authorization", common::BEARER)
            .header("content-type", "application/json");
        if let Some(command) = command {
            request = request.header(COMMAND_HEADER, command);
        }
        let mut request = request.body(Body::from(body.to_string())).unwrap();
        let address: SocketAddr = "127.0.0.1:1".parse().unwrap();
        request.extensions_mut().insert(ConnectInfo(address));
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status().as_u16();
        let revision = response.headers().get(REVISION_HEADER);
        let revision = revision.map(|value| value.to_str().unwrap().parse().unwrap());
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
        (status, revision, body)
    }

    async fn ticket(&self, id: &str) -> Ticket {
        let (_, body) = self
            .call("GET", &format!("/tickets/{id}"), &Value::Null)
            .await;
        serde_json::from_value(body).unwrap()
    }

    /// The ticket, once the app is done with it.
    async fn found(&self, id: &str) -> Ticket {
        for _ in 0..500 {
            let ticket = self.ticket(id).await;
            if ticket.state != TicketState::Working || ticket.stuck {
                return ticket;
            }
            sleep(Duration::from_millis(10)).await;
        }
        panic!("still working: {:?}", self.ticket(id).await);
    }

    /// Sends a command, with the ticket's current revision, and expects it to work.
    async fn act(&self, id: &str, command: &str, body: Value) -> Ticket {
        let (status, answer) = self.try_act(id, command, body).await;
        assert_eq!(status, 200, "{command}: {answer}");
        serde_json::from_value(answer).unwrap()
    }

    async fn try_act(&self, id: &str, command: &str, mut body: Value) -> (u16, Value) {
        body["expected_revision"] = json!(self.ticket(id).await.revision);
        let method = if command == "location" { "PUT" } else { "POST" };
        self.call(method, &format!("/tickets/{id}/{command}"), &body)
            .await
    }
}

fn sign(name: &str, open: &str) -> Value {
    let frame = json!({ "left": 100, "top": 200, "right": 500, "bottom": 400 });
    json!({
        "name": { "value": name, "quote": name, "certainty": "clear", "box": frame },
        "category": "massage salon",
        "hours": { "quote": "x", "certainty": "clear", "box": frame, "not_representable": null,
            "rules": [{ "days": ["Mo", "Tu", "We", "Th", "Fr"], "closed": false,
                        "intervals": [{ "open": open, "close": "17:00" }] }] },
        "facts": [{ "kind": "phone", "value": "22 668 60 06", "quote": "22 668 60 06",
                    "owner": "business", "certainty": "unsure", "box": frame },
                  { "kind": "wifi", "value": "available", "quote": "wifi",
                    "owner": "business", "certainty": "clear", "box": frame }],
        "notices": [],
    })
}

fn values(ticket: &Ticket) -> Vec<(&str, Option<&str>, Decision)> {
    let mut all: Vec<_> = ticket
        .changes
        .iter()
        .map(|change| {
            (
                change.key.as_str(),
                change.value.as_deref(),
                change.decision,
            )
        })
        .collect();
    all.sort_by_key(|(key, ..)| *key);
    all
}

use Decision::{Accepted, Pending, Rejected};

#[tokio::test]
async fn a_clear_match_goes_straight_to_review() {
    let shop = json!({ "shop": "massage", "name": "Tao", "opening_hours": "Mo-Fr 09:00-17:00" });
    let places = [
        place(1, 0.0, json!({ "amenity": "bench" })),
        place(2, 0.001, shop),
    ];
    let service = Service::new(&places, json!({ "p001": 0.97, "none": 0.03 }), "same").await;
    let id = service.add(1, &sign("Tao", "10:00")).await;
    let ticket = service.found(&id).await;
    assert_eq!(
        (ticket.state, ticket.outcome()),
        (TicketState::NeedsReview, Outcome::Changes)
    );
    let place = ticket.place.as_ref().unwrap();
    assert!(place.by_app && place.answer == PlaceAnswer::Same);
    assert_eq!(place.object.unwrap().to_string(), "node/2");
    assert_eq!(place.tags["name"], "Tao");
    assert_eq!(
        values(&ticket),
        [
            ("check_date", Some("2026-12-20"), Accepted),
            ("check_date:opening_hours", Some("2026-12-20"), Accepted),
            ("internet_access", Some("wlan"), Rejected),
            ("opening_hours", Some("Mo-Fr 10:00-17:00"), Pending),
            ("phone", Some("+48 22 668 60 06"), Pending),
        ]
    );
    let hours = ticket
        .changes
        .iter()
        .find(|c| c.key == "opening_hours")
        .unwrap();
    let opens = |rules: &Option<Vec<HoursRule>>| {
        let rules = rules.as_ref().unwrap();
        (rules[0].days.len(), rules[0].intervals[0].open.clone())
    };
    assert_eq!(opens(&hours.old_hours), (5, "09:00".into()));
    assert_eq!(opens(&hours.new_hours), (5, "10:00".into()));
    let suggestion = ticket.suggestion.unwrap();
    assert_eq!(suggestion.places.len(), 1, "a bench is no business");
    assert_eq!(suggestion.places[0].chance, Some(0.97));
    assert_eq!(suggestion.places[0].same_hours, Some(false));

    // What the model was asked: the sign and the place, but not where the photo was taken.
    let question = service.world.questions.lock().unwrap()[0].to_string();
    assert!(
        question.contains("Tao; massage shop; hours Mo-Fr 09:00-17:00; 0 m away"),
        "{question}"
    );
    assert!(!question.contains("52.37") && !question.contains("someone"));
}

#[tokio::test]
async fn nothing_around_a_walk_is_read_twice() {
    let near = place(1, 0.001, json!({ "shop": "massage", "name": "Tao" }));
    let far = place(2, 0.004, json!({ "shop": "massage", "name": "Zen" }));
    let service = Service::new(
        std::slice::from_ref(&near),
        json!({ "p001": 0.99, "none": 0.01 }),
        "same",
    )
    .await;
    let queries = || service.world.queries.lock().unwrap().clone();
    let first = service.add(1, &sign("Tao", "10:00")).await;
    service.found(&first).await;
    // The next door, about 20 metres away.
    let second = service.add_at(2, 0.0012, &sign("Tao", "10:00")).await;
    service.found(&second).await;
    assert_eq!(queries().len(), 1);

    // Further away, only the new photo's surroundings are read. The others are not forgotten.
    service.world.map.lock().unwrap()["elements"] = json!([far]);
    let third = service.add(4, &sign("Zen", "10:00")).await;
    let third = service.found(&third).await;
    assert_eq!(third.place.unwrap().object.unwrap().to_string(), "node/2");
    assert_eq!(queries().len(), 2);
    assert_eq!(queries()[1].matches("[shop]").count(), 1);
    let (_, near_first) = service
        .call("GET", &format!("/tickets/{first}/places"), &Value::Null)
        .await;
    assert_eq!(near_first["places"][0]["tags"]["name"], "Tao");
}

#[tokio::test]
async fn the_mapper_decides_and_the_result_is_frozen() {
    let shop = json!({ "shop": "massage", "name": "Tao", "phone": "+48 22 111 11 11" });
    let places = [place(1, 0.001, shop)];
    let service = Service::new(&places, json!({ "p001": 0.99, "none": 0.01 }), "same").await;
    let id = service.add(1, &sign("Tao", "10:00")).await;
    service.found(&id).await;

    let (status, problem) = service.try_act(&id, "done", json!({})).await;
    assert_eq!((status, &problem["code"]), (409, &json!("undecided")));
    let wrong = json!({ "key": "opening_hours", "decision": "accepted", "value": "at noon" });
    assert_eq!(service.try_act(&id, "decision", wrong).await.0, 422);
    let own_kind = json!({ "key": "shop", "decision": "accepted" });
    assert_eq!(service.try_act(&id, "decision", own_kind).await.0, 422);
    let own =
        json!({ "key": "opening_hours", "decision": "accepted", "value": "Mo-Fr 10:00-18:00" });
    service.act(&id, "decision", own).await;
    // The number that is on the map already is no change.
    let same = json!({ "key": "phone", "decision": "accepted", "value": "+48 22 111 11 11" });
    let ticket = service.act(&id, "decision", same).await;
    assert_eq!(ticket.pending(), 0);
    let extra = json!({ "key": "internet_access", "decision": "accepted" });
    service.act(&id, "decision", extra).await;

    // An outdated screen cannot overwrite a newer decision.
    let old = json!({ "expected_revision": 3, "key": "phone", "decision": "accepted" });
    let (status, problem) = service
        .call("POST", &format!("/tickets/{id}/decision"), &old)
        .await;
    assert_eq!(
        (status, &problem["code"]),
        (409, &json!("revision_conflict"))
    );

    let ticket = service.act(&id, "done", json!({})).await;
    assert_eq!(
        ticket.outcome(),
        Outcome::NotSent,
        "no account is connected"
    );
    let mut tx = service.store.read().await.unwrap();
    let payload: String = sqlx::query_scalar("SELECT payload_json FROM approvals")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    drop(tx);
    let payload: Value = serde_json::from_str(&payload).unwrap();
    assert_eq!(
        (&payload["object"], &payload["version"]),
        (&json!("node/1"), &json!(3))
    );
    let sent: Vec<_> = payload["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["key"])
        .collect();
    assert_eq!(
        sent,
        [
            "opening_hours",
            "internet_access",
            "check_date",
            "check_date:opening_hours"
        ]
    );

    // From here on, it is on its way to the map.
    for (method, path) in [("POST", "/reopen"), ("POST", "/skip"), ("DELETE", "")] {
        let revision = service.ticket(&id).await.revision;
        let body = json!({ "expected_revision": revision });
        let path = format!("/tickets/{id}{path}?expected_revision={revision}");
        let (status, _) = service.call(method, &path, &body).await;
        assert_eq!(status, 409, "{method} {path}");
    }
}

#[tokio::test]
async fn a_doubtful_match_waits_for_the_mapper() {
    let places = [
        place(
            1,
            0.001,
            json!({ "shop": "massage", "name": "Tao", "phone": "+48 1" }),
        ),
        place(
            2,
            0.002,
            json!({ "shop": "books", "name": "Lira", "opening_hours": "Mo-Fr 10:00-17:00" }),
        ),
    ];
    let chances = json!({ "p001": 0.3, "p002": 0.1, "none": 0.6 });
    let service = Service::new(&places, chances, "not_listed").await;
    let id = service.add(1, &sign("Thaim", "10:00")).await;
    let ticket = service.found(&id).await;
    assert_eq!(
        (ticket.outcome(), ticket.place),
        (Outcome::NeedsChoice, None)
    );
    let suggestion = ticket.suggestion.unwrap();
    assert_eq!(suggestion.answer, Some(PlaceAnswer::New));
    assert_eq!(suggestion.kind.as_deref(), Some("shop=massage"));
    let (_, near) = service
        .call("GET", &format!("/tickets/{id}/places"), &Value::Null)
        .await;
    assert_eq!(near["places"][1]["object"], "node/2");
    assert_eq!(near["places"][1]["same_hours"], true);
    assert_eq!(
        near["places"][1]["hours"][0]["days"],
        json!(["Mo", "Tu", "We", "Th", "Fr"])
    );
    assert_eq!(near["places"][0]["same_hours"], Value::Null);

    // A new place needs a position.
    let (status, _) = service
        .try_act(&id, "place", json!({ "answer": "new" }))
        .await;
    assert_eq!(status, 422);
    let here = json!({ "answer": "new", "location": { "lat": 52.1, "lon": 4.9 } });
    let ticket = service.act(&id, "place", here).await;
    let place = ticket.place.as_ref().unwrap();
    assert_eq!(
        (place.object, place.kind.as_deref()),
        (None, Some("shop=massage"))
    );
    assert_eq!(place.location.unwrap().lat, 52.1);
    assert!(values(&ticket).contains(&("shop", Some("massage"), Pending)));

    // Changing one's mind starts over, but keeps decisions that still fit.
    let phone = json!({ "key": "phone", "decision": "accepted" });
    service.act(&id, "decision", phone).await;
    let other = json!({ "answer": "same", "object": "node/2", "kind": "amenity=cafe" });
    let ticket = service.act(&id, "place", other).await;
    let changes = values(&ticket);
    for expected in [
        // The mapper chose the kind, so that is no question.
        ("amenity", Some("cafe"), Accepted),
        ("shop", None, Accepted),
        ("name", Some("Thaim"), Pending),
        ("phone", Some("+48 22 668 60 06"), Accepted),
    ] {
        assert!(changes.contains(&expected), "{expected:?} in {changes:?}");
    }
    let unknown = json!({ "answer": "same", "object": "node/99" });
    let (status, problem) = service.try_act(&id, "place", unknown).await;
    assert_eq!((status, &problem["code"]), (409, &json!("unknown_place")));
}

#[tokio::test]
async fn another_name_is_never_settled_by_the_app() {
    let shop = json!({
        "shop": "butcher", "name": "Boucherie de Varsovie", "website": "https://boucherie.pl" });
    let places = [place(1, 0.001, shop)];
    let service = Service::new(&places, json!({ "p001": 0.99, "none": 0.01 }), "same").await;
    let id = service.add(1, &sign("Buczeria", "10:00")).await;
    let ticket = service.found(&id).await;
    assert_eq!(ticket.outcome(), Outcome::NeedsChoice);
    assert_eq!(ticket.suggestion.unwrap().answer, Some(PlaceAnswer::Same));
    let same = json!({ "answer": "same", "object": "node/1" });
    let ticket = service.act(&id, "place", same).await;
    let of_name = |ticket: &Ticket| -> Vec<_> {
        let all = values(ticket).into_iter();
        let all = all.filter(|(key, ..)| ["name", "shop", "website"].contains(key));
        all.map(|(key, _, decision)| (key.to_owned(), decision))
            .collect()
    };
    let each = |name, others| {
        [("name", name), ("shop", others), ("website", others)]
            .map(|(key, decision)| (key.to_owned(), decision))
    };
    assert_eq!(of_name(&ticket), each(Pending, Pending));

    // Without the new name, there is no reason to doubt the rest.
    let name = |decision: &str| json!({ "key": "name", "decision": decision });
    let ticket = service.act(&id, "decision", name("rejected")).await;
    assert_eq!(of_name(&ticket), each(Rejected, Rejected));
    let ticket = service.act(&id, "decision", name("accepted")).await;
    assert_eq!(of_name(&ticket), each(Accepted, Pending));
    // Saying it again takes nothing back.
    let keep = json!({ "key": "website", "decision": "rejected" });
    service.act(&id, "decision", keep).await;
    let ticket = service.act(&id, "decision", name("accepted")).await;
    let website = ("website".to_owned(), Rejected);
    assert!(of_name(&ticket).contains(&website));
}

#[tokio::test]
async fn edits_of_older_rules_are_made_again() {
    let shop = json!({ "shop": "massage", "name": "Tao", "opening_hours": "Mo-Fr 09:00-17:00" });
    let places = [place(1, 0.001, shop)];
    let service = Service::new(&places, json!({ "p001": 0.99, "none": 0.01 }), "same").await;
    let id = service.add(1, &sign("Tao", "10:00")).await;
    service.found(&id).await;
    let phone = json!({ "key": "phone", "decision": "accepted" });
    let before = service.act(&id, "decision", phone).await;
    assert_eq!(review::refresh(&service.store, 9).await.unwrap(), 0);

    // Older rules accepted clear hours by themselves.
    let mut tx = service.store.write().await.unwrap();
    for sql in [
        "UPDATE edits SET rules_version = 1",
        "UPDATE changes SET decision = 'accepted', decided_by = 'app'
         WHERE tag_key = 'opening_hours'",
    ] {
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
    }
    tx.commit().await.unwrap();
    assert_eq!(review::refresh(&service.store, 9).await.unwrap(), 1);
    let after = service.ticket(&id).await;
    assert_eq!(values(&after), values(&before));
    assert!(after.revision > before.revision);
    assert_eq!(review::refresh(&service.store, 9).await.unwrap(), 0);
}

#[tokio::test]
async fn a_failing_map_server_is_asked_again_and_then_explained() {
    let service = Service::new(&[], json!({}), "same").await;
    *service.world.map.lock().unwrap() =
        json!({ "elements": [], "remark": "runtime error: out of memory" });
    let id = service.add(1, &sign("Tao", "10:00")).await;
    let ticket = service.found(&id).await;
    assert!(ticket.stuck);
    assert_eq!(
        ticket.problem.as_deref(),
        Some("The map data service did not answer.")
    );
    assert_eq!(service.world.queries.lock().unwrap().len(), 4);

    // With no business nearby, only the kind is asked.
    *service.world.map.lock().unwrap() = json!({ "elements": [] });
    let (status, _) = service
        .call("POST", &format!("/tickets/{id}/retry"), &json!({}))
        .await;
    assert_eq!(status, 204);
    let ticket = service.found(&id).await;
    assert_eq!(ticket.suggestion.unwrap().answer, Some(PlaceAnswer::New));
    let question = service.world.questions.lock().unwrap()[0]["input"]["questions"].clone();
    assert!(question["place"].is_null() && question["kind"].is_object());
}

#[tokio::test]
async fn moving_the_photo_searches_again() {
    let places = [place(1, 0.001, json!({ "shop": "massage", "name": "Tao" }))];
    let service = Service::new(&places, json!({ "p001": 0.99, "none": 0.01 }), "same").await;
    let id = service.add(1, &sign("Tao", "10:00")).await;
    service.found(&id).await;
    let far = json!({ "location": { "lat": 50.0, "lon": 20.0 } });
    let ticket = service.act(&id, "location", far).await;
    assert_eq!((ticket.state, ticket.place), (TicketState::Working, None));
    let ticket = service.found(&id).await;
    assert_eq!(ticket.location.unwrap().lat, 50.0);
    assert_eq!(
        ticket.outcome(),
        Outcome::NeedsChoice,
        "nothing is near the new position"
    );
    let (_, body) = service
        .call("GET", &format!("/walks/{WALK}"), &Value::Null)
        .await;
    let walk: WalkDetail = serde_json::from_value(body).unwrap();
    assert_eq!((walk.walk.to_check_count, walk.walk.unread_count), (1, 0));
}

#[tokio::test]
async fn two_photos_do_not_add_the_same_place_twice() {
    let service = Service::new(&[], json!({ "none": 1.0 }), "not_listed").await;
    let mut ids = Vec::new();
    for (n, name) in [(1, "Thaim"), (2, "THAIM"), (3, "Lira")] {
        let id = service.add(n, &sign(name, "10:00")).await;
        service.found(&id).await;
        let here =
            json!({ "answer": "new", "location": { "lat": 52.1, "lon": 4.9 + n as f64 * 0.0001 } });
        let ticket = service.act(&id, "place", here).await;
        for change in ticket.changes.iter().filter(|c| c.decision == Pending) {
            let accept = json!({ "key": change.key, "decision": "accepted" });
            service.act(&id, "decision", accept).await;
        }
        ids.push(id);
    }
    service.act(&ids[0], "done", json!({})).await;
    let (status, problem) = service.try_act(&ids[1], "done", json!({})).await;
    assert_eq!(status, 422, "{problem}");
    service.act(&ids[2], "done", json!({})).await;
}

#[tokio::test]
async fn a_decision_that_is_repeated_counts_once() {
    let shop = json!({ "shop": "massage", "name": "Tao", "phone": "+48 22 111 11 11" });
    let places = [place(1, 0.001, shop)];
    let service = Service::new(&places, json!({ "p001": 0.99, "none": 0.01 }), "same").await;
    let id = service.add(1, &sign("Tao", "10:00")).await;
    let start = service.found(&id).await.revision;
    let ids: Vec<_> = (0..9).map(|_| app::new_id()).collect();
    let send = async |command: &str, n: usize, mut body: Value, revision: i64| {
        body["expected_revision"] = json!(revision);
        let method = if command == "location" { "PUT" } else { "POST" };
        let path = format!("/tickets/{id}/{command}");
        service.send(method, &path, &body, Some(&ids[n])).await
    };
    let count = async |sql: &'static str| -> i64 {
        let mut tx = service.store.read().await.unwrap();
        sqlx::query_scalar(sql).fetch_one(&mut *tx).await.unwrap()
    };

    // Every kind of decision, each sent again after its answer got lost.
    let same = json!({ "answer": "same", "object": "node/1" });
    let decide = |key: &str| json!({ "key": key, "decision": "rejected" });
    let mut revision = start;
    for (n, (command, body)) in [
        ("place", same),
        ("skip", json!({})),
        ("reopen", json!({})),
        ("decision", decide("phone")),
        ("decision", decide("opening_hours")),
        ("done", json!({})),
    ]
    .into_iter()
    .enumerate()
    {
        let (status, after, first) = send(command, n, body.clone(), revision).await;
        assert_eq!((status, after), (200, Some(revision + 1)), "{first}");
        let again = send(command, n, body, revision).await;
        assert_eq!(again, (200, after, first), "{command}");
        revision += 1;
    }
    assert_eq!(service.ticket(&id).await.revision, revision);
    assert_eq!(count("SELECT count(*) FROM approvals").await, 1);
    let events = "SELECT count(*) FROM ticket_events WHERE kind IN ('skip', 'reopen', 'done')";
    assert_eq!(count(events).await, 3);

    // It also succeeds when much has happened since, and says which revision it had led to.
    let (status, after, ticket) = send("skip", 1, json!({}), start + 1).await;
    assert_eq!((status, after), (200, Some(start + 2)));
    assert_eq!(ticket["revision"], json!(revision));
    // Another decision at that revision is a real conflict.
    let (status, after, problem) = send("reopen", 6, json!({}), start + 2).await;
    assert_eq!((status, after), (409, None));
    assert_eq!(problem["code"], "revision_conflict");
    // What was refused did not happen, so it is refused again.
    let again = send("reopen", 6, json!({}), start + 2).await;
    assert_eq!(again, (409, None, problem));

    let path = format!("/tickets/{id}/skip");
    let body = json!({ "expected_revision": revision });
    let (status, _, problem) = service.send("POST", &path, &body, Some("x")).await;
    assert_eq!(
        (status, &problem["code"]),
        (400, &json!("malformed_request"))
    );
}

#[tokio::test]
async fn the_ids_of_decisions_belong_to_a_ticket() {
    let service = Service::new(&[], json!({ "none": 1.0 }), "same").await;
    let first = service.add(1, &sign("Tao", "10:00")).await;
    let second = service.add(2, &sign("Zen", "11:00")).await;
    let command = app::new_id();
    let mut revisions = Vec::new();
    for id in [&first, &second] {
        let revision = service.found(id).await.revision;
        let body = json!({ "expected_revision": revision });
        let path = format!("/tickets/{id}/skip");
        let (status, after, _) = service.send("POST", &path, &body, Some(&command)).await;
        assert_eq!((status, after), (200, Some(revision + 1)));
        assert_eq!(service.ticket(id).await.state, TicketState::Skipped);
        revisions.push(revision + 1);
    }
    // They go with their ticket.
    let path = format!("/tickets/{first}?expected_revision={}", revisions[0]);
    let remove = async || {
        service
            .send("DELETE", &path, &Value::Null, Some(&command))
            .await
    };
    assert_eq!(remove().await.0, 204);
    assert_eq!(
        remove().await.0,
        404,
        "the phone knows that it is gone then"
    );
    let mut tx = service.store.read().await.unwrap();
    let left: Vec<String> = sqlx::query_scalar("SELECT ticket_id FROM handled_commands")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(left, [second]);
}

/// Millionths of a dollar that the mapper has spent.
async fn spent(service: &Service) -> i64 {
    let mut tx = service.store.read().await.unwrap();
    let running: i64 = sqlx::query_scalar("SELECT count(*) FROM ai_reservations")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(running, 0);
    sqlx::query_scalar("SELECT spent FROM ai_budgets WHERE osm_id = 7")
        .fetch_one(&mut *tx)
        .await
        .unwrap()
}

#[tokio::test]
async fn without_a_budget_the_mapper_still_chooses_and_publishes() {
    let shop = json!({ "shop": "massage", "name": "Tao" });
    let places = [place(1, 0.001, shop)];
    let service = Service::new(&places, json!({ "p001": 0.99, "none": 0.01 }), "same").await;
    let id = service.add(1, &sign("Tao", "10:00")).await;
    let found = service.found(&id).await;
    assert!(found.place.is_some() && !found.suggestion.unwrap().no_budget);
    let asked = || service.world.questions.lock().unwrap().len();
    assert_eq!((asked(), spent(&service).await), (1, 397));

    // Moving the photo asks again.
    let there = |north: f64| json!({ "location": { "lat": PLACE.0 + north, "lon": PLACE.1 } });
    service.act(&id, "location", there(0.0011)).await;
    service.found(&id).await;
    assert_eq!((asked(), spent(&service).await), (2, 794));

    // Not enough for another search.
    let mut tx = service.store.write().await.unwrap();
    sqlx::query("UPDATE ai_budgets SET spent = 12200")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    service.act(&id, "location", there(0.0012)).await;
    let ticket = service.found(&id).await;
    assert_eq!((asked(), spent(&service).await), (2, 12_200));
    assert_eq!(ticket.state, TicketState::NeedsChoice);
    let suggestion = ticket.suggestion.unwrap();
    assert!(suggestion.no_budget && suggestion.answer.is_none());
    assert_eq!(suggestion.places[0].object.to_string(), "node/1");
    let body = json!({ "answer": "same", "object": suggestion.places[0].object });
    let ticket = service.act(&id, "place", body).await;
    assert_eq!(ticket.state, TicketState::NeedsReview);
    for change in &ticket.changes {
        let body = json!({ "key": change.key, "decision": "accepted" });
        service.act(&id, "decision", body).await;
    }
    let done = service.act(&id, "done", json!({})).await;
    assert_eq!(done.state, TicketState::Ready);
}

#[tokio::test]
async fn the_phone_learns_which_houses_are_around_a_photo() {
    let at = |north: f64, east: f64| json!({ "lat": PLACE.0 + north, "lon": PLACE.1 + east });
    let corners = [
        at(-1e-4, -1e-4),
        at(1e-4, -1e-4),
        at(1e-4, 1e-4),
        at(-1e-4, 1e-4),
        at(-1e-4, -1e-4),
    ];
    let house = json!({ "type": "way", "id": 9, "geometry": corners,
        "tags": { "building": "yes", "addr:street": "Sea Lane", "addr:housenumber": "4" } });
    let far = json!({ "type": "node", "id": 8, "lat": PLACE.0 + 0.0035, "lon": PLACE.1,
        "tags": { "addr:street": "Sea Lane", "addr:housenumber": "99" } });
    let shop = place(1, 0.0, json!({ "shop": "tea", "name": "Tea" }));
    let service = Service::new(&[shop, house, far], json!({ "none": 1.0 }), "not_listed").await;
    let id = service.add_at(0, 0.0, &sign("Tea", "09:00")).await;
    let ticket = service.found(&id).await;
    let path = format!("/tickets/{id}/places");
    let (status, near) = service.call("GET", &path, &Value::Null).await;
    assert_eq!(status, 200);
    let near: Places = serde_json::from_value(near).unwrap();
    assert_eq!(near.places.len(), 1, "a house is no business");
    let addresses = near.addresses.unwrap();
    assert_eq!(addresses.houses.buildings.len(), 1);
    assert!(addresses.houses.points.is_empty(), "too far away");
    let found = addresses.at(ticket.location.unwrap());
    assert_eq!(found, Some(PinAddress::One("Sea Lane 4".into())));

    // Surroundings from before the app asked for houses. They are read again for the next photo.
    let mut tx = service.store.write().await.unwrap();
    sqlx::query("UPDATE osm_areas SET houses_json = NULL")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let (_, near) = service.call("GET", &path, &Value::Null).await;
    assert_eq!(near["addresses"], Value::Null);
    let next = service.add_at(1, 1e-5, &sign("Tea", "09:00")).await;
    service.found(&next).await;
    let (_, near) = service.call("GET", &path, &Value::Null).await;
    assert_eq!(near["addresses"]["buildings"][0]["address"], "Sea Lane 4");
    assert_eq!(service.world.queries.lock().unwrap().len(), 2);
}
