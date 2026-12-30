//! Sending places to a fake OpenStreetMap that behaves like the real one, or worse.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    net::SocketAddr,
    path::{Path as FilePath, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, Path, Query, State},
    http::{HeaderMap, Request, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use common::{ME, PLACE, WALK};
use http_body_util::BodyExt;
use pinhole::{
    accounts::Accounts,
    api::{self, Context},
    app,
    config::Config,
    handover,
    osm::{Object, Osm, change_document},
    places::Element,
    remote::Retry,
    review::{self, Answer},
    send::{Courier, Outcome, SendError, send},
    store::{Store, backup, database_path, places, readings, sending, tickets, users},
    vault::Vault,
};
use pinhole_ai::read;
use pinhole_api::{Decision, EditSource, PlaceAnswer, TicketState, WalkDetail};
use pinhole_core::edit::{ApprovedChange, Fate, Handover, Payload};
use roxmltree::Document;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{net::TcpListener, sync::Notify, task::JoinHandle, time::sleep};
use tower::ServiceExt;

/// What goes wrong with the next upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Trouble {
    #[default]
    None,
    /// It is applied, but the answer gets lost.
    AnswerLost,
    /// It never arrives.
    RequestLost,
    /// Someone else changes every object right before.
    Overtaken,
    /// The account was disconnected.
    Refused,
    /// Something is wrong with the upload itself.
    Rejected,
    /// What should be deleted is a corner of a building.
    InUse,
    /// Neither the answer nor anything afterwards works.
    Offline,
}

#[derive(Default)]
struct World {
    /// Objects by name, as the API shows them.
    objects: BTreeMap<String, Value>,
    /// The upload in each changeset.
    changesets: Vec<Option<String>>,
    closed: Vec<bool>,
    comments: Vec<String>,
    trouble: Trouble,
    uploads: usize,
    /// Downloads do not show the newest changes yet, because they come from a copy of the database.
    is_behind: bool,
    /// What the list of changesets answers instead.
    no_list: Option<StatusCode>,
    /// What closing a changeset answers instead.
    no_close: Option<StatusCode>,
    /// The service's data folder, and where to put a copy of its database before each answer.
    copies: Option<(PathBuf, PathBuf)>,
}

impl World {
    /// A changeset as the API shows it. All of them belong to [`ME`].
    fn changeset(&self, id: usize) -> Value {
        let tags = Document::parse(&self.comments[id - 1]).unwrap();
        let tags: BTreeMap<_, _> = tags
            .descendants()
            .filter_map(|tag| tag.attribute("k").zip(tag.attribute("v")))
            .collect();
        let mut shown = json!({
            "id": id, "uid": 7, "created_at": "2026-12-24T18:58:03Z", "tags": tags,
            "open": !self.closed[id - 1], "changes_count": 0,
        });
        if let Some(upload) = &self.changesets[id - 1] {
            let upload = Document::parse(upload).unwrap();
            let blocks = upload.root_element().children();
            shown["changes_count"] = json!(blocks.flat_map(|block| block.children()).count());
            for (key, sides) in [
                ("lat", ["min_lat", "max_lat"]),
                ("lon", ["min_lon", "max_lon"]),
            ] {
                let all = upload.descendants().filter_map(|node| node.attribute(key));
                let all: Vec<f64> = all.map(|text| text.parse().unwrap()).collect();
                if !all.is_empty() {
                    shown[sides[0]] = json!(all.iter().copied().fold(f64::MAX, f64::min));
                    shown[sides[1]] = json!(all.iter().copied().fold(f64::MIN, f64::max));
                }
            }
        }
        shown
    }
}

async fn list(State(fake): State<Fake>, Query(query): Query<HashMap<String, String>>) -> Response {
    let world = fake.lock().unwrap();
    if let Some(status) = world.no_list {
        return status.into_response();
    }
    let area = query.get("bbox").map(|area| {
        let sides: Vec<f64> = area.split(',').map(|side| side.parse().unwrap()).collect();
        <[f64; 4]>::try_from(sides).unwrap()
    });
    let is_there = |shown: &Value| {
        area.is_none_or(|[west, south, east, north]| {
            // One without changes is nowhere.
            let side = |key: &str| shown[key].as_f64().unwrap_or(f64::NAN);
            side("min_lon") < east
                && side("max_lon") > west
                && side("min_lat") < north
                && side("max_lat") > south
        })
    };
    let found: Vec<_> = (1..=world.changesets.len())
        .rev()
        .map(|id| world.changeset(id))
        .filter(|_| query["user"] == "7")
        .filter(|shown| !query.contains_key("open") || shown["open"] == true)
        .filter(is_there)
        .collect();
    Json(json!({ "changesets": found })).into_response()
}

async fn show(State(fake): State<Fake>, Path(id): Path<String>) -> Json<Value> {
    let id = id.trim_end_matches(".json").parse().unwrap();
    Json(json!({ "changeset": fake.lock().unwrap().changeset(id) }))
}

/// Remembers what the service knew when it asked.
async fn copy(State(fake): State<Fake>, request: Request<Body>, next: Next) -> Response {
    let copies = fake.lock().unwrap().copies.clone();
    if let Some((from, to)) = copies {
        backup::run(&from, &to, None).await.unwrap();
    }
    next.run(request).await
}

type Fake = Arc<Mutex<World>>;

async fn read(State(fake): State<Fake>, Path((kind, id)): Path<(String, String)>) -> Response {
    let name = format!("{kind}/{}", id.trim_end_matches(".json"));
    match fake.lock().unwrap().objects.get(&name) {
        Some(object) => Json(json!({ "elements": [object] })).into_response(),
        None => StatusCode::GONE.into_response(),
    }
}

async fn create(State(fake): State<Fake>, headers: HeaderMap, body: String) -> Response {
    assert_eq!(headers["authorization"], "Bearer t0ken");
    let mut world = fake.lock().unwrap();
    world.comments.push(body);
    world.changesets.push(None);
    world.closed.push(false);
    world.changesets.len().to_string().into_response()
}

