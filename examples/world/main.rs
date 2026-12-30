//! Stands in for every service that the backend uses, so that trying things out costs nothing, needs
//! no network, and cannot change the real map: OpenStreetMap, Overpass, the map's tiles and the AI.
//!
//! `scripts/dev up` starts it, together with a backend and the photos next to this file. It keeps
//! everything in memory.
#![allow(clippy::unwrap_used)]

mod openai;
mod phone;

use std::{
    collections::BTreeMap,
    env,
    f64::consts::PI,
    fs,
    io::Cursor,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::{
    Form, Json, Router,
    extract::{DefaultBodyLimit, Path, Query, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{Next, from_fn_with_state},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post, put},
};
use base64::{Engine, prelude::BASE64_STANDARD};
use image::{Rgb, RgbImage, imageops::FilterType};
use openai::OpenAi;
use roxmltree::{Document, Node};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{net::TcpListener, time::sleep};

const FOLDER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/world");
/// In the North Sea. make_photos.py has it as well.
const PLACE: (f64, f64) = (52.5, 3.5);
const METRES_PER_DEGREE: f64 = 111_320.0;
/// The houses, as south, west, north and east in metres from there, with their numbers in Sea Lane.
/// One of them has several, one has none, and Cafe Anchor is in no house at all.
const HOUSES: [([f64; 4], &[&str]); 6] = [
    ([-12.0, -9.0, 12.0, 13.0], &["4"]),
    ([18.0, -9.0, 42.0, 13.0], &["6"]),
    ([48.0, -9.0, 72.0, 13.0], &["9"]),
    ([78.0, -9.0, 102.0, 13.0], &["10", "12", "14"]),
    ([138.0, -9.0, 162.0, 13.0], &[]),
    ([198.0, -9.0, 222.0, 13.0], &["20"]),
];
const DAYS: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];

#[derive(Clone, Deserialize)]
struct Shop {
    photo: String,
    /// In metres. None if the photo does not say where it was taken.
    north: Option<f64>,
    name: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    kind: String,
    phone: Option<String>,
    /// Such as `Mo-Fr 09:00-17:00`.
    #[serde(default)]
    hours: String,
    /// The sign is hard to read.
    #[serde(default)]
    unsure: bool,
    /// The photo cannot be read at all.
    #[serde(default)]
    fails: bool,
    /// Its tags in OpenStreetMap, if it is there.
    map: Option<BTreeMap<String, String>>,
}

/// How the AI is doing. `scripts/dev ai` changes it.
#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mood {
    Well,
    /// Takes 20 seconds for a photo.
    Slow,
    /// Its spend cap is reached.
    Unpaid,
    Down,
}

struct World {
    mood: Mutex<Mood>,
    /// Nobody gets an answer, as in flight mode.
    is_offline: AtomicBool,
    /// With a tiny copy of the photo, to recognise it.
    shops: Vec<(Shop, RgbImage)>,
    /// OpenStreetMap's objects by ID. All of them are nodes.
    nodes: Mutex<BTreeMap<i64, Value>>,
    changesets: Mutex<Vec<Changeset>>,
}

/// All of them belong to the made-up mapper.
struct Changeset {
    created_at: String,
    tags: BTreeMap<String, String>,
    is_open: bool,
    /// What was uploaded.
    contents: String,
}

fn tags(node: Node) -> BTreeMap<String, String> {
    let tags = node.descendants();
    tags.filter_map(|tag| Some((tag.attribute("k")?.into(), tag.attribute("v")?.into())))
        .collect()
}

impl Changeset {
    /// As OpenStreetMap's API shows it.
    fn view(&self, id: usize) -> Value {
        let contents = Document::parse(&self.contents).unwrap();
        let nodes = || {
            contents
                .descendants()
                .filter(|node| node.has_tag_name("node"))
        };
        let all = |key| nodes().filter_map(move |node| node.attribute(key)?.parse::<f64>().ok());
        let least = |key| all(key).reduce(f64::min);
        let most = |key| all(key).reduce(f64::max);
        json!({
            "id": id, "uid": 1, "created_at": self.created_at, "open": self.is_open,
            "changes_count": nodes().count(), "tags": self.tags,
            "min_lat": least("lat"), "min_lon": least("lon"),
            "max_lat": most("lat"), "max_lon": most("lon"),
        })
    }
}

