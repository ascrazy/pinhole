//! What phones do with the AI, through the HTTP API, with a fake AI and a fake map server.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    io::Write,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    body::Body,
    extract::ConnectInfo,
    extract::DefaultBodyLimit,
    http::Request,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::post,
};
use common::{PLACE, WALK};
use http_body_util::BodyExt;
use pinhole::{
    api::{self, Context},
    app,
    budget::Use,
    config::Config,
    gateway::Gateway,
    store::{
        Store,
        budgets::{self, Reserved},
        users,
    },
    work,
};
use pinhole_ai::{chatgpt, cloudflare, photo};
use pinhole_api::{
    Account, AskForWork, Failed, FoundPlace, NewReading, PlaceAnswer, Task, Ticket, TicketState,
    ToFind, WalkDetail, Work,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{net::TcpListener, task::JoinSet, time::sleep};
use tower::ServiceExt;

const SIGN: &[u8] = include_bytes!("data/sign-rotated-gps.jpg");
const MINE: &str = "0193f0c2-0000-7000-8000-0000000000aa";
const OTHER: &str = "0193f0c2-0000-7000-8000-0000000000bb";
const HERS: &str = "0193f0c2-0000-7000-8000-000000000009";
const ANNA: &str = "Bearer hers";
/// (5000 × 0.07 + 1200 × 0.35) × 1.05 for a photo, and 9000 × 0.042 × 1.05 for its place.
const PHOTO: i64 = 809;
const FOUND: i64 = 397;

struct Ai {
    photo: (u16, Value),
    slowness: Duration,
    asked: Vec<&'static str>,
}

struct Service {
    _dir: TempDir,
    store: Arc<Store>,
    router: Router,
    context: Arc<Context>,
    ai: Arc<Mutex<Ai>>,
    map: Arc<Mutex<(u16, usize)>>,
    _servers: JoinSet<()>,
}

fn sign() -> Value {
    let frame = json!({ "left": 100, "top": 200, "right": 500, "bottom": 400 });
    json!({ "name": { "value": "Bakkerij", "quote": "BAKKERIJ", "certainty": "clear", "box": frame },
            "category": "bakery", "hours": null, "facts": [], "notices": [] })
}

fn chat(content: &str) -> Value {
    json!({ "choices": [{ "finish_reason": "stop", "message": { "content": content } }],
            "usage": { "prompt_tokens": 5000, "completion_tokens": 1200 } })
}

impl Service {
    /// The budget of everyone, in photos.
    async fn new(photos: i64) -> Self {
        let ai = Arc::new(Mutex::new(Ai {
            photo: (200, chat(&sign().to_string())),
            slowness: Duration::ZERO,
            asked: Vec::new(),
        }));
        let map = Arc::new(Mutex::new((200, 0)));
        let (about_photos, about_places, around) = (ai.clone(), ai.clone(), map.clone());
        let routes = Router::new()
            .route(
                "/v1/chat/completions",
                post(async move |headers: HeaderMap| {
                    // Neither the question nor the answer belongs in the gateway's log.
                    assert_eq!(headers["cf-aig-collect-log-payload"], "false");
                    assert_eq!(headers["authorization"], "Bearer secret");
                    let slowness = {
                        let mut ai = about_photos.lock().unwrap();
                        ai.asked.push("photo");
                        ai.slowness
                    };
                    sleep(slowness).await;
                    let (status, answer) = about_photos.lock().unwrap().photo.clone();
                    (StatusCode::from_u16(status).unwrap(), Json(answer)).into_response()
                }),
            )
            .route(
                "/run",
                post(async move || {
                    about_places.lock().unwrap().asked.push("place");
                    Json(json!({ "result": { "usage": { "input_tokens": 9000 }, "answers": {
                        "place": { "probabilities": { "p001": 0.97, "none": 0.03 } },
                        "relation": { "choice": "same" }, "kind": { "choice": "shop=bakery" } } } }))
                }),
            )
            .route(
                "/map",
                post(async move || {
                    let mut map = around.lock().unwrap();
                    map.1 += 1;
                    let status = StatusCode::from_u16(map.0).unwrap();
                    let shop = json!({ "type": "node", "id": 5, "version": 1, "lat": PLACE.0,
                        "lon": PLACE.1, "tags": { "shop": "bakery", "name": "Bakkerij" } });
                    (status, Json(json!({ "elements": [shop] }))).into_response()
                }),
            )
            .layer(DefaultBodyLimit::disable());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let mut servers = JoinSet::new();
        servers.spawn(async move { axum::serve(listener, routes).await.unwrap() });

        let (dir, store) = common::store().await;
        let store = Arc::new(store);
        let mut config = Config {
            overpass_url: format!("{url}/map"),
            ..Config::default()
        };
        let price = config.budget().unwrap().to_reserve(Use::ReadPhoto);
        config.ai_budget_per_user = (price * photos) as f64 / 1e6;
        let gateway = Gateway::new(&url, "gw", "secret").unwrap();
        let context = Context::with_gateway(Arc::clone(&store), &config, Some(gateway)).unwrap();
        let context = Arc::new(context);
        app::put_walk(&store, common::ME, WALK, None, 1)
            .await
            .unwrap();
        Self {
            _dir: dir,
            store,
            router: api::router(Arc::clone(&context)),
            context,
            ai,
            map,
            _servers: servers,
        }
    }

    async fn add(&self, count: usize) {
        for n in 0..count {
            let photo = common::photo(n, PLACE);
            app::add_photo(&self.store, WALK, &photo, 1).await.unwrap();
        }
    }

    fn request(&self, method: &str, path: &str, who: &str, body: Vec<u8>) -> Request<Body> {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"))
            .header("host", "localhost")
            .header("content-type", "application/json")
            .header("authorization", who);
        if body.starts_with(&[0x1f, 0x8b]) {
            request = request.header("content-encoding", "gzip");
        }
        let mut request = request.body(Body::from(body)).unwrap();
        let address: SocketAddr = "127.0.0.1:1".parse().unwrap();
        request.extensions_mut().insert(ConnectInfo(address));
        request
    }

    async fn send(&self, request: Request<Body>) -> (u16, Value) {
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status().as_u16();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    async fn call(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let body = body.to_string().into_bytes();
        self.send(self.request(method, path, common::BEARER, body))
            .await
    }

    /// For a phone that has the first few photos.
    async fn work_for(&self, who: &str, phone: &str, doing: &[&Task]) -> Work {
        let photos = (0..20).map(|n| common::photo(n, PLACE).sha256).collect();
        self.work_with(who, phone, doing, photos).await
    }

    async fn work_with(
        &self,
        who: &str,
        phone: &str,
        doing: &[&Task],
        photos: Vec<String>,
    ) -> Work {
        let ask = AskForWork {
            phone: phone.into(),
            doing: doing.iter().map(|task| task.id.clone()).collect(),
            photos,
            reads: 3 - doing.len() as u32,
            finds: 1,
        };
        let body = serde_json::to_vec(&ask).unwrap();
        let (status, work) = self.send(self.request("POST", "/work", who, body)).await;
        assert_eq!(status, 200, "{work}");
        serde_json::from_value(work).unwrap()
    }

    async fn work(&self, phone: &str, doing: &[&Task]) -> Work {
        self.work_for(common::BEARER, phone, doing).await
    }

    async fn only_task(&self) -> Task {
        self.work(MINE, &[]).await.tasks.remove(0)
    }

    fn question(&self) -> Value {
        cloudflare::read_photo(&self.context.relay.models.reads, &[0xff, 0xd8, 0xff, 1])
    }

    async fn ask(&self, task: &Task) -> (u16, Value) {
        let path = format!("/work/{}/answer", task.id);
        self.call("POST", &path, &self.question()).await
    }

    fn reading(&self, task: &Task, answer: &Value) -> Value {
        let facts = cloudflare::photo_read(&self.context.relay.models.reads, answer).unwrap();
        serde_json::to_value(NewReading {
            photo_id: task.photo.clone().unwrap().id,
            model: "m".into(),
            prompt_version: 3,
            schema_version: 3,
            sent_sha256: "a".repeat(64),
            sent_width: 1,
            sent_height: 1,
            facts,
        })
        .unwrap()
    }

    async fn fail(&self, task: &Task, code: &str, again_in_ms: Option<u64>, counts: bool) -> u16 {
        let failed = Failed {
            code: code.into(),
            detail: "as planned".into(),
            again_in_ms,
            counts,
        };
        let path = format!("/work/{}/failed", task.id);
        self.call("POST", &path, &json!(failed)).await.0
    }

    async fn tickets(&self) -> Vec<Ticket> {
        let (_, walk) = self
            .call("GET", &format!("/walks/{WALK}"), &Value::Null)
            .await;
        serde_json::from_value::<WalkDetail>(walk).unwrap().tickets
    }

    async fn account(&self, who: &str) -> Account {
        let (_, account) = self
            .send(self.request("GET", "/account", who, Vec::new()))
            .await;
        serde_json::from_value(account).unwrap()
    }

    async fn number(&self, sql: &'static str) -> i64 {
        let mut tx = self.store.read().await.unwrap();
        sqlx::query_scalar(sql).fetch_one(&mut *tx).await.unwrap()
    }

    async fn spent(&self) -> i64 {
        assert_eq!(self.number("SELECT count(*) FROM ai_reservations").await, 0);
        self.number("SELECT coalesce(sum(spent), 0) FROM ai_budgets")
            .await
    }

    fn asked(&self) -> usize {
        self.ai.lock().unwrap().asked.len()
    }

    async fn sql(&self, sql: &'static str) {
        let mut tx = self.store.write().await.unwrap();
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    }

    /// Everything that a phone does for a photo and then for its place.
    async fn read(&self, task: &Task) {
        let (status, answer) = self.ask(task).await;
        assert_eq!(status, 200, "{answer}");
        let path = format!("/work/{}/reading", task.id);
        let reading = self.reading(task, &answer);
        assert_eq!(self.call("POST", &path, &reading).await.0, 204);
    }
}

#[tokio::test]
async fn a_phone_reads_a_photo_and_finds_its_place() {
    let service = Service::new(10).await;
    service.add(1).await;
    let work = service.work(MINE, &[]).await;
    assert_eq!((work.tasks.len(), work.left), (1, 1));
    assert_eq!(work.models.reads, "meta/muse-ember-1.1");
    let task = &work.tasks[0];
    assert!(!task.asked && task.failures == 0);
    assert_eq!(service.tickets().await[0].reading.as_str(), "reading");

    let copy = photo::for_model(SIGN).unwrap().jpeg;
    // Its question is compressed.
    let question = cloudflare::read_photo(&work.models.reads, &copy).to_string();
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gzip.write_all(question.as_bytes()).unwrap();
    let question = gzip.finish().unwrap();
    assert!(question.len() < copy.len() * 11 / 10);
    let path = format!("/work/{}/answer", task.id);
    let request = service.request("POST", &path, common::BEARER, question);
    let (status, answer) = service.send(request).await;
    assert_eq!(status, 200, "{answer}");
    let path = format!("/work/{}/reading", task.id);
    let reading = service.reading(task, &answer);
    assert_eq!(service.call("POST", &path, &reading).await.0, 204);
    let ticket = service.tickets().await.remove(0);
    assert_eq!(ticket.facts.len(), 2);
    let raw = "SELECT count(*) FROM readings WHERE raw_response_json IS NOT NULL
               AND input_tokens = 5000";
    assert_eq!(service.number(raw).await, 1);

    // Reporting it again, as after a lost answer, says that the task is over.
    let (status, problem) = service.call("POST", &path, &reading).await;
    assert_eq!((status, &problem["code"]), (404, &json!("no_task")));

    let task = service.only_task().await;
    assert_eq!((&task.photo, &task.ticket_id), (&None, &ticket.id));
    let path = |step: &str| format!("/work/{}/{step}", task.id);
    let (_, places) = service.call("GET", &path("places"), &Value::Null).await;
    let to_find: ToFind = serde_json::from_value(places).unwrap();
    assert_eq!((to_find.places.len(), to_find.facts.len()), (1, 2));
    let question = cloudflare::find_place(&work.models.finds, &to_find.facts, &to_find.places);
    let (status, answer) = service
        .call("POST", &path("answer"), &question.unwrap())
        .await;
    assert_eq!(status, 200, "{answer}");
    let found = cloudflare::place_found(&work.models.finds, &answer, &to_find.places).unwrap();
    let found = json!(FoundPlace { found: Some(found) });
    assert_eq!(service.call("POST", &path("place"), &found).await.0, 204);

    let ticket = service.tickets().await.remove(0);
    assert_eq!(ticket.state, TicketState::NeedsReview);
    let place = ticket.place.unwrap();
    assert!(place.by_app && place.answer == PlaceAnswer::Same);
    assert_eq!(service.spent().await, PHOTO + FOUND);
    assert_eq!(service.number("SELECT count(*) FROM ai_answers").await, 0);
    let work = service.work(MINE, &[]).await;
    assert_eq!(
        (work.tasks.len(), work.left, work.again_in_ms),
        (0, 0, None)
    );
}

#[tokio::test]
async fn an_answer_that_nobody_waited_for_is_kept_and_paid_once() {
    let service = Service::new(10).await;
    service.add(1).await;
    service.ai.lock().unwrap().slowness = Duration::from_millis(300);
    let task = service.only_task().await;
    // The phone loses its connection while the model thinks.
    let cut_off = tokio::time::timeout(Duration::from_millis(100), service.ask(&task));
    assert!(cut_off.await.is_err());
    // Opened again, it gets its task back at once, and asks before it prepares the photo.
    let task = service.only_task().await;
    assert!(task.asked);
    let path = format!("/work/{}/answer", task.id);
    let (status, answer) = service.call("GET", &path, &Value::Null).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(service.ask(&task).await, (200, answer));
    assert_eq!((service.asked(), service.spent().await), (1, PHOTO));
}

#[tokio::test]
async fn an_answer_survives_the_phone_that_asked() {
    let service = Service::new(10).await;
    service.add(1).await;
    let task = service.only_task().await;
    assert_eq!(service.ask(&task).await.0, 200);
    // The other phone has to wait until the first one is surely gone.
    let work = service.work(OTHER, &[]).await;
    assert!(work.tasks.is_empty() && work.left == 1);
    assert!(work.again_in_ms.unwrap() <= work::LEASE.as_millis() as u64);
    service.sql("UPDATE jobs SET leased_until = 1").await;
    let task = service.work(OTHER, &[]).await.tasks.remove(0);
    assert!(task.asked);
    service.read(&task).await;
    assert_eq!((service.asked(), service.spent().await), (1, PHOTO));
}

#[tokio::test]
async fn phones_share_the_work() {
    let service = Service::new(10).await;
    service.add(5).await;
    let mine = service.work(MINE, &[]).await;
    let other = service.work(OTHER, &[]).await;
    assert_eq!((mine.tasks.len(), other.tasks.len()), (3, 2));
    let ids: std::collections::HashSet<_> = mine
        .tasks
        .iter()
        .chain(&other.tasks)
        .map(|t| &t.id)
        .collect();
    assert_eq!(ids.len(), 5);
    // What a phone does not mention any more is free again.
    let work = service.work(MINE, &[&mine.tasks[0]]).await;
    assert_eq!(work.tasks.len(), 2);
    // Both ask about the same task, because one of them was offline for long.
    service.ai.lock().unwrap().slowness = Duration::from_millis(100);
    let task = &mine.tasks[0];
    let (first, second) = tokio::join!(service.ask(task), service.ask(task));
    assert_eq!((first.0, first), (200, second));
    assert_eq!(service.asked(), 1);
}

#[tokio::test]
async fn only_a_phone_with_the_photo_reads_it() {
    let service = Service::new(10).await;
    service.add(2).await;
    let first = common::photo(0, PLACE).sha256;
    let ask = async |phone, photos: &[&String]| {
        let photos = photos.iter().map(|hash| (*hash).clone()).collect();
        service.work_with(common::BEARER, phone, &[], photos).await
    };
    // Nothing waits for it, so it does not have to ask again, and Android can let it sleep.
    let nothing = ask(OTHER, &[]).await;
    assert!(nothing.tasks.is_empty());
    assert_eq!((nothing.left, nothing.again_in_ms), (0, None));
    let mine = ask(MINE, &[&first]).await;
    assert_eq!((mine.tasks.len(), mine.left), (1, 1));
    assert_eq!(mine.tasks[0].photo.as_ref().unwrap().sha256, first);
    // Finding its place needs no picture.
    service.read(&mine.tasks[0]).await;
    let theirs = ask(OTHER, &[]).await;
    assert_eq!((theirs.tasks.len(), theirs.left), (1, 1));
    assert!(theirs.tasks[0].photo.is_none());

    // The other one waits without a problem and without losing a try, whoever asks and how often.
    for _ in 0..12 {
        assert!(
            ask(OTHER, &[])
                .await
                .tasks
                .iter()
                .all(|t| t.photo.is_none())
        );
    }
    let waits = service.tickets().await;
    let waits = waits.iter().find(|t| t.facts.is_empty()).unwrap();
    assert_eq!((waits.reading.as_str(), waits.stuck), ("waiting", false));
    assert_eq!(waits.problem, None);

    // An older version of the app has uploaded it. Then every phone can read it.
    common::upload(&service.store, &waits.photos[0].id, SIGN).await;
    let all = ask(OTHER, &[]).await;
    let photo = all
        .tasks
        .iter()
        .find_map(|task| task.photo.as_ref())
        .unwrap();
    assert_eq!(photo.id, waits.photos[0].id);
    let path = format!("/photos/{}/for-reading", photo.id);
    let request = service.request("GET", &path, common::BEARER, Vec::new());
    let response = service.router.clone().oneshot(request).await.unwrap();
    let copy = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(copy, photo::for_model(SIGN).unwrap().jpeg);
}

#[tokio::test]
async fn a_question_about_a_photo_leaves_no_picture_behind() {
    let service = Service::new(10).await;
    service.add(1).await;
    let task = service.only_task().await;
    let picture = photo::for_model(SIGN).unwrap().jpeg;
    let question = cloudflare::read_photo(&service.context.relay.models.reads, &picture);
    let path = format!("/work/{}/answer", task.id);
    assert_eq!(service.call("POST", &path, &question).await.0, 200);
    // The answer waits for the phone, and the picture is nowhere: not in the database, which is all
    // that backups have, and not in another file.
    let has = |bytes: &[u8]| {
        let part = &picture[picture.len() / 2..][..64];
        let text = base64::Engine::encode(&base64::prelude::BASE64_STANDARD, &picture);
        let text = &text.as_bytes()[text.len() / 2..][..64];
        let holds = |part: &[u8]| bytes.windows(part.len()).any(|found| found == part);
        holds(part) || holds(text)
    };
    assert!(has(question.to_string().as_bytes()));
    assert_eq!(service.number("SELECT count(*) FROM ai_answers").await, 1);
    let mut files = 0;
    for file in std::fs::read_dir(service._dir.path().join("data")).unwrap() {
        let file = file.unwrap().path();
        if file.is_file() {
            assert!(!has(&std::fs::read(&file).unwrap()), "{}", file.display());
            files += 1;
        }
    }
    assert!(files >= 2);
}

#[tokio::test]
async fn a_failure_waits_or_ends_as_the_phone_says() {
    let service = Service::new(10).await;
    service.add(1).await;
    let task = service.only_task().await;
    assert_eq!(service.ask(&task).await.0, 200);
    // It was of no use, so the next answer is a new one.
    assert_eq!(service.fail(&task, "bad_answer", Some(0), true).await, 204);
    let task = service.only_task().await;
    assert_eq!((task.failures, task.asked), (1, false));
    assert_eq!(service.ask(&task).await.0, 200);
    assert_eq!((service.asked(), service.spent().await), (2, 2 * PHOTO));

    service.fail(&task, "unavailable", Some(60_000), true).await;
    let work = service.work(MINE, &[]).await;
    assert!(work.tasks.is_empty() && work.left == 1);
    assert!((50_000..=60_000).contains(&work.again_in_ms.unwrap()));
    let ticket = service.tickets().await.remove(0);
    assert!(!ticket.stuck && ticket.problem.is_some());

    // The gateway has no money, which can take forever, so Android need not keep the app running.
    service.fail(&task, "ai_limit", Some(60_000), false).await;
    let work = service.work(MINE, &[]).await;
    assert!(work.left == 0 && work.again_in_ms.is_some());
    // That is why the others wait as well, although nobody has tried them.
    service.add(2).await;
    let tickets = service.tickets().await;
    let is_told = |ticket: &Ticket| {
        ticket
            .problem
            .as_ref()
            .is_some_and(|p| p.contains("spending"))
    };
    assert!(tickets.len() == 2 && tickets.iter().all(is_told));
    let other = tickets
        .iter()
        .find(|other| other.id != task.ticket_id)
        .unwrap();
    app::delete_ticket(&service.store, &other.id, other.revision)
        .await
        .unwrap();

    service.fail(&task, "refused", None, true).await;
    let ticket = service.tickets().await.remove(0);
    assert!(ticket.stuck && ticket.problem_is_error);
    let retry = format!("/tickets/{}/retry", ticket.id);
    assert_eq!(service.call("POST", &retry, &Value::Null).await.0, 204);
    let task = service.only_task().await;
    assert_eq!(task.failures, 0);
    service.read(&task).await;
}

#[tokio::test]
async fn refusals_of_the_gateway_reach_the_phone_and_cost_nothing() {
    let service = Service::new(10).await;
    service.add(1).await;
    let task = service.only_task().await;
    let cap = json!({ "error": { "message": "Spending limit exceeded" } });
    for (status, code, answer) in [
        (429, "ai_limit", 424),
        (503, "unavailable", 424),
        (400, "rejected", 422),
    ] {
        service.ai.lock().unwrap().photo = (status, cap.clone());
        let (status, problem) = service.ask(&task).await;
        assert_eq!((status, &problem["code"]), (answer, &json!(code)));
        assert!(!problem.to_string().contains("Spending"));
    }
    assert_eq!(service.spent().await, 0);
    // The model may have been done when the gateway gave up.
    service.ai.lock().unwrap().photo = (504, cap);
    service.ask(&task).await;
    assert!(service.spent().await > 0);
}

#[tokio::test]
async fn photos_wait_while_the_budget_is_used_up() {
    let service = Service::new(1).await;
    service.add(3).await;
    // The first one is enough for all, so two are too many.
    let work = service.work(MINE, &[]).await;
    assert_eq!(work.tasks.len(), 3);
    service.ai.lock().unwrap().slowness = Duration::from_millis(100);
    let [first, second, third] = &work.tasks[..] else {
        panic!("{work:?}")
    };
    let (paid, busy) = tokio::join!(service.ask(first), async {
        sleep(Duration::from_millis(30)).await;
        service.ask(second).await
    });
    assert_eq!((paid.0, busy.0), (200, 409));
    let path = format!("/work/{}/reading", first.id);
    let reading = service.reading(first, &paid.1);
    service.call("POST", &path, &reading).await;
    let (status, problem) = service.ask(third).await;
    assert_eq!((status, &problem["code"]), (402, &json!("budget_used_up")));

    let work = service.work(MINE, &[]).await;
    assert!(work.tasks.iter().all(|task| task.photo.is_none()));
    assert_eq!(
        (work.tasks.len(), work.left, work.again_in_ms),
        (1, 1, None)
    );
    // The place can be found without the AI.
    let find = &work.tasks[0];
    let path = |step: &str| format!("/work/{}/{step}", find.id);
    service.call("GET", &path("places"), &Value::Null).await;
    let nothing = json!(FoundPlace::default());
    assert_eq!(service.call("POST", &path("place"), &nothing).await.0, 204);
    let tickets = service.tickets().await;
    let ticket = tickets.iter().find(|t| t.id == find.ticket_id).unwrap();
    assert_eq!(ticket.state, TicketState::NeedsChoice);
    let suggestion = ticket.suggestion.as_ref().unwrap();
    assert!(suggestion.no_budget && suggestion.places.len() == 1);

    let mut tx = service.store.write().await.unwrap();
    budgets::give(&mut tx, 7, 1_000_000).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(service.work(MINE, &[]).await.tasks.len(), 2);
}

#[tokio::test]
async fn a_phone_with_its_own_ai_needs_no_budget() {
    let service = Service::new(0).await;
    service.add(2).await;
    let ask = async || {
        let photos = [0, 1].map(|n| common::photo(n, PLACE).sha256);
        let ask = json!({ "phone": MINE, "doing": [], "photos": photos, "reads": 3, "finds": 1 });
        let body = ask.to_string().into_bytes();
        let mut request = service.request("POST", "/work", common::BEARER, body);
        let headers = request.headers_mut();
        headers.insert(pinhole_api::OWN_AI_HEADER, "chatgpt".parse().unwrap());
        let (status, work) = service.send(request).await;
        assert_eq!(status, 200, "{work}");
        serde_json::from_value::<Work>(work).unwrap()
    };
    let work = ask().await;
    assert_eq!((work.tasks.len(), work.left), (2, 2));
    // Without the header, the budget counts.
    assert_eq!(service.work(OTHER, &[]).await.tasks.len(), 0);

    // It is the phone that knows why a photo waits.
    let [first, second] = &work.tasks[..] else {
        panic!("{work:?}")
    };
    let waits = pinhole_api::OWN_AI_WAITS;
    assert_eq!(service.fail(second, waits, Some(0), false).await, 204);
    let tickets = service.tickets().await;
    let ticket = tickets.iter().find(|t| t.id == second.ticket_id).unwrap();
    assert_eq!((ticket.problem.as_deref(), ticket.stuck), (None, false));

    let mut reading = service.reading(first, &chat(&sign().to_string()));
    reading["model"] = json!(chatgpt::READS);
    let path = |task: &Task, step: &str| format!("/work/{}/{step}", task.id);
    let read = path(first, "reading");
    assert_eq!(service.call("POST", &read, &reading).await.0, 204);
    let work = ask().await;
    let find = work.tasks.iter().find(|task| task.photo.is_none()).unwrap();
    let (_, places) = service
        .call("GET", &path(find, "places"), &Value::Null)
        .await;
    let to_find: ToFind = serde_json::from_value(places).unwrap();
    let answer = r#"{"kind":"shop=bakery","place":"p001","relation":"same","sure":40}"#;
    let found = chatgpt::place_found(answer, &to_find.places).unwrap();
    let found = json!(FoundPlace { found: Some(found) });
    let place = path(find, "place");
    assert_eq!(service.call("POST", &place, &found).await.0, 204);
    let tickets = service.tickets().await;
    let ticket = tickets.iter().find(|t| t.id == find.ticket_id).unwrap();
    assert_eq!(ticket.photos[0].read_by.as_deref(), Some(chatgpt::READS));
    // The name settles it, whatever the model says about its own certainty.
    assert!(ticket.place.as_ref().unwrap().by_app);
    assert_eq!((service.asked(), service.spent().await), (0, 0));
}

#[tokio::test]
async fn everyone_reads_for_themselves() {
    let service = Service::new(10).await;
    common::sign_in(&service.store, "anna", 42, "Anna", "hers").await;
    app::put_walk(&service.store, "anna", HERS, None, 1)
        .await
        .unwrap();
    service.add(1).await;
    let photo = common::photo(0, PLACE);
    app::add_photo(&service.store, HERS, &photo, 1)
        .await
        .unwrap();
    let mine = service.only_task().await;
    let hers = service.work_for(ANNA, MINE, &[]).await.tasks.remove(0);
    assert_ne!(mine.id, hers.id);
    assert_eq!(mine.photo, hers.photo);
    // Nobody can do or see anything about the tasks of others.
    for (method, step) in [
        ("GET", "answer"),
        ("POST", "answer"),
        ("GET", "places"),
        ("POST", "reading"),
        ("POST", "place"),
        ("POST", "failed"),
    ] {
        let body = match step {
            "reading" => service.reading(&hers, &chat(&sign().to_string())),
            "place" => json!({ "found": null }),
            "failed" => json!({ "code": "a", "detail": "", "again_in_ms": null, "counts": true }),
            _ => json!({}),
        };
        let path = format!("/work/{}/{step}", hers.id);
        let (status, problem) = service.call(method, &path, &body).await;
        assert_eq!(
            (status, &problem["code"]),
            (404, &json!("no_task")),
            "{step}"
        );
    }
    // What I report about the picture is not what she sees.
    service.read(&mine).await;
    let request = service.request("GET", &format!("/walks/{HERS}"), ANNA, Vec::new());
    let (_, walk) = service.send(request).await;
    assert_eq!(walk["tickets"][0]["facts"], json!([]));
    assert_eq!(service.tickets().await[0].facts.len(), 2);
}

#[tokio::test]
async fn what_a_phone_reports_is_checked() {
    let service = Service::new(10).await;
    service.add(1).await;
    let task = service.only_task().await;
    let good = service.reading(&task, &chat(&sign().to_string()));
    let path = format!("/work/{}/reading", task.id);
    for (key, value) in [
        ("photo_id", json!("nope")),
        ("model", json!("")),
        ("sent_sha256", json!("abc")),
        ("facts", json!(vec![good["facts"][0].clone(); 200])),
    ] {
        let mut bad = good.clone();
        bad[key] = value;
        assert_eq!(service.call("POST", &path, &bad).await.0, 422, "{key}");
    }
    let mut unknown = good.clone();
    unknown["more"] = json!(1);
    assert_eq!(service.call("POST", &path, &unknown).await.0, 400);
    let ask = format!("/work/{}/answer", task.id);
    let other = json!({ "model": "openai/gpt-6", "messages": [] });
    assert_eq!(service.call("POST", &ask, &other).await.0, 422);
    assert_eq!(service.asked(), 0);
    let nobody = json!({ "phone": "x", "doing": [], "photos": [], "reads": 1, "finds": 1 });
    assert_eq!(service.call("POST", "/work", &nobody).await.0, 422);

    service.read(&task).await;
    let task = service.only_task().await;
    let path = |step: &str| format!("/work/{}/{step}", task.id);
    service.call("GET", &path("places"), &Value::Null).await;
    let found = |object: &str, chance: f64| {
        json!({ "found": { "model": "m", "places": [[object, chance]], "none_chance": 0.0,
                           "renamed": false, "kind": null } })
    };
    let impossible = service
        .call("POST", &path("place"), &found("node/5", 1.5))
        .await;
    assert_eq!(impossible.0, 422);
    // A place that is not around the photo cannot be suggested.
    let elsewhere = found("node/99", 1.0);
    assert_eq!(
        service.call("POST", &path("place"), &elsewhere).await.0,
        204
    );
    let ticket = service.tickets().await.remove(0);
    assert_eq!(ticket.state, TicketState::NeedsChoice);
    assert!(ticket.suggestion.unwrap().places.is_empty());
}

#[tokio::test]
async fn the_map_is_read_once_for_a_walk_and_its_failure_is_told() {
    let service = Service::new(10).await;
    service.add(2).await;
    for _ in 0..2 {
        let work = service.work(MINE, &[]).await;
        let task = work.tasks.iter().find(|task| task.photo.is_some());
        service.read(task.unwrap()).await;
    }
    service.map.lock().unwrap().0 = 504;
    let task = service.only_task().await;
    let path = format!("/work/{}/places", task.id);
    let (status, problem) = service.call("GET", &path, &Value::Null).await;
    assert_eq!((status, &problem["code"]), (424, &json!("osm_unavailable")));
    *service.map.lock().unwrap() = (200, 0);
    let (first, second) = tokio::join!(
        service.call("GET", &path, &Value::Null),
        service.call("GET", &path, &Value::Null)
    );
    assert_eq!((first.0, second.0), (200, 200));
    assert_eq!(service.map.lock().unwrap().1, 1);
}

#[tokio::test]
async fn a_photo_that_ends_the_app_each_time_is_given_up() {
    let service = Service::new(10).await;
    service.add(1).await;
    for _ in 0..10 {
        service.only_task().await;
    }
    assert!(service.work(MINE, &[]).await.tasks.is_empty());
    let ticket = service.tickets().await.remove(0);
    assert!(ticket.stuck && ticket.problem_is_error);
}

#[tokio::test]
async fn deleting_a_photo_ends_its_task() {
    let service = Service::new(10).await;
    service.add(1).await;
    service.ai.lock().unwrap().slowness = Duration::from_millis(200);
    let task = service.only_task().await;
    let ticket = service.tickets().await.remove(0);
    let (answer, ()) = tokio::join!(service.ask(&task), async {
        sleep(Duration::from_millis(50)).await;
        app::delete_ticket(&service.store, &ticket.id, ticket.revision)
            .await
            .unwrap();
    });
    // The answer has no use, but it was paid for.
    assert_eq!((answer.0, service.spent().await), (200, PHOTO));
    assert_eq!(service.fail(&task, "gone", None, true).await, 404);
    assert_eq!(service.number("SELECT count(*) FROM ai_answers").await, 0);
}

#[tokio::test]
async fn a_reservation_becomes_the_real_cost() {
    let service = Service::new(2).await;
    service.add(1).await;
    let job = service.only_task().await.id;
    let budget = service.context.relay.budget;
    let price = budget.to_reserve(Use::ReadPhoto);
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
    let service = Service::new(10).await;
    let account = service.account(common::BEARER).await;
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
        photos(&service.account(common::BEARER).await)
    };
    assert_eq!(change(3_000, 0).await, (3, 10, Some(7)));
    // Older apps then say that there are no more, too.
    assert_eq!(change(12_400, 0).await, (10, 10, Some(0)));
    // A few last requests can cost a little more than expected.
    assert_eq!(change(13_000, 0).await, (10, 10, Some(0)));
    assert_eq!(change(13_000, 1_000_000).await, (10, 821, Some(811)));
}

#[tokio::test]
async fn deleting_gives_nothing_back() {
    let service = Service::new(2).await;
    service.add(1).await;
    service.read(&service.only_task().await).await;
    let before = service.account(common::BEARER).await.photos_left;
    let ticket = service.tickets().await.remove(0);
    app::delete_ticket(&service.store, &ticket.id, ticket.revision)
        .await
        .unwrap();
    // Only the search for its place does not have to be paid any more.
    assert_eq!(service.spent().await, PHOTO);
    app::delete_account(&service.store, common::ME)
        .await
        .unwrap();
    // The same mapper with a new account.
    let mut tx = service.store.write().await.unwrap();
    users::put(&mut tx, "again", 7, "Mapper", 1).await.unwrap();
    tx.commit().await.unwrap();
    common::sign_in(&service.store, "anna", 42, "Anna", "hers").await;
    service
        .sql("UPDATE sessions SET user_id = 'again' WHERE user_id = 'anna'")
        .await;
    assert_eq!(service.account(ANNA).await.photos_left, before);
    assert_eq!(service.spent().await, PHOTO);
}

fn ask_path(id: &str, kind: &str, waiting: u32) -> String {
    format!("/ai/{id}?kind={kind}&waiting={waiting}")
}

#[tokio::test]
async fn a_question_of_a_phone_is_paid_once_and_needs_no_task() {
    let service = Service::new(10).await;
    let (status, offer) = service.call("GET", "/ai", &Value::Null).await;
    assert_eq!((status, &offer["photos_left"]), (200, &json!(10)));
    assert_eq!(offer["models"]["reads"], "meta/muse-ember-1.1");
    let path = format!("/ai/{MINE}");
    let no_answer = service.call("GET", &path, &Value::Null).await;
    assert_eq!(
        (no_answer.0, &no_answer.1["code"]),
        (404, &json!("no_answer"))
    );

    let ask = ask_path(MINE, "read", 0);
    let (status, answer) = service.call("POST", &ask, &service.question()).await;
    assert_eq!(status, 200, "{answer}");
    // The connection broke, or the app was stopped.
    let again = service.call("POST", &ask, &service.question()).await;
    let known = service.call("GET", &path, &Value::Null).await;
    assert_eq!((&again.1, &known.1), (&answer, &answer));
    assert_eq!((service.asked(), service.spent().await), (1, PHOTO));

    // Nobody else gets it, also not by asking with the same ID.
    common::sign_in(&service.store, "anna", 8, "Anna", "hers").await;
    let hers = service.request("GET", &path, ANNA, Vec::new());
    assert_eq!(service.send(hers).await.0, 404);
    let hers = service.request("DELETE", &path, ANNA, Vec::new());
    assert_eq!(service.send(hers).await.0, 204);
    assert_eq!(service.call("GET", &path, &Value::Null).await.0, 200);

    // It goes once the phone has the result. Another try costs again.
    assert_eq!(service.call("DELETE", &path, &Value::Null).await.0, 204);
    assert_eq!(service.number("SELECT count(*) FROM ai_questions").await, 0);
    let place = json!({ "model": "typesafe/jev-1.14.0", "input": {} });
    let (status, _) = service
        .call("POST", &ask_path(OTHER, "find", 0), &place)
        .await;
    assert_eq!((status, service.spent().await), (200, PHOTO + FOUND));
    assert_eq!(service.number("SELECT count(*) FROM tickets").await, 0);
}

#[tokio::test]
async fn questions_of_phones_follow_the_same_rules() {
    let service = Service::new(1).await;
    for (path, question, status) in [
        (ask_path("no-uuid", "read", 0), service.question(), 400),
        (format!("/ai/{MINE}"), service.question(), 400),
        (ask_path(MINE, "find", 0), service.question(), 422),
        (
            ask_path(MINE, "read", 0),
            json!({ "model": "openai/gpt-6" }),
            422,
        ),
    ] {
        assert_eq!(
            service.call("POST", &path, &question).await.0,
            status,
            "{path}"
        );
    }
    let nobody = service.request("GET", "/ai", "Bearer x", Vec::new());
    assert_eq!(service.send(nobody).await.0, 401);
    // The photos that were read before need the rest of the budget for their places.
    let (_, offer) = service.call("GET", "/ai?waiting=1", &Value::Null).await;
    assert_eq!(offer["photos_left"], 0);
    let ask = ask_path(MINE, "read", 1);
    let (status, problem) = service.call("POST", &ask, &service.question()).await;
    assert_eq!((status, &problem["code"]), (402, &json!("budget_used_up")));
    assert_eq!((service.asked(), service.spent().await), (0, 0));
}

#[tokio::test]
async fn an_answer_that_was_paid_before_the_update_still_counts() {
    let service = Service::new(10).await;
    service.add(1).await;
    let task = service.only_task().await;
    let (_, answer) = service.ask(&task).await;
    let (_, export) = service.call("GET", "/export", &Value::Null).await;
    let exported = &export["walks"][0]["tickets"][0]["task"];
    assert_eq!(
        (&exported["question"], &exported["work"]),
        (&json!(task.id), &json!("read"))
    );
    let ask = ask_path(&task.id, "read", 0);
    let (_, again) = service.call("POST", &ask, &service.question()).await;
    assert_eq!((again, service.asked()), (answer, 1));
    let path = format!("/ai/{}", task.id);
    assert_eq!(service.call("DELETE", &path, &Value::Null).await.0, 204);
    assert_eq!(service.number("SELECT count(*) FROM ai_answers").await, 0);
}

#[tokio::test]
async fn everyone_may_ask_for_the_servers_of_the_map() {
    let service = Service::new(1).await;
    let (status, servers) = service
        .send(service.request("GET", "/servers", "", Vec::new()))
        .await;
    assert_eq!(status, 200);
    assert!(servers["overpass_url"].as_str().unwrap().ends_with("/map"));
    assert!(servers["tiles_url"].as_str().unwrap().contains("{z}"));
}