async fn upload(State(fake): State<Fake>, Path(id): Path<usize>, body: String) -> Response {
    let mut world = fake.lock().unwrap();
    world.uploads += 1;
    let trouble = std::mem::take(&mut world.trouble);
    match trouble {
        Trouble::RequestLost => return StatusCode::BAD_GATEWAY.into_response(),
        Trouble::Refused => return StatusCode::UNAUTHORIZED.into_response(),
        Trouble::Rejected => return StatusCode::BAD_REQUEST.into_response(),
        Trouble::Overtaken => {
            for object in world.objects.values_mut() {
                object["version"] = json!(object["version"].as_i64().unwrap() + 1);
                object["tags"]["wheelchair"] = json!("yes");
            }
        }
        _ => {}
    }
    if world.closed[id - 1] {
        return (StatusCode::CONFLICT, "The changeset was closed").into_response();
    }
    let document = Document::parse(&body).unwrap();
    let mut objects = world.objects.clone();
    let mut results = String::new();
    for block in document.root_element().children() {
        for node in block.children() {
            assert_eq!(node.attribute("changeset"), Some(id.to_string().as_str()));
            let kind = node.tag_name().name();
            let number: i64 = node.attribute("id").unwrap().parse().unwrap();
            if block.has_tag_name("delete") {
                let gone = objects.remove(&format!("{kind}/{number}")).unwrap();
                let version = gone["version"].to_string();
                if node.attribute("version") != Some(version.as_str()) {
                    return (StatusCode::CONFLICT, "Version mismatch").into_response();
                }
                if trouble == Trouble::InUse {
                    let text =
                        format!("Precondition failed: Node {number} is still used by ways 7.");
                    return (StatusCode::PRECONDITION_FAILED, text).into_response();
                }
                results += &format!("<{kind} old_id=\"{number}\"/>");
                continue;
            }
            let tags: BTreeMap<_, _> = node
                .children()
                .filter(|child| child.has_tag_name("tag"))
                .map(|tag| (tag.attribute("k").unwrap(), tag.attribute("v").unwrap()))
                .collect();
            let (new_id, version) = if number < 0 {
                (1000 + i64::try_from(objects.len()).unwrap(), 1)
            } else {
                let known = &objects[&format!("{kind}/{number}")];
                let version = known["version"].as_i64().unwrap();
                if node.attribute("version") != Some(version.to_string().as_str()) {
                    let text = format!("Version mismatch: Provided 1, server had: {version}");
                    return (StatusCode::CONFLICT, text).into_response();
                }
                (number, version + 1)
            };
            let nodes: Vec<i64> = node
                .children()
                .filter_map(|child| child.attribute("ref")?.parse().ok())
                .collect();
            let mut object =
                json!({ "type": kind, "id": new_id, "version": version, "tags": tags });
            for (key, value) in [
                ("lat", node.attribute("lat")),
                ("lon", node.attribute("lon")),
            ] {
                if let Some(value) = value {
                    object[key] = json!(value.parse::<f64>().unwrap());
                }
            }
            if !nodes.is_empty() {
                object["nodes"] = json!(nodes);
            }
            objects.insert(format!("{kind}/{new_id}"), object);
            results += &format!(
                "<{kind} old_id=\"{number}\" new_id=\"{new_id}\" new_version=\"{version}\"/>"
            );
        }
    }
    world.objects = objects;
    // The download shows the versions and IDs after the upload.
    let mut stored = body.clone();
    for result in Document::parse(&format!("<r>{results}</r>"))
        .unwrap()
        .root_element()
        .children()
    {
        let old = result.attribute("old_id").unwrap();
        let Some(new) = result.attribute("new_id") else {
            continue;
        };
        let version: i64 = result.attribute("new_version").unwrap().parse().unwrap();
        stored = stored.replace(
            &format!("id=\"{old}\" version=\"{}\"", version - 1),
            &format!("id=\"{new}\" version=\"{version}\""),
        );
    }
    world.changesets[id - 1] = Some(stored);
    if trouble == Trouble::Offline {
        world.trouble = Trouble::Offline;
    }
    if matches!(trouble, Trouble::AnswerLost | Trouble::Offline) {
        return StatusCode::GATEWAY_TIMEOUT.into_response();
    }
    format!("<diffResult version=\"0.6\">{results}</diffResult>").into_response()
}

async fn close(State(fake): State<Fake>, Path(id): Path<usize>) -> StatusCode {
    let mut world = fake.lock().unwrap();
    if world.trouble == Trouble::Offline {
        return StatusCode::BAD_GATEWAY;
    }
    if let Some(status) = world.no_close {
        return status;
    }
    if std::mem::replace(&mut world.closed[id - 1], true) {
        StatusCode::CONFLICT
    } else {
        StatusCode::OK
    }
}

async fn download(State(fake): State<Fake>, Path(id): Path<usize>) -> String {
    let world = fake.lock().unwrap();
    let contents = world.changesets[id - 1].clone();
    let empty = || "<osmChange version=\"0.6\"/>".into();
    contents.filter(|_| !world.is_behind).unwrap_or_else(empty)
}

struct Service {
    _dir: TempDir,
    store: Arc<Store>,
    site: String,
    osm: Osm,
    fake: Fake,
    accounts: Arc<Accounts>,
}

fn shop(id: i64, name: &str) -> Value {
    json!({ "type": "node", "id": id, "version": 3, "lat": PLACE.0, "lon": PLACE.1,
            "tags": { "shop": "tea", "name": name, "phone": "+48 1" } })
}

impl Service {
    async fn new(objects: &[Value]) -> Self {
        let fake = Fake::default();
        for object in objects {
            let name = format!("{}/{}", object["type"].as_str().unwrap(), object["id"]);
            fake.lock().unwrap().objects.insert(name, object.clone());
        }
        let routes = Router::new()
            .route("/api/0.6/changeset/create", put(create))
            .route("/api/0.6/changeset/{id}/upload", post(upload))
            .route("/api/0.6/changeset/{id}/close", put(close))
            .route("/api/0.6/changeset/{id}/download", get(download))
            .route("/api/0.6/changeset/{id}", get(show))
            .route("/api/0.6/changesets.json", get(list))
            .route("/api/0.6/{kind}/{id}", get(read))
            .layer(middleware::from_fn_with_state(Arc::clone(&fake), copy))
            .with_state(Arc::clone(&fake));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let (dir, store) = common::store().await;
        app::put_walk(&store, common::ME, WALK, None, 1)
            .await
            .unwrap();
        let store = Arc::new(store);
        let accounts = Accounts::new(Arc::clone(&store), &Config::default()).unwrap();
        Self {
            _dir: dir,
            accounts: Arc::new(accounts),
            store,
            osm: Osm::new(&site, "t0ken").unwrap(),
            site,
            fake,
        }
    }

    /// The mapper checks a photo, and is done.
    async fn done(
        &self,
        n: usize,
        name: &str,
        answer: PlaceAnswer,
        object: Option<&str>,
    ) -> String {
        let id = self.open(n, name, answer, object).await;
        self.finish(&id).await.unwrap();
        id
    }