type Shared = Arc<World>;

fn tiny(photo: &[u8]) -> RgbImage {
    let photo = image::load_from_memory(photo).unwrap();
    photo.resize_exact(8, 8, FilterType::Triangle).to_rgb8()
}

fn difference(a: &RgbImage, b: &RgbImage) -> u32 {
    let pairs = a.as_raw().iter().zip(b.as_raw());
    pairs.map(|(a, b)| u32::from(a.abs_diff(*b))).sum()
}

impl World {
    fn new() -> Self {
        let shops: Vec<Shop> =
            serde_json::from_str(&fs::read_to_string(format!("{FOLDER}/shops.json")).unwrap())
                .unwrap();
        let mut nodes = BTreeMap::new();
        for (id, shop) in (1..).zip(&shops) {
            if let Some(tags) = &shop.map {
                let lat = PLACE.0 + shop.north.unwrap_or(0.0) / METRES_PER_DEGREE;
                nodes.insert(
                    id,
                    json!({ "type": "node", "id": id, "version": 1, "lat": lat, "lon": PLACE.1,
                            "tags": tags }),
                );
            }
        }
        let with_photo = |shop: Shop| {
            let photo = fs::read(format!("{FOLDER}/photos/{}.jpg", shop.photo)).unwrap();
            (shop, tiny(&photo))
        };
        Self {
            mood: Mutex::new(Mood::Well),
            is_offline: AtomicBool::new(false),
            shops: shops.into_iter().map(with_photo).collect(),
            nodes: Mutex::new(nodes),
            changesets: Mutex::default(),
        }
    }

    /// Any other photo shows a shop that is not on the map.
    fn on_photo(&self, photo: &[u8]) -> Shop {
        let seen = tiny(photo);
        let known = self
            .shops
            .iter()
            .map(|(s, tiny)| (difference(tiny, &seen), s));
        let (difference, shop) = known.min_by_key(|(difference, _)| *difference).unwrap();
        // Less than 5 of 255 for each colour.
        if difference < 8 * 8 * 3 * 5 {
            return shop.clone();
        }
        let sum: u32 = photo.iter().map(|byte| u32::from(*byte)).sum();
        Shop {
            name: format!("Shop {}", sum % 1000),
            map: None,
            ..self.shops[0].0.clone()
        }
    }
}

/// `Mo-Fr 09:00-17:00` as the model would answer it. Without days, it assumes Monday to Friday.
fn rules(hours: &str) -> Value {
    let (days, times) = hours.split_once(' ').unwrap_or(("Mo-Fr", hours));
    let (first, last) = days.split_once('-').unwrap();
    let (open, close) = times.split_once('-').unwrap();
    let day = |name| DAYS.iter().position(|day| *day == name).unwrap();
    json!([{ "days": DAYS[day(first)..=day(last)], "closed": false,
             "intervals": [{ "open": open, "close": close }] }])
}

/// What a model answers about a photo.
fn on_sign(shop: &Shop) -> String {
    if shop.fails {
        return "This is not JSON.".into();
    }
    let frame = |top, bottom| json!({ "left": 90, "top": top, "right": 910, "bottom": bottom });
    let certainty = if shop.unsure { "unsure" } else { "clear" };
    let phone = shop.phone.as_ref().map(|phone| {
        json!({ "kind": "phone", "value": phone, "quote": phone, "owner": "business",
                "certainty": "clear", "box": frame(525, 600) })
    });
    json!({
        "name": { "value": shop.name, "quote": shop.name, "certainty": "clear",
                  "box": frame(165, 265) },
        "category": shop.category,
        "hours": { "quote": shop.hours, "certainty": certainty, "box": frame(385, 465),
                   "not_representable": null,
                   "days_guessed": !shop.hours.contains(' '), "rules": rules(&shop.hours) },
        "facts": phone.into_iter().collect::<Vec<_>>(),
        "notices": [],
    })
    .to_string()
}

