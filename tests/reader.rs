//! Reading photos in the background, with a fake vision model.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    collections::VecDeque,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit, State},
    http::{HeaderMap, Request, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
};
use base64::{Engine, prelude::BASE64_STANDARD};
use common::{PLACE, WALK};
use http_body_util::BodyExt;
use pinhole::{
    api::{self, Context},
    app,
    budget::{Budget, Use},
    config::Config,
    gateway::Gateway,
    images,
    queue::Queue,
    reader::Reader,
    store::{
        Store,
        budgets::{self, Reserved},
        jobs,
        photos::NewPhoto,
        users,
    },
};
use pinhole_api::{Account, Day, Owner, ReadingState, Ticket, WalkDetail};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{net::TcpListener, sync::Notify, task::JoinSet, time::sleep};
use tower::ServiceExt;

const SIGN: &[u8] = include_bytes!("data/sign-rotated-gps.jpg");
const MODEL: &str = "meta/muse-ember-1.1";

#[derive(Default)]
struct Fake {
    /// Status and body, in order. The last one repeats.
    answers: Mutex<VecDeque<(u16, Value)>>,
    requests: Mutex<Vec<(HeaderMap, Value)>>,
    /// Never answers while this is true.
    hangs: Mutex<bool>,
}

async fn answer(
    State(fake): State<Arc<Fake>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    fake.requests.lock().unwrap().push((headers, body));
    if *fake.hangs.lock().unwrap() {
        sleep(Duration::from_secs(60)).await;
    }
    let mut answers = fake.answers.lock().unwrap();
    let next = if answers.len() > 1 {
        answers.pop_front()
    } else {
        answers.front().cloned()
    };
    let (status, body) = next.unwrap();
    (StatusCode::from_u16(status).unwrap(), Json(body)).into_response()
}

fn facts() -> Value {
    let frame = json!({ "left": 100, "top": 200, "right": 500, "bottom": 400 });
    json!({
        "name": { "value": "Bakkerij", "quote": "BAKKERIJ", "certainty": "clear", "box": frame },
        "category": "bakery",
        "hours": { "quote": "ma-vr 9-17.30", "certainty": "unsure", "box": frame, "not_representable": null,
            "rules": [{ "days": ["Mo", "Tu"], "closed": false,
                        "intervals": [{ "open": "9:00", "close": "17:30" }] }] },
        "facts": [{ "kind": "phone", "value": "22 668 60 06", "quote": "22 668 60 06",
                    "owner": "someone_else", "certainty": "clear", "box": frame }],
        "notices": [{ "quote": "24 december gesloten", "about": "holiday" }],
    })
}

fn chat(content: &str) -> Value {
    json!({ "id": "r-1", "choices": [{ "finish_reason": "stop", "message": { "content": content } }],
            "usage": { "prompt_tokens": 5000, "completion_tokens": 1200 } })
}

struct Service {
    _dir: TempDir,
    store: Arc<Store>,
    router: Router,
    wake: Arc<Notify>,
    fake: Arc<Fake>,
    url: String,
    reading: JoinSet<()>,
    _server: JoinSet<()>,
    budget: Budget,
}

/// Enough for this many photos.
fn budget(photos: i64) -> Budget {
    let mut budget = Config::default().budget().unwrap();
    budget.per_user = photos * budget.to_reserve(Use::ReadPhoto);
    budget
}

impl Service {
    async fn new(answers: impl IntoIterator<Item = (u16, Value)>) -> Self {
        let fake = Arc::new(Fake::default());
        fake.answers.lock().unwrap().extend(answers);
        let routes = Router::new()
            .route("/v1/chat/completions", post(answer))
            .route("/v1/messages", post(answer))
            .layer(DefaultBodyLimit::disable())
            .with_state(Arc::clone(&fake));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let mut server = JoinSet::new();
        server.spawn(async move { axum::serve(listener, routes).await.unwrap() });

        let (dir, store) = common::store().await;
        let store = Arc::new(store);
        let context = Arc::new(Context::new(Arc::clone(&store), &Config::default()).unwrap());
        app::put_walk(&store, common::ME, WALK, None, app::now())
            .await
            .unwrap();
        Self {
            _dir: dir,
            wake: Arc::clone(&context.wake),
            router: api::router(context),
            store,
            fake,
            url,
            reading: JoinSet::new(),
            _server: server,
            budget: budget(100),
        }
    }