    /// Photo `n` shows this business at 10:00 to 17:00. The mapper says which place it is, or which
    /// one it replaces.
    async fn open(
        &self,
        n: usize,
        name: &str,
        answer: PlaceAnswer,
        object: Option<&str>,
    ) -> String {
        let added = common::add(&self.store, n, 1).await;
        let id = added.ticket_id;
        let frame = json!({ "left": 100, "top": 200, "right": 500, "bottom": 400 });
        let sign = json!({
            "name": { "value": name, "quote": name, "certainty": "clear", "box": frame },
            "category": "tea",
            "hours": { "quote": "x", "certainty": "clear", "box": frame, "not_representable": null,
                "rules": [{ "days": ["Mo"], "closed": false,
                            "intervals": [{ "open": "10:00", "close": "17:00" }] }] },
            "facts": [], "notices": [],
        });
        let mut tx = self.store.write().await.unwrap();
        let reading = format!("r{n}");
        sqlx::query(
            "INSERT INTO readings (id, photo_id, status, model, prompt_version, schema_version,
                 sent_sha256, sent_width, sent_height, started_at)
             VALUES (?1, ?2, 'succeeded', 'm', 1, 1, 'x', 1, 1, 1)",
        )
        .bind(&reading)
        .bind(&added.photo_id)
        .execute(&mut *tx)
        .await
        .unwrap();
        for (i, fact) in read::facts(&sign.to_string()).unwrap().iter().enumerate() {
            let fact_id = format!("{reading}-{i}");
            readings::add_fact(&mut tx, &fact_id, &reading, fact)
                .await
                .unwrap();
        }
        readings::use_for(&mut tx, &reading, &id, &added.photo_id)
            .await
            .unwrap();
        tickets::set_state(&mut tx, &id, TicketState::NeedsChoice, 1)
            .await
            .unwrap();
        // What the search found.
        let elements: Vec<Element> = {
            let world = self.fake.lock().unwrap();
            let element = |(name, object): (&String, &Value)| Element {
                object: name.parse().unwrap(),
                version: object["version"].as_i64().unwrap(),
                lat: PLACE.0,
                lon: PLACE.1,
                tags: serde_json::from_value(object["tags"].clone()).unwrap(),
            };
            world.objects.iter().map(element).collect()
        };
        let area = pinhole::places::overpass::Area {
            points: vec![PLACE],
            radius: 300,
            as_of: None,
            places: elements,
            houses: None,
        };
        places::set_area(&mut tx, &app::new_id(), WALK, &area, 1)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let object = object.map(|object| object.parse().unwrap());
        let is_new = answer == New;
        let answer = Answer {
            answer,
            object: object.filter(|_| !is_new),
            replaces: object.filter(|_| is_new),
            location: object.is_none().then_some((52.5, 21.5)),
            kind: Some("shop=tea".into()),
        };
        let revision = self.ticket(&id).await.revision;
        review::answer_place(&self.store, &id, revision.into(), &answer, 2)
            .await
            .unwrap();
        id
    }

    /// The mapper accepts what is open, and is done.
    async fn finish(&self, id: &str) -> app::Result<()> {
        self.decide_all(id).await;
        let revision = self.ticket(id).await.revision;
        review::done(&self.store, id, revision.into(), 4)
            .await
            .map(drop)
    }

    async fn decide_all(&self, id: &str) {
        let mut tx = self.store.read().await.unwrap();
        let changes = pinhole::store::edits::changes_of_ticket(&mut tx, id)
            .await
            .unwrap();
        drop(tx);
        for (change, _) in changes {
            if change.decision == Decision::Pending {
                let revision = self.ticket(id).await.revision;
                let accept = Decision::Accepted;
                review::decide(
                    &self.store,
                    id,
                    revision.into(),
                    &change.key,
                    accept,
                    None,
                    3,
                )
                .await
                .unwrap();
            }
        }
    }

    async fn reopen(&self, id: &str) -> app::Result<()> {
        let revision = self.ticket(id).await.revision;
        review::reopen(&self.store, id, revision.into(), 5)
            .await
            .map(drop)
    }

    async fn delete(&self, id: &str) -> app::Result<()> {
        let revision = self.ticket(id).await.revision;
        app::delete_ticket(&self.store, id, revision).await
    }

    /// Starts what sends in the background.
    fn courier(&self, wake: &Arc<Notify>) -> JoinHandle<()> {
        let courier = Courier {
            store: Arc::clone(&self.store),
            accounts: Arc::clone(&self.accounts),
            site: self.site.clone(),
            wake: Arc::clone(wake),
            pause: Duration::from_millis(10),
        };
        tokio::spawn(courier.run())
    }

    /// The mapper signed in again.
    async fn connect(&self) {
        self.connect_as(ME).await;
    }

    async fn connect_as(&self, user: &str) {
        let vault = Vault::open(self.store.dir()).unwrap();
        let sealed = vault.seal(user, "t0ken").unwrap();
        let mut tx = self.store.write().await.unwrap();
        users::set_token(&mut tx, user, &sealed).await.unwrap();
        tx.commit().await.unwrap();
    }

    /// Waits until a ticket has this state and this problem.
    async fn wait_for(&self, id: &str, state: TicketState, problem: Option<&str>) {
        for _ in 0..500 {
            let ticket = self.ticket(id).await;
            if (ticket.state, ticket.send_problem.as_deref()) == (state, problem) {
                return;
            }
            sleep(Duration::from_millis(10)).await;
        }
        panic!("still {:?}", self.ticket(id).await);
    }

    async fn ticket(&self, id: &str) -> tickets::Ticket {
        let mut tx = self.store.read().await.unwrap();
        tickets::get(&mut tx, id).await.unwrap().unwrap()
    }

    async fn send(&self, id: &str) -> Result<Outcome, SendError> {
        send(&self.store, &self.osm, id).await
    }

    /// Sends a ticket, and returns what the service knew each time it asked OpenStreetMap for
    /// something: copies of its database, oldest first.
    async fn send_with_copies(&self, id: &str) -> (TempDir, Vec<PathBuf>) {
        let folder = tempfile::tempdir().unwrap();
        let from = self.store.dir().to_owned();
        self.fake.lock().unwrap().copies = Some((from, folder.path().to_owned()));
        assert_eq!(self.send(id).await.unwrap(), Outcome::Sent);
        self.fake.lock().unwrap().copies = None;
        let files = fs::read_dir(folder.path()).unwrap();
        let mut copies: Vec<_> = files.map(|file| file.unwrap().path()).collect();
        copies.sort();
        (folder, copies)
    }

    /// The service starts again with an older copy of its database.
    async fn go_back(&mut self, copy: &FilePath) {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        fs::create_dir(&data).unwrap();
        fs::copy(copy, database_path(&data)).unwrap();
        self.store = Arc::new(Store::open(&data).await.unwrap());
        self._dir = dir;
    }

    /// Uploads a point as this app would, without a trace in the database.
    async fn upload_unnoticed(&self, made_with: &str, place: (f64, f64), tags: &Value) -> i64 {
        let about = BTreeMap::from([("created_by", made_with.to_owned())]);
        let changeset = self.osm.create_changeset(&about).await.unwrap();
        let tags = serde_json::from_value(tags.clone()).unwrap();
        let document = change_document(&[Object::new_node(-1, place, tags)], &[], changeset);
        self.osm.upload(changeset, document).await.unwrap();
        changeset
    }

    fn trouble(&self, trouble: Trouble) {
        self.fake.lock().unwrap().trouble = trouble;
    }

    fn object(&self, name: &str) -> Value {
        self.fake.lock().unwrap().objects[name].clone()
    }

    fn uploads(&self) -> usize {
        self.fake.lock().unwrap().uploads
    }

    async fn count(&self, table: &'static str) -> i64 {
        let mut tx = self.store.read().await.unwrap();
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
            .fetch_one(&mut *tx)
            .await
            .unwrap()
    }
}

use PlaceAnswer::{New, Same};

