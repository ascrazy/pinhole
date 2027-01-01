//! The phone's worker with the real backend, and stand-ins for everything around them: the AIs, the map server and
//! OpenStreetMap.
#![allow(dead_code, clippy::unwrap_used)]

#[path = "../../../dev/world/openai.rs"]
pub(crate) mod openai;
#[path = "../../../dev/world/osm.rs"]
pub(crate) mod osm;
#[path = "../../../dev/world/signer.rs"]
pub(crate) mod signer;

use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    io::Cursor,
    net::{SocketAddr, TcpListener},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use axum::{
    body::{Body, to_bytes},
    extract::Request,
    http::{Method, StatusCode},
    middleware::{Next, from_fn},
    response::{IntoResponse, Response},
};
use exif::{Field, In, Rational, Tag, Value, experimental::Writer};
use image::{ImageEncoder, codecs::png::PngEncoder};
use openai::OpenAi;
use osm::OpenStreetMap;
use pinhole::{
    api::{self, Context},
    config::Config,
    gateway::Gateway,
    store::{self, Store},
};
use pinhole_core::data::{Ticket, TicketState};
use pinhole_phone::{
    ai::{Ai, Choice},
    atlas::Atlas,
    background::Transfer,
    chatgpt::{ChatGpt, Stop},
    decisions::{Act, Decided},
    osm::Site,
    outbox::new_id,
    permits::Permits,
    session,
    worker::{Command, Home, News, Worker},
};
use pinhole_protocol::{Activated, Device};
use rune::{FileHandle, credentials::Credentials};
use tempfile::TempDir;

pub(crate) fn png(shade: u8) -> Vec<u8> {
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
pub(crate) struct World(pub(crate) Arc<Mutex<Inner>>, pub(crate) Arc<OpenStreetMap>);

pub(crate) struct Inner {
    pub(crate) ai: u16,
    pub(crate) slowness: Duration,
    /// No photo gets its answer before this is false again.
    pub(crate) is_thinking: bool,
    /// Photos that the AI was asked about.
    pub(crate) questions: usize,
    /// Nothing reaches the backend.
    pub(crate) is_offline: bool,
    /// Requests reach the backend, and the answers get lost.
    pub(crate) loses_answers: bool,
    /// What the phone asked the backend for.
    pub(crate) paths: Vec<String>,
    /// How the map server answers, and how often it was asked.
    pub(crate) map: u16,
    pub(crate) maps: usize,
}

pub(crate) const PLACE: &str = r#"{"result":{"usage":{"input_tokens":9000},"answers":{
    "place":{"probabilities":{"p001":0.97,"none":0.03}},
    "relation":{"choice":"same"},"kind":{"choice":"shop=bakery"}}}}"#;

pub(crate) const SIGN: &str = r#"{"name":{"value":"Bakkerij","quote":"B","certainty":"clear",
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
    pub(crate) fn new(osm: Arc<OpenStreetMap>) -> Self {
        let inner = Mutex::new(Inner {
            ai: 200,
            slowness: Duration::ZERO,
            is_thinking: false,
            questions: 0,
            is_offline: false,
            loses_answers: false,
            paths: Vec::new(),
            map: 200,
            maps: 0,
        });
        Self(Arc::new(inner), osm)
    }

    pub(crate) fn change(&self, change: impl FnOnce(&mut Inner)) {
        change(&mut self.0.lock().unwrap());
    }

    pub(crate) fn get<T>(&self, get: impl FnOnce(&Inner) -> T) -> T {
        get(&self.0.lock().unwrap())
    }

    pub(crate) fn uploads(&self) -> usize {
        self.1.lock().uploads()
    }

    pub(crate) fn questions(&self) -> usize {
        self.0.lock().unwrap().questions
    }

    async fn outside(self, request: Request) -> Response {
        let path = request.uri().path().to_owned();
        drop(to_bytes(request.into_body(), usize::MAX).await.unwrap());
        if path.ends_with("/map") {
            let mut inner = self.0.lock().unwrap();
            inner.maps += 1;
            let shop = self.1.lock().objects["node/5"].clone();
            let status = StatusCode::from_u16(inner.map).unwrap();
            let answer = serde_json::json!({ "elements": [shop] }).to_string();
            return (status, answer).into_response();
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
        while self.get(|world| world.is_thinking) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        (StatusCode::from_u16(status).unwrap(), sign()).into_response()
    }

    async fn between(self, request: Request, next: Next) -> Response {
        let path = request.uri().path().to_owned();
        let is_change = request.method() != Method::GET;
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
        let is_lost = self.get(|world| world.is_offline || world.loses_answers && is_change);
        if is_lost {
            return StatusCode::BAD_GATEWAY.into_response();
        }
        answer
    }
}