/// Reads a photo.
async fn read(State(world): State<Shared>, Json(body): Json<Value>) -> Response {
    let mood = *world.mood.lock().unwrap();
    if let Some(refusal) = refuses(mood) {
        return refusal;
    }
    // As slow as a fast model, so that the app shows that it is waiting.
    let seconds = if mood == Mood::Slow { 20 } else { 2 };
    sleep(Duration::from_secs(seconds)).await;
    println!("read a photo");
    let url = body.pointer("/messages/1/content/0/image_url/url").unwrap();
    let (_, photo) = url.as_str().unwrap().split_once(',').unwrap();
    let shop = world.on_photo(&BASE64_STANDARD.decode(photo).unwrap());
    let answer = on_sign(&shop);
    Json(
        json!({ "id": "example", "usage": { "prompt_tokens": 5058, "completion_tokens": 1248 },
                "choices": [{ "finish_reason": "stop", "message": { "content": answer } }] }),
    )
    .into_response()
}

fn refuses(mood: Mood) -> Option<Response> {
    let cap = json!({ "success": false, "error": { "message": "Spending limit exceeded" } });
    match mood {
        Mood::Well | Mood::Slow => None,
        Mood::Unpaid => Some((StatusCode::TOO_MANY_REQUESTS, Json(cap)).into_response()),
        Mood::Down => Some(StatusCode::SERVICE_UNAVAILABLE.into_response()),
    }
}

async fn set_mood(State(world): State<Shared>, Path(mood): Path<Mood>) {
    *world.mood.lock().unwrap() = mood;
}

/// Which place a sign belongs to.
struct Decided {
    place: Option<String>,
    relation: &'static str,
    kind: String,
}

impl World {
    /// `state` has the sign, and the places by their IDs, as all models get them.
    fn decide(&self, state: &Value) -> Decided {
        let sign = state["sign"]["name"].as_str().unwrap_or_default();
        // "Bakery Sunrise (not sure)" is the same shop.
        let mut shops = self.shops.iter().map(|(shop, _)| shop);
        let shop = shops.find(|shop| sign.starts_with(&shop.name));
        let listed = shop.and_then(|shop| shop.map.as_ref()?.get("name"));
        let mut places = state["places"].as_object().into_iter().flatten();
        let fits =
            |place: &Value| listed.is_some_and(|name| place.as_str().unwrap().starts_with(name));
        Decided {
            place: places
                .find(|(_, place)| fits(place))
                .map(|(id, _)| id.clone()),
            relation: match listed {
                Some(name) if *name == sign => "same",
                Some(_) => "renamed",
                None => "not_listed",
            },
            kind: shop.map_or("shop=bakery".into(), |shop| shop.kind.clone()),
        }
    }
}

/// The same shops for the models on a ChatGPT plan.
struct Plan(Shared);

impl openai::Models for Plan {
    fn read(&self, jpeg: &[u8]) -> String {
        on_sign(&self.0.on_photo(jpeg))
    }

    fn find(&self, state: &Value) -> Value {
        let found = self.0.decide(state);
        json!({ "kind": found.kind, "place": found.place.as_deref().unwrap_or("none"),
                "relation": found.relation, "sure": 97 })
    }
}

/// Says which place a sign belongs to.
async fn decide(State(world): State<Shared>, Json(body): Json<Value>) -> Response {
    if let Some(refusal) = refuses(*world.mood.lock().unwrap()) {
        return refusal;
    }
    let state = &body["input"]["state"];
    let found = world.decide(state);
    let mut chances = BTreeMap::from([("none", 1.0)]);
    for id in state["places"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(id, _)| id)
    {
        let fits = found.place.as_ref() == Some(id);
        chances.insert(id, if fits { 0.97 } else { 0.0 });
        if fits {
            chances.insert("none", 0.03);
        }
    }
    Json(
        json!({ "result": { "usage": { "input_tokens": 9000 }, "answers": {
        "place": { "probabilities": chances },
        "relation": { "choice": found.relation },
        "kind": { "choice": found.kind },
    } } }),
    )
    .into_response()
}