#[tokio::test]
async fn every_place_is_sent_in_a_changeset_of_its_own() {
    let building = json!({ "type": "way", "id": 2, "version": 5, "nodes": [7, 8, 9, 7],
        "tags": { "shop": "books", "name": "Lira", "building": "yes" } });
    let service = Service::new(&[shop(1, "Tea"), building]).await;
    let changed = service.done(1, "Tea", Same, Some("node/1")).await;
    let outlined = service.done(2, "Lira", Same, Some("way/2")).await;
    let added = service.done(3, "Coffee", New, None).await;
    for id in [&changed, &outlined, &added] {
        assert_eq!(service.send(id).await.unwrap(), Outcome::Sent);
        assert_eq!(service.ticket(id).await.state, TicketState::Sent);
    }

    let tea = service.object("node/1");
    assert_eq!(
        (&tea["version"], &tea["tags"]["opening_hours"]),
        (&json!(4), &json!("Mo 10:00-17:00"))
    );
    assert_eq!(
        (&tea["tags"]["phone"], &tea["tags"]["check_date"]),
        (&json!("+48 1"), &json!("2026-12-20"))
    );
    let lira = service.object("way/2");
    assert_eq!(lira["tags"]["opening_hours"], "Mo 10:00-17:00");
    assert!(lira["tags"]["shop"] == "books" && lira["tags"]["building"] == "yes");
    assert_eq!(
        lira["nodes"],
        json!([7, 8, 9, 7]),
        "the outline must not get lost"
    );
    let coffee = service.object("node/1002");
    assert_eq!(
        (&coffee["lat"], &coffee["tags"]["shop"]),
        (&json!(52.5), &json!("tea"))
    );
    {
        let world = service.fake.lock().unwrap();
        let [tea, lira, coffee] = world.comments.as_slice() else {
            panic!("{:?}", world.comments)
        };
        assert!(tea.contains("Update the opening hours of Tea") && tea.contains("v=\"survey\""));
        assert!(lira.contains("of Lira") && coffee.contains("Add Coffee"));
        assert_eq!(world.closed, [true; 3]);
    }
    assert_eq!(service.send(&changed).await.unwrap(), Outcome::Nothing);
    assert_eq!(service.uploads(), 3);

    // Each leads back to its photo, but only for its owner.
    let mut tx = service.store.read().await.unwrap();
    let ids = [1, 3, 99];
    let mut sources = sending::sources(&mut tx, common::ME, &ids).await.unwrap();
    sources.sort_by_key(|(id, _)| *id);
    let source = |ticket_id: &String| EditSource {
        walk_id: WALK.into(),
        ticket_id: ticket_id.clone(),
    };
    assert_eq!(sources, [(1, source(&changed)), (3, source(&added))]);
    let others = sending::sources(&mut tx, "someone else", &ids).await;
    assert!(others.unwrap().is_empty());
}

#[tokio::test]
async fn a_lost_answer_is_looked_up_and_nothing_is_sent_twice() {
    let service = Service::new(&[shop(1, "Tea")]).await;
    let changed = service.done(1, "Tea", Same, Some("node/1")).await;
    let added = service.done(2, "Coffee", New, None).await;
    for id in [&changed, &added] {
        service.trouble(Trouble::AnswerLost);
        assert_eq!(service.send(id).await.unwrap(), Outcome::Sent);
        assert_eq!(service.ticket(id).await.state, TicketState::Sent);
    }
    assert_eq!(service.uploads(), 2);
    assert_eq!(service.fake.lock().unwrap().objects.len(), 2);
    assert_eq!(service.count("results WHERE osm_id IS NOT NULL").await, 2);
}

#[tokio::test]
async fn an_upload_that_never_arrived_is_sent_by_the_next_attempt() {
    let service = Service::new(&[shop(1, "Tea")]).await;
    let id = service.done(1, "Tea", Same, Some("node/1")).await;
    service.trouble(Trouble::RequestLost);
    assert!(matches!(service.send(&id).await, Err(SendError::Remote(_))));
    assert_eq!(service.ticket(&id).await.state, TicketState::Ready);
    assert_eq!(service.object("node/1")["version"], 3);
    assert_eq!(service.send(&id).await.unwrap(), Outcome::Sent);
    assert_eq!(service.object("node/1")["version"], 4);
}

#[tokio::test]
async fn while_it_is_uncertain_nothing_is_sent_again() {
    let service = Service::new(&[shop(1, "Tea")]).await;
    let id = service.done(1, "Coffee", New, None).await;
    service.trouble(Trouble::Offline);
    for _ in 0..2 {
        assert!(matches!(
            service.send(&id).await,
            Err(SendError::Uncertain(_))
        ));
    }
    assert_eq!(service.uploads(), 1);
    // Back online, it turns out that the upload had arrived.
    service.trouble(Trouble::None);
    assert_eq!(service.send(&id).await.unwrap(), Outcome::Sent);
    assert_eq!(service.uploads(), 1);
    assert_eq!(
        service.fake.lock().unwrap().objects.len(),
        2,
        "one shop was added, not two"
    );
}

/// After a crash, the service may start with a copy of its database from just before, or from days ago.
#[tokio::test]
async fn whatever_copy_of_the_database_it_goes_back_to_nothing_is_sent_twice() {
    for (name, answer, object) in [
        ("Coffee", New, None),
        ("Coffee", New, Some("node/1")),
        ("Tea", Same, Some("node/1")),
    ] {
        let mut service = Service::new(&[shop(1, "Tea"), shop(2, "Lira")]).await;
        let id = service.done(1, name, answer, object).await;
        let (_folder, copies) = service.send_with_copies(&id).await;
        assert!(copies.len() >= 3, "{copies:?}");
        let map = service.fake.lock().unwrap().objects.clone();
        for copy in copies {
            let step = format!("{name} in place of {object:?}, {}", copy.display());
            service.go_back(&copy).await;
            let before = service.ticket(&id).await.state;
            let outcome = service.send(&id).await.unwrap();
            if before == TicketState::Sent {
                assert_eq!(outcome, Outcome::Nothing, "{step}");
            } else {
                assert_eq!(outcome, Outcome::Sent, "{step}");
            }
            assert_eq!(service.ticket(&id).await.state, TicketState::Sent, "{step}");
            assert_eq!(service.fake.lock().unwrap().objects, map, "{step}");
            assert_eq!(service.uploads(), 1, "{step}");
            let known = service.count("results WHERE osm_id IS NOT NULL").await;
            assert_eq!(known, 1, "{step}");
        }
    }
}

#[tokio::test]
async fn an_upload_from_before_a_crash_cannot_arrive_late() {
    let service = Service::new(&[]).await;
    let id = service.done(1, "Coffee", New, None).await;
    let begin = async |made_with: &str| {
        let about = BTreeMap::from([("created_by", made_with.to_owned())]);
        service.osm.create_changeset(&about).await.unwrap()
    };
    let ours = begin("Pinhole 0.1.60").await;
    let other = begin("iD 2.43.1").await;
    assert_eq!(service.send(&id).await.unwrap(), Outcome::Sent);
    let (name, coffee) = {
        let world = service.fake.lock().unwrap();
        let (name, coffee) = world.objects.first_key_value().unwrap();
        (name.clone(), coffee.clone())
    };
    let late = Object {
        id: -1,
        ..serde_json::from_value(coffee).unwrap()
    };
    let late = |changeset| change_document(std::slice::from_ref(&late), &[], changeset);
    let answer = service.osm.upload(ours, late(ours)).await;
    assert_eq!(answer.unwrap_err().status, Some(409));
    let names: Vec<_> = service
        .fake
        .lock()
        .unwrap()
        .objects
        .keys()
        .cloned()
        .collect();
    assert_eq!(names, [name]);
    // What the mapper does with another app is none of our business.
    let closed = service.fake.lock().unwrap().closed.clone();
    assert!(!closed[usize::try_from(other).unwrap() - 1]);
}