/// Leaves the session of an older app, which needed an account for Pinhole AI, and one that only fetched what the
/// server had.
pub(crate) fn sign_in_as_before(credentials: &Credentials) {
    let session = serde_json::json!({ "token": "t", "osm_id": 1, "name": "Developer" });
    let session = session.to_string().into_bytes();
    for service in OLD_SESSIONS {
        credentials.write(service, "session", &session).unwrap();
    }
}

pub(crate) const OLD_SESSIONS: [&str; 2] = ["me.ascrazy.pinhole", "me.ascrazy.pinhole.errand"];

fn bind() -> (TcpListener, SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    (listener, address)
}

pub(crate) struct Backend {
    pub(crate) runtime: tokio::runtime::Runtime,
    /// Our server, as phones reach it.
    pub(crate) server: axum::Router,
    pub(crate) folder: TempDir,
    pub(crate) world: World,
    pub(crate) openai: Arc<OpenAi>,
    pub(crate) osm: Arc<OpenStreetMap>,
    /// Where the stand-in for the map server is.
    pub(crate) overpass: String,
    /// Where the stand-in for OpenAI is.
    pub(crate) openai_address: String,
}

impl Backend {
    /// The budget of every phone, in dollars.
    pub(crate) fn start(dollars: f64) -> Self {
        let folder = TempDir::new().unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let (outside, out) = bind();
        let osm = OpenStreetMap::new(&format!("http://{out}/osm"), (42, "Anna"));
        osm.lock().put(serde_json::json!({
            "type": "node", "id": 5, "version": 1, "lat": 52.5, "lon": 52.5,
            "tags": { "shop": "bakery", "name": "Bakkerij" },
        }));
        let world = World::new(Arc::clone(&osm));
        let other = world.clone();
        let openai = OpenAi::new(Plan);
        let services = axum::Router::new()
            .nest("/openai", openai::routes(&openai))
            .nest("/osm", osm::routes(&osm))
            .fallback(move |request| other.clone().outside(request))
            .layer(axum::extract::DefaultBodyLimit::disable());
        let config = Config {
            overpass_url: format!("http://{out}/map"),
            tiles_url: format!("http://{out}/tiles/{{z}}/{{x}}/{{y}}"),
            ai_budget_per_device: dollars,
            ai_budget_per_day: 1000.0,
            ..Config::default()
        };
        let data = folder.path().join("server");
        let store = Arc::new(runtime.block_on(Store::open(&data)).unwrap());
        let gateway = Gateway::new(&format!("http://{out}"), "gw", "secret").unwrap();
        let context = Context::with_gateway(store, &config, Some(gateway)).unwrap();
        let between = world.clone();
        let server = api::router(Arc::new(context)).layer(from_fn(move |request, next| {
            between.clone().between(request, next)
        }));
        runtime.spawn(async move {
            let listener = tokio::net::TcpListener::from_std(outside).unwrap();
            axum::serve(listener, services).await.unwrap();
        });
        runtime.block_on(async {
            let mut db = store::connect(&data).await.unwrap();
            let token = pinhole::activation::dev_token(&mut db).await;
            std::fs::write(data.join("session"), token.unwrap()).unwrap();
        });
        Self {
            runtime,
            server,
            folder,
            world,
            openai,
            osm,
            overpass: format!("http://{out}/map"),
            openai_address: format!("http://{out}/openai"),
        }
    }

    /// Connects the mapper's own plan on a phone with these credentials, as the first one to use.
    pub(crate) fn connect(&self, credentials: &Credentials) {
        // What the app saves. It has to understand this after each update.
        let record = serde_json::json!({
            "client_id": "client", "subject": "someone", "email": "someone@example.org",
            "tokens": { "access": "outdated", "refresh": self.openai.invite(), "until": 0 },
            "stop": null,
        });
        let secret = record.to_string().into_bytes();
        credentials
            .write_account("me.ascrazy.pinhole.chatgpt", "phone", &secret)
            .unwrap();
    }

