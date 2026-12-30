//! What phones do with the Pinhole provider, through the HTTP API, with a fake AI.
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
};
use pinhole_ai::{cloudflare, photo};
use pinhole_api::Account;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{net::TcpListener, task::JoinSet, time::sleep};
use tower::ServiceExt;

const SIGN: &[u8] = include_bytes!("data/sign-rotated-gps.jpg");
const MINE: &str = "0193f0c2-0000-7000-8000-0000000000aa";
const OTHER: &str = "0193f0c2-0000-7000-8000-0000000000bb";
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
        let (about_photos, about_places) = (ai.clone(), ai.clone());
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
            .layer(DefaultBodyLimit::disable());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let mut servers = JoinSet::new();
        servers.spawn(async move { axum::serve(listener, routes).await.unwrap() });

        let (dir, store) = common::store().await;
        let store = Arc::new(store);
        let mut config = Config {
            overpass_url: "https://overpass.example/map".into(),
            ..Config::default()
        };
        let price = config.budget().unwrap().to_reserve(Use::ReadPhoto);
        config.ai_budget_per_user = (price * photos) as f64 / 1e6;
        let gateway = Gateway::new(&url, "gw", "secret").unwrap();
        let context = Context::with_gateway(Arc::clone(&store), &config, Some(gateway)).unwrap();
        let context = Arc::new(context);
        Self {
            _dir: dir,
            store,
            router: api::router(Arc::clone(&context)),
            context,
            ai,
            _servers: servers,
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

    fn question(&self) -> Value {
        cloudflare::read_photo(&self.context.relay.models.reads, &[0xff, 0xd8, 0xff, 1])
    }

    /// Asks about a photo.
    async fn ask(&self, id: &str) -> (u16, Value) {
        self.call("POST", &ask_path(id, "read", 0), &self.question())
            .await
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
}

#[tokio::test]
async fn an_answer_that_nobody_waited_for_is_kept_and_paid_once() {
    let service = Service::new(10).await;
    service.ai.lock().unwrap().slowness = Duration::from_millis(300);
    // The phone loses its connection while the model thinks.
    let cut_off = tokio::time::timeout(Duration::from_millis(100), service.ask(MINE));
    assert!(cut_off.await.is_err());
    // Opened again, it asks before it prepares the photo.
    let path = format!("/ai/{MINE}");
    let (status, answer) = service.call("GET", &path, &Value::Null).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(service.ask(MINE).await, (200, answer));
    // Twice at the same moment is one question, too.
    let (first, second) = tokio::join!(service.ask(OTHER), service.ask(OTHER));
    assert_eq!((first.0, first), (200, second));
    assert_eq!((service.asked(), service.spent().await), (2, 2 * PHOTO));
}

#[tokio::test]
async fn a_question_about_a_photo_leaves_no_picture_behind() {
    let service = Service::new(10).await;
    let picture = photo::for_model(SIGN).unwrap().jpeg;
    let question = cloudflare::read_photo(&service.context.relay.models.reads, &picture);
    // It is compressed.
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gzip.write_all(question.to_string().as_bytes()).unwrap();
    let body = gzip.finish().unwrap();
    assert!(body.len() < picture.len() * 11 / 10);
    let ask = service.request("POST", &ask_path(MINE, "read", 0), common::BEARER, body);
    assert_eq!(service.send(ask).await.0, 200);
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
    assert_eq!(service.number("SELECT count(*) FROM ai_questions").await, 1);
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
async fn refusals_of_the_gateway_reach_the_phone_and_cost_nothing() {
    let service = Service::new(10).await;
    let cap = json!({ "error": { "message": "Spending limit exceeded" } });
    for (status, code, answer) in [
        (429, "ai_limit", 424),
        (503, "unavailable", 424),
        (400, "rejected", 422),
    ] {
        service.ai.lock().unwrap().photo = (status, cap.clone());
        let (status, problem) = service.ask(MINE).await;
        assert_eq!((status, &problem["code"]), (answer, &json!(code)));
        assert!(!problem.to_string().contains("Spending"));
    }
    assert_eq!(service.spent().await, 0);
    // The model may have been done when the gateway gave up.
    service.ai.lock().unwrap().photo = (504, cap);
    service.ask(MINE).await;
    assert!(service.spent().await > 0);
}

#[tokio::test]
async fn photos_wait_while_the_budget_is_used_up() {
    let service = Service::new(1).await;
    service.ai.lock().unwrap().slowness = Duration::from_millis(100);
    let (paid, busy) = tokio::join!(service.ask(MINE), async {
        sleep(Duration::from_millis(30)).await;
        service.ask(OTHER).await
    });
    assert_eq!((paid.0, busy.0), (200, 409));
    let (status, problem) = service.ask(OTHER).await;
    assert_eq!((status, &problem["code"]), (402, &json!("budget_used_up")));
    let mut tx = service.store.write().await.unwrap();
    budgets::give(&mut tx, 7, 1_000_000).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(service.ask(OTHER).await.0, 200);
}

#[tokio::test]
async fn a_reservation_becomes_the_real_cost() {
    let service = Service::new(2).await;
    let budget = service.context.relay.budget;
    let price = budget.to_reserve(Use::ReadPhoto);
    let mut tx = service.store.write().await.unwrap();
    let mut reserve = async |kind, at| {
        let balance = budgets::balance(&mut tx, 7, &budget, 0).await.unwrap();
        budgets::reserve(&mut tx, 7, &balance, &budget, kind, at)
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
    let balance = budgets::balance(&mut tx, 7, &budget, 0).await.unwrap();
    assert_eq!((balance.spent, balance.photos_left(&budget)), (100, 0));

    // Nobody waits for the second one any more.
    budgets::charge_lost(&mut tx, 20).await.unwrap();
    let balance = budgets::balance(&mut tx, 7, &budget, 0).await.unwrap();
    assert_eq!(balance.spent, 100);
    budgets::charge_lost(&mut tx, 21).await.unwrap();
    let balance = budgets::balance(&mut tx, 7, &budget, 0).await.unwrap();
    assert_eq!(balance.spent, 100 + price);
    // It is charged only once, also if it ends after all.
    budgets::settle(&mut tx, first, 100).await.unwrap();
    budgets::charge_lost(&mut tx, 100).await.unwrap();
    let after = budgets::balance(&mut tx, 7, &budget, 0).await.unwrap();
    assert_eq!(after, balance);
    let used_up = budgets::reserve(&mut tx, 7, &after, &budget, Use::ReadPhoto, 40).await;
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
    assert_eq!(service.ask(MINE).await.0, 200);
    let before = service.account(common::BEARER).await.photos_left;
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
    common::before(&service.store, common::ME).await;
    service
        .sql(
            "INSERT INTO ai_answers (job_id, answer_json, input_tokens, output_tokens, asked_at)
             SELECT id, '{\"paid\":true}', 1, 1, 1 FROM jobs WHERE kind = 'read_photos' AND status = 'queued'",
        )
        .await;
    let (_, export) = service.call("GET", "/export", &Value::Null).await;
    let tickets = export["walks"][0]["tickets"].as_array().unwrap();
    let unread = tickets
        .iter()
        .find(|ticket| ticket["id"] == json!(common::ticket(106)))
        .unwrap();
    assert_eq!(unread["task"]["work"], "read");
    let question = unread["task"]["question"].as_str().unwrap();
    assert_eq!(service.ask(question).await, (200, json!({ "paid": true })));
    assert_eq!(service.asked(), 0);
    let path = format!("/ai/{question}");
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
