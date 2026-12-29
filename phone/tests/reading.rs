//! Reading photos on the phone, against the real backend with a fake AI and a fake map server.
#![allow(clippy::unwrap_used)]

use std::{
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
use pinhole::{
    api::{self, Context},
    config::Config,
    gateway::Gateway,
    store::{self, Store, budgets},
};
use pinhole_api::{ReadingState, SignedIn, Ticket, TicketState};
use pinhole_phone::{
    background::Transfer,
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

fn sign() -> String {
    let sign = r#"{"name":{"value":"Bakkerij","quote":"B","certainty":"clear",
        "box":{"left":1,"top":1,"right":9,"bottom":9}},"category":"bakery","hours":null,
        "facts":[],"notices":[]}"#;
    serde_json::json!({ "usage": { "prompt_tokens": 5000, "completion_tokens": 1200 },
        "choices": [{ "finish_reason": "stop", "message": { "content": sign } }] })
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
        let services = axum::Router::new().fallback(move |request| other.clone().outside(request));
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
        }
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

    fn phone(&self, name: &str) -> Phone {
        let token = self.folder.path().join("server/session");
        let session = SignedIn {
            token: std::fs::read_to_string(token).unwrap(),
            osm_id: 1,
            name: "Developer".into(),
        };
        let credentials = Credentials::memory();
        session::save(&credentials, &session).unwrap();
        let (commands, receiver) = channel();
        let (tell, news) = channel();
        let storage = self.folder.path().join(name);
        let transfer = Arc::<Transfer>::default();
        let home = Home {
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
        }
    }
}

struct Phone {
    commands: Sender<Command>,
    news: Receiver<News>,
    worker: JoinHandle<()>,
    transfer: Arc<Transfer>,
}

impl Phone {
    fn send(&self, command: Command) {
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
            if let News::Server { mut details, .. } = news
                && let Some(detail) = details.pop()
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
    let cache = backend.folder.path().join("phone/cache/user-1");
    let files = std::fs::read_dir(&cache).unwrap_or_else(|_| panic!("{cache:?}"));
    let is_unread = |name: &str| name.starts_with("unread-");
    let unread =
        files.filter(|file| is_unread(file.as_ref().unwrap().file_name().to_str().unwrap()));
    assert_eq!(unread.count(), 0);
    // The phone had all of them, so none came back from the server.
    let paths = std::mem::take(&mut backend.world.0.lock().unwrap().paths);
    assert!(!paths.iter().any(|path| path.ends_with("/for-reading")));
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
    assert!(phone.transfer.now().reading > 0, "it is not over");
    world.change(|world| world.is_offline = false);
    phone.until_ready(2);
    assert_eq!((world.questions(), backend.spent()), (2, 2 * COST));
}

#[test]
fn another_phone_gets_the_photos_from_the_server() {
    let backend = Backend::start(1.0);
    let world = &backend.world;
    // The first phone never gets an answer, and is then lost.
    world.change(|world| world.ai = 503);
    let phone = backend.phone("phone");
    let walk = new_id();
    phone.add(&walk, 0..1);
    phone.until("failure", |tickets| {
        tickets.iter().any(|ticket| ticket.problem.is_some())
    });
    phone.stop();
    assert_eq!(backend.spent(), 0);
    world.change(|world| world.ai = 200);
    // After a failure, it is tried again later.
    backend.runtime.block_on(async {
        let mut db = store::connect(&backend.folder.path().join("server"))
            .await
            .unwrap();
        sqlx::query("UPDATE jobs SET run_after = 1")
            .execute(&mut db)
            .await
            .unwrap();
    });
    let other = backend.phone("other");
    other.send(Command::Show(Some(walk)));
    other.until_ready(1);
    let paths = std::mem::take(&mut world.0.lock().unwrap().paths);
    assert!(paths.iter().any(|path| path.ends_with("/for-reading")));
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
