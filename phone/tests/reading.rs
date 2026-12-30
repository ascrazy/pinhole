//! Reading photos on the phone, against the real backend with a fake AI and a fake map server.
#![allow(clippy::unwrap_used)]

#[path = "../../examples/world/openai.rs"]
mod openai;

use std::{
    cell::RefCell,
    io::Cursor,
    net::{SocketAddr, TcpListener},
    path::Path,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use axum::{
    body::{Body, to_bytes},
    extract::Request,
    http::StatusCode,
    middleware::{Next, from_fn},
    response::{IntoResponse, Response},
};
use exif::{Field, In, Rational, Tag, Value, experimental::Writer};
use image::{ImageEncoder, codecs::png::PngEncoder};
use openai::{Mood, OpenAi};
use pinhole::{
    api::{self, Context},
    config::Config,
    gateway::Gateway,
    store::{self, Store, budgets},
};
use pinhole_ai::chatgpt::{FINDS, READS};
use pinhole_api::{ReadingState, SignedIn, Ticket, TicketState};
use pinhole_phone::{
    ai::{Ai, Choice},
    background::Transfer,
    chatgpt::{ChatGpt, Plan as Connected, Stop, View, sign_in::Problem},
    outbox::new_id,
    session,
    worker::{Command, Home, News, Worker},
};
use rune::{FileHandle, credentials::Credentials};
use tempfile::TempDir;

fn png(shade: u8) -> Vec<u8> {
    let field = |tag, value| Field {
        tag,
        ifd_num: In::PRIMARY,
        value,
    };
    let degrees = [(52, 1), (30, 1), (0, 1)].map(|(num, denom)| Rational { num, denom });
    let letter = |letter: &[u8]| Value::Ascii(vec![letter.to_vec()]);
    let fields = [
        field(Tag::GPSLatitudeRef, letter(b"N")),
        field(Tag::GPSLatitude, Value::Rational(degrees.to_vec())),
        field(Tag::GPSLongitudeRef, letter(b"E")),
        field(Tag::GPSLongitude, Value::Rational(degrees.to_vec())),
    ];
    let mut writer = Writer::new();
    for field in &fields {
        writer.push_field(field);
    }
    let mut exif = Cursor::new(Vec::new());
    writer.write(&mut exif, false).unwrap();
    let mut bytes = Vec::new();
    let mut encoder = PngEncoder::new(&mut bytes);
    encoder.set_exif_metadata(exif.into_inner()).unwrap();
    image::RgbImage::from_pixel(8, 6, image::Rgb([shade, 0, 0]))
        .write_with_encoder(encoder)
        .unwrap();
    bytes
}

/// The AI, the map server, and what is between the phone and the backend.
#[derive(Clone)]
struct World(Arc<Mutex<Inner>>);

struct Inner {
    ai: u16,
    slowness: Duration,
    /// Photos that the AI was asked about.
    questions: usize,
    /// Nothing reaches the backend.
    is_offline: bool,
    /// What the phone asked for, without photos and lists.
    paths: Vec<String>,
}

const SHOP: &str = r#"{"elements":[{"type":"node","id":5,"version":1,"lat":52.5,"lon":52.5,
    "tags":{"shop":"bakery","name":"Bakkerij"}}]}"#;
const PLACE: &str = r#"{"result":{"usage":{"input_tokens":9000},"answers":{
    "place":{"probabilities":{"p001":0.97,"none":0.03}},
    "relation":{"choice":"same"},"kind":{"choice":"shop=bakery"}}}}"#;

const SIGN: &str = r#"{"name":{"value":"Bakkerij","quote":"B","certainty":"clear",
    "box":{"left":1,"top":1,"right":9,"bottom":9}},"category":"bakery","hours":null,
    "facts":[],"notices":[]}"#;

/// What the models on the mapper's own plan say.
struct Plan;

impl openai::Models for Plan {
    fn read(&self, _: &[u8]) -> String {
        SIGN.into()
    }

    fn find(&self, _: &serde_json::Value) -> serde_json::Value {
        // Its certainty does not matter.
        serde_json::json!({ "kind": "shop=bakery", "place": "p001", "relation": "same", "sure": 30 })
    }
}

fn sign() -> String {
    serde_json::json!({ "usage": { "prompt_tokens": 5000, "completion_tokens": 1200 },
        "choices": [{ "finish_reason": "stop", "message": { "content": SIGN } }] })
    .to_string()
}