    /// What was spent, once nothing is on its way.
    pub(crate) fn spent(&self) -> i64 {
        self.runtime.block_on(async {
            let data = self.folder.path().join("server");
            let mut db = store::connect(&data).await.unwrap();
            let sql = "SELECT coalesce(sum(spent), 0) FROM devices
                       WHERE NOT EXISTS (SELECT 1 FROM ai_reservations)";
            sqlx::query_scalar(sql).fetch_one(&mut db).await.unwrap()
        })
    }

    pub(crate) fn change(&self, sql: impl Into<String>) {
        let sql = sqlx::AssertSqlSafe(sql.into());
        self.runtime.block_on(async {
            let data = self.folder.path().join("server");
            let mut db = store::connect(&data).await.unwrap();
            sqlx::raw_sql(sql).execute(&mut db).await.unwrap();
        });
    }

    pub(crate) fn number(&self, sql: &'static str) -> i64 {
        self.runtime.block_on(async {
            let data = self.folder.path().join("server");
            let mut db = store::connect(&data).await.unwrap();
            sqlx::query_scalar(sql).fetch_one(&mut db).await.unwrap()
        })
    }

    pub(crate) fn phone(&self, name: &str) -> Phone {
        self.phone_with(name, Credentials::memory())
    }

    /// With this, a phone uses Pinhole AI.
    pub(crate) fn active(&self) -> Activated {
        let token = self.folder.path().join("server/session");
        Activated {
            token: std::fs::read_to_string(token).unwrap(),
        }
    }

    /// A phone that publishes for the developer, and does not use Pinhole AI.
    pub(crate) fn phone_without_ai(&self, name: &str) -> Phone {
        let credentials = Credentials::memory();
        permit(&credentials, 1, "fake");
        self.connect_as(name, 1, "Developer");
        self.open(name, credentials)
    }

    /// Whoever was connected to OpenStreetMap last on a phone.
    pub(crate) fn connect_as(&self, name: &str, osm_id: i64, who: &str) {
        let owner = serde_json::json!({ "osm_id": osm_id, "name": who });
        std::fs::create_dir_all(self.files(name)).unwrap();
        std::fs::write(self.files(name).join("owner.json"), owner.to_string()).unwrap();
    }

    pub(crate) fn phone_with(&self, name: &str, credentials: Credentials) -> Phone {
        let has_plan = credentials.read_account("me.ascrazy.pinhole.chatgpt", "phone");
        if has_plan.unwrap().is_some() {
            FIRST.save(&self.folder.path().join(name).join("files"));
        }
        session::save(&credentials, &self.active()).unwrap();
        permit(&credentials, 1, "fake");
        self.connect_as(name, 1, "Developer");
        self.open(name, credentials)
    }

    /// Gives a phone what an older app left there: one of the folders in `tests/data/phones`.
    pub(crate) fn restore(&self, name: &str, state: &str) -> Credentials {
        let from = std::path::Path::new("tests/data/phones").join(state);
        copy(&from, &self.folder.path().join(name));
        let secrets = std::fs::read(from.join("secrets.json")).unwrap();
        let secrets: BTreeMap<String, String> = serde_json::from_slice(&secrets).unwrap();
        let credentials = Credentials::memory();
        for (place, secret) in secrets {
            let (service, account) = place.split_once(' ').unwrap();
            let secret = secret.as_bytes();
            credentials.write_account(service, account, secret).unwrap();
        }
        credentials
    }

    pub(crate) fn files(&self, phone: &str) -> std::path::PathBuf {
        self.folder.path().join(phone).join("files")
    }

    /// An address of our server for one start of the app. Nothing gets through any more once `is_over`.
    fn line(&self, is_over: &Arc<AtomicBool>) -> SocketAddr {
        let (listener, address) = bind();
        let is_over = Arc::clone(is_over);
        let server = self.server.clone();
        let server = server.layer(from_fn(move |request: Request, next: Next| {
            let is_over = is_over.load(Ordering::SeqCst);
            async move {
                if is_over {
                    return StatusCode::BAD_GATEWAY.into_response();
                }
                next.run(request).await
            }
        }));
        self.runtime.spawn(async move {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            let service = server.into_make_service_with_connect_info::<SocketAddr>();
            axum::serve(listener, service).await.unwrap();
        });
        address
    }

