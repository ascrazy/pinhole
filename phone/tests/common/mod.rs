//! The phone's worker with the real backend, and stand-ins for everything around them: the AIs, the map server and
//! OpenStreetMap.
#![allow(dead_code, clippy::unwrap_used)]

#[path = "../../../examples/world/openai.rs"]
pub(crate) mod openai;

use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    io::Cursor,
    net::{SocketAddr, TcpListener},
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
    http::{Method, StatusCode},
    middleware::{Next, from_fn},
    response::{IntoResponse, Response},
};
use exif::{Field, In, Rational, Tag, Value, experimental::Writer};
use image::{ImageEncoder, codecs::png::PngEncoder};
use openai::OpenAi;
use pinhole::{
    api::{self, Context},
    config::Config,
    gateway::Gateway,
    send::Courier,
    store::{self, Store},
};
use pinhole_api::{SignedIn, Ticket, TicketState};
use pinhole_phone::{
    ai::{Ai, Choice},
    atlas::Atlas,
    background::Transfer,
    chatgpt::{ChatGpt, Stop},
    decisions::{Act, Decided},
    outbox::new_id,
    session,
    worker::{Command, Home, News, Worker},
};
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

/// The AI, the map server, OpenStreetMap, and what is between the phone and the backend.
#[derive(Clone)]
pub(crate) struct World(pub(crate) Arc<Mutex<Inner>>);