#[tokio::test]
async fn whoever_has_to_sign_in_again_is_told_so() {
    let service = Service::new(&[]).await;
    let id = service.done(1, "Coffee", New, None).await;
    let about = BTreeMap::from([("created_by", "Pinhole".to_owned())]);
    service.osm.create_changeset(&about).await.unwrap();
    service.fake.lock().unwrap().no_close = Some(StatusCode::UNAUTHORIZED);
    let Err(SendError::Remote(error)) = service.send(&id).await else {
        panic!("it was sent")
    };
    assert_eq!((error.code, service.uploads()), ("not_allowed", 0));
}

#[tokio::test]
async fn only_the_same_place_counts_as_sent_before() {
    let service = Service::new(&[]).await;
    let id = service.done(1, "Coffee", New, None).await;
    let mut tx = service.store.read().await.unwrap();
    let approved = pinhole::store::sending::ready(&mut tx, &id).await;
    drop(tx);
    let changes = approved.unwrap().unwrap().payload.changes;
    let tags: BTreeMap<_, _> = changes.into_iter().map(|c| (c.key, c.new)).collect();
    let (tags, mut fewer) = (json!(tags), json!(tags));
    fewer.as_object_mut().unwrap().remove("opening_hours");
    // Another branch down the street, one with other details, and one by another app.
    let place = (52.5, 21.5);
    service
        .upload_unnoticed("Pinhole", (52.5002, 21.5), &tags)
        .await;
    service.upload_unnoticed("Pinhole", place, &fewer).await;
    service.upload_unnoticed("iD 2.43.1", place, &tags).await;
    assert_eq!(service.send(&id).await.unwrap(), Outcome::Sent);
    assert_eq!(service.uploads(), 4);
}

#[tokio::test]
async fn a_download_that_is_behind_does_not_mean_that_nothing_arrived() {
    let service = Service::new(&[]).await;
    let id = service.done(1, "Coffee", New, None).await;
    service.fake.lock().unwrap().is_behind = true;
    service.trouble(Trouble::AnswerLost);
    for _ in 0..2 {
        assert!(matches!(
            service.send(&id).await,
            Err(SendError::Uncertain(_))
        ));
    }
    service.fake.lock().unwrap().is_behind = false;
    assert_eq!(service.send(&id).await.unwrap(), Outcome::Sent);
    assert_eq!(service.uploads(), 1);
    assert_eq!(service.fake.lock().unwrap().objects.len(), 1);
}

#[tokio::test]
async fn without_knowing_what_was_sent_before_no_place_is_added() {
    let service = Service::new(&[shop(1, "Tea")]).await;
    let added = service.done(1, "Coffee", New, None).await;
    let changed = service.done(2, "Tea", Same, Some("node/1")).await;
    // Whatever the reason, it is no refusal of the place or of the mapper.
    for status in [500, 429, 404, 403, 401] {
        service.fake.lock().unwrap().no_list = StatusCode::from_u16(status).ok();
        let Err(SendError::Remote(error)) = service.send(&added).await else {
            panic!("it was sent")
        };
        assert!(matches!(error.retry, Retry::Later(_)), "{error:?}");
        assert_eq!(error.code, "unavailable");
    }
    assert_eq!(service.uploads(), 0);
    // Existing places do not need it, because OpenStreetMap checks their version.
    assert_eq!(service.send(&changed).await.unwrap(), Outcome::Sent);
    service.fake.lock().unwrap().no_list = None;
    assert_eq!(service.send(&added).await.unwrap(), Outcome::Sent);
}

#[tokio::test]
async fn edits_by_others_are_kept() {
    let service = Service::new(&[shop(1, "Tea")]).await;
    let id = service.done(1, "Tea", Same, Some("node/1")).await;
    service.trouble(Trouble::Overtaken);
    assert_eq!(service.send(&id).await.unwrap(), Outcome::Sent);
    let tea = service.object("node/1");
    assert_eq!((&tea["version"], service.uploads()), (&json!(5), 2));
    assert_eq!(tea["tags"]["wheelchair"], "yes");
    assert_eq!(tea["tags"]["opening_hours"], "Mo 10:00-17:00");
}

#[tokio::test]
async fn a_conflict_goes_back_to_the_mapper() {
    let service = Service::new(&[shop(1, "Tea"), shop(3, "Gone")]).await;
    let conflict = service.done(1, "Tea", Same, Some("node/1")).await;
    let deleted = service.done(3, "Gone", Same, Some("node/3")).await;
    {
        let mut world = service.fake.lock().unwrap();
        world.objects.remove("node/3");
        let tea = world.objects.get_mut("node/1").unwrap();
        tea["version"] = json!(4);
        tea["tags"]["opening_hours"] = json!("Mo-Fr 08:00-16:00");
    }
    for id in [&conflict, &deleted] {
        assert_eq!(service.send(id).await.unwrap(), Outcome::CheckAgain);
        let ticket = service.ticket(id).await;
        assert_eq!(ticket.send_problem.as_deref(), Some("changed"));
    }
    assert_eq!(service.uploads(), 0);
    let ticket = service.ticket(&deleted).await;
    assert_eq!(
        (ticket.state, ticket.place),
        (TicketState::NeedsChoice, None)
    );

    // The mapper now sees what the other one wrote, and can still decide otherwise.
    assert_eq!(
        service.ticket(&conflict).await.state,
        TicketState::NeedsReview
    );
    let mut tx = service.store.read().await.unwrap();
    let changes = pinhole::store::edits::changes_of_ticket(&mut tx, &conflict)
        .await
        .unwrap();
    drop(tx);
    let hours = changes
        .iter()
        .find(|(change, _)| change.key == "opening_hours")
        .unwrap();
    assert_eq!(hours.0.old.as_deref(), Some("Mo-Fr 08:00-16:00"));
    service.finish(&conflict).await.unwrap();
    assert_eq!(service.ticket(&conflict).await.send_problem, None);
    assert_eq!(service.send(&conflict).await.unwrap(), Outcome::Sent);
    assert_eq!(
        service.object("node/1")["tags"]["opening_hours"],
        "Mo 10:00-17:00"
    );
}

#[tokio::test]
async fn what_the_map_says_already_needs_no_edit() {
    let service = Service::new(&[shop(1, "Tea")]).await;
    let first = service.done(1, "Tea", Same, Some("node/1")).await;
    let second = service.done(2, "Tea", Same, Some("node/1")).await;
    for id in [&first, &second] {
        assert_eq!(service.send(id).await.unwrap(), Outcome::Sent);
        assert_eq!(service.ticket(id).await.state, TicketState::Sent);
    }
    assert_eq!(service.object("node/1")["version"], 4);
    let changesets = service.fake.lock().unwrap().comments.len();
    assert_eq!(
        (changesets, service.uploads()),
        (1, 1),
        "no empty changeset"
    );
}