impl World {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(Inner {
            ai: 200,
            slowness: Duration::ZERO,
            questions: 0,
            is_offline: false,
            paths: Vec::new(),
        })))
    }

    fn change(&self, change: impl FnOnce(&mut Inner)) {
        change(&mut self.0.lock().unwrap());
    }

    fn questions(&self) -> usize {
        self.0.lock().unwrap().questions
    }

    async fn outside(self, request: Request) -> Response {
        let path = request.uri().path().to_owned();
        drop(to_bytes(request.into_body(), usize::MAX).await);
        if path.ends_with("/map") {
            return Body::from(SHOP).into_response();
        }
        if path.ends_with("/run") {
            return Body::from(PLACE).into_response();
        }
        let (slowness, status) = {
            let mut inner = self.0.lock().unwrap();
            inner.questions += 1;
            (inner.slowness, inner.ai)
        };
        tokio::time::sleep(slowness).await;
        (StatusCode::from_u16(status).unwrap(), sign()).into_response()
    }

    async fn between(self, request: Request, next: Next) -> Response {
        let path = request.uri().path().to_owned();
        let is_offline = {
            let mut inner = self.0.lock().unwrap();
            inner.paths.push(path);
            inner.is_offline
        };
        if is_offline {
            return StatusCode::BAD_GATEWAY.into_response();
        }
        let answer = next.run(request).await;
        // The line can break while the phone waits.
        if self.0.lock().unwrap().is_offline {
            return StatusCode::BAD_GATEWAY.into_response();
        }
        answer
    }
}

struct Backend {
    runtime: tokio::runtime::Runtime,
    address: SocketAddr,
    folder: TempDir,
    world: World,
    openai: Arc<OpenAi>,
    /// Where the stand-in for OpenAI is.
    openai_address: String,
}

impl Backend {
    /// The budget of everyone, in dollars.
    fn start(dollars: f64) -> Self {
        let folder = TempDir::new().unwrap();
        let world = World::new();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let bind = || {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let address = listener.local_addr().unwrap();
            (listener, address)
        };
        let ((outside, out), (inside, address)) = (bind(), bind());
        let other = world.clone();
        let openai = OpenAi::new(Plan);
        let services = axum::Router::new()
            .nest("/openai", openai::routes(&openai))
            .fallback(move |request| other.clone().outside(request))
            .layer(axum::extract::DefaultBodyLimit::disable());
        let config = Config {
            overpass_url: format!("http://{out}/map"),
            ai_budget_per_user: dollars,
            ..Config::default()
        };
        let data = folder.path().join("server");
        let store = Arc::new(runtime.block_on(Store::open(&data)).unwrap());
        let gateway = Gateway::new(&format!("http://{out}"), "gw", "secret").unwrap();
        let context = Context::with_gateway(store, &config, Some(gateway)).unwrap();
        let between = world.clone();
        let router = api::router(Arc::new(context)).layer(from_fn(move |request, next| {
            between.clone().between(request, next)
        }));
        runtime.spawn(async move {
            let listener = tokio::net::TcpListener::from_std(outside).unwrap();
            axum::serve(listener, services).await.unwrap();
        });
        runtime.spawn(async move {
            let listener = tokio::net::TcpListener::from_std(inside).unwrap();
            let service = router.into_make_service_with_connect_info::<SocketAddr>();
            axum::serve(listener, service).await.unwrap();
        });
        runtime.block_on(async {
            let mut db = store::connect(&data).await.unwrap();
            let vault = pinhole::vault::Vault::open(&data).unwrap();
            let token = pinhole::accounts::dev_session(&mut db, &vault, None).await;
            std::fs::write(data.join("session"), token.unwrap()).unwrap();
        });
        Self {
            runtime,
            address,
            folder,
            world,
            openai,
            openai_address: format!("http://{out}/openai"),
        }
    }

    /// Connects the mapper's own plan on a phone with these credentials, as the first one to use.
    fn connect(&self, credentials: &Credentials) {
        // What the app saves. It has to understand this after each update.
        let record = serde_json::json!({
            "client_id": "client", "subject": "someone", "email": "someone@example.org",
            "tokens": { "access": "outdated", "refresh": self.openai.invite(), "until": 0 },
            "stop": null,
        });
        let secret = record.to_string().into_bytes();
        credentials
            .write_account("me.ascrazy.pinhole.chatgpt", "user-1", &secret)
            .unwrap();
    }

    /// What was spent, once nothing is on its way.
    fn spent(&self) -> i64 {
        self.runtime.block_on(async {
            let data = self.folder.path().join("server");
            let mut db = store::connect(&data).await.unwrap();
            let sql = "SELECT coalesce(sum(spent), 0) FROM ai_budgets
                       WHERE NOT EXISTS (SELECT 1 FROM ai_reservations)";
            sqlx::query_scalar(sql).fetch_one(&mut db).await.unwrap()
        })
    }