fn metres_per_degree_east() -> f64 {
    METRES_PER_DEGREE * PLACE.0.to_radians().cos()
}

/// The houses, and the numbers of those that have several, as Overpass shows them.
fn houses() -> Vec<Value> {
    let at = |north: f64, east: f64| {
        json!({ "lat": PLACE.0 + north / METRES_PER_DEGREE,
                "lon": PLACE.1 + east / metres_per_degree_east() })
    };
    let address = |number: &str| json!({ "addr:street": "Sea Lane", "addr:housenumber": number });
    let mut all = Vec::new();
    for (id, ([south, west, north, east], numbers)) in (1..).zip(HOUSES) {
        let mut tags = match numbers {
            [number] => address(number),
            _ => json!({}),
        };
        tags["building"] = json!("yes");
        let corners = [
            at(south, west),
            at(north, west),
            at(north, east),
            at(south, east),
            at(south, west),
        ];
        all.push(json!({ "type": "way", "id": id, "tags": tags, "geometry": corners }));
        if numbers.len() > 1 {
            for (n, number) in (0..).zip(numbers) {
                let share = (f64::from(n) + 0.5) / numbers.len() as f64;
                let mut point = at(south + (north - south) * share, east - 1.0);
                point["type"] = json!("node");
                point["id"] = json!(1000 * id + n);
                point["tags"] = address(number);
                all.push(point);
            }
        }
    }
    all
}

/// Overpass finds everything, wherever it is asked to look.
async fn search(State(world): State<Shared>, query: String) -> Json<Value> {
    let nodes = world.nodes.lock().unwrap();
    let asks_for_houses = query.contains("[building]");
    let houses = asks_for_houses.then(houses).into_iter().flatten();
    let all = nodes.values().cloned().chain(houses);
    Json(json!({ "elements": all.collect::<Vec<_>>() }))
}

/// A plain piece of the map: the houses, and Sea Lane in front of them.
async fn tile(Path((z, x, y)): Path<(u8, u32, String)>) -> Response {
    let y: u32 = y.trim_end_matches(".png").parse().unwrap_or(0);
    let world = f64::from(z).exp2() * 256.0;
    let image = RgbImage::from_fn(256, 256, |right, down| {
        let part = |tile: u32, pixel: u32| (f64::from(tile) * 256.0 + f64::from(pixel)) / world;
        let lon = part(x, right) * 360.0 - 180.0;
        let lat = (PI * (1.0 - 2.0 * part(y, down))).sinh().atan();
        let north = (lat.to_degrees() - PLACE.0) * METRES_PER_DEGREE;
        let east = (lon - PLACE.1) * metres_per_degree_east();
        let is_in = |[south, west, top, right]: [f64; 4]| {
            (south..top).contains(&north) && (west..right).contains(&east)
        };
        Rgb(if HOUSES.iter().any(|(house, _)| is_in(*house)) {
            [217, 208, 201]
        } else if (17.0..27.0).contains(&east) {
            [255; 3]
        } else {
            [242, 239, 233]
        })
    });
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let headers = [
        (header::CONTENT_TYPE, "image/png"),
        (header::CACHE_CONTROL, "max-age=86400"),
    ];
    (headers, png.into_inner()).into_response()
}

async fn object(State(world): State<Shared>, Path((_, id)): Path<(String, String)>) -> Response {
    let id = id.trim_end_matches(".json").parse().unwrap_or(0);
    match world.nodes.lock().unwrap().get(&id) {
        Some(node) => Json(json!({ "elements": [node] })).into_response(),
        None => StatusCode::GONE.into_response(),
    }
}

async fn create(State(world): State<Shared>, body: String) -> String {
    let mut changesets = world.changesets.lock().unwrap();
    changesets.push(Changeset {
        created_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        tags: tags(Document::parse(&body).unwrap().root()),
        is_open: true,
        contents: r#"<osmChange version="0.6"/>"#.into(),
    });
    changesets.len().to_string()
}