/// The places that the walk's next photo can choose from.
async fn known(service: &Service) -> Vec<(String, Option<String>)> {
    let mut tx = service.store.read().await.unwrap();
    let area = places::area(&mut tx, WALK, 0).await.unwrap().unwrap();
    let mut known: Vec<_> = area
        .places
        .iter()
        .map(|place| (place.object.to_string(), place.tags.get("name").cloned()))
        .collect();
    known.sort();
    known
}

#[tokio::test]
async fn a_replaced_place_is_deleted_and_nothing_of_it_is_kept() {
    let service = Service::new(&[shop(1, "Tea"), shop(2, "Lira")]).await;
    let id = service.done(1, "Coffee", New, Some("node/1")).await;
    // Also if the answer gets lost.
    service.trouble(Trouble::AnswerLost);
    assert_eq!(service.send(&id).await.unwrap(), Outcome::Sent);
    assert_eq!(service.uploads(), 1);
    {
        let world = service.fake.lock().unwrap();
        assert!(!world.objects.contains_key("node/1"));
        assert_eq!(world.objects.len(), 2);
        assert!(world.comments[0].contains("Replace Tea with Coffee, as on its sign"));
    }
    let name = known(&service).await[0].0.clone();
    let coffee = service.object(&name);
    assert_eq!(
        (&coffee["lat"], &coffee["lon"]),
        (&json!(PLACE.0), &json!(PLACE.1)),
        "it is where the old one was"
    );
    assert_eq!(coffee["tags"]["name"], "Coffee");
    assert!(coffee["tags"].get("phone").is_none());
    // The next photo sees the map as it is now.
    let expected = [(name, "Coffee"), ("node/2".into(), "Lira")];
    let expected = expected.map(|(object, name)| (object, Some(name.to_owned())));
    assert_eq!(known(&service).await, expected);
}

#[tokio::test]
async fn a_place_is_only_replaced_as_the_mapper_saw_it() {
    let service = Service::new(&[shop(1, "Tea"), shop(2, "Lira"), shop(3, "Books")]).await;
    let changed = service.done(1, "Coffee", New, Some("node/1")).await;
    let gone = service.done(2, "Nails", New, Some("node/2")).await;
    let corner = service.done(3, "Shoes", New, Some("node/3")).await;
    {
        let mut world = service.fake.lock().unwrap();
        world.objects.get_mut("node/1").unwrap()["tags"]["name"] = json!("Tea House");
        world.objects.remove("node/2");
    }
    for (id, why) in [
        (&changed, "changed"),
        (&gone, "changed"),
        (&corner, "in_use"),
    ] {
        service.trouble(if why == "in_use" {
            Trouble::InUse
        } else {
            Trouble::None
        });
        assert_eq!(service.send(id).await.unwrap(), Outcome::CheckAgain);
        let ticket = service.ticket(id).await;
        assert_eq!(ticket.send_problem.as_deref(), Some(why));
        assert_eq!(
            (ticket.state, ticket.place),
            (TicketState::NeedsChoice, None)
        );
    }
    assert_eq!(service.object("node/3")["tags"]["name"], "Books");
    let names = known(&service)
        .await
        .into_iter()
        .map(|(_, name)| name.unwrap());
    assert_eq!(names.collect::<Vec<_>>(), ["Tea House", "Books"]);
}

#[tokio::test]
async fn only_a_single_pin_can_be_replaced() {
    let building = json!({ "type": "way", "id": 2, "version": 5, "nodes": [7, 8, 9, 7],
        "tags": { "shop": "books", "name": "Lira", "building": "yes" } });
    let service = Service::new(&[shop(1, "Tea"), building]).await;
    let id = service.open(1, "Coffee", New, Some("node/1")).await;
    let placed = service.ticket(&id).await.place.unwrap();
    assert_eq!(placed.replaces, "node/1".parse().ok());
    let mut answer = Answer {
        answer: New,
        object: None,
        replaces: "way/2".parse().ok(),
        location: None,
        kind: None,
    };
    let try_it = async |answer: &Answer| {
        let revision = service.ticket(&id).await.revision;
        review::answer_place(&service.store, &id, revision.into(), answer, 5).await
    };
    assert!(matches!(
        try_it(&answer).await,
        Err(app::Error::InvalidValue(_))
    ));
    // Without the old one, it needs a position of its own.
    answer.replaces = None;
    assert!(try_it(&answer).await.is_err());
    answer.location = Some((52.1, 21.1));
    try_it(&answer).await.unwrap();
    let placed = service.ticket(&id).await.place.unwrap();
    assert_eq!(
        (placed.replaces, placed.new_location),
        (None, answer.location)
    );
}

#[tokio::test]
async fn a_new_place_is_not_added_again_by_the_next_photo() {
    let service = Service::new(&[]).await;
    let id = service.done(1, "Coffee", New, None).await;
    service.send(&id).await.unwrap();
    let again = service.open(2, "Coffee", New, None).await;
    assert!(matches!(
        service.finish(&again).await,
        Err(app::Error::InvalidValue(_))
    ));
}

#[tokio::test]
async fn what_is_done_cannot_be_changed_or_deleted() {
    let service = Service::new(&[shop(1, "Tea")]).await;
    let id = service.done(1, "Tea", Same, Some("node/1")).await;
    service.trouble(Trouble::Refused);
    let Err(SendError::Remote(error)) = service.send(&id).await else {
        panic!("it was sent")
    };
    assert_eq!((error.code, service.uploads()), ("not_allowed", 1));
    // Neither while it waits nor afterwards.
    for state in [TicketState::Ready, TicketState::Sent] {
        assert_eq!(service.ticket(&id).await.state, state);
        for result in [service.reopen(&id).await, service.delete(&id).await] {
            assert!(matches!(result, Err(app::Error::AlreadySent)));
        }
        service.send(&id).await.unwrap();
    }
}

#[tokio::test]
async fn what_is_not_accepted_comes_back_and_the_rest_is_sent() {
    let service = Service::new(&[shop(1, "Tea"), shop(2, "Lira")]).await;
    let bad = service.done(1, "Tea", Same, Some("node/1")).await;
    let good = service.done(2, "Lira", Same, Some("node/2")).await;
    service.trouble(Trouble::Rejected);
    service.connect().await;
    let courier = service.courier(&Arc::default());
    service.wait_for(&good, TicketState::Sent, None).await;
    service
        .wait_for(&bad, TicketState::NeedsReview, Some("rejected"))
        .await;
    // Nothing is left to decide, so the mapper can try again or give up.
    service.finish(&bad).await.unwrap();
    assert_eq!(service.ticket(&bad).await.send_problem, None);
    courier.abort();
    let again = service.done(3, "Tea", Same, Some("node/1")).await;
    service.trouble(Trouble::Rejected);
    assert!(service.send(&again).await.is_err());
    let mut tx = service.store.write().await.unwrap();
    review::refused(&mut tx, &again, 6).await.unwrap();
    tx.commit().await.unwrap();
    service.delete(&again).await.unwrap();
}