    /// Opens the app on a phone where whoever has a session in here is signed in.
    pub(crate) fn open(&self, name: &str, credentials: Credentials) -> Phone {
        let (commands, receiver) = channel();
        let (tell, news) = channel();
        let storage = self.folder.path().join(name);
        let transfer = Arc::<Transfer>::default();
        let chatgpt = ChatGpt::new(Some(&self.openai_address), credentials.clone());
        let chatgpt = Arc::new(chatgpt);
        let is_over = Arc::<AtomicBool>::default();
        let address = format!("http://{}", self.line(&is_over));
        let site = Site {
            url: self.osm.site.clone(),
            client_id: "client".into(),
        };
        let permits = Permits::new(site.clone(), credentials.clone(), &storage.join("files"));
        let home = Home {
            osm: site,
            permits: Arc::new(permits),
            atlas: Arc::new(Atlas::new(&address, &storage.join("files"))),
            connection: Arc::default(),
            chatgpt: Arc::clone(&chatgpt),
            transfer: Arc::clone(&transfer),
            address,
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
            is_over,
            transfer,
            chatgpt,
            shown: RefCell::default(),
            device: RefCell::default(),
            decided: Cell::new(0),
            osm_id: Cell::new(1),
        }
    }
}

pub(crate) fn copy(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Someone has signed in on a phone with these credentials.
pub(crate) fn permit(credentials: &Credentials, osm_id: i64, token: &str) {
    let account = session::folder(osm_id);
    let service = "me.ascrazy.pinhole.openstreetmap";
    credentials
        .write_account(service, &account, token.as_bytes())
        .unwrap();
}

/// The token that a phone has for someone.
pub(crate) fn permit_of(credentials: &Credentials, osm_id: i64) -> Option<String> {
    let service = "me.ascrazy.pinhole.openstreetmap";
    let found = credentials.read_account(service, &session::folder(osm_id));
    Some(String::from_utf8(found.unwrap()?.secret().to_vec()).unwrap())
}

/// As after connecting a plan.
pub(crate) const FIRST: Choice = Choice { first: Ai::ChatGpt };

pub(crate) struct Phone {
    pub(crate) commands: Sender<Command>,
    pub(crate) news: Receiver<News>,
    worker: JoinHandle<()>,
    is_over: Arc<AtomicBool>,
    pub(crate) transfer: Arc<Transfer>,
    pub(crate) chatgpt: Arc<ChatGpt>,
    /// What the app shows.
    shown: RefCell<BTreeMap<String, Ticket>>,
    /// What it knows about its budget for Pinhole AI, while that is on.
    device: RefCell<Option<Device>>,
    decided: Cell<u64>,
    /// Who publishes.
    pub(crate) osm_id: Cell<i64>,
}

impl Phone {
    /// Why the mapper's plan cannot be used.
    pub(crate) fn stop_of_plan(&self) -> Option<Stop> {
        self.chatgpt.plan().unwrap().stop
    }

    pub(crate) fn send(&self, command: Command) {
        self.commands.send(command).unwrap();
    }

    pub(crate) fn add(&self, shades: std::ops::Range<u8>) -> String {
        let walk_id = new_id();
        let photo = |shade| FileHandle::from_bytes("photo.png", png(shade));
        self.send(Command::Add {
            walk_id: walk_id.clone(),
            photos: shades.map(photo).collect(),
        });
        walk_id
    }

    /// The next news, after the app has taken it in.
    pub(crate) fn next(&self, end: Instant) -> Option<News> {
        let left = end.saturating_duration_since(Instant::now());
        let news = self.news.recv_timeout(left).ok()?;
        let mut shown = self.shown.borrow_mut();
        match &news {
            News::Everything { walks, .. } => {
                let tickets = walks.iter().flat_map(|walk| &walk.tickets);
                *shown = tickets.map(|it| (it.id.clone(), it.clone())).collect();
            }
            News::Saved(ticket) => {
                shown.insert(ticket.id.clone(), ticket.as_ref().clone());
            }
            News::Removed(id) => {
                shown.remove(id);
            }
            News::Accounts {
                owner, has_pinhole, ..
            } => {
                self.osm_id.set(owner.osm_id);
                if !has_pinhole {
                    self.device.take();
                }
            }
            News::Device(device) => drop(self.device.replace(Some(device.clone()))),
            _ => {}
        }
        Some(news)
    }

    /// Waits for a piece of news.
    pub(crate) fn hears<T>(&self, what: &str, get: impl Fn(News) -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(30);
        while let Some(news) = self.next(end) {
            if let Some(found) = get(news) {
                return found;
            }
        }
        panic!("never heard {what}");
    }

    /// Waits until all tickets look like this, by the time they were taken in.
    pub(crate) fn until(&self, what: &str, fits: impl Fn(&[Ticket]) -> bool) -> Vec<Ticket> {
        let end = Instant::now() + Duration::from_secs(40);
        loop {
            let tickets: Vec<_> = self.shown.borrow().values().cloned().collect();
            if fits(&tickets) {
                return tickets;
            }
            assert!(self.next(end).is_some(), "no {what}: {tickets:#?}");
        }
    }

    /// Waits until the app knows this about its budget. That can be before or after the photo that it was spent on is
    /// ready.
    pub(crate) fn until_device(&self, what: &str, fits: impl Fn(&Device) -> bool) -> Device {
        let end = Instant::now() + Duration::from_secs(40);
        loop {
            let device = self.device.borrow().clone();
            if let Some(device) = device.filter(&fits) {
                return device;
            }
            assert!(self.next(end).is_some(), "never {what}");
        }
    }

    pub(crate) fn until_ready(&self, count: usize) -> Vec<Ticket> {
        self.until("results", |tickets| {
            let is_ready = |ticket: &Ticket| ticket.state == TicketState::NeedsReview;
            tickets.len() == count && tickets.iter().all(is_ready)
        })
    }

    pub(crate) fn until_one_of(&self, states: &[TicketState]) -> Ticket {
        let mut all = self.until("one", |all| {
            all.len() == 1 && states.contains(&all[0].state)
        });
        all.remove(0)
    }

    pub(crate) fn until_one(&self, state: TicketState) -> Ticket {
        let mut all = self.until(state.as_str(), |all| {
            all.len() == 1 && all[0].state == state
        });
        all.remove(0)
    }

    /// What the app makes of a decision about a ticket as it is shown.
    pub(crate) fn decided(&self, ticket: &Ticket, act: Act, after: Option<&Decided>) -> Decided {
        self.decided.set(self.decided.get() + 1);
        Decided {
            id: new_id(),
            osm_id: self.osm_id.get(),
            order: self.decided.get(),
            walk_id: "w".into(),
            ticket_id: ticket.id.clone(),
            revision: ticket.revision,
            after: after.map(|after| after.id.clone()),
            act,
        }
    }

    pub(crate) fn act(&self, ticket: &Ticket, act: Act) -> Decided {
        let decided = self.decided(ticket, act, None);
        self.send(Command::Act(decided.clone()));
        decided
    }

    /// Waits until this phone publishes for someone, or could if they signed in again.
    pub(crate) fn publishes_for(&self, who: i64, wanted: bool) {
        self.hears("who publishes", |news| match news {
            News::Accounts {
                owner,
                is_signed_in,
                ..
            } => (owner.osm_id == who && is_signed_in == wanted).then_some(()),
            _ => None,
        });
    }

    /// Waits until Pinhole AI is on, or off.
    pub(crate) fn has_pinhole(&self, wanted: bool) {
        self.hears("whether Pinhole AI is on", |news| match news {
            News::Accounts { has_pinhole, .. } => (has_pinhole == wanted).then_some(()),
            _ => None,
        });
    }

    /// Opens the page for signing in, and does what the browser does there. Returns the address that opens the app.
    pub(crate) fn browse(&self, osm: &OpenStreetMap, command: Command) -> String {
        self.send(command);
        let page = self.hears("the page", |news| match news {
            News::Browse(page) => Some(page),
            _ => None,
        });
        osm.allow(&page)
    }

    /// Signs in to publish, as whoever is signed in in the browser.
    pub(crate) fn sign_in(&self, osm: &OpenStreetMap) {
        let link = self.browse(osm, Command::SignIn(None));
        self.send(Command::Return(link));
    }

    /// As when Android ends the app: what is only in memory is gone. In here, its other threads can live on for a
    /// while, but they must not ask our server for anything that the next start of the app has dealt with already.
    pub(crate) fn stop(self) {
        drop(self.commands);
        self.worker.join().unwrap();
        self.is_over.store(true, Ordering::SeqCst);
    }
}

pub(crate) fn until(what: &str, is_so: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !is_so() {
        assert!(Instant::now() < end, "never {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}