    fn change(&self, sql: &'static str) {
        self.runtime.block_on(async {
            let data = self.folder.path().join("server");
            let mut db = store::connect(&data).await.unwrap();
            sqlx::query(sql).execute(&mut db).await.unwrap();
        });
    }

    fn number(&self, sql: &'static str) -> i64 {
        self.runtime.block_on(async {
            let data = self.folder.path().join("server");
            let mut db = store::connect(&data).await.unwrap();
            sqlx::query_scalar(sql).fetch_one(&mut db).await.unwrap()
        })
    }

    fn phone(&self, name: &str) -> Phone {
        self.phone_with(name, Credentials::memory())
    }

    fn phone_with(&self, name: &str, credentials: Credentials) -> Phone {
        let has_plan = credentials.read_account("me.ascrazy.pinhole.chatgpt", "user-1");
        if has_plan.unwrap().is_some() {
            FIRST.save(&self.folder.path().join(name).join("files"), 1);
        }
        let token = self.folder.path().join("server/session");
        let session = SignedIn {
            token: std::fs::read_to_string(token).unwrap(),
            osm_id: 1,
            name: "Developer".into(),
        };
        session::save(&credentials, &session).unwrap();
        let (commands, receiver) = channel();
        let (tell, news) = channel();
        let storage = self.folder.path().join(name);
        let transfer = Arc::<Transfer>::default();
        let chatgpt = ChatGpt::new(Some(&self.openai_address), credentials.clone());
        let chatgpt = Arc::new(chatgpt);
        let home = Home {
            chatgpt: Arc::clone(&chatgpt),
            transfer: Arc::clone(&transfer),
            address: format!("http://{}", self.address),
            files: storage.join("files"),
            cache: storage.join("cache"),
            credentials,
            tell: Arc::new(move |item| drop(tell.send(item))),
        };
        let worker = std::thread::spawn(move || Worker::run(home, &receiver));
        Phone {
            commands,
            news,
            worker,
            transfer,
            chatgpt,
            shown: RefCell::default(),
        }
    }
}

/// As after connecting a plan.
const FIRST: Choice = Choice {
    is_pinhole_on: true,
    first: Ai::ChatGpt,
};

struct Phone {
    commands: Sender<Command>,
    news: Receiver<News>,
    worker: JoinHandle<()>,
    transfer: Arc<Transfer>,
    chatgpt: Arc<ChatGpt>,
    /// The walk on the screen.
    shown: RefCell<String>,
}

impl Phone {
    /// Why the mapper's plan cannot be used.
    fn stop_of_plan(&self) -> Option<Stop> {
        self.chatgpt.plan(1).unwrap().stop
    }

    fn send(&self, command: Command) {
        if let Command::Show(Some(walk_id)) = &command {
            self.shown.borrow_mut().clone_from(walk_id);
        }
        self.commands.send(command).unwrap();
    }

    fn add(&self, walk_id: &str, shades: std::ops::Range<u8>) {
        let photo = |shade| FileHandle::from_bytes("photo.png", png(shade));
        self.send(Command::Add {
            walk_id: walk_id.into(),
            photos: shades.map(photo).collect(),
        });
        self.send(Command::Show(Some(walk_id.into())));
    }

    /// Waits until the tickets of the walk on the screen look like this.
    fn until(&self, what: &str, fits: impl Fn(&[Ticket]) -> bool) -> Vec<Ticket> {
        let end = Instant::now() + Duration::from_secs(40);
        let mut last = Vec::new();
        while let Ok(news) = self
            .news
            .recv_timeout(end.saturating_duration_since(Instant::now()))
        {
            if let News::Server { details, .. } = news
                && let Some(detail) = details
                    .into_iter()
                    .find(|detail| detail.walk.id == *self.shown.borrow())
            {
                last = detail.tickets;
                if fits(&last) {
                    return last;
                }
            }
        }
        panic!("no {what}: {last:#?}");
    }

    fn until_ready(&self, count: usize) -> Vec<Ticket> {
        self.until("results", |tickets| {
            let is_ready = |ticket: &Ticket| ticket.state == TicketState::NeedsReview;
            tickets.len() == count && tickets.iter().all(is_ready)
        })
    }

    /// As when Android ends the app: what is only in memory is gone.
    fn stop(self) {
        drop(self.commands);
        self.worker.join().unwrap();
    }
}