    fn start_with(&mut self, model: &str) {
        let gateway = Gateway::new(&self.url, "gw", "secret").unwrap();
        let queue = Queue {
            store: Arc::clone(&self.store),
            work: Reader {
                store: Arc::clone(&self.store),
                gateway,
                model: model.into(),
                budget: self.budget,
            },
            wake: Arc::clone(&self.wake),
            pauses: vec![Duration::from_millis(20); 3],
            rest: Duration::from_millis(20),
        };
        self.reading.spawn(queue.run());
    }

    fn start(&mut self) {
        self.start_with(MODEL);
    }

    async fn call(&self, method: &str, path: &str, body: impl Into<Body>) -> (StatusCode, Vec<u8>) {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"))
            .header("host", "localhost")
            .header("authorization", common::BEARER)
            .body(body.into())
            .unwrap();
        let address: SocketAddr = "127.0.0.1:1".parse().unwrap();
        request.extensions_mut().insert(ConnectInfo(address));
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        (
            status,
            response
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
    }

    async fn add(&self, photo: &[u8]) {
        let (status, _) = self
            .call("POST", &format!("/walks/{WALK}/photos"), photo.to_vec())
            .await;
        assert_eq!(status, StatusCode::CREATED);
    }

    async fn tickets(&self) -> Vec<Ticket> {
        let (_, body) = self.call("GET", &format!("/walks/{WALK}"), "").await;
        serde_json::from_slice::<WalkDetail>(&body).unwrap().tickets
    }

    /// The first ticket, once reading it has come this far.
    async fn until(&self, state: ReadingState) -> Ticket {
        for _ in 0..3000 {
            let ticket = self.tickets().await.remove(0);
            if ticket.reading == state {
                return ticket;
            }
            sleep(Duration::from_millis(10)).await;
        }
        panic!("never {state:?}: {:?}", self.tickets().await);
    }

    async fn rows(&self, sql: &'static str) -> Vec<(String, i64)> {
        let mut tx = self.store.read().await.unwrap();
        sqlx::query_as(sql).fetch_all(&mut *tx).await.unwrap()
    }

    async fn account(&self) -> Account {
        let (_, body) = self.call("GET", "/account", "").await;
        serde_json::from_slice(&body).unwrap()
    }

    /// Adds plain pictures to a walk without uploading them.
    async fn add_plain(&self, walk: &str, shades: std::ops::Range<u8>) -> Vec<app::Added> {
        let mut added = Vec::new();
        for shade in shades {
            let photo = plain(shade);
            let photo = app::add_photo(&self.store, walk, &photo, app::now()).await;
            added.push(photo.unwrap());
        }
        self.wake.notify_waiters();
        added
    }

    /// Waits until the database has these rows, and makes sure that they stay. All tests take turns to
    /// decode photos, so on a busy computer this takes long.
    async fn settles(&self, sql: &'static str, expected: &[(&str, i64)]) {
        let expected: Vec<_> = expected
            .iter()
            .map(|(a, n)| ((*a).to_owned(), *n))
            .collect();
        for _ in 0..3000 {
            if self.rows(sql).await == expected {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        sleep(Duration::from_millis(200)).await;
        assert_eq!(self.rows(sql).await, expected);
    }

    fn requests(&self) -> usize {
        self.fake.requests.lock().unwrap().len()
    }
}

fn plain(shade: u8) -> NewPhoto {
    let picture = image::RgbImage::from_pixel(8, 6, image::Rgb([shade, 0, 0]));
    images::prepare(common::png(&picture.into()), None).unwrap()
}

/// By OpenStreetMap's number of the mapper. Mine is 7, and Anna's is 42.
const SPENT: &str = "SELECT cast(osm_id AS TEXT), spent FROM ai_budgets ORDER BY 1";
const RESERVED: &str = "SELECT cast(osm_id AS TEXT), count(*) FROM ai_reservations GROUP BY 1";
/// What the answers of `chat` cost: (5000 × 0.07 + 1200 × 0.35) × 1.05.
const COST: i64 = 809;
/// What a photo costs on average.
const ESTIMATE: i64 = 835;
const HERS: &str = "0193f0c2-0000-7000-8000-000000000009";
const READINGS: &str = "SELECT coalesce(error_code, status), count(*) FROM readings GROUP BY 1";
const JOBS: &str = "SELECT kind || ' ' || status, count(*) FROM jobs GROUP BY 1";

#[tokio::test]
async fn reading_finishes_while_the_next_upload_is_still_open() {
    let mut service = Service::new([(200, chat(&facts().to_string()))]).await;
    service.start();
    service.add(SIGN).await;

    // Hold the second request open after its first bytes reach the server.
    let path = format!("/walks/{WALK}/photos");
    let slow = Body::from(&SIGN[..10]).with_trailers(std::future::pending());
    tokio::select! {
        biased;
        _ = service.call("POST", &path, Body::new(slow)) => panic!("upload ended early"),
        ticket = service.until(ReadingState::Done) => assert!(!ticket.facts.is_empty()),
    }
}

#[tokio::test]
async fn an_added_photo_is_read_and_its_facts_appear() {
    let mut service = Service::new([(200, chat(&facts().to_string()))]).await;
    service.start();
    let before = std::time::Instant::now();
    service.add(SIGN).await;
    let ticket = service.until(ReadingState::Done).await;
    assert!(
        before.elapsed() < Duration::from_secs(20),
        "it does not wait for the next nap"
    );
    let kinds: Vec<_> = ticket.facts.iter().map(|fact| fact.kind.as_str()).collect();
    assert_eq!(kinds, ["name", "category", "hours", "phone", "notice"]);
    let [name, _, hours, phone, notice] = &ticket.facts[..] else {
        unreachable!()
    };
    assert_eq!(
        (name.text.as_deref(), name.quote.as_deref()),
        (Some("Bakkerij"), Some("BAKKERIJ"))
    );
    let area = name.area.unwrap();
    assert!((area.x - 0.1).abs() < 1e-9 && (area.h - 0.2).abs() < 1e-9);
    let rule = &hours.hours.as_ref().unwrap()[0];
    assert_eq!(
        (&rule.days[..], rule.intervals[0].open.as_str()),
        (&[Day::Mo, Day::Tu][..], "09:00")
    );
    assert!(!hours.certain && name.certain);
    assert_eq!((phone.owner, notice.temporary), (Owner::SomeoneElse, true));
    assert_eq!((ticket.problem, ticket.revision), (None, 2));
    // The next step is waiting for its turn.
    assert_eq!(
        service.rows(JOBS).await,
        [
            ("find_place queued".into(), 1),
            ("read_photos succeeded".into(), 1)
        ]
    );
    assert_eq!(
        service
            .rows("SELECT provider_request_id, input_tokens FROM readings")
            .await,
        [("r-1".into(), 5000)]
    );
}

#[tokio::test]
async fn the_request_has_no_metadata_and_asks_not_to_be_logged() {
    for (model, path) in [
        (MODEL, "messages.1.content.0.image_url.url"),
        (
            "anthropic/claude-haiku-5.5",
            "messages.0.content.0.source.data",
        ),
    ] {
        let text = facts().to_string();
        let claude = json!({ "id": "m-1", "stop_reason": "end_turn", "content": [{ "type": "text", "text": text }],
                             "usage": { "input_tokens": 5000, "output_tokens": 1200 } });
        let reply = if model == MODEL { chat(&text) } else { claude };
        let mut service = Service::new([(200, reply)]).await;
        service.start_with(model);
        service.add(SIGN).await;
        service.until(ReadingState::Done).await;
        let requests = service.fake.requests.lock().unwrap();
        let (headers, body) = &requests[0];
        for (name, value) in [
            ("authorization", "Bearer secret"),
            ("cf-aig-gateway-id", "gw"),
            ("cf-aig-collect-log-payload", "false"),
        ] {
            assert_eq!(headers[name], value);
        }
        assert_eq!(body["model"], model);
        let image = path
            .split('.')
            .fold(body, |value, key| match key.parse::<usize>() {
                Ok(index) => &value[index],
                Err(_) => &value[key],
            });
        let image = image
            .as_str()
            .unwrap()
            .trim_start_matches("data:image/jpeg;base64,");
        let sent = images::prepare(BASE64_STANDARD.decode(image).unwrap(), None).unwrap();
        assert_eq!((sent.exif_location, sent.captured_local), (None, None));
        let original = images::prepare(SIGN.to_vec(), None).unwrap();
        assert_eq!(
            sent.width > sent.height,
            original.width > original.height,
            "upright"
        );
        let (lat, _) = original.exif_location.unwrap();
        assert!(!body.to_string().contains(&format!("{lat:.2}")));
    }
}

#[tokio::test]
async fn an_outage_is_survived() {
    let mut service = Service::new([
        (503, json!({})),
        (429, json!({})),
        (200, chat(&facts().to_string())),
    ])
    .await;
    service.start();
    service.add(SIGN).await;
    let ticket = service.until(ReadingState::Done).await;
    assert_eq!((ticket.facts.len(), ticket.problem), (5, None));
    let readings = service.rows(READINGS).await;
    assert_eq!(
        readings,
        [
            ("ai_limit".into(), 1),
            ("succeeded".into(), 1),
            ("unavailable".into(), 1)
        ]
    );
    // Only the answer cost something.
    assert_eq!(service.rows(SPENT).await, [("7".into(), COST)]);
    assert_eq!(service.rows(RESERVED).await, []);
}

#[tokio::test]
async fn a_failure_is_explained_and_can_be_retried() {
    for (reply, tries, words) in [
        ((400, json!({ "error": "no" })), 1, "Something went wrong"),
        ((200, chat("nonsense")), 2, "unusable answer"),
        ((503, json!({})), 4, "did not answer"),
    ] {
        let mut service = Service::new([reply]).await;
        service.start();
        service.add(SIGN).await;
        let ticket = service.until(ReadingState::Failed).await;
        assert!(
            ticket.problem.as_ref().unwrap().contains(words),
            "{ticket:?}"
        );
        assert!(ticket.problem_is_error, "nothing goes on by itself");
        assert_eq!(service.requests(), tries);

        *service.fake.answers.lock().unwrap() = [(200, chat(&facts().to_string()))].into();
        let retry = format!("/tickets/{}/retry", ticket.id);
        assert_eq!(
            service.call("POST", &retry, "").await.0,
            StatusCode::NO_CONTENT
        );
        assert_eq!(service.until(ReadingState::Done).await.facts.len(), 5);
        assert_eq!(
            service.call("POST", &retry, "").await.0,
            StatusCode::CONFLICT
        );
    }
}

#[tokio::test]
async fn a_reading_that_was_cut_off_starts_over() {
    let mut service = Service::new([(200, chat(&facts().to_string()))]).await;
    *service.fake.hangs.lock().unwrap() = true;
    service.start();
    service.add(SIGN).await;
    service.until(ReadingState::Reading).await;
    while service.requests() == 0 {
        sleep(Duration::from_millis(5)).await;
    }
    // The service stops in the middle, and starts again.
    service.reading.shutdown().await;
    *service.fake.hangs.lock().unwrap() = false;
    let mut tx = service.store.write().await.unwrap();
    assert_eq!(jobs::interrupt(&mut tx, app::now()).await.unwrap(), 1);
    assert_eq!(jobs::recover(&mut tx, app::now()).await.unwrap(), 0);
    tx.commit().await.unwrap();
    service.until(ReadingState::Waiting).await;
    service.start();
    assert_eq!(service.until(ReadingState::Done).await.facts.len(), 5);
    assert_eq!(
        service.rows(READINGS).await,
        [("interrupted".into(), 1), ("succeeded".into(), 1)]
    );
    // The first request may have cost money, together with its place.
    let lost = service.budget.to_reserve(Use::ReadPhoto);
    assert_eq!(service.rows(SPENT).await, [("7".into(), lost + COST)]);
    assert_eq!(service.rows(RESERVED).await, []);
}

#[tokio::test]
async fn a_spend_cap_is_waited_for() {
    // As in the documentation of Cloudflare AI Gateway. More often than a failure is tried again.
    let cap = json!({ "success": false, "error": { "message": "Spending limit exceeded",
                      "bucket": "b", "spent": 5.01, "limit": 5 } });
    let credits =
        json!({ "error": [{ "code": 2052, "message": "Insufficient unified billing balance" }] });
    let no_billing =
        json!({ "error": [{ "code": 2049, "message": "Insufficient balance; add money" }] });
    let refusals = std::iter::repeat_n((429, cap), 6);
    let refusals = refusals.chain([(402, credits), (403, no_billing)]);
    let answers = refusals.chain([(200, chat(&facts().to_string()))]);
    let mut service = Service::new(answers).await;
    service.start();
    service.add(SIGN).await;
    assert_eq!(service.until(ReadingState::Done).await.facts.len(), 5);
    assert_eq!(service.requests(), 9);
    let attempts = "SELECT status, attempts FROM jobs WHERE kind = 'read_photos'";
    assert_eq!(service.rows(attempts).await, [("succeeded".into(), 1)]);
    assert_eq!(service.rows(SPENT).await, [("7".into(), COST)]);
}

#[tokio::test]
async fn what_may_have_cost_money_is_charged() {
    let without_tokens = json!({ "choices": chat(&facts().to_string())["choices"] });
    for (reply, tries, spent) in [
        ((200, without_tokens), 1, ESTIMATE),
        // Unusable, but paid.
        ((200, chat("nonsense")), 2, 2 * COST),
        // The model may have been done when the gateway stopped waiting.
        ((504, json!({})), 4, 4 * ESTIMATE),
        ((503, json!({})), 4, 0),
        ((400, json!({})), 1, 0),
    ] {
        let mut service = Service::new([reply]).await;
        service.start();
        service.add(SIGN).await;
        let jobs = "SELECT kind, count(*) FROM jobs WHERE kind = 'read_photos'
                    AND status IN ('succeeded', 'failed') GROUP BY 1";
        service.settles(jobs, &[("read_photos", 1)]).await;
        assert_eq!(service.requests(), tries);
        assert_eq!(service.rows(SPENT).await, [("7".into(), spent)]);
        assert_eq!(service.rows(RESERVED).await, []);
    }
}

#[tokio::test]
async fn a_photo_that_crashes_the_service_is_not_read_forever() {
    let mut service = Service::new([(200, chat(&facts().to_string()))]).await;
    *service.fake.hangs.lock().unwrap() = true;
    service.add(SIGN).await;
    for state in [ReadingState::Waiting, ReadingState::Failed] {
        service.start();
        service.until(ReadingState::Reading).await;
        service.reading.shutdown().await;
        // Nothing was written down before this start.
        let mut tx = service.store.write().await.unwrap();
        assert_eq!(jobs::recover(&mut tx, app::now()).await.unwrap(), 1);
        tx.commit().await.unwrap();
        service.until(state).await;
    }
    let ticket = service.tickets().await.remove(0);
    assert!(ticket.stuck && ticket.problem.unwrap().contains("stopped"));

    // The mapper can still try it again.
    *service.fake.hangs.lock().unwrap() = false;
    let retry = format!("/tickets/{}/retry", ticket.id);
    let (status, _) = service.call("POST", &retry, "").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    service.start();
    assert_eq!(service.until(ReadingState::Done).await.facts.len(), 5);
}

#[tokio::test]
async fn a_stored_photo_that_is_too_large_is_not_tried_again() {
    let mut service = Service::new([(200, chat(&facts().to_string()))]).await;
    let mut photo = common::photo(1, Some(PLACE));
    photo.original = common::jpeg_of_size(SIGN, 15_000, 15_000);
    app::add_photo(&service.store, WALK, &photo, app::now())
        .await
        .unwrap();
    service.start();
    let ticket = service.until(ReadingState::Failed).await;
    assert!(ticket.problem.unwrap().contains("too many pixels"));
    assert_eq!(service.requests(), 0);
    assert_eq!(service.rows(JOBS).await, [("read_photos failed".into(), 1)]);
}

/// They were accepted before, so some can still be waiting.
#[tokio::test]
async fn a_photo_without_a_location_is_not_read() {
    let mut service = Service::new([(200, chat(&facts().to_string()))]).await;
    service.add_plain(WALK, 0..1).await;
    let mut tx = service.store.write().await.unwrap();
    sqlx::query("UPDATE tickets SET lat = NULL, lon = NULL, location_source = NULL")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    service.start();
    let ticket = service.until(ReadingState::Failed).await;
    assert!(ticket.stuck && ticket.problem.unwrap().contains("no location"));
    assert_eq!(service.requests(), 0);
    assert!(service.rows(READINGS).await.is_empty());
}

#[tokio::test]
async fn a_deleted_ticket_needs_nothing() {
    let mut service = Service::new([(200, chat(&facts().to_string()))]).await;
    service.add_plain(WALK, 0..1).await;
    // Deleted while the model is thinking: the late answer must not break anything.
    *service.fake.hangs.lock().unwrap() = true;
    service.start();
    while service.requests() < 1 {
        sleep(Duration::from_millis(5)).await;
    }
    let ticket = service.tickets().await.remove(0);
    app::delete_ticket(&service.store, &ticket.id, 1)
        .await
        .unwrap();
    assert!(service.tickets().await.is_empty());
}

#[tokio::test]
async fn a_used_up_budget_stops_new_readings_until_there_is_more() {
    let mut service = Service::new([(200, chat(&facts().to_string()))]).await;
    for n in 0..4 {
        let mut photo = images::prepare(SIGN.to_vec(), None).unwrap();
        photo.sha256 = format!("{n:064}");
        app::add_photo(&service.store, WALK, &photo, app::now())
            .await
            .unwrap();
    }
    service.budget = budget(2);
    service.start();
    let jobs = [
        ("find_place queued", 2),
        ("read_photos queued", 2),
        ("read_photos succeeded", 2),
    ];
    service.settles(JOBS, &jobs).await;
    assert_eq!(service.requests(), 2);
    let states: Vec<_> = service
        .tickets()
        .await
        .iter()
        .map(|ticket| ticket.reading)
        .collect();
    let count = |state| states.iter().filter(|s| **s == state).count();
    assert_eq!(
        (count(ReadingState::Done), count(ReadingState::Waiting)),
        (2, 2)
    );

    // Enough for one more.
    let mut tx = service.store.write().await.unwrap();
    let price = service.budget.to_reserve(Use::ReadPhoto);
    budgets::give(&mut tx, 7, price).await.unwrap();
    tx.commit().await.unwrap();
    service.wake.notify_waiters();
    let jobs = [
        ("find_place queued", 3),
        ("read_photos queued", 1),
        ("read_photos succeeded", 3),
    ];
    service.settles(JOBS, &jobs).await;
    assert_eq!(service.requests(), 3);
}

#[tokio::test]
async fn a_user_without_a_budget_does_not_hold_up_the_others() {
    let mut service = Service::new([(200, chat(&facts().to_string()))]).await;
    common::sign_in(&service.store, "anna", 42, "Anna", "hers").await;
    app::put_walk(&service.store, "anna", HERS, None, 1)
        .await
        .unwrap();
    service.add_plain(WALK, 0..3).await;
    service.add_plain(HERS, 3..4).await;
    service.budget = budget(2);
    service.start();
    let read = "SELECT w.user_id, count(*) FROM readings r JOIN ticket_photos USING (photo_id)
                JOIN tickets t ON t.id = ticket_id JOIN walks w ON w.id = t.walk_id
                WHERE r.status = 'succeeded' GROUP BY w.user_id ORDER BY w.user_id";
    service.settles(read, &[("anna", 1), (common::ME, 2)]).await;
    // The rest waits, without an error. It may have started for a moment before the others were counted.
    let left = "SELECT status, attempts FROM jobs WHERE kind = 'read_photos' AND status = 'queued'";
    service.settles(left, &[("queued", 0)]).await;
}

#[tokio::test]
async fn deleting_gives_nothing_back() {
    let mut service = Service::new([(200, chat(&facts().to_string()))]).await;
    service.budget = budget(2);
    service.start();
    let read = service.add_plain(WALK, 0..2).await;
    service.settles(READINGS, &[("succeeded", 2)]).await;
    service.settles(SPENT, &[("7", 2 * COST)]).await;
    for added in &read {
        let tickets = service.tickets().await;
        let ticket = tickets.iter().find(|ticket| ticket.id == added.ticket_id);
        app::delete_ticket(&service.store, &added.ticket_id, ticket.unwrap().revision)
            .await
            .unwrap();
    }
    service.settles(READINGS, &[]).await;
    service.add_plain(WALK, 2..3).await;
    service.settles(JOBS, &[("read_photos queued", 1)]).await;

    // The same mapper with a new account.
    app::delete_account(&service.store, common::ME)
        .await
        .unwrap();
    let mut tx = service.store.write().await.unwrap();
    users::put(&mut tx, "me-again", 7, "Mapper", 1)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    app::put_walk(&service.store, "me-again", HERS, None, 1)
        .await
        .unwrap();
    service.add_plain(HERS, 3..4).await;
    service.settles(JOBS, &[("read_photos queued", 1)]).await;
    assert_eq!(service.rows(SPENT).await, [("7".into(), 2 * COST)]);
    assert_eq!(service.requests(), 2);
}

/// Results that come from a phone are only for its mapper, so everyone has their own.
#[tokio::test]
async fn a_photo_that_two_mappers_have_is_read_for_each() {
    let mut service = Service::new([(200, chat(&facts().to_string()))]).await;
    common::sign_in(&service.store, "anna", 42, "Anna", "hers").await;
    app::put_walk(&service.store, "anna", HERS, None, 1)
        .await
        .unwrap();
    service.add_plain(WALK, 0..1).await;
    service.add_plain(HERS, 0..1).await;
    service.start();
    service.settles(SPENT, &[("42", COST), ("7", COST)]).await;
    let photos = "SELECT 'photos', count(*) FROM photos";
    assert_eq!(service.rows(photos).await, [("photos".into(), 1)]);
    // Only mine goes away with my ticket.
    let ticket = service.until(ReadingState::Done).await;
    app::delete_ticket(&service.store, &ticket.id, ticket.revision)
        .await
        .unwrap();
    assert_eq!(service.rows(READINGS).await, [("succeeded".into(), 1)]);
    let linked = "SELECT ticket_id, 1 FROM ticket_photos WHERE reading_id IS NOT NULL";
    assert_eq!(service.rows(linked).await.len(), 1);
}

#[tokio::test]
async fn jobs_at_once_cannot_use_the_same_money() {
    let mut service = Service::new([(200, chat(&facts().to_string()))]).await;
    // All requests stay open, so none is finished when the next job looks.
    *service.fake.hangs.lock().unwrap() = true;
    service.budget = budget(2);
    service.add_plain(WALK, 0..6).await;
    service.start();
    // Until both are reserved, a third job can start for a moment. It is put back before its request.
    service.settles(RESERVED, &[("7", 2)]).await;
    service
        .settles(
            JOBS,
            &[("read_photos queued", 4), ("read_photos running", 2)],
        )
        .await;
    assert_eq!(service.requests(), 2);
    assert_eq!(service.rows(SPENT).await, [("7".into(), 0)]);
}

#[tokio::test]
async fn a_reservation_becomes_the_real_cost() {
    let service = Service::new([(200, json!({}))]).await;
    service.add_plain(WALK, 0..1).await;
    let job = service.rows("SELECT id, 1 FROM jobs").await.remove(0).0;
    let (budget, price) = (budget(2), budget(1).per_user);
    let mut tx = service.store.write().await.unwrap();
    let mut reserve = async |kind, at| {
        budgets::reserve(&mut tx, &job, &budget, kind, at)
            .await
            .unwrap()
    };
    let Reserved::Yes(first) = reserve(Use::ReadPhoto, 10).await else {
        panic!("there is enough");
    };
    assert!(matches!(
        reserve(Use::ReadPhoto, 20).await,
        Reserved::Yes(_)
    ));
    // The requests before may turn out to be cheaper.
    assert_eq!(reserve(Use::ReadPhoto, 30).await, Reserved::Later);
    assert_eq!(reserve(Use::FindPlace, 30).await, Reserved::Later);
    budgets::settle(&mut tx, first, 100).await.unwrap();
    let balance = budgets::balance(&mut tx, 7, &budget).await.unwrap();
    assert_eq!((balance.spent, balance.photos_left(&budget)), (100, 0));

    // Nobody waits for the second one any more.
    budgets::charge_lost(&mut tx, 20).await.unwrap();
    let balance = budgets::balance(&mut tx, 7, &budget).await.unwrap();
    assert_eq!(balance.spent, 100);
    budgets::charge_lost(&mut tx, 21).await.unwrap();
    let balance = budgets::balance(&mut tx, 7, &budget).await.unwrap();
    assert_eq!(balance.spent, 100 + price);
    // It is charged only once, also if it ends after all.
    budgets::settle(&mut tx, first, 100).await.unwrap();
    budgets::charge_lost(&mut tx, 100).await.unwrap();
    let after = budgets::balance(&mut tx, 7, &budget).await.unwrap();
    assert_eq!(after, balance);
    let used_up = budgets::reserve(&mut tx, &job, &budget, Use::ReadPhoto, 40).await;
    assert_eq!(used_up.unwrap(), Reserved::UsedUp);
}

#[tokio::test]
async fn the_account_says_for_how_many_photos_the_budget_is_enough() {
    let service = Service::new([(200, json!({}))]).await;
    let account = service.account().await;
    let photos = |account: &Account| {
        (
            account.photos_read,
            account.photos_limit,
            account.photos_left,
        )
    };
    assert_eq!(photos(&account), (0, 10, Some(10)));
    let change = async |spent: i64, extra: i64| {
        let mut tx = service.store.write().await.unwrap();
        sqlx::query("REPLACE INTO ai_budgets (osm_id, spent, extra) VALUES (7, ?1, ?2)")
            .bind(spent)
            .bind(extra)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        photos(&service.account().await)
    };
    assert_eq!(change(3_000, 0).await, (3, 10, Some(7)));
    // Older apps then say that there are no more, too.
    assert_eq!(change(12_400, 0).await, (10, 10, Some(0)));
    // A few last requests can cost a little more than expected.
    assert_eq!(change(13_000, 0).await, (10, 10, Some(0)));
    assert_eq!(change(13_000, 1_000_000).await, (10, 821, Some(811)));
}
