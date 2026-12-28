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
    config::Config,
    gateway::Gateway,
    images,
    queue::Queue,
    reader::Reader,
    store::{Store, jobs},
    vision::Vision,
};
use pinhole_api::{Day, Owner, ReadingState, Ticket, WalkDetail};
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
    max_per_user: u32,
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
            max_per_user: 100,
        }
    }

    fn start_with(&mut self, model: &str, max_per_day: u32) {
        let gateway = Gateway::new(&self.url, "gw", "secret").unwrap();
        let queue = Queue {
            store: Arc::clone(&self.store),
            work: Reader {
                store: Arc::clone(&self.store),
                vision: Vision::new(gateway, model),
                max_per_day,
                max_per_user: self.max_per_user,
            },
            wake: Arc::clone(&self.wake),
            pauses: vec![Duration::from_millis(20); 3],
        };
        self.reading.spawn(queue.run());
    }

    fn start(&mut self) {
        self.start_with(MODEL, 100);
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

    fn requests(&self) -> usize {
        self.fake.requests.lock().unwrap().len()
    }
}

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
        service.start_with(model, 100);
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
            ("limit".into(), 1),
            ("succeeded".into(), 1),
            ("unavailable".into(), 1)
        ]
    );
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

#[tokio::test]
async fn a_photo_without_a_location_needs_a_choice_and_a_deleted_ticket_nothing() {
    let mut service = Service::new([(200, chat(&facts().to_string()))]).await;
    let photo = |location| {
        images::prepare(SIGN.to_vec(), None).map(|mut photo| {
            photo.exif_location = location;
            photo.sha256 = format!("{:064}", u8::from(location.is_some()));
            photo
        })
    };
    let without = app::add_photo(&service.store, WALK, &photo(None).unwrap(), app::now())
        .await
        .unwrap();
    service.start();
    service.until(ReadingState::Done).await;
    let ticket = service.tickets().await.remove(0);
    assert_eq!(
        (ticket.id.as_str(), ticket.state.as_str()),
        (without.ticket_id.as_str(), "needs_choice")
    );

    // Deleted while the model is thinking: the late answer must not break anything.
    *service.fake.hangs.lock().unwrap() = true;
    let with = app::add_photo(
        &service.store,
        WALK,
        &photo(Some(PLACE)).unwrap(),
        app::now(),
    )
    .await
    .unwrap();
    service.wake.notify_waiters();
    while service.requests() < 2 {
        sleep(Duration::from_millis(5)).await;
    }
    app::delete_ticket(&service.store, &with.ticket_id, 1)
        .await
        .unwrap();
    assert_eq!(service.tickets().await.len(), 1);
}

#[tokio::test]
async fn the_daily_limit_stops_new_readings() {
    let mut service = Service::new([(200, chat(&facts().to_string()))]).await;
    for n in 0..4 {
        let mut photo = images::prepare(SIGN.to_vec(), None).unwrap();
        photo.sha256 = format!("{n:064}");
        app::add_photo(&service.store, WALK, &photo, app::now())
            .await
            .unwrap();
    }
    service.start_with(MODEL, 2);
    while service
        .rows(JOBS)
        .await
        .iter()
        .all(|(job, n)| job != "find_place queued" || *n < 2)
    {
        sleep(Duration::from_millis(10)).await;
    }
    sleep(Duration::from_millis(300)).await;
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
}

#[tokio::test]
async fn a_user_at_their_limit_does_not_hold_up_the_others() {
    let mut service = Service::new([(200, chat(&facts().to_string()))]).await;
    const HERS: &str = "0193f0c2-0000-7000-8000-000000000009";
    common::sign_in(&service.store, "anna", 42, "Anna", "hers").await;
    app::put_walk(&service.store, "anna", HERS, None, 1)
        .await
        .unwrap();
    let mut photos: Vec<_> = (0..4)
        .map(|shade| {
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::RgbImage::from_pixel(8, 6, image::Rgb([shade, 0, 0]))
                .write_to(&mut bytes, image::ImageFormat::Png)
                .unwrap();
            images::prepare(bytes.into_inner(), None).unwrap()
        })
        .collect();
    let last = photos.pop().unwrap();
    for photo in &photos {
        app::add_photo(&service.store, WALK, photo, app::now())
            .await
            .unwrap();
    }
    app::add_photo(&service.store, HERS, &last, app::now())
        .await
        .unwrap();
    service.max_per_user = 2;
    service.start();
    let read = "SELECT w.user_id, count(*) FROM readings r JOIN ticket_photos USING (photo_id)
                JOIN tickets t ON t.id = ticket_id JOIN walks w ON w.id = t.walk_id
                WHERE r.status = 'succeeded' GROUP BY w.user_id ORDER BY w.user_id";
    let expected = [("anna".to_owned(), 1), (common::ME.to_owned(), 2)];
    for _ in 0..200 {
        if service.rows(read).await == expected {
            break;
        }
        sleep(Duration::from_millis(10)).await;
    }
    sleep(Duration::from_millis(100)).await;
    assert_eq!(service.rows(read).await, expected);
    // The rest waits, without an error.
    let left = "SELECT status, attempts FROM jobs WHERE kind = 'read_photos' AND status = 'queued'";
    assert_eq!(service.rows(left).await, [("queued".to_owned(), 0)]);
}