fn until(what: &str, is_so: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !is_so() {
        assert!(Instant::now() < end, "never {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// For a photo and its place.
const COST: i64 = 809 + 397;

#[test]
fn photos_are_read_and_their_places_found() {
    let backend = Backend::start(1.0);
    let phone = backend.phone("phone");
    phone.add(&new_id(), 0..5);
    let tickets = phone.until_ready(5);
    assert!(tickets.iter().all(|t| t.facts.len() == 2));
    assert!(tickets.iter().all(|t| t.place.as_ref().unwrap().by_app));
    assert_eq!((backend.world.questions(), backend.spent()), (5, 5 * COST));
    // Android can stop the app now, and nothing is left behind.
    until("done", || phone.transfer.now().packed() == 0);
    // Of each photo, there is a copy in which small letters can be read, and a small one.
    let photos = names(&backend, "phone");
    assert!(!photos.iter().any(|name| name.starts_with("original-")));
    assert_eq!(photos.len(), 10, "{photos:?}");
    // No picture went to the server, and none came back.
    let paths = std::mem::take(&mut backend.world.0.lock().unwrap().paths);
    assert!(!paths.iter().any(|path| path.contains("/api/v1/photos/")));
    assert_eq!(backend.number("SELECT count(*) FROM photo_blobs"), 0);
}

/// The photos in the folder of the mapper on a phone.
fn names(backend: &Backend, phone: &str) -> Vec<String> {
    let folder = backend
        .folder
        .path()
        .join(phone)
        .join("files/user-1/photos");
    let files = std::fs::read_dir(folder).into_iter().flatten();
    let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
    names.collect()
}

#[test]
fn an_app_that_was_stopped_goes_on_and_pays_once() {
    let backend = Backend::start(1.0);
    let world = &backend.world;
    world.change(|world| world.slowness = Duration::from_millis(1500));
    let phone = backend.phone("phone");
    let walk = new_id();
    phone.add(&walk, 0..3);
    until("asked", || world.questions() == 3);
    phone.stop();
    let opened = Instant::now();
    let phone = backend.phone("phone");
    phone.send(Command::Show(Some(walk)));
    phone.until_ready(3);
    // It does not wait until its old tasks are given to others.
    assert!(opened.elapsed() < Duration::from_secs(30));
    assert_eq!((world.questions(), backend.spent()), (3, 3 * COST));
}

#[test]
fn a_lost_connection_costs_nothing() {
    let backend = Backend::start(1.0);
    let world = &backend.world;
    world.change(|world| world.slowness = Duration::from_millis(500));
    let phone = backend.phone("phone");
    phone.add(&new_id(), 0..2);
    until("asked", || world.questions() == 2);
    world.change(|world| world.is_offline = true);
    std::thread::sleep(Duration::from_secs(2));
    assert!(phone.transfer.now().left > 0, "it is not over");
    world.change(|world| world.is_offline = false);
    phone.until_ready(2);
    assert_eq!((world.questions(), backend.spent()), (2, 2 * COST));
}

#[test]
fn another_phone_leaves_a_photo_to_the_one_that_has_it() {
    let backend = Backend::start(1.0);
    let world = &backend.world;
    // The first phone gets no answer, and is then away.
    world.change(|world| world.ai = 503);
    let phone = backend.phone("phone");
    let walk = new_id();
    phone.add(&walk, 0..1);
    phone.until("failure", |tickets| {
        tickets.iter().any(|ticket| ticket.problem.is_some())
    });
    phone.stop();
    world.change(|world| world.ai = 200);
    // After a failure, it is tried again later.
    backend.change("UPDATE jobs SET run_after = 1");
    let before = world.questions();
    let other = backend.phone("other");
    other.send(Command::Show(Some(walk.clone())));
    let state = || {
        let sql = "SELECT 100 * starts + 10 * attempts + (status = 'queued') FROM jobs";
        backend.number(sql)
    };
    let is_waiting = |tickets: &[Ticket]| {
        let is_free = |ticket: &Ticket| ticket.reading == ReadingState::Waiting && !ticket.stuck;
        tickets.len() == 1 && tickets.iter().all(is_free)
    };
    other.until("the photo", is_waiting);
    for _ in 0..15 {
        other.send(Command::Visible(true));
        std::thread::sleep(Duration::from_millis(100));
    }
    other.until("the same", is_waiting);
    assert_eq!(state(), 11, "no try is used up");
    assert_eq!(world.questions(), before);
    // Android need not keep this one awake for what it cannot do.
    until("nothing", || other.transfer.now().packed() == 0);

    // Then the first one is back.
    let phone = backend.phone("phone");
    other.until_ready(1);
    assert_eq!(world.questions(), before + 1);
    drop(phone);

    // If it never comes back, the mapper can add the photo to the other one.
    world.change(|world| world.ai = 503);
    let phone = backend.phone("phone");
    phone.add(&walk, 1..2);
    phone.until("another failure", |tickets| {
        tickets.iter().any(|ticket| ticket.problem.is_some())
    });
    phone.stop();
    world.change(|world| world.ai = 200);
    backend.change("UPDATE jobs SET run_after = 1");
    other.send(Command::Add {
        walk_id: new_id(),
        photos: vec![FileHandle::from_bytes("photo.png", png(1))],
    });
    other.until_ready(2);
}

#[test]
fn a_photo_that_an_older_app_uploaded_is_read_on_any_phone() {
    let backend = Backend::start(1.0);
    let walk = new_id();
    backend.world.change(|world| world.ai = 503);
    let phone = backend.phone("phone");
    phone.add(&walk, 0..1);
    phone.until("failure", |tickets| {
        tickets.iter().any(|ticket| ticket.problem.is_some())
    });
    phone.stop();
    backend.world.change(|world| world.ai = 200);
    backend.change("UPDATE jobs SET run_after = 1");
    backend.runtime.block_on(async {
        let data = backend.folder.path().join("server");
        let mut db = store::connect(&data).await.unwrap();
        sqlx::query("INSERT INTO photo_blobs SELECT id, ?1, ?1 FROM photos")
            .bind(png(0))
            .execute(&mut db)
            .await
            .unwrap();
    });
    let other = backend.phone("other");
    other.send(Command::Show(Some(walk)));
    other.until_ready(1);
    let paths = std::mem::take(&mut backend.world.0.lock().unwrap().paths);
    assert!(paths.iter().any(|path| path.ends_with("/for-reading")));
}

#[test]
fn a_photo_that_failed_can_be_tried_again() {
    let backend = Backend::start(1.0);
    let phone = backend.phone("phone");
    backend.world.change(|world| world.ai = 400);
    phone.add(&new_id(), 0..1);
    let stuck = phone.until("the end", |tickets| tickets.iter().any(|t| t.stuck));
    // The original is still there, because nothing else is.
    assert!(
        names(&backend, "phone")
            .iter()
            .any(|name| name.starts_with("original-"))
    );
    backend.world.change(|world| world.ai = 200);
    phone.send(Command::Retry(stuck[0].id.clone()));
    phone.until_ready(1);
    until("tidied", || {
        !names(&backend, "phone")
            .iter()
            .any(|name| name.starts_with("original-"))
    });
}

#[test]
fn a_used_up_budget_waits_for_more() {
    // Enough for one photo.
    let backend = Backend::start(0.0013);
    let phone = backend.phone("phone");
    phone.add(&new_id(), 0..3);
    let is_waiting = |ticket: &Ticket| {
        ticket.state == TicketState::Working && ticket.reading == ReadingState::Waiting
    };
    phone.until("one result", |tickets| {
        let waiting = tickets.iter().filter(|ticket| is_waiting(ticket)).count();
        tickets.len() == 3 && waiting == 2
    });
    assert_eq!(backend.world.questions(), 1);
    // Android need not keep the app running for that.
    until("rest", || phone.transfer.now().packed() == 0);
    backend.runtime.block_on(async {
        let mut db = store::connect(&backend.folder.path().join("server"))
            .await
            .unwrap();
        budgets::give(&mut db, 1, 1_000_000).await.unwrap();
    });
    // The app is opened, or asks again by itself after a while.
    phone.send(Command::Visible(true));
    phone.until("the others", |tickets| {
        tickets
            .iter()
            .all(|ticket| ticket.state != TicketState::Working)
    });
    assert_eq!(backend.world.questions(), 3);
}

#[test]
fn trying_again_does_not_wait_for_the_pause() {
    let backend = Backend::start(1.0);
    let world = &backend.world;
    // It would always end in the same way, so the mapper decides.
    world.change(|world| world.ai = 400);
    let phone = backend.phone("phone");
    phone.add(&new_id(), 0..1);
    let tickets = phone.until("failure", |tickets| tickets.iter().any(|t| t.stuck));
    assert_eq!(
        (world.questions(), tickets[0].reading),
        (1, ReadingState::Failed)
    );
    world.change(|world| world.ai = 200);
    phone.send(Command::Retry(tickets[0].id.clone()));
    phone.until_ready(1);
}

#[test]
fn the_ai_is_left_alone_while_it_has_no_money() {
    let backend = Backend::start(1.0);
    let world = &backend.world;
    world.change(|world| world.ai = 429);
    let phone = backend.phone("phone");
    phone.add(&new_id(), 0..6);
    let tickets = phone.until("refusals", |tickets| {
        tickets.len() == 6 && tickets.iter().any(|ticket| ticket.problem.is_some())
    });
    let told = tickets.iter().find_map(|ticket| ticket.problem.as_deref());
    assert!(told.unwrap().contains("spending limit"));
    assert!(tickets.iter().all(|ticket| !ticket.stuck));
    std::thread::sleep(Duration::from_secs(1));
    // Only those that were on their way at once.
    assert!(world.questions() <= 3, "{}", world.questions());
    assert_eq!(backend.spent(), 0);
}

#[test]
fn the_folder_of_a_phone_keeps_its_id() {
    let backend = Backend::start(1.0);
    let id = |name: &str| {
        backend.phone(name).stop();
        let file = Path::new(name).join("files/phone-id");
        std::fs::read_to_string(backend.folder.path().join(file)).unwrap()
    };
    assert_eq!(id("a"), id("a"));
    assert_ne!(id("a"), id("b"));
}

#[test]
fn a_connected_plan_does_everything_and_costs_nobody_else_anything() {
    // Our own AI could not even read one photo.
    let backend = Backend::start(0.0);
    let credentials = Credentials::memory();
    backend.connect(&credentials);
    let phone = backend.phone_with("phone", credentials);
    phone.add(&new_id(), 0..4);
    let tickets = phone.until_ready(4);
    assert!(tickets.iter().all(|t| t.place.as_ref().unwrap().by_app));
    let openai = &backend.openai;
    assert_eq!((openai.asked(READS), openai.asked(FINDS)), (4, 4));
    // Several threads needed access at once, and only one got it for all.
    assert_eq!(openai.lock().renewed, 1);
    assert_eq!((backend.world.questions(), backend.spent()), (0, 0));
    let folder = backend.folder.path().join("phone/files/user-1/answers");
    until("no answers left", || {
        std::fs::read_dir(&folder).unwrap().count() == 0
    });
    until("done", || phone.transfer.now().packed() == 0);
    // Access that ends early is renewed.
    openai.end_access();
    phone.add(&new_id(), 4..5);
    phone.until_ready(1);
    assert_eq!(openai.lock().renewed, 2);
}

#[test]
fn an_answer_of_the_plan_is_saved_before_the_server_hears_of_it() {
    let backend = Backend::start(0.0);
    let world = &backend.world;
    let credentials = Credentials::memory();
    backend.connect(&credentials);
    backend.openai.lock().slowness = Duration::from_millis(1000);
    let phone = backend.phone_with("phone", credentials.clone());
    let walk = new_id();
    phone.add(&walk, 0..2);
    until("asked", || backend.openai.asked(READS) == 2);
    // The answers arrive, but the server cannot be reached, and Android ends the app.
    world.change(|world| world.is_offline = true);
    let folder = backend.folder.path().join("phone/files/user-1/answers");
    until("saved", || {
        std::fs::read_dir(&folder).is_ok_and(|files| files.count() == 2)
    });
    phone.stop();
    world.change(|world| world.is_offline = false);
    let phone = backend.phone_with("phone", credentials);
    phone.send(Command::Show(Some(walk)));
    phone.until_ready(2);
    assert_eq!(backend.openai.asked(READS), 2);
}

#[test]
fn a_reached_limit_pauses_everything_without_our_ai() {
    let backend = Backend::start(1.0);
    let credentials = Credentials::memory();
    backend.connect(&credentials);
    backend.openai.lock().mood = Mood::LimitUntil;
    let phone = backend.phone_with("phone", credentials.clone());
    let walk = new_id();
    phone.add(&walk, 0..5);
    until("limited", || {
        matches!(
            phone.stop_of_plan(),
            Some(Stop::Limit { until: Some(_), .. })
        )
    });
    let waiting = |tickets: &[Ticket]| {
        let waits = |ticket: &Ticket| {
            ticket.reading == ReadingState::Waiting && ticket.problem.is_none() && !ticket.stuck
        };
        tickets.len() == 5 && tickets.iter().all(waits)
    };
    phone.until("waiting photos", waiting);
    // Android need not keep the app running for that.
    until("rest", || phone.transfer.now().packed() == 0);
    // It is still known after a restart.
    phone.stop();
    let phone = backend.phone_with("phone", credentials);
    phone.send(Command::Show(Some(walk)));
    phone.until("waiting photos", waiting);
    assert_eq!((backend.world.questions(), backend.spent()), (0, 0));
    assert_eq!(backend.openai.asked(READS), 0);

    backend.openai.lock().mood = Mood::Well;
    phone.chatgpt.try_again(1);
    phone.send(Command::Retry(String::new()));
    phone.send(Command::Visible(true));
    phone.until_ready(5);
    assert_eq!((phone.stop_of_plan(), backend.spent()), (None, 0));
}

#[test]
fn each_trouble_with_a_plan_is_told_apart() {
    let backend = Backend::start(1.0);
    let stop = |mood| {
        let credentials = Credentials::memory();
        backend.connect(&credentials);
        backend.openai.lock().mood = mood;
        let phone = backend.phone_with(&format!("{mood:?}"), credentials);
        phone.add(&new_id(), 0..1);
        until("stopped", || phone.stop_of_plan().is_some());
        let stop = phone.stop_of_plan();
        phone.stop();
        stop
    };
    let limit = stop(Mood::Limit);
    assert!(matches!(limit, Some(Stop::Limit { until: None, .. })));
    assert_eq!(stop(Mood::Ended), Some(Stop::Ended));
    assert_eq!(stop(Mood::NotAllowed), Some(Stop::NotAllowed));
    assert_eq!(stop(Mood::Unsupported), Some(Stop::Unsupported));
    // Our own AI never took over.
    assert_eq!((backend.world.questions(), backend.spent()), (0, 0));
}

#[test]
fn a_photo_can_fail_without_the_plan() {
    for (mood, is_final, words) in [
        (Mood::Refuses, true, "refused"),
        (Mood::BreaksOff, false, "did not answer"),
        (Mood::Down, false, "did not answer"),
    ] {
        let backend = Backend::start(1.0);
        let credentials = Credentials::memory();
        backend.connect(&credentials);
        backend.openai.lock().mood = mood;
        let phone = backend.phone_with("phone", credentials);
        phone.add(&new_id(), 0..1);
        let failed = phone.until("failure", |tickets| {
            tickets.iter().any(|ticket| ticket.problem.is_some())
        });
        let problem = failed[0].problem.as_deref().unwrap();
        assert!(problem.contains(words), "{mood:?}: {problem}");
        assert_eq!(failed[0].stuck, is_final, "{mood:?}");
        assert_eq!((phone.stop_of_plan(), backend.spent()), (None, 0));
    }
}

/// Signs in to ChatGPT in the browser, and waits until the app shows how that went.
fn sign_in(phone: &Phone, another: bool, answer: &str) -> View {
    phone.send(Command::ConnectPlan { another });
    let page = loop {
        if let News::Browse(page) = phone.news.recv_timeout(Duration::from_secs(20)).unwrap() {
            break page;
        }
    };
    // The way back leads to the app, and says how it went.
    let mut end = ureq::get(format!("{page}&allow={answer}")).call().unwrap();
    let end = end.body_mut().read_to_string().unwrap();
    assert!(end.contains("me.ascrazy.pinhole://chatgpt"), "{end}");
    loop {
        if let News::Plan(view) = phone.news.recv_timeout(Duration::from_secs(20)).unwrap()
            && !view.is_connecting
        {
            return view;
        }
    }
}

#[test]
fn photos_that_waited_for_the_budget_go_on_with_a_plan() {
    let backend = Backend::start(0.0);
    let credentials = Credentials::memory();
    let phone = backend.phone_with("phone", credentials.clone());
    let walk = new_id();
    phone.add(&walk, 0..2);
    phone.until("waiting photos", |tickets| {
        let waits = |ticket: &Ticket| ticket.reading == ReadingState::Waiting;
        tickets.len() == 2 && tickets.iter().all(waits)
    });
    let view = sign_in(&phone, false, "yes");
    let plan = Connected {
        email: "someone@example.org".into(),
        account_id: "someone".into(),
        stop: None,
        is_unreachable: false,
    };
    assert_eq!((view.plan.as_ref(), view.problem), (Some(&plan), None));
    phone.until_ready(2);
    assert_eq!(
        (backend.world.questions(), backend.openai.asked(READS)),
        (0, 2)
    );

    // Signing out of Pinhole ends it, and nobody else on this phone can use it.
    phone.send(Command::SignOut);
    until("revoked", || backend.openai.lock().revoked == 1);
    assert_eq!(phone.chatgpt.plan(1), None);
    assert_eq!(phone.chatgpt.view(2), View::default());
}

#[test]
fn a_sign_in_that_does_not_work_says_why() {
    let backend = Backend::start(1.0);
    let phone = backend.phone("phone");
    let view = sign_in(&phone, false, "no");
    assert_eq!((view.plan, view.problem), (None, Some(Problem::Denied)));
    backend.openai.lock().allows_plan = false;
    let view = sign_in(&phone, false, "yes");
    assert_eq!(
        (view.plan, view.problem),
        (None, Some(Problem::WithoutPlan))
    );
    backend.openai.lock().allows_plan = true;
    assert!(sign_in(&phone, false, "yes").plan.is_some());

    // The browser is signed in to another account now.
    phone.send(Command::DisconnectPlan);
    until("disconnected", || phone.chatgpt.plan(1).is_none());
    backend.openai.lock().subject = "another";
    let view = sign_in(&phone, false, "yes");
    assert_eq!(
        (view.plan, view.problem),
        (None, Some(Problem::OtherAccount))
    );
    let view = sign_in(&phone, true, "yes");
    assert_eq!(view.plan.unwrap().email, "another@example.org");

    // Without the browser.
    phone.send(Command::DisconnectPlan);
    phone.send(Command::ConnectPlan { another: false });
    until("connecting", || phone.chatgpt.is_connecting());
    phone.send(Command::GiveUpPlan);
    until("given up", || !phone.chatgpt.view(1).is_connecting);
    assert_eq!(phone.chatgpt.view(1).problem, None);
}

#[test]
fn a_plan_ends_with_the_account() {
    let backend = Backend::start(1.0);
    let credentials = Credentials::memory();
    let phone = backend.phone_with("phone", credentials.clone());
    assert!(sign_in(&phone, false, "yes").plan.is_some());
    phone.send(Command::DeleteAccount);
    until("forgotten", || phone.chatgpt.view(1) == View::default());
    let left = credentials.read_account("me.ascrazy.pinhole.chatgpt", "user-1");
    assert!(left.unwrap().is_none());
    until("revoked", || backend.openai.lock().revoked == 1);
}

#[test]
fn the_first_ai_does_everything_and_the_mapper_can_change_which_one_that_is() {
    let backend = Backend::start(1.0);
    let phone = backend.phone("phone");
    let asked = || (backend.world.questions(), backend.openai.asked(READS));
    let models = |tickets: &[Ticket]| -> Vec<_> {
        let photos = tickets.iter().flat_map(|ticket| &ticket.photos);
        photos
            .map(|photo| Ai::of_model(photo.read_by.as_deref().unwrap()))
            .collect()
    };
    // Whoever connects a plan wants to use it.
    assert!(sign_in(&phone, false, "yes").plan.is_some());
    phone.add(&new_id(), 0..1);
    assert_eq!(models(&phone.until_ready(1)), [Ai::ChatGpt]);
    assert_eq!(asked(), (0, 1));

    phone.send(Command::ChooseAi(Choice::default()));
    phone.add(&new_id(), 1..2);
    assert_eq!(models(&phone.until_ready(1)), [Ai::Pinhole]);
    assert_eq!(asked(), (1, 1));

    // Without ours, the plan is the only one, whatever comes first.
    let first = Ai::Pinhole;
    let off = Choice {
        is_pinhole_on: false,
        first,
    };
    phone.send(Command::ChooseAi(off));
    phone.add(&new_id(), 2..3);
    phone.until_ready(1);
    assert_eq!(asked(), (1, 2));

    // Without any, photos wait until there is one again.
    phone.send(Command::DisconnectPlan);
    until("disconnected", || phone.chatgpt.plan(1).is_none());
    phone.add(&new_id(), 3..4);
    let is_waiting =
        |tickets: &[Ticket]| tickets.len() == 1 && tickets[0].reading == ReadingState::Waiting;
    phone.until("a waiting photo", is_waiting);
    until("rest", || phone.transfer.now().packed() == 0);
    assert_eq!(asked(), (1, 2));
    phone.send(Command::ChooseAi(Choice::default()));
    phone.until_ready(1);
    assert_eq!(asked(), (2, 2));
}

#[test]
fn an_answer_that_was_paid_before_is_used_first() {
    let backend = Backend::start(1.0);
    let world = &backend.world;
    world.change(|world| world.slowness = Duration::from_millis(500));
    let credentials = Credentials::memory();
    let phone = backend.phone_with("phone", credentials.clone());
    let walk = new_id();
    phone.add(&walk, 0..1);
    until("asked", || world.questions() == 1);
    phone.stop();
    backend.connect(&credentials);
    let phone = backend.phone_with("phone", credentials);
    phone.send(Command::Show(Some(walk)));
    phone.until_ready(1);
    assert_eq!((world.questions(), backend.openai.asked(READS)), (1, 0));
    assert_eq!(backend.openai.asked(FINDS), 1);
}