#[tokio::test]
async fn what_is_done_is_sent_as_soon_as_possible() {
    let service = Service::new(&[shop(1, "Tea"), shop(2, "Lira")]).await;
    let first = service.done(1, "Tea", Same, Some("node/1")).await;
    let wake = Arc::default();
    let courier = service.courier(&wake);
    sleep(Duration::from_millis(50)).await;
    service.wait_for(&first, TicketState::Ready, None).await;

    // It goes out once the mapper has signed in.
    service.connect().await;
    wake.notify_one();
    service.wait_for(&first, TicketState::Sent, None).await;

    let second = service.done(2, "Lira", Same, Some("node/2")).await;
    let third = service.done(3, "Coffee", New, None).await;
    service.trouble(Trouble::Offline);
    wake.notify_one();
    let ready = TicketState::Ready;
    service.wait_for(&second, ready, Some("uncertain")).await;
    // The other one would not get through either.
    service.wait_for(&third, ready, Some("unavailable")).await;
    service.trouble(Trouble::None);
    service.wait_for(&second, TicketState::Sent, None).await;
    service.wait_for(&third, TicketState::Sent, None).await;
    assert_eq!(service.uploads(), 3);
    courier.abort();
}

#[tokio::test]
async fn a_refused_account_does_not_hold_up_the_others() {
    let service = Service::new(&[shop(1, "Tea"), shop(2, "Lira"), shop(3, "Coffee")]).await;
    let refused = service.done(1, "Tea", Same, Some("node/1")).await;
    let behind = service.done(2, "Lira", Same, Some("node/2")).await;
    let hers = service.done(3, "Coffee", Same, Some("node/3")).await;
    // The third place is in someone else's walk.
    const HERS: &str = "0193f0c2-0000-7000-8000-000000000009";
    common::sign_in(&service.store, "anna", 42, "Anna", "hers").await;
    app::put_walk(&service.store, "anna", HERS, None, 1)
        .await
        .unwrap();
    let mut tx = service.store.write().await.unwrap();
    sqlx::query("UPDATE tickets SET walk_id = ?1 WHERE id = ?2")
        .bind(HERS)
        .bind(&hers)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    service.connect().await;
    service.connect_as("anna").await;
    service.trouble(Trouble::Refused);
    let wake = Arc::default();
    let courier = service.courier(&wake);
    service.wait_for(&hers, TicketState::Sent, None).await;
    let ready = TicketState::Ready;
    service.wait_for(&refused, ready, Some("not_allowed")).await;
    service.wait_for(&behind, ready, Some("not_allowed")).await;
    // Nobody asks OpenStreetMap again before the mapper has signed in.
    let uploads = service.uploads();
    wake.notify_one();
    sleep(Duration::from_millis(50)).await;
    assert_eq!(service.uploads(), uploads);
    service.connect().await;
    wake.notify_one();
    service.wait_for(&refused, TicketState::Sent, None).await;
    service.wait_for(&behind, TicketState::Sent, None).await;
    courier.abort();
}

#[tokio::test]
async fn done_on_the_phone_sends_a_place() {
    let service = Service::new(&[shop(1, "Tea")]).await;
    let config = Config {
        osm_url: Some(service.site.clone()),
        ..Config::default()
    };
    let context = Arc::new(Context::new(Arc::clone(&service.store), &config).unwrap());
    let router = api::router(Arc::clone(&context));
    let call = async |method: &str, path: String, body: Value| {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"))
            .header("host", "localhost")
            .header("authorization", common::BEARER)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let address: SocketAddr = "127.0.0.1:1".parse().unwrap();
        request.extensions_mut().insert(ConnectInfo(address));
        let response = router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        response.into_body().collect().await.unwrap().to_bytes()
    };
    let walk = async || -> WalkDetail {
        let body = call("GET", format!("/walks/{WALK}"), Value::Null).await;
        serde_json::from_slice(&body).unwrap()
    };
    let waiting = service.done(1, "Tea", Same, Some("node/1")).await;
    let detail = walk().await;
    assert_eq!((detail.walk.ready_count, detail.walk.sending_count), (1, 0));
    let ticket = &detail.tickets[0];
    assert_eq!(
        (ticket.problem.as_deref(), ticket.problem_is_error),
        (Some("Sign in with OpenStreetMap again to send this."), true)
    );

    service.connect().await;
    let detail = walk().await;
    assert_eq!((detail.walk.ready_count, detail.walk.sending_count), (1, 1));
    let ticket = &detail.tickets[0];
    assert_eq!((&ticket.problem, ticket.problem_is_error), (&None, false));
    for (code, is_error) in [
        ("unavailable", false),
        ("limit", false),
        ("uncertain", false),
        ("internal", false),
        ("changed", false),
        ("in_use", true),
        ("not_allowed", true),
        ("rejected", true),
    ] {
        let mut tx = service.store.write().await.unwrap();
        tickets::set_send_problem(&mut tx, &waiting, Some(code))
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let ticket = &walk().await.tickets[0];
        assert!(ticket.problem.is_some());
        assert_eq!(ticket.problem_is_error, is_error, "{code}");
    }
    let mut tx = service.store.write().await.unwrap();
    tickets::set_send_problem(&mut tx, &waiting, None)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let courier = service.courier(&context.send);
    service.wait_for(&waiting, TicketState::Sent, None).await;
    let id = service.open(2, "Tea", Same, Some("node/1")).await;
    service.decide_all(&id).await;
    let revision = json!({ "expected_revision": service.ticket(&id).await.revision });
    call("POST", format!("/tickets/{id}/done"), revision).await;
    service.wait_for(&id, TicketState::Sent, None).await;
    let detail = walk().await;
    assert_eq!((detail.walk.ready_count, detail.walk.sent_count), (0, 2));
    let page = format!("{}/node/1", service.site);
    for ticket in &detail.tickets {
        assert_eq!(ticket.map_url.as_ref(), Some(&page));
    }
    courier.abort();
}

const OTHER_WALK: &str = "0193f0c2-0000-7000-8000-000000000002";
const TICKET: &str = "0193f0c2-0000-7000-8000-000000000003";
const EDIT: &str = "0193f0c2-0000-7000-8000-000000000004";
const NEXT: &str = "0193f0c2-0000-7000-8000-000000000005";

/// A phone finished an edit of node 5, or a new place.
fn finished(is_new: bool) -> Handover {
    let change = |key: &str, old: Option<&str>, new: &str| ApprovedChange {
        key: key.into(),
        old: old.map(str::to_owned),
        new: Some(new.into()),
    };
    let at = pinhole_api::Location {
        lat: 52.5,
        lon: 21.5,
    };
    let seen = Element {
        object: "node/5".parse().unwrap(),
        version: 3,
        lat: PLACE.0,
        lon: PLACE.1,
        tags: serde_json::from_value(shop(5, "Tea")["tags"].clone()).unwrap(),
    };
    Handover {
        walk_id: OTHER_WALK.into(),
        ticket_id: TICKET.into(),
        payload: Payload {
            format: 1,
            object: (!is_new).then_some(seen.object),
            version: (!is_new).then_some(3),
            replaces: None,
            location: is_new.then_some(at),
            changes: if is_new {
                vec![change("shop", None, "tea"), change("name", None, "Lira")]
            } else {
                vec![change("name", Some("Tea"), "Tea & Co")]
            },
        },
        seen: (!is_new).then_some(seen),
    }
}

impl Service {
    async fn hand_over(&self, id: &str, edit: &Handover) -> app::Result<Fate> {
        handover::take(&self.store, ME, id, edit, Some(&self.site), 5).await
    }

