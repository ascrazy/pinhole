//! Signing in through a fake OpenStreetMap, and keeping people's things apart.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    collections::HashMap,
    fs,
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use axum::{
    Form, Json, Router,
    body::Body,
    extract::{ConnectInfo, State},
    http::{HeaderMap, Request, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use common::{BEARER, ME, PLACE, WALK};
use http_body_util::BodyExt;
use osm_companion::{
    accounts::{self, Accounts},
    api::{self, Context},
    app,
    config::Config,
    osm::login::challenge,
    store::{Store, jobs, users},
    vault::Vault,
};
use osm_companion_api::{AddedPhoto, Problem, SignedIn, WalkDetail, Walks};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tower::ServiceExt;

const SIGN: &[u8] = include_bytes!("data/sign-rotated-gps.jpg");
const SECRET: &str = "the-app-alone-knows-this";
const APP: &str = "app.osmcompanion://signed-in?";
const DAY: i64 = 24 * 60 * 60 * 1000;

/// Who is signed in on the fake site, and which tokens were given back.
#[derive(Default)]
struct World {
    mapper: (i64, &'static str),
    /// By code: the challenge and the way back, as in the address of the page.
    pages: HashMap<String, HashMap<String, String>>,
    revoked: Vec<String>,
}

type Fake = Arc<Mutex<World>>;

async fn token(State(fake): State<Fake>, Form(form): Form<HashMap<String, String>>) -> Response {
    let mut world = fake.lock().unwrap();
    let Some(page) = world.pages.remove(&form["code"]) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    assert_eq!(form["client_id"], "client");
    assert_eq!(form["redirect_uri"], page["redirect_uri"]);
    assert_eq!(challenge(&form["code_verifier"]), page["code_challenge"]);
    let token = format!("token-of-{}", world.mapper.0);
    Json(json!({ "access_token": token, "token_type": "Bearer" })).into_response()
}

async fn details(State(fake): State<Fake>, headers: HeaderMap) -> Response {
    let (id, name) = fake.lock().unwrap().mapper;
    if headers["authorization"] != format!("Bearer token-of-{id}") {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Json(json!({ "version": "0.6", "user": { "id": id, "display_name": name } })).into_response()
}

async fn revoke(
    State(fake): State<Fake>,
    Form(form): Form<HashMap<String, String>>,
) -> Json<Value> {
    fake.lock().unwrap().revoked.push(form["token"].clone());
    Json(json!({}))
}

struct Service {
    dir: TempDir,
    store: Arc<Store>,
    router: Router,
    fake: Fake,
    site: String,
    config: Config,
}

/// The parameters of an address, without decoding.
fn query(address: &str) -> HashMap<String, String> {
    let (_, query) = address.split_once('?').unwrap();
    let pairs = query.split('&').filter_map(|pair| pair.split_once('='));
    pairs
        .map(|(name, value)| {
            let value = value.replace("%3A", ":").replace("%2F", "/");
            (name.to_owned(), value.replace("%20", " "))
        })
        .collect()
}

impl Service {
    async fn new() -> Self {
        let fake = Fake::default();
        let routes = Router::new()
            .route("/oauth2/token", post(token))
            .route("/oauth2/revoke", post(revoke))
            .route("/api/0.6/user/details.json", get(details))
            .with_state(Arc::clone(&fake));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let (dir, store) = common::store().await;
        let store = Arc::new(store);
        let config = Config {
            osm_url: Some(site.clone()),
            osm_client_id: Some("client".into()),
            public_url: Some("https://pinhole.example/".into()),
            ..Config::default()
        };
        let context = Context::new(Arc::clone(&store), &config).unwrap();
        Self {
            dir,
            store,
            router: api::router(Arc::new(context)),
            fake,
            site,
            config,
        }
    }

    async fn call(&self, method: &str, path: &str, bearer: &str, body: Vec<u8>) -> Reply {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("host", "localhost")
            .header("content-type", "application/json");
        if !bearer.is_empty() {
            request = request.header("authorization", bearer);
        }
        let mut request = request.body(Body::from(body)).unwrap();
        let address: SocketAddr = "127.0.0.1:1".parse().unwrap();
        request.extensions_mut().insert(ConnectInfo(address));
        let response = self.router.clone().oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        Reply {
            status: parts.status.as_u16(),
            headers: parts.headers,
            body: body.collect().await.unwrap().to_bytes().to_vec(),
        }
    }

    async fn get(&self, path: &str) -> Reply {
        self.call("GET", path, "", Vec::new()).await
    }

    fn mapper(&self, id: i64, name: &'static str) {
        self.fake.lock().unwrap().mapper = (id, name);
    }

    async fn invite(&self, name: &str) {
        let mut db = osm_companion::store::connect(self.store.dir())
            .await
            .unwrap();
        assert!(users::invite(&mut db, name, 1).await.unwrap());
        assert!(!users::invite(&mut db, name, 1).await.unwrap());
    }

    /// Opens OpenStreetMap's page as the app would, and returns its parameters.
    async fn start(&self) -> HashMap<String, String> {
        let path = format!("/auth/start?challenge={}", challenge(SECRET));
        let reply = self.get(&path).await;
        assert_eq!(reply.status, 303);
        let page = reply.headers["location"].to_str().unwrap().to_owned();
        assert!(page.starts_with(&format!("{}/oauth2/authorize?", self.site)));
        query(&page)
    }

    /// Allows access there, and returns what the app gets.
    async fn allow(&self) -> HashMap<String, String> {
        let page = self.start().await;
        let path = format!("/auth/callback?code=c0de&state={}", page["state"]);
        self.fake.lock().unwrap().pages.insert("c0de".into(), page);
        self.get(&path).await.way_back()
    }

    async fn finish(&self, code: &str, verifier: &str) -> Reply {
        let body = json!({ "code": code, "verifier": verifier }).to_string();
        self.call("POST", "/auth/session", "", body.into()).await
    }

    /// Signs in, and returns the header for requests.
    async fn sign_in(&self) -> String {
        let back = self.allow().await;
        let session: SignedIn = self.finish(&back["code"], SECRET).await.json();
        format!("Bearer {}", session.token)
    }

    async fn walks(&self, bearer: &str) -> Walks {
        self.call("GET", "/api/v1/walks", bearer, Vec::new())
            .await
            .json()
    }

    async fn add(&self, bearer: &str, walk: &str, photo: &[u8]) -> AddedPhoto {
        let path = format!("/api/v1/walks/{walk}");
        self.call("PUT", &path, bearer, b"{}".to_vec()).await;
        let path = format!("{path}/photos");
        self.call("POST", &path, bearer, photo.to_vec())
            .await
            .json()
    }

    async fn count(&self, table: &'static str) -> i64 {
        let mut tx = self.store.read().await.unwrap();
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
            .fetch_one(&mut *tx)
            .await
            .unwrap()
    }
}

struct Reply {
    status: u16,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Reply {
    fn json<T: serde::de::DeserializeOwned>(&self) -> T {
        serde_json::from_slice(&self.body).unwrap_or_else(|error| {
            panic!(
                "{error}: {} {}",
                self.status,
                String::from_utf8_lossy(&self.body)
            )
        })
    }

    fn problem(&self) -> (u16, String) {
        (self.status, self.json::<Problem>().code)
    }

    /// The parameters of the address that opens the app.
    fn way_back(&self) -> HashMap<String, String> {
        let page = String::from_utf8(self.body.clone()).unwrap();
        let (_, rest) = page.split_once("<a href=\"").unwrap();
        let address = rest.split_once('"').unwrap().0.replace("&amp;", "&");
        assert!(address.starts_with(APP), "{address}");
        assert_eq!(self.headers["cache-control"], "no-store");
        query(&address)
    }
}

#[tokio::test]
async fn an_invited_mapper_signs_in() {
    let service = Service::new().await;
    service.invite("anna B").await;
    service.mapper(42, "Anna B");
    let page = service.start().await;
    assert_eq!(
        page["redirect_uri"],
        "https://pinhole.example/auth/callback"
    );
    assert_eq!(page["scope"], "read_prefs write_api");
    assert_eq!(page["client_id"], "client");

    let back = service.allow().await;
    // Another app may see the code, but it does not know the secret. Trying uses the code up.
    let stolen = service.finish(&back["code"], "a guess").await;
    assert_eq!(stolen.problem(), (400, "sign_in_expired".into()));
    let late = service.finish(&back["code"], SECRET).await;
    assert_eq!(late.problem(), (400, "sign_in_expired".into()));

    let back = service.allow().await;
    let session: SignedIn = service.finish(&back["code"], SECRET).await.json();
    assert_eq!((session.osm_id, session.name.as_str()), (42, "Anna B"));
    let account = service.walks(&format!("Bearer {}", session.token)).await;
    let account = account.account.unwrap();
    assert!(account.can_send);
    assert_eq!((account.photos_read, account.photos_limit), (0, 100));
    let profile = format!("{}/user/Anna%20B", service.site);
    assert_eq!(account.profile_url, Some(profile));

    // Nothing that opens a door is readable in the database.
    let mut file = fs::read(service.dir.path().join("data/osm-companion.db")).unwrap();
    file.extend(fs::read(service.dir.path().join("data/osm-companion.db-wal")).unwrap());
    for secret in [session.token.as_str(), "token-of-42", back["code"].as_str()] {
        let found = file
            .windows(secret.len())
            .any(|part| part == secret.as_bytes());
        assert!(!found, "{secret}");
    }
}

#[tokio::test]
async fn others_stay_outside() {
    let service = Service::new().await;
    service.mapper(43, "tom/maps");
    let back = service.allow().await;
    assert_eq!(back["problem"], "not_invited");
    assert_eq!(back["name"], "tom/maps");
    assert_eq!(service.fake.lock().unwrap().revoked, ["token-of-43"]);
    assert_eq!(service.count("users").await, 1);

    // A sign-in works once, and saying no is fine.
    let state = &service.start().await["state"];
    let path = format!("/auth/callback?error=access_denied&state={state}");
    assert_eq!(service.get(&path).await.way_back()["problem"], "denied");
    assert_eq!(service.get(&path).await.way_back()["problem"], "expired");
    let unknown = service.get("/auth/callback?code=x&state=y").await;
    assert_eq!(unknown.way_back()["problem"], "expired");
    let start = service.get("/auth/start?challenge=%3Cscript%3E").await;
    assert_eq!(start.problem().0, 400);

    for bearer in ["", "Bearer nope", "Basic my-session"] {
        for path in ["/walks", "/account", "/map/1/1/1", "/photos/x/original"] {
            let path = format!("/api/v1{path}");
            let reply = service.call("GET", &path, bearer, Vec::new()).await;
            assert_eq!(reply.problem(), (401, "sign_in_needed".into()), "{path}");
        }
    }
}

#[tokio::test]
async fn an_invitation_belongs_to_the_account_and_not_to_the_name() {
    let service = Service::new().await;
    service.invite("Anna").await;
    service.mapper(42, "Anna");
    let anna = service.sign_in().await;
    // She has a new name now, and someone else took the old one.
    service.mapper(42, "Anna B");
    service.sign_in().await;
    service.mapper(99, "Anna");
    assert_eq!(service.allow().await["problem"], "not_invited");

    // Without an invitation, a session ends at once.
    service.walks(&anna).await;
    let mut db = osm_companion::store::connect(service.store.dir())
        .await
        .unwrap();
    assert!(users::uninvite(&mut db, "Anna").await.unwrap());
    assert!(!users::uninvite(&mut db, "Anna").await.unwrap());
    let reply = service
        .call("GET", "/api/v1/walks", &anna, Vec::new())
        .await;
    assert_eq!(reply.problem().0, 401);
}

#[tokio::test]
async fn nobody_reaches_the_things_of_others() {
    let service = Service::new().await;
    service.invite("Anna").await;
    service.mapper(42, "Anna");
    let anna = service.sign_in().await;
    let mine = service.add(BEARER, WALK, SIGN).await;
    let (ticket, photo) = (&mine.ticket_id, &mine.photo_id);
    let revision = r#"{"expected_revision":1}"#;
    let place = r#"{"expected_revision":1,"answer":"new"}"#;
    let locate = r#"{"expected_revision":1,"location":{"lat":1.0,"lon":1.0}}"#;
    let decide = r#"{"expected_revision":1,"key":"name","decision":"accepted"}"#;
    let all = [
        ("GET", format!("/walks/{WALK}"), ""),
        ("PUT", format!("/walks/{WALK}"), r#"{"title":"Mine"}"#),
        ("POST", format!("/walks/{WALK}/photos"), "x"),
        ("GET", format!("/photos/{photo}/thumbnail"), ""),
        ("GET", format!("/photos/{photo}/large"), ""),
        ("GET", format!("/photos/{photo}/original"), ""),
        ("GET", format!("/tickets/{ticket}"), ""),
        ("GET", format!("/tickets/{ticket}/places"), ""),
        ("POST", format!("/tickets/{ticket}/retry"), ""),
        ("POST", format!("/tickets/{ticket}/place"), place),
        ("PUT", format!("/tickets/{ticket}/location"), locate),
        ("POST", format!("/tickets/{ticket}/decision"), decide),
        ("POST", format!("/tickets/{ticket}/done"), revision),
        ("POST", format!("/tickets/{ticket}/skip"), revision),
        ("POST", format!("/tickets/{ticket}/reopen"), revision),
        (
            "DELETE",
            format!("/tickets/{ticket}?expected_revision=1"),
            "",
        ),
    ];
    for (method, path, body) in &all {
        let path = format!("/api/v1{path}");
        let reply = service
            .call(method, &path, &anna, body.as_bytes().to_vec())
            .await;
        assert_eq!(
            reply.problem(),
            (404, "not_found".into()),
            "{method} {path}"
        );
    }
    assert!(service.walks(&anna).await.walks.is_empty());
    assert_eq!(service.walks(BEARER).await.walks[0].title, None);

    // The same picture is new to her, although it is stored once.
    const HERS: &str = "0193f0c2-0000-7000-8000-000000000009";
    let hers = service.add(&anna, HERS, SIGN).await;
    assert_eq!((hers.walk_id.as_str(), hers.duplicate), (HERS, false));
    assert_ne!(hers.ticket_id, mine.ticket_id);
    assert!(service.add(&anna, HERS, SIGN).await.duplicate);
    assert_eq!(service.count("photos").await, 1);

    // Deleting hers leaves mine alone.
    let gone = service
        .call("DELETE", "/api/v1/account", &anna, Vec::new())
        .await;
    assert_eq!(gone.status, 204);
    assert_eq!(service.fake.lock().unwrap().revoked, ["token-of-42"]);
    let reply = service
        .call("GET", "/api/v1/walks", &anna, Vec::new())
        .await;
    assert_eq!(reply.problem().0, 401);
    assert_eq!(
        (service.count("users").await, service.count("walks").await),
        (1, 1)
    );
    let path = format!("/api/v1/photos/{photo}/original");
    assert_eq!(
        service.call("GET", &path, BEARER, Vec::new()).await.body,
        SIGN
    );
    // She may come back, and starts with nothing.
    assert!(
        service
            .walks(&service.sign_in().await)
            .await
            .walks
            .is_empty()
    );
}

#[tokio::test]
async fn an_account_is_deleted_with_everything_in_it() {
    let service = Service::new().await;
    let added = service.add(BEARER, WALK, SIGN).await;
    let mut tx = service.store.write().await.unwrap();
    // As after the place was sent.
    for sql in [
        "UPDATE tickets SET state = 'ready', place_answer = 'same', place_answered_by = 'user',
             target_type = 'node', target_id = 1",
        "INSERT INTO edits SELECT 'e', id, NULL, 1, 'approved', 1, 1 FROM tickets",
        "INSERT INTO approvals SELECT 'a', id, 'e', '{}', 1, NULL FROM tickets",
        "INSERT INTO changesets (id, walk_id, osm_id, status, comment, created_at)
         SELECT 'c', id, 1, 'uploading', '', 1 FROM walks",
        "INSERT INTO sends VALUES ('c', 'a')",
        "INSERT INTO handled_commands SELECT id, '0193f0c2-0000-7000-8000-000000000002', 1, 1
         FROM tickets",
    ] {
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
    }
    tx.commit().await.unwrap();
    let delete = async || {
        service
            .call("DELETE", "/api/v1/account", BEARER, Vec::new())
            .await
    };
    assert_eq!(delete().await.problem(), (409, "sending".into()));
    let mut tx = service.store.write().await.unwrap();
    for sql in [
        "UPDATE changesets SET status = 'done'",
        "INSERT INTO results VALUES ('a', 'c', 'node', 1, 2, 1)",
        "UPDATE tickets SET state = 'sent'",
    ] {
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
    }
    tx.commit().await.unwrap();
    assert_eq!(delete().await.status, 204);
    for table in [
        "users",
        "sessions",
        "walks",
        "tickets",
        "ticket_photos",
        "photos",
        "photo_blobs",
        "jobs",
        "edits",
        "approvals",
        "sends",
        "results",
        "changesets",
        "ticket_events",
        "handled_commands",
    ] {
        assert_eq!(service.count(table).await, 0, "{table}");
    }
    assert!(!added.duplicate);
}

#[tokio::test]
async fn signing_out_ends_only_this_session() {
    let service = Service::new().await;
    service.invite("Anna").await;
    service.mapper(42, "Anna");
    let (phone, tablet) = (service.sign_in().await, service.sign_in().await);
    let out = service
        .call("DELETE", "/api/v1/session", &phone, Vec::new())
        .await;
    assert_eq!(out.status, 204);
    let reply = service
        .call("GET", "/api/v1/account", &phone, Vec::new())
        .await;
    assert_eq!(reply.problem().0, 401);
    // Both use the same token of OpenStreetMap, so it is not given back.
    assert!(service.walks(&tablet).await.account.unwrap().can_send);
    assert!(service.fake.lock().unwrap().revoked.is_empty());
}

#[tokio::test]
async fn sessions_last_as_long_as_they_are_used() {
    let service = Service::new().await;
    let accounts = Accounts::new(Arc::clone(&service.store), &service.config).unwrap();
    let start = app::now();
    let user = async |days: i64| {
        accounts
            .user("my-session", start + days * DAY)
            .await
            .unwrap()
    };
    assert_eq!(user(170).await.as_deref(), Some(ME));
    assert_eq!(user(340).await.as_deref(), Some(ME));
    assert_eq!(user(530).await, None);
}

#[tokio::test]
async fn the_walks_from_before_get_their_owner() {
    let service = Service::new().await;
    let walk = |detail: &Walks| {
        detail
            .walks
            .iter()
            .map(|w| w.id.clone())
            .collect::<Vec<_>>()
    };
    service.add(BEARER, WALK, SIGN).await;
    let mut tx = service.store.write().await.unwrap();
    for sql in ["UPDATE walks SET user_id = NULL", "DELETE FROM sessions"] {
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
    }
    tx.commit().await.unwrap();
    let accounts = Accounts::new(Arc::clone(&service.store), &service.config).unwrap();
    let adopt = async || accounts.adopt(&service.site, 5).await;
    assert_eq!(adopt().await.unwrap(), None);

    let file = service.store.dir().join("osm-token");
    service.mapper(42, "Anna");
    // While nobody knows whose they are, nothing changes.
    fs::write(&file, "wrong").unwrap();
    assert!(adopt().await.is_err() && file.exists());
    fs::write(&file, "token-of-42\n").unwrap();
    assert_eq!(adopt().await.unwrap(), Some(("Anna".into(), 1)));
    assert!(!file.exists());
    assert_eq!(adopt().await.unwrap(), None);
    // She is invited without anyone doing anything, and can send at once.
    let session = service.sign_in().await;
    let walks = service.walks(&session).await;
    assert_eq!(walk(&walks), [WALK]);
    let path = format!("/api/v1/walks/{WALK}");
    let detail: WalkDetail = service
        .call("GET", &path, &session, Vec::new())
        .await
        .json();
    assert_eq!(detail.tickets.len(), 1);
}

#[tokio::test]
async fn users_take_turns() {
    let (_dir, store) = common::store().await;
    common::sign_in(&store, "anna", 42, "Anna", "hers").await;
    const HERS: &str = "0193f0c2-0000-7000-8000-000000000009";
    app::put_walk(&store, "anna", HERS, None, 1).await.unwrap();
    for n in 0..3 {
        common::add(&store, n, 1).await;
    }
    let photo = common::photo(9, Some(PLACE));
    let hers = app::add_photo(&store, HERS, &photo, 50).await.unwrap();
    let mut tx = store.write().await.unwrap();
    let mut order = Vec::new();
    for time in 100..104 {
        let kind = jobs::JobKind::ReadPhotos;
        let job = jobs::claim(&mut tx, kind, &[], time)
            .await
            .unwrap()
            .unwrap();
        order.push(job.ticket_id == hers.ticket_id);
    }
    assert_eq!(order, [false, true, false, false]);
}

#[tokio::test]
async fn sessions_without_signing_in_are_only_for_development() {
    let config = |public, site: Option<&str>| Config {
        public,
        osm_url: site.map(Into::into),
        ..Config::default()
    };
    for (public, site, expected) in [
        (false, None, true),
        (false, Some("http://127.0.0.1:8798"), true),
        (false, Some("http://localhost/"), true),
        (true, None, false),
        (true, Some("http://127.0.0.1:8798"), false),
        (false, Some("https://www.openstreetmap.org"), false),
        (false, Some("http://localhost.evil.example"), false),
        (
            false,
            Some("https://master.apis.dev.openstreetmap.org"),
            false,
        ),
    ] {
        let is_for_development = accounts::is_for_development(&config(public, site));
        assert_eq!(is_for_development, expected, "{public} {site:?}");
    }
    let service = Service::new().await;
    service.add(BEARER, WALK, SIGN).await;
    let mut db = osm_companion::store::connect(service.store.dir())
        .await
        .unwrap();
    let vault = Vault::open(service.store.dir()).unwrap();
    // In a copy of real data, someone's own walks are there.
    let session = accounts::dev_session(&mut db, &vault, Some("Mapper"))
        .await
        .unwrap();
    let walks = service.walks(&format!("Bearer {session}")).await;
    assert!(walks.walks.len() == 1 && walks.account.unwrap().can_send);
    assert!(
        accounts::dev_session(&mut db, &vault, Some("Nobody"))
            .await
            .is_err()
    );
    let session = accounts::dev_session(&mut db, &vault, None).await.unwrap();
    assert!(
        service
            .walks(&format!("Bearer {session}"))
            .await
            .walks
            .is_empty()
    );
}