pub(crate) struct Inner {
    pub(crate) ai: u16,
    pub(crate) slowness: Duration,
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
    /// Who is signed in on OpenStreetMap in the browser.
    pub(crate) who: (i64, &'static str),
    /// The bakery's version and tags on OpenStreetMap.
    pub(crate) bakery: (i64, serde_json::Value),
    pub(crate) osm: u16,
    /// Everything that was published.
    pub(crate) uploads: Vec<String>,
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
    pub(crate) fn new() -> Self {
        Self(Arc::new(Mutex::new(Inner {
            ai: 200,
            slowness: Duration::ZERO,
            questions: 0,
            is_offline: false,
            loses_answers: false,
            paths: Vec::new(),
            map: 200,
            maps: 0,
            who: (42, "Anna"),
            bakery: (
                1,
                serde_json::json!({ "shop": "bakery", "name": "Bakkerij" }),
            ),
            osm: 200,
            uploads: Vec::new(),
        })))
    }

    pub(crate) fn change(&self, change: impl FnOnce(&mut Inner)) {
        change(&mut self.0.lock().unwrap());
    }

    pub(crate) fn get<T>(&self, get: impl FnOnce(&Inner) -> T) -> T {
        get(&self.0.lock().unwrap())
    }

    pub(crate) fn uploads(&self) -> usize {
        self.get(|world| world.uploads.len())
    }

    pub(crate) fn questions(&self) -> usize {
        self.0.lock().unwrap().questions
    }

    async fn outside(self, request: Request) -> Response {
        let path = request.uri().path().to_owned();
        let body = to_bytes(request.into_body(), usize::MAX).await.unwrap();
        if let Some(path) = path.strip_prefix("/osm") {
            return self.osm(path, &String::from_utf8_lossy(&body));
        }
        if path.ends_with("/map") {
            let mut inner = self.0.lock().unwrap();
            inner.maps += 1;
            let shop = inner.node();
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
        (StatusCode::from_u16(status).unwrap(), sign()).into_response()
    }

    /// As much of OpenStreetMap as one bakery and new places need.
    fn osm(&self, path: &str, body: &str) -> Response {
        let mut inner = self.0.lock().unwrap();
        if inner.osm != 200 {
            return StatusCode::from_u16(inner.osm).unwrap().into_response();
        }
        let json = |value: serde_json::Value| value.to_string().into_response();
        match path {
            "/oauth2/token" => json(serde_json::json!({ "access_token": "t0ken" })),
            "/api/0.6/user/details.json" => {
                let (id, name) = inner.who;
                json(serde_json::json!({ "user": { "id": id, "display_name": name } }))
            }
            "/api/0.6/node/5.json" => json(serde_json::json!({ "elements": [inner.node()] })),
            "/api/0.6/changesets.json" => json(serde_json::json!({ "changesets": [] })),
            "/api/0.6/changeset/create" => (inner.uploads.len() + 1).to_string().into_response(),
            _ if path.ends_with("/upload") => {
                inner.uploads.push(body.to_owned());
                let n = inner.uploads.len();
                let node = if body.contains("<create>") {
                    format!(
                        "<node old_id=\"-1\" new_id=\"{}\" new_version=\"1\"/>",
                        1000 + n
                    )
                } else {
                    let document = roxmltree::Document::parse(body).unwrap();
                    let tags = document.descendants().filter_map(|tag| {
                        Some((
                            tag.attribute("k")?.to_owned(),
                            tag.attribute("v")?.to_owned(),
                        ))
                    });
                    inner.bakery.1 = serde_json::json!(tags.collect::<BTreeMap<_, _>>());
                    inner.bakery.0 += 1;
                    let version = inner.bakery.0;
                    format!("<node old_id=\"5\" new_id=\"5\" new_version=\"{version}\"/>")
                };
                format!("<diffResult version=\"0.6\">{node}</diffResult>").into_response()
            }
            _ => ().into_response(),
        }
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

impl Inner {
    fn node(&self) -> serde_json::Value {
        let (version, tags) = &self.bakery;
        serde_json::json!({ "type": "node", "id": 5, "version": version, "lat": 52.5, "lon": 52.5,
                            "tags": tags })
    }
}

pub(crate) struct Backend {
    pub(crate) runtime: tokio::runtime::Runtime,
    pub(crate) address: SocketAddr,
    pub(crate) folder: TempDir,
    pub(crate) world: World,
    pub(crate) store: Arc<Store>,
    /// Tells the backend that there is something to send.
    pub(crate) wake: Arc<tokio::sync::Notify>,
    pub(crate) openai: Arc<OpenAi>,
    /// Where the stand-in for OpenAI is.
    pub(crate) openai_address: String,
}

impl Backend {
    /// The budget of everyone, in dollars.
    pub(crate) fn start(dollars: f64) -> Self {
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
            tiles_url: format!("http://{out}/tiles/{{z}}/{{x}}/{{y}}"),
            osm_url: Some(format!("http://{out}/osm")),
            osm_client_id: Some("client".into()),
            public_url: Some(format!("http://{address}")),
            ai_budget_per_user: dollars,
            ..Config::default()
        };
        let data = folder.path().join("server");
        let store = Arc::new(runtime.block_on(Store::open(&data)).unwrap());
        let gateway = Gateway::new(&format!("http://{out}"), "gw", "secret").unwrap();
        let context = Context::with_gateway(Arc::clone(&store), &config, Some(gateway)).unwrap();
        let wake = Arc::clone(&context.send);
        let courier = Courier {
            store: Arc::clone(&store),
            accounts: Arc::clone(&context.accounts),
            site: format!("http://{out}/osm"),
            wake: Arc::clone(&context.send),
            pause: Duration::from_millis(300),
        };
        runtime.spawn(courier.run());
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
            store,
            wake,
            openai,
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
            .write_account("me.ascrazy.pinhole.chatgpt", "user-1", &secret)
            .unwrap();
    }

    /// What was spent, once nothing is on its way.
    pub(crate) fn spent(&self) -> i64 {
        self.runtime.block_on(async {
            let data = self.folder.path().join("server");
            let mut db = store::connect(&data).await.unwrap();
            let sql = "SELECT coalesce(sum(spent), 0) FROM ai_budgets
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

    pub(crate) fn phone_with(&self, name: &str, credentials: Credentials) -> Phone {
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
        self.open(name, credentials)
    }

    pub(crate) fn files(&self, phone: &str) -> std::path::PathBuf {
        self.folder.path().join(phone).join("files")
    }

    /// Opens the app on a phone where whoever has a session in here is signed in.
    pub(crate) fn open(&self, name: &str, credentials: Credentials) -> Phone {
        let (commands, receiver) = channel();
        let (tell, news) = channel();
        let storage = self.folder.path().join(name);
        let transfer = Arc::<Transfer>::default();
        let chatgpt = ChatGpt::new(Some(&self.openai_address), credentials.clone());
        let chatgpt = Arc::new(chatgpt);
        let address = format!("http://{}", self.address);
        let home = Home {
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
            transfer,
            chatgpt,
            shown: RefCell::default(),
            decided: Cell::new(0),
            osm_id: Cell::new(1),
        }
    }
}

/// As after connecting a plan.
pub(crate) const FIRST: Choice = Choice {
    is_pinhole_on: true,
    first: Ai::ChatGpt,
};

pub(crate) struct Phone {
    pub(crate) commands: Sender<Command>,
    pub(crate) news: Receiver<News>,
    worker: JoinHandle<()>,
    pub(crate) transfer: Arc<Transfer>,
    pub(crate) chatgpt: Arc<ChatGpt>,
    /// What the app shows.
    shown: RefCell<BTreeMap<String, Ticket>>,
    decided: Cell<u64>,
    /// Whose photos these are.
    pub(crate) osm_id: Cell<i64>,
}

impl Phone {
    /// Why the mapper's plan cannot be used.
    pub(crate) fn stop_of_plan(&self) -> Option<Stop> {
        self.chatgpt.plan(1).unwrap().stop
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
            News::Owner { owner, .. } => self.osm_id.set(owner.osm_id),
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

    pub(crate) fn until_ready(&self, count: usize) -> Vec<Ticket> {
        self.until("results", |tickets| {
            let is_ready = |ticket: &Ticket| ticket.state == TicketState::NeedsReview;
            tickets.len() == count && tickets.iter().all(is_ready)
        })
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

    /// As when Android ends the app: what is only in memory is gone.
    pub(crate) fn stop(self) {
        drop(self.commands);
        self.worker.join().unwrap();
    }
}

pub(crate) fn until(what: &str, is_so: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !is_so() {
        assert!(Instant::now() < end, "never {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}