    async fn fate(&self, id: &str) -> Fate {
        let fate = handover::fate(&self.store, ME, id, Some(&self.site)).await;
        fate.unwrap()
    }
}

#[tokio::test]
async fn an_edit_from_a_phone_is_sent_once_however_often_it_is_handed_over() {
    for (is_new, trouble) in [
        (false, Trouble::None),
        (false, Trouble::AnswerLost),
        (true, Trouble::None),
        (true, Trouble::AnswerLost),
        (true, Trouble::RequestLost),
    ] {
        let service = Service::new(&[shop(5, "Tea")]).await;
        let edit = finished(is_new);
        let waits = service.hand_over(EDIT, &edit).await.unwrap();
        assert!(matches!(waits, Fate::Waiting { .. }), "{waits:?}");
        // The phone did not get the answer.
        assert_eq!(service.hand_over(EDIT, &edit).await.unwrap(), waits);
        service.fake.lock().unwrap().trouble = trouble;
        for _ in 0..3 {
            drop(send(&service.store, &service.osm, TICKET).await);
            service.hand_over(EDIT, &edit).await.unwrap();
        }
        let Fate::Sent { object, url, now } = service.fate(EDIT).await else {
            panic!("{trouble:?}: {:?}", service.fate(EDIT).await);
        };
        let now = now.unwrap();
        assert_eq!(
            (Some(now.object), url.unwrap()),
            (object, format!("{}/{}", service.site, now.object))
        );
        assert_eq!(now.tags["name"], if is_new { "Lira" } else { "Tea & Co" });
        {
            let world = service.fake.lock().unwrap();
            let named = world
                .objects
                .values()
                .filter(|o| o["tags"]["name"] == now.tags["name"]);
            assert_eq!(named.count(), 1, "{trouble:?}");
            assert_eq!(world.changesets.iter().flatten().count(), 1, "{trouble:?}");
        }
        // Another ID for the same photo, such as from another phone.
        let again = service.hand_over(NEXT, &edit).await;
        assert!(matches!(again, Err(app::Error::SentElsewhere)), "{again:?}");
    }
}

#[tokio::test]
async fn a_phone_hears_why_its_edit_came_back() {
    let service = Service::new(&[shop(5, "Tea")]).await;
    let edit = finished(false);
    service.hand_over(EDIT, &edit).await.unwrap();
    service
        .fake
        .lock()
        .unwrap()
        .objects
        .get_mut("node/5")
        .unwrap()["tags"]["name"] = json!("Coffee");
    assert_eq!(
        send(&service.store, &service.osm, TICKET).await.unwrap(),
        Outcome::CheckAgain
    );
    let Fate::Back { why, now } = service.fate(EDIT).await else {
        panic!("it is not back");
    };
    let now = now.unwrap();
    assert_eq!(
        (why.as_str(), now.tags["name"].as_str()),
        ("changed", "Coffee")
    );
    assert_eq!((now.lat, now.lon), PLACE);
    // That stays the answer for this ID, also after the next edit of the photo.
    let mut next = edit.clone();
    next.payload.changes[0].old = Some("Coffee".into());
    next.seen = Some(now.clone());
    service.hand_over(NEXT, &next).await.unwrap();
    assert_eq!(
        service.hand_over(EDIT, &edit).await.unwrap(),
        Fate::Back {
            why,
            now: Some(now)
        }
    );
    assert_eq!(
        send(&service.store, &service.osm, TICKET).await.unwrap(),
        Outcome::Sent
    );
    assert!(matches!(service.fate(NEXT).await, Fate::Sent { .. }));
    assert_eq!(
        service
            .fake
            .lock()
            .unwrap()
            .changesets
            .iter()
            .flatten()
            .count(),
        1
    );

    // Gone, and refused.
    let service = Service::new(&[]).await;
    service.hand_over(EDIT, &edit).await.unwrap();
    send(&service.store, &service.osm, TICKET).await.unwrap();
    let back = Fate::Back {
        why: "changed".into(),
        now: None,
    };
    assert_eq!(service.fate(EDIT).await, back);
    service.hand_over(NEXT, &finished(true)).await.unwrap();
    let mut tx = service.store.write().await.unwrap();
    review::refused(&mut tx, TICKET, 9).await.unwrap();
    tx.commit().await.unwrap();
    let back = Fate::Back {
        why: "rejected".into(),
        now: None,
    };
    assert_eq!(service.fate(NEXT).await, back);
}

#[tokio::test]
async fn only_whole_edits_of_ones_own_are_taken_over() {
    let service = Service::new(&[shop(5, "Tea")]).await;
    let refused = async |change: &dyn Fn(&mut Handover), is_new: bool| {
        let mut edit = finished(is_new);
        change(&mut edit);
        let answer = service.hand_over(EDIT, &edit).await;
        assert!(answer.is_err(), "{edit:?}");
    };
    refused(&|edit| edit.payload.location = None, true).await;
    refused(&|edit| edit.payload.changes.clear(), true).await;
    refused(&|edit| edit.seen = None, false).await;
    refused(
        &|edit| edit.payload.changes[0].new = Some("a".repeat(256)),
        false,
    )
    .await;
    refused(
        &|edit| edit.payload.changes[0].key = "opening_hours".into(),
        false,
    )
    .await;
    refused(&|edit| edit.ticket_id = "x".into(), false).await;
    refused(
        &|edit| edit.payload.location = Some(pinhole_api::Location { lat: 1.0, lon: 1.0 }),
        false,
    )
    .await;

    // The walk or the ticket of someone else.
    common::sign_in(&service.store, "anna", 8, "Anna", "hers").await;
    let hers = finished(false);
    let site = Some(service.site.as_str());
    handover::take(&service.store, "anna", EDIT, &hers, site, 5)
        .await
        .unwrap();
    assert!(service.hand_over(NEXT, &hers).await.is_err());
    let mut mine = hers.clone();
    mine.walk_id = WALK.into();
    assert!(service.hand_over(NEXT, &mine).await.is_err());
    assert!(
        handover::fate(&service.store, ME, EDIT, site)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn what_was_on_its_way_before_the_update_ends_for_the_phone() {
    let service = Service::new(&[shop(5, "Tea")]).await;
    let id = service.done(1, "Lira", Same, Some("node/5")).await;
    let export = pinhole::export::of_user(&service.store, ME, Some(&service.site))
        .await
        .unwrap();
    let record = &export.walks[0].tickets[0];
    assert_eq!(
        (record.id.as_str(), record.state),
        (id.as_str(), TicketState::Ready)
    );
    let sending = record.sending.clone().unwrap();
    let waits = service.fate(&sending.id).await;
    assert_eq!(
        waits,
        Fate::Waiting {
            problem: Some("not_connected".into())
        }
    );
    assert_eq!(
        send(&service.store, &service.osm, &id).await.unwrap(),
        Outcome::Sent
    );
    assert!(matches!(service.fate(&sending.id).await, Fate::Sent { .. }));
    let export = pinhole::export::of_user(&service.store, ME, Some(&service.site))
        .await
        .unwrap();
    let record = &export.walks[0].tickets[0];
    assert_eq!(record.state, TicketState::Sent);
    assert_eq!(record.map_url, Some(format!("{}/node/5", service.site)));
}
