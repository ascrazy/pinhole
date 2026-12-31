//! Letting people in with a note that a fake OpenStreetMap has signed, and keeping their things apart.
#![allow(clippy::unwrap_used)]

mod common;
#[path = "../examples/world/signer.rs"]
mod signer;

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
    http::{Request, StatusCode},
    routing::{get, post},
};
use common::{BEARER, ME, WALK};
use http_body_util::BodyExt;
use pinhole::{
    accounts::{self, Accounts},
    api::{self, Context},
    app,
    config::Config,
    give_back,
    osm::login::challenge,
    store::{
        Store, budgets,
        users::{self, Forgotten},
    },
    vault::Vault,
};
use pinhole_api::{Account, Problem, SignedIn};
use pinhole_core::edit::Export;
use serde_json::{Value, json};
use signer::Signer;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tower::ServiceExt;

const SECRET: &str = "the-app-alone-knows-this";
const DAY: i64 = 24 * 60 * 60 * 1000;

/// Who is signed in on the fake site, and which tokens were given back.
struct World {
    is_down: bool,
    mapper: (i64, &'static str),
    signer: Signer,
    /// How often someone asked for its keys.
    asked: usize,
    revoked: Vec<String>,
}

type Fake = Arc<Mutex<World>>;

async fn keys(State(fake): State<Fake>) -> Json<Value> {
    let mut world = fake.lock().unwrap();
    world.asked += 1;
    Json(world.signer.keys())
}

async fn revoke(State(fake): State<Fake>, Form(form): Form<HashMap<String, String>>) -> StatusCode {
    let mut world = fake.lock().unwrap();
    if world.is_down {
        return StatusCode::SERVICE_UNAVAILABLE;
    }
    world.revoked.push(form["token"].clone());
    StatusCode::OK
}

struct Service {
    dir: TempDir,
    store: Arc<Store>,
    router: Router,
    fake: Fake,
    site: String,
    config: Config,
}

impl Service {
    async fn new() -> Self {
        let fake = Arc::new(Mutex::new(World {
            is_down: false,
            mapper: (0, ""),
            signer: Signer::new(),
            asked: 0,
            revoked: Vec::new(),
        }));
        let routes = Router::new()
            .route("/oauth2/discovery/keys", get(keys))
            .route("/oauth2/revoke", post(revoke))
            .with_state(Arc::clone(&fake));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let (dir, store) = common::store().await;
        let store = Arc::new(store);
        let config = Config {
            osm_url: Some(site.clone()),
            osm_client_id: Some("client".into()),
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
        let mut db = pinhole::store::connect(self.store.dir()).await.unwrap();
        assert!(users::invite(&mut db, name, 1).await.unwrap());
        assert!(!users::invite(&mut db, name, 1).await.unwrap());
    }

    /// What OpenStreetMap says about whoever is signed in there, to an app with this secret.
    fn note(&self) -> Value {
        let (id, name) = self.fake.lock().unwrap().mapper;
        let now = app::now() / 1000;
        json!({ "iss": self.site, "sub": id.to_string(), "aud": "client", "iat": now,
                "exp": now + 120, "nonce": challenge(SECRET), "preferred_username": name })
    }

    fn sign(&self, note: &Value) -> String {
        self.fake.lock().unwrap().signer.sign(note)
    }

    async fn introduce(&self, id_token: &str, secret: &str) -> Reply {
        let body = json!({ "id_token": id_token, "secret": secret }).to_string();
        self.call("POST", "/api/v1/session", "", body.into()).await
    }

    /// Someone comes in, and gets the header for requests.
    async fn sign_in(&self) -> String {
        let note = self.sign(&self.note());
        let session: SignedIn = self.introduce(&note, SECRET).await.json();
        format!("Bearer {}", session.token)
    }

    /// They had given the server a permission, before phones kept it.
    async fn had_permission(&self, osm_id: i64) {
        let mut tx = self.store.write().await.unwrap();
        let id: String = sqlx::query_scalar("SELECT id FROM users WHERE osm_id = ?1")
            .bind(osm_id)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        let vault = Vault::open(self.store.dir()).unwrap();
        let sealed = vault.seal(&id, &format!("token-of-{osm_id}")).unwrap();
        users::set_token(&mut tx, &id, &sealed).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn account(&self, bearer: &str) -> Account {
        self.call("GET", "/api/v1/account", bearer, Vec::new())
            .await
            .json()
    }

    /// The walks that someone has here.
    async fn walks(&self, bearer: &str) -> Vec<String> {
        let export: Export = self
            .call("GET", "/api/v1/export", bearer, Vec::new())
            .await
            .json();
        export.walks.into_iter().map(|walk| walk.id).collect()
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
}

#[tokio::test]
async fn an_invited_mapper_comes_in_without_giving_a_permission() {
    let service = Service::new().await;
    service.invite("anna B").await;
    service.mapper(42, "Anna B");
    let note = service.sign(&service.note());
    // Another app may see the note, but it does not know the secret.
    let stolen = service.introduce(&note, "a guess").await;
    assert_eq!(stolen.problem(), (400, "sign_in_expired".into()));
    let session: SignedIn = service.introduce(&note, SECRET).await.json();
    assert_eq!((session.osm_id, session.name.as_str()), (42, "Anna B"));
    let account = service.account(&format!("Bearer {}", session.token)).await;
    assert_eq!((account.photos_read, account.photos_limit), (0, 10));
    assert_eq!(account.photos_left, Some(10));
    assert_eq!(service.count("users WHERE osm_token IS NOT NULL").await, 0);

    // Nothing that opens a door is readable in the database.
    let mut file = fs::read(service.dir.path().join("data/pinhole.db")).unwrap();
    file.extend(fs::read(service.dir.path().join("data/pinhole.db-wal")).unwrap());
    for secret in [session.token.as_str(), SECRET, note.as_str()] {
        let found = file
            .windows(secret.len())
            .any(|part| part == secret.as_bytes());
        assert!(!found, "{secret}");
    }
}

#[tokio::test]
async fn only_a_fresh_note_from_openstreetmap_for_this_app_counts() {
    let service = Service::new().await;
    service.invite("Anna").await;
    service.mapper(42, "Anna");
    let now = app::now() / 1000;
    for (field, value) in [
        ("iss", json!("https://evil.example")),
        ("aud", json!("another-app")),
        ("exp", json!(now - 100)),
        ("nonce", json!(challenge("another"))),
    ] {
        let mut note = service.note();
        note[field] = value;
        let reply = service.introduce(&service.sign(&note), SECRET).await;
        assert_eq!(reply.problem(), (400, "sign_in_expired".into()), "{field}");
    }
    let forged = Signer::new().sign(&service.note());
    let reply = service.introduce(&forged, SECRET).await;
    assert_eq!(reply.problem().0, 400);
    // Whoever tries that does not make us ask for the keys each time.
    assert_eq!(service.fake.lock().unwrap().asked, 1);
    service.sign_in().await;
    assert_eq!(service.fake.lock().unwrap().asked, 1);
}

#[tokio::test]
async fn others_stay_outside() {
    let service = Service::new().await;
    service.mapper(43, "tom/maps");
    let note = service.sign(&service.note());
    let reply = service.introduce(&note, SECRET).await;
    assert_eq!(reply.problem(), (403, "not_invited".into()));
    assert_eq!(service.count("users").await, 1);
    for bearer in ["", "Bearer nope", "Basic my-session"] {
        for path in ["/export", "/account", "/ai", "/changesets"] {
            let path = format!("/api/v1{path}");
            let reply = service.call("GET", &path, bearer, Vec::new()).await;
            assert_eq!(reply.problem(), (401, "sign_in_needed".into()), "{path}");
        }
    }
    // What there was before phones published themselves is gone.
    for (method, path) in [
        ("GET", "/auth/start"),
        ("GET", "/auth/callback"),
        ("GET", "/api/v1/edits"),
    ] {
        let reply = service.call(method, path, BEARER, Vec::new()).await;
        assert_eq!(reply.problem().0, 404, "{path}");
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
    let note = service.sign(&service.note());
    let reply = service.introduce(&note, SECRET).await;
    assert_eq!(reply.problem(), (403, "not_invited".into()));

    // Without an invitation, a session ends at once.
    service.walks(&anna).await;
    let mut db = pinhole::store::connect(service.store.dir()).await.unwrap();
    assert!(users::uninvite(&mut db, "Anna").await.unwrap());
    assert!(!users::uninvite(&mut db, "Anna").await.unwrap());
    let reply = service
        .call("GET", "/api/v1/account", &anna, Vec::new())
        .await;
    assert_eq!(reply.problem().0, 401);
}

#[tokio::test]
async fn nobody_reaches_the_things_of_others() {
    let service = Service::new().await;
    service.invite("Anna").await;
    service.mapper(42, "Anna");
    let anna = service.sign_in().await;
    common::before(&service.store, ME).await;
    let sent = common::hand_over(&service.store, ME, WALK, 1).await;
    assert_eq!(service.walks(BEARER).await, [WALK]);
    assert!(service.walks(&anna).await.is_empty());
    // Whoever knows the ID of an edit is the phone that made it. Nobody can hand over another one.
    let path = format!("/api/v1/publish/{sent}");
    assert_eq!(service.get(&path).await.status, 200);
    let unknown = format!("/api/v1/publish/{}", common::ticket(300));
    let reply = service.get(&unknown).await;
    assert_eq!(reply.problem(), (404, "no_handover".into()));
    let reply = service.call("PUT", &path, BEARER, b"{}".to_vec()).await;
    assert_eq!(reply.problem().0, 405);

    // Deleting hers leaves mine alone.
    service.had_permission(42).await;
    let gone = service
        .call("DELETE", "/api/v1/account", &anna, Vec::new())
        .await;
    assert_eq!(gone.status, 204);
    assert_eq!(service.fake.lock().unwrap().revoked, ["token-of-42"]);
    let reply = service
        .call("GET", "/api/v1/account", &anna, Vec::new())
        .await;
    assert_eq!(reply.problem().0, 401);
    assert_eq!(
        (service.count("users").await, service.count("walks").await),
        (1, 1)
    );
    // She may come back, and starts with nothing.
    let anna = service.sign_in().await;
    assert!(service.walks(&anna).await.is_empty());
}

#[tokio::test]
async fn an_account_is_deleted_with_everything_in_it() {
    let service = Service::new().await;
    common::before(&service.store, ME).await;
    common::upload_all(&service.store, b"picture").await;
    let mut tx = service.store.write().await.unwrap();
    // One place is being sent right now.
    for sql in [
        "INSERT INTO changesets (id, walk_id, osm_id, status, comment, created_at)
         SELECT 'c', id, 1, 'uploading', '', 1 FROM walks",
        "INSERT INTO sends SELECT 'c', a.id FROM approvals a JOIN tickets t ON t.id = a.ticket_id
         WHERE t.state = 'ready'",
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
    sqlx::query("UPDATE changesets SET status = 'done'")
        .execute(&mut *tx)
        .await
        .unwrap();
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
}

#[tokio::test]
async fn whoever_is_forgotten_starts_like_someone_new() {
    let service = Service::new().await;
    common::before(&service.store, ME).await;
    service.invite("Anna").await;
    service.mapper(42, "Anna");
    let anna = service.sign_in().await;
    let left = async |bearer: &str| {
        let reply = service.call("GET", "/api/v1/account", bearer, Vec::new());
        reply.await.json::<Account>().photos_left.unwrap()
    };
    let new = left(&anna).await;
    let mut tx = service.store.write().await.unwrap();
    budgets::give(&mut tx, 42, 1_000_000).await.unwrap();
    budgets::give(&mut tx, 7, 1_000_000).await.unwrap();
    // One request of hers is still running.
    sqlx::query("INSERT INTO ai_reservations (osm_id, amount, at) VALUES (42, 5, 1)")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(left(&anna).await > new);
    let forget = async || {
        let mut tx = service.store.write().await.unwrap();
        let forgotten = users::forget(&mut tx, 42).await.unwrap();
        tx.commit().await.unwrap();
        forgotten
    };

    // Her permission has to be ended first, for which the server needs it.
    service.had_permission(42).await;
    assert_eq!(forget().await, Forgotten::NotYet);
    let accounts = Accounts::new(Arc::clone(&service.store), &service.config).unwrap();
    give_back::once(&service.store, &accounts).await.unwrap();
    assert_eq!(forget().await, Forgotten::Yes);
    let reply = service
        .call("GET", "/api/v1/account", &anna, Vec::new())
        .await;
    assert_eq!(reply.problem().0, 401);
    // Only what is mine is left.
    for table in ["users", "walks", "ai_budgets", "invites"] {
        assert_eq!(service.count(table).await, 1, "{table}");
    }
    assert_eq!(service.count("ai_reservations").await, 0);

    let note = service.sign(&service.note());
    let reply = service.introduce(&note, SECRET).await;
    assert_eq!(reply.problem(), (403, "not_invited".into()));
    service.invite("Anna").await;
    let anna = service.sign_in().await;
    assert_eq!(left(&anna).await, new);

    // It also works after she deleted her account herself.
    let mut tx = service.store.write().await.unwrap();
    budgets::give(&mut tx, 42, 1_000_000).await.unwrap();
    tx.commit().await.unwrap();
    let gone = service.call("DELETE", "/api/v1/account", &anna, Vec::new());
    assert_eq!(gone.await.status, 204);
    assert_eq!(service.count("ai_budgets").await, 2);
    assert_eq!(forget().await, Forgotten::Yes);
    assert_eq!(service.count("ai_budgets").await, 1);
}

#[tokio::test]
async fn permissions_are_given_back_once_nobody_needs_them() {
    let service = Service::new().await;
    common::before(&service.store, ME).await;
    service.invite("Anna").await;
    service.mapper(42, "Anna");
    let anna = service.sign_in().await;
    for osm_id in [7, 42] {
        service.had_permission(osm_id).await;
    }
    let accounts = Accounts::new(Arc::clone(&service.store), &service.config).unwrap();
    let once = async || give_back::once(&service.store, &accounts).await.unwrap();
    // While OpenStreetMap does not answer, nobody can say that one is over.
    service.fake.lock().unwrap().is_down = true;
    assert_eq!(once().await, 2);
    service.fake.lock().unwrap().is_down = false;
    // One of my places is still waiting here.
    assert_eq!(once().await, 1);
    assert_eq!(service.fake.lock().unwrap().revoked, ["token-of-42"]);
    let mut tx = service.store.write().await.unwrap();
    sqlx::query("UPDATE tickets SET state = 'sent' WHERE state = 'ready'")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(once().await, 0);
    assert_eq!(
        service.fake.lock().unwrap().revoked,
        ["token-of-42", "token-of-7"]
    );
    // Pinhole AI does not need it.
    assert_eq!(service.account(&anna).await.osm_id, 42);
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
    assert_eq!(service.account(&tablet).await.osm_id, 42);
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
    common::before(&service.store, ME).await;
    let mut db = pinhole::store::connect(service.store.dir()).await.unwrap();
    let vault = Vault::open(service.store.dir()).unwrap();
    // In a copy of real data, someone's own walks are there.
    let session = accounts::dev_session(&mut db, &vault, Some("Mapper"))
        .await
        .unwrap();
    let session = format!("Bearer {session}");
    assert_eq!(service.walks(&session).await, [WALK]);
    assert_eq!(service.account(&session).await.osm_id, 7);
    assert!(
        accounts::dev_session(&mut db, &vault, Some("Nobody"))
            .await
            .is_err()
    );
    let session = accounts::dev_session(&mut db, &vault, None).await.unwrap();
    assert!(service.walks(&format!("Bearer {session}")).await.is_empty());
}