async fn close(State(world): State<Shared>, Path(id): Path<usize>) {
    if let Some(changeset) = world.changesets.lock().unwrap().get_mut(id.wrapping_sub(1)) {
        changeset.is_open = false;
    }
}

#[derive(Deserialize)]
struct Filter {
    open: Option<bool>,
    /// West, south, east and north.
    bbox: Option<String>,
}

/// Newest first.
async fn list(State(world): State<Shared>, Query(filter): Query<Filter>) -> Json<Value> {
    let area = filter.bbox.map(|area| {
        let sides = area.split(',').map(|side| side.parse::<f64>().unwrap());
        sides.collect::<Vec<_>>()
    });
    let is_there = |shown: &Value| {
        area.as_ref().is_none_or(|area| {
            // One without changes is nowhere.
            let side = |key: &str| shown[key].as_f64().unwrap_or(f64::NAN);
            side("min_lon") < area[2]
                && side("max_lon") > area[0]
                && side("min_lat") < area[3]
                && side("max_lat") > area[1]
        })
    };
    let changesets = world.changesets.lock().unwrap();
    let found = changesets
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, changeset)| filter.open.is_none_or(|open| changeset.is_open == open))
        .map(|(n, changeset)| changeset.view(n + 1))
        .filter(is_there);
    Json(json!({ "changesets": found.collect::<Vec<_>>() }))
}

async fn show(State(world): State<Shared>, Path(id): Path<String>) -> Response {
    let id: usize = id.trim_end_matches(".json").parse().unwrap_or(0);
    match world.changesets.lock().unwrap().get(id.wrapping_sub(1)) {
        Some(changeset) => Json(json!({ "changeset": changeset.view(id) })).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn upload(State(world): State<Shared>, Path(id): Path<usize>, body: String) -> Response {
    sleep(Duration::from_millis(500)).await;
    let document = Document::parse(&body).unwrap();
    let mut changesets = world.changesets.lock().unwrap();
    let Some(changeset) = changesets.get_mut(id.wrapping_sub(1)).filter(|c| c.is_open) else {
        return (StatusCode::CONFLICT, "The changeset was closed").into_response();
    };
    let mut nodes = world.nodes.lock().unwrap();
    let mut results = String::new();
    // The download shows the numbers and versions from after the upload.
    let mut contents = body.clone();
    for block in document
        .root_element()
        .children()
        .filter(|c| c.is_element())
    {
        for node in block.children().filter(|c| c.is_element()) {
            let number = |key| node.attribute(key)?.parse::<i64>().ok();
            let old = number("id").unwrap();
            let version = nodes
                .get(&old)
                .map_or(0, |known| known["version"].as_i64().unwrap());
            if old > 0 && number("version") != Some(version) {
                return (StatusCode::CONFLICT, "Version mismatch").into_response();
            }
            if block.has_tag_name("delete") {
                nodes.remove(&old);
                println!("deleted node {old}");
                results += &format!(r#"<node old_id="{old}"/>"#);
                continue;
            }
            let new = if old > 0 {
                old
            } else {
                nodes.keys().max().unwrap() + 1
            };
            let tags = tags(node);
            contents = contents.replace(
                &format!(r#"id="{old}" version="{version}""#),
                &format!(r#"id="{new}" version="{}""#, version + 1),
            );
            println!("node {new}, version {}: {tags:?}", version + 1);
            let position = |key| {
                node.attribute(key)
                    .and_then(|text| text.parse::<f64>().ok())
            };
            nodes.insert(
                new,
                json!({ "type": "node", "id": new, "version": version + 1,
                        "lat": position("lat"), "lon": position("lon"), "tags": tags }),
            );
            results += &format!(
                r#"<node old_id="{old}" new_id="{new}" new_version="{}"/>"#,
                version + 1
            );
        }
    }
    changeset.contents = contents;
    format!(r#"<diffResult version="0.6">{results}</diffResult>"#).into_response()
}

async fn download(State(world): State<Shared>, Path(id): Path<usize>) -> Response {
    let changesets = world.changesets.lock().unwrap();
    match changesets.get(id.wrapping_sub(1)) {
        Some(changeset) => changeset.contents.clone().into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

#[derive(Deserialize)]
struct Authorize {
    redirect_uri: String,
    state: String,
}

/// Asks for permission. Like OpenStreetMap, it goes straight back for those who gave it before.
async fn authorize(Query(ask): Query<Authorize>, headers: HeaderMap) -> Response {
    let back = format!("{}?code=example&state={}", ask.redirect_uri, ask.state);
    if headers.contains_key(header::COOKIE) {
        return Redirect::to(&back).into_response();
    }
    let page = format!(
        "<!doctype html><meta name=viewport content='width=device-width'><title>Stand-in</title>\
         <h1>Not OpenStreetMap</h1><p>Allow Pinhole to edit as Developer?</p>\
         <form method=post action='/oauth2/allow'><input type=hidden name=back value='{back}'>\
         <button style='font-size:2rem'>Authorize</button></form>"
    );
    Html(page).into_response()
}

#[derive(Deserialize)]
struct Allow {
    back: String,
}

async fn allow(Form(allow): Form<Allow>) -> Response {
    let cookie = [(header::SET_COOKIE, "allowed=yes; Path=/oauth2")];
    (cookie, Redirect::to(&allow.back)).into_response()
}

async fn set_offline(State(world): State<Shared>, Path(is): Path<bool>) {
    world.is_offline.store(is, Ordering::Relaxed);
}

async fn pass(State(world): State<Shared>, request: Request, next: Next) -> Response {
    if world.is_offline.load(Ordering::Relaxed) && !request.uri().path().starts_with("/offline") {
        // Ends the connection without an answer.
        std::panic::resume_unwind(Box::new(()));
    }
    next.run(request).await
}

#[tokio::main]
async fn main() {
    let arguments: Vec<_> = env::args().skip(1).collect();
    if let [command, outbox] = &arguments[..]
        && command == "photos"
    {
        return phone::fill(outbox.as_ref());
    }
    let port: u16 = env::args()
        .nth(1)
        .and_then(|port| port.parse().ok())
        .expect("a port");
    let world = Arc::new(World::new());
    let openai = OpenAi::new(Plan(Arc::clone(&world)));
    openai.lock().slowness = Duration::from_secs(2);
    let plan = Arc::clone(&openai);
    let routes = Router::new()
        .nest("/openai", openai::routes(&openai))
        .route(
            "/chatgpt/{mood}",
            post(async move |Path(mood): Path<openai::Mood>| plan.lock().mood = mood),
        )
        .route("/ai/v1/chat/completions", post(read))
        .route("/ai/run", post(decide))
        .route("/mood/{mood}", post(set_mood))
        .route("/offline/{is}", post(set_offline))
        .route("/overpass", post(search))
        .route("/tiles/{z}/{x}/{y}", get(tile))
        .route("/oauth2/authorize", get(authorize))
        .route("/oauth2/allow", post(allow))
        .route(
            "/oauth2/token",
            post(async || Json(json!({ "access_token": "fake" }))),
        )
        .route("/oauth2/revoke", post(async || ()))
        .route(
            "/api/0.6/user/details.json",
            get(async || Json(json!({ "user": { "id": 1, "display_name": "Developer" } }))),
        )
        .route("/api/0.6/changeset/create", put(create))
        .route("/api/0.6/changeset/{id}/upload", post(upload))
        .route("/api/0.6/changeset/{id}/close", put(close))
        .route("/api/0.6/changeset/{id}/download", get(download))
        .route("/api/0.6/changeset/{id}", get(show))
        .route("/api/0.6/changesets.json", get(list))
        .route("/api/0.6/{kind}/{id}", get(object))
        .layer(DefaultBodyLimit::disable())
        .layer(from_fn_with_state(Arc::clone(&world), pass))
        .with_state(world);
    let listener = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
    axum::serve(listener, routes).await.unwrap();
}
