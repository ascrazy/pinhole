//! Stands in for OpenStreetMap: signing in, reading, and editing. It behaves like the real one where that matters for
//! publishing exactly once, and it can end the connection at any point. The phone's tests use it as well.
#![allow(dead_code, clippy::unwrap_used)] // Neither of them needs all of it.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, MutexGuard},
};

use axum::{
    Form, Json, Router,
    body::{Body, to_bytes},
    extract::{Path, Query, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{Next, from_fn_with_state},
    response::{Html, IntoResponse, Response},
    routing::{get, post, put},
};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use roxmltree::{Document, Node};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::signer::Signer;

/// Where people come back to.
const BACK: &str = "me.ascrazy.pinhole://openstreetmap";
/// For editing, and for only saying who someone is.
const SCOPES: [&str; 2] = ["openid read_prefs write_api", "openid read_prefs"];

/// The number of the first changeset. Tests with older data have smaller ones.
const FIRST: usize = 5001;

/// What `scripts/dev osm` can do. Those about an upload only count for the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mood {
    Well,
    /// The next upload never arrives, and nobody gets an answer any more until "well".
    UploadLost,
    /// The next upload arrives, and nobody gets an answer any more until "well".
    AnswerLost,
    /// Someone else gives every place another name right before the next upload.
    Overtaken,
    /// The account may not edit.
    Blocked,
    /// The mapper took the permission back.
    Withdrawn,
    Down,
}

/// When the connection ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cut {
    /// Before the request arrives.
    Before,
    /// After it was carried out, so that only the answer is missing.
    After,
    /// The request is still on its way. [`OpenStreetMap::arrive_late`] carries it out.
    Held,
}

pub(crate) struct Changeset {
    pub(crate) uid: i64,
    pub(crate) created_at: String,
    pub(crate) tags: BTreeMap<String, String>,
    pub(crate) is_open: bool,
    /// As it was sent.
    pub(crate) document: String,
    /// What was uploaded, all together, with the numbers and versions from afterwards.
    pub(crate) uploads: Vec<String>,
    /// The same as it was sent.
    pub(crate) bodies: Vec<String>,
}

struct Grant {
    challenge: String,
    nonce: String,
    who: (i64, String),
    scope: String,
}

pub(crate) struct Inner {
    /// By names such as `node/5`, as the API shows them.
    pub(crate) objects: BTreeMap<String, Value>,
    /// All versions there have ever been, by names such as `node/5v2`.
    versions: BTreeMap<String, Value>,
    pub(crate) changesets: Vec<Changeset>,
    /// Who is signed in in the browser.
    pub(crate) who: (i64, String),
    codes: HashMap<String, Grant>,
    /// Those that are valid. Everyone has one at most, on however many phones.
    pub(crate) tokens: HashMap<String, i64>,
    pub(crate) revoked: usize,
    /// Those that only say who someone is. They cannot edit.
    pub(crate) notes: HashMap<String, i64>,
    /// All requests of the editing API since the last [`OpenStreetMap::cut_at`], such as `PUT changeset/create`.
    pub(crate) requests: Vec<String>,
    /// The connection ends at the request with this number, and there is none afterwards.
    cut: Option<(usize, Cut)>,
    is_cut_off: bool,
    held: Option<(usize, String)>,
    /// Downloads do not show the newest changes yet, because they come from a copy of the database.
    pub(crate) is_behind: bool,
    pub(crate) is_blocked: bool,
    /// What it answers to every request, instead.
    pub(crate) status: Option<u16>,
    /// What it answers to every upload.
    pub(crate) upload_status: Option<u16>,
    /// The next one is applied after someone else was faster.
    is_overtaken: bool,
    mood: Mood,
    made: i64,
    /// How often someone has allowed something.
    granted: usize,
}

pub(crate) struct OpenStreetMap {
    inner: Mutex<Inner>,
    signer: Signer,
    /// Its own address, which is in the notes that it signs.
    pub(crate) site: String,
}

type Shared = Arc<OpenStreetMap>;

fn tags_of(node: Node) -> BTreeMap<String, String> {
    let tags = node.descendants();
    tags.filter_map(|tag| Some((tag.attribute("k")?.into(), tag.attribute("v")?.into())))
        .collect()
}

fn elements<'a>(node: Node<'a, 'a>) -> impl Iterator<Item = Node<'a, 'a>> {
    node.children().filter(Node::is_element)
}

fn now() -> i64 {
    chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now()).timestamp()
}

impl Changeset {
    fn view(&self, id: usize) -> Value {
        let documents: Vec<_> = self.uploads.iter().collect();
        let documents: Vec<_> = documents
            .iter()
            .map(|text| Document::parse(text).unwrap())
            .collect();
        let changed = || {
            let blocks = documents
                .iter()
                .flat_map(|document| elements(document.root_element()));
            blocks.flat_map(elements)
        };
        let all = |key| changed().filter_map(move |node| node.attribute(key)?.parse::<f64>().ok());
        let least = |key| all(key).reduce(f64::min);
        let most = |key| all(key).reduce(f64::max);
        json!({
            "id": id, "uid": self.uid, "created_at": self.created_at, "open": self.is_open,
            "changes_count": changed().count(), "tags": self.tags,
            "min_lat": least("lat"), "min_lon": least("lon"),
            "max_lat": most("lat"), "max_lon": most("lon"),
        })
    }
}

impl Inner {
    fn new(who: (i64, String)) -> Self {
        Self {
            objects: BTreeMap::new(),
            versions: BTreeMap::new(),
            changesets: Vec::new(),
            who,
            codes: HashMap::new(),
            // For development, without signing in.
            tokens: HashMap::from([("fake".to_owned(), 1)]),
            revoked: 0,
            notes: HashMap::new(),
            requests: Vec::new(),
            cut: None,
            is_cut_off: false,
            held: None,
            is_behind: false,
            is_blocked: false,
            status: None,
            upload_status: None,
            is_overtaken: false,
            mood: Mood::Well,
            made: 1000,
            granted: 0,
        }
    }

    pub(crate) fn put(&mut self, object: Value) {
        let name = format!("{}/{}", object["type"].as_str().unwrap(), object["id"]);
        let version = format!("{name}v{}", object["version"]);
        self.versions.insert(version, object.clone());
        self.objects.insert(name, object);
    }

    /// Someone else changes an object.
    pub(crate) fn change(&mut self, name: &str, change: impl FnOnce(&mut Value)) {
        let mut object = self.objects[name].clone();
        object["version"] = json!(object["version"].as_i64().unwrap() + 1);
        change(&mut object);
        self.put(object);
    }

    /// How many uploads have arrived.
    pub(crate) fn uploads(&self) -> usize {
        self.changesets.iter().map(|one| one.uploads.len()).sum()
    }

    fn may_edit(&self, headers: &HeaderMap) -> Result<i64, Response> {
        let bearer = headers.get(header::AUTHORIZATION);
        let token = bearer.and_then(|it| it.to_str().ok()?.strip_prefix("Bearer "));
        let Some(uid) = token.and_then(|token| self.tokens.get(token)) else {
            return Err((StatusCode::UNAUTHORIZED, "Couldn't authenticate you").into_response());
        };
        if self.is_blocked {
            let words = "Your access to the API has been blocked.";
            return Err((StatusCode::FORBIDDEN, words).into_response());
        }
        Ok(*uid)
    }

    fn own(&mut self, headers: &HeaderMap, id: usize) -> Result<&mut Changeset, Response> {
        let uid = self.may_edit(headers)?;
        let changeset = self.changesets.get_mut(id.wrapping_sub(FIRST));
        let changeset = changeset.ok_or_else(|| StatusCode::NOT_FOUND.into_response())?;
        if changeset.uid != uid {
            let words = "The user doesn't own that changeset";
            return Err((StatusCode::CONFLICT, words).into_response());
        }
        if !changeset.is_open {
            let words = format!("The changeset {id} was closed at 2026-12-30 12:00:00 UTC");
            return Err((StatusCode::CONFLICT, words).into_response());
        }
        Ok(changeset)
    }

    /// Applies an upload completely, or not at all.
    fn upload(&mut self, id: usize, body: &str) -> Result<String, Response> {
        let document = Document::parse(body).unwrap();
        let mut objects = self.objects.clone();
        let mut new = Vec::new();
        let mut results = String::new();
        // The download shows the numbers and versions from after the upload.
        let mut contents = body.to_owned();
        let mut made = self.made;
        for block in elements(document.root_element()) {
            for node in elements(block) {
                let number = |key| node.attribute(key)?.parse::<i64>().ok();
                assert_eq!(number("changeset"), i64::try_from(id).ok());
                let (kind, old) = (node.tag_name().name(), number("id").unwrap());
                let name = format!("{kind}/{old}");
                let known = objects.get(&name);
                let version = known.map_or(0, |known| known["version"].as_i64().unwrap());
                if old > 0 && known.is_none() {
                    return Err((StatusCode::GONE, "It was deleted").into_response());
                }
                if old > 0 && number("version") != Some(version) {
                    let words = format!("Version mismatch: server had: {version} of {name}");
                    return Err((StatusCode::CONFLICT, words).into_response());
                }
                if block.has_tag_name("delete") {
                    if known.is_some_and(|known| known["used"] == true) {
                        let words = "Precondition failed: it is still used by ways 7.";
                        return Err((StatusCode::PRECONDITION_FAILED, words).into_response());
                    }
                    objects.remove(&name);
                    results += &format!(r#"<{kind} old_id="{old}"/>"#);
                    println!("deleted {name}");
                    continue;
                }
                let id = if old > 0 {
                    old
                } else {
                    made += 1;
                    made
                };
                let tags = tags_of(node);
                println!("{kind}/{id}, version {}: {tags:?}", version + 1);
                let mut object =
                    json!({ "type": kind, "id": id, "version": version + 1, "tags": tags });
                for key in ["lat", "lon"] {
                    if let Some(value) = node.attribute(key) {
                        object[key] = json!(value.parse::<f64>().unwrap());
                    }
                }
                let refs = elements(node).filter(|child| child.has_tag_name("nd"));
                let refs: Vec<_> = refs.filter_map(|nd| number_of(nd, "ref")).collect();
                if !refs.is_empty() {
                    object["nodes"] = json!(refs);
                }
                let members = elements(node).filter(|child| child.has_tag_name("member"));
                let members: Vec<_> = members
                    .map(|member| {
                        json!({ "type": member.attribute("type"), "ref": number_of(member, "ref"),
                                "role": member.attribute("role") })
                    })
                    .collect();
                if !members.is_empty() {
                    object["members"] = json!(members);
                }
                contents = contents.replace(
                    &format!(r#"id="{old}" version="{version}""#),
                    &format!(r#"id="{id}" version="{}""#, version + 1),
                );
                objects.insert(format!("{kind}/{id}"), object.clone());
                new.push(object);
                results += &format!(
                    r#"<{kind} old_id="{old}" new_id="{id}" new_version="{}"/>"#,
                    version + 1
                );
            }
        }
        self.objects = objects;
        self.made = made;
        for object in new {
            self.put(object);
        }
        let changeset = &mut self.changesets[id - FIRST];
        changeset.uploads.push(contents);
        changeset.bodies.push(body.to_owned());
        Ok(format!(
            r#"<diffResult version="0.6">{results}</diffResult>"#
        ))
    }
}

fn number_of(node: Node, key: &str) -> Option<i64> {
    node.attribute(key)?.parse().ok()
}

impl OpenStreetMap {
    /// `site` is its own address. New objects get numbers after 1000.
    pub(crate) fn new(site: &str, who: (i64, &str)) -> Shared {
        Arc::new(Self {
            inner: Mutex::new(Inner::new((who.0, who.1.to_owned()))),
            signer: Signer::new(),
            site: site.to_owned(),
        })
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Starts over with only these objects on the map, and nobody signed in anywhere but the developer.
    pub(crate) fn reset(&self, objects: &[Value]) {
        let mut inner = self.lock();
        let who = inner.who.clone();
        *inner = Inner::new(who);
        objects.iter().for_each(|object| inner.put(object.clone()));
    }

    /// Ends the connection at the request with this number from now on, beginning with 0. Afterwards, there is none
    /// until [`Self::mend`].
    pub(crate) fn cut_at(&self, request: usize, how: Cut) {
        let mut inner = self.lock();
        inner.requests.clear();
        inner.cut = Some((request, how));
    }

    pub(crate) fn is_cut_off(&self) -> bool {
        self.lock().is_cut_off
    }

    pub(crate) fn mend(&self) {
        let mut inner = self.lock();
        inner.cut = None;
        inner.is_cut_off = false;
    }

    /// An upload arrives that was on its way for long. Returns what it would have been answered, if there was one.
    pub(crate) fn arrive_late(&self) -> Option<StatusCode> {
        let mut inner = self.lock();
        let (id, body) = inner.held.take()?;
        if !inner.changesets[id - FIRST].is_open {
            return Some(StatusCode::CONFLICT);
        }
        Some(match inner.upload(id, &body) {
            Ok(_) => StatusCode::OK,
            Err(refusal) => refusal.status(),
        })
    }

    pub(crate) fn set_mood(&self, mood: Mood) {
        let mut inner = self.lock();
        inner.is_blocked = mood == Mood::Blocked;
        inner.is_overtaken = mood == Mood::Overtaken;
        inner.status = (mood == Mood::Down).then_some(503);
        inner.is_cut_off = false;
        if mood == Mood::Withdrawn {
            inner.tokens.clear();
        }
        inner.mood = mood;
    }

    /// What the browser does when the mapper allows it on that page: the address that opens the app.
    pub(crate) fn allow(&self, page: &str) -> String {
        let query = page.split_once('?').unwrap().1;
        let query: HashMap<_, _> = query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .collect();
        let get = |key: &str| query[key].replace("%3A", ":").replace("%2F", "/");
        assert!(page.starts_with(&format!("{}/oauth2/authorize?", self.site)));
        assert_eq!(
            (get("redirect_uri"), get("response_type")),
            (BACK.into(), "code".into())
        );
        let scope = get("scope").replace("%20", " ");
        assert!(SCOPES.contains(&scope.as_str()) && get("code_challenge_method") == "S256");
        let mut inner = self.lock();
        let code = format!("code-{}", inner.granted);
        let grant = Grant {
            challenge: get("code_challenge"),
            nonce: get("nonce"),
            who: inner.who.clone(),
            scope,
        };
        inner.granted += 1;
        inner.codes.insert(code.clone(), grant);
        format!("{BACK}?code={code}&state={}", get("state"))
    }

    pub(crate) fn deny(page: &str) -> String {
        let state = page.split_once("state=").unwrap().1;
        let state = state.split('&').next().unwrap();
        format!("{BACK}?error=access_denied&error_description=No&state={state}")
    }

    fn tokens(&self, form: &HashMap<String, String>) -> Option<Value> {
        let mut inner = self.lock();
        // A code works once.
        let grant = inner.codes.remove(form.get("code")?)?;
        let challenge = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(form.get("code_verifier")?));
        if challenge != grant.challenge || form.get("redirect_uri")? != BACK {
            return None;
        }
        let (id, name) = grant.who;
        let can_edit = grant.scope == SCOPES[0];
        let known = inner
            .tokens
            .iter()
            .find(|(token, owner)| **owner == id && *token != "fake");
        let known = known.map(|(token, _)| token.clone());
        let token = if can_edit {
            let token = known.unwrap_or_else(|| format!("token-{id}-{}", inner.revoked));
            inner.tokens.insert(token.clone(), id);
            token
        } else {
            let token = format!("note-{id}-{}", inner.granted);
            inner.notes.insert(token.clone(), id);
            token
        };
        let note = json!({
            "iss": self.site, "sub": id.to_string(), "aud": form.get("client_id")?, "iat": now(),
            "exp": now() + 120, "nonce": grant.nonce, "preferred_username": name,
        });
        Some(
            json!({ "access_token": token, "token_type": "Bearer", "scope": grant.scope,
                     "id_token": self.signer.sign(&note) }),
        )
    }
}

/// Ends the connection without an answer.
fn hang_up() -> ! {
    std::panic::resume_unwind(Box::new(()))
}

/// Everything may be cut off.
async fn between(State(osm): State<Shared>, request: Request, next: Next) -> Response {
    let path = request.uri().path().to_owned();
    let is_api = path.contains("/api/0.6/");
    let is_upload = path.ends_with("/upload");
    if osm.is_cut_off() {
        hang_up();
    }
    let cut = {
        let mut inner = osm.lock();
        if let Some(status) = inner.status {
            return StatusCode::from_u16(status).unwrap().into_response();
        }
        let mut cut = None;
        if is_api {
            let n = inner.requests.len();
            let name = path.split_once("/api/0.6/").unwrap().1;
            inner.requests.push(format!("{} {name}", request.method()));
            cut = inner.cut.filter(|(at, _)| *at == n).map(|(_, how)| how);
        }
        if is_upload {
            cut = match inner.mood {
                Mood::UploadLost => Some(Cut::Before),
                Mood::AnswerLost => Some(Cut::After),
                _ => cut,
            };
            inner.mood = Mood::Well;
        }
        inner.is_cut_off |= cut.is_some();
        cut
    };
    let (parts, body) = request.into_parts();
    let body = to_bytes(body, usize::MAX).await.unwrap();
    if cut == Some(Cut::Held) && is_upload {
        let id = path.rsplit('/').nth(1).unwrap().parse().unwrap();
        osm.lock().held = Some((id, String::from_utf8(body.to_vec()).unwrap()));
    }
    if matches!(cut, Some(Cut::Before | Cut::Held)) {
        hang_up();
    }
    let answer = next.run(Request::from_parts(parts, Body::from(body))).await;
    if cut == Some(Cut::After) {
        hang_up();
    }
    answer
}

async fn object(State(osm): State<Shared>, Path((kind, id)): Path<(String, String)>) -> Response {
    let name = format!("{kind}/{}", id.trim_end_matches(".json"));
    match osm.lock().objects.get(&name) {
        Some(object) => Json(json!({ "elements": [object] })).into_response(),
        None => StatusCode::GONE.into_response(),
    }
}

async fn versions(
    State(osm): State<Shared>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let (kinds, names) = query.iter().next().unwrap();
    let kind = kinds.trim_end_matches('s');
    let inner = osm.lock();
    let names = names.split(',');
    let found: Option<Vec<_>> = names
        .map(|name| inner.versions.get(&format!("{kind}/{name}")))
        .collect();
    match found {
        Some(found) => Json(json!({ "elements": found })).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn create(State(osm): State<Shared>, headers: HeaderMap, body: String) -> Response {
    let mut inner = osm.lock();
    let uid = match inner.may_edit(&headers) {
        Ok(uid) => uid,
        Err(refusal) => return refusal,
    };
    let time = chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now());
    inner.changesets.push(Changeset {
        uid,
        created_at: time.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        tags: tags_of(Document::parse(&body).unwrap().root()),
        is_open: true,
        document: body,
        uploads: Vec::new(),
        bodies: Vec::new(),
    });
    (FIRST + inner.changesets.len() - 1)
        .to_string()
        .into_response()
}

async fn upload(
    State(osm): State<Shared>,
    Path(id): Path<usize>,
    headers: HeaderMap,
    body: String,
) -> Response {
    let mut inner = osm.lock();
    if let Err(refusal) = inner.own(&headers, id) {
        return refusal;
    }
    if let Some(status) = inner.upload_status {
        // Too many changes: it says for how long that lasts.
        let wait = (status == 429).then_some([(header::RETRY_AFTER, "3")]);
        return (StatusCode::from_u16(status).unwrap(), wait, "No").into_response();
    }
    if std::mem::take(&mut inner.is_overtaken) {
        let names: Vec<_> = inner.objects.keys().cloned().collect();
        for name in names {
            inner.change(&name, |object| {
                object["tags"]["name"] = json!("Another name");
            });
        }
    }
    let applied = inner.upload(id, &body);
    applied.map_or_else(|refusal| refusal, IntoResponse::into_response)
}

async fn close(State(osm): State<Shared>, Path(id): Path<usize>, headers: HeaderMap) -> Response {
    match osm.lock().own(&headers, id) {
        Ok(changeset) => {
            changeset.is_open = false;
            StatusCode::OK.into_response()
        }
        Err(refusal) => refusal,
    }
}

#[derive(Deserialize)]
struct Filter {
    user: i64,
    open: Option<bool>,
    limit: Option<usize>,
    /// West, south, east and north.
    bbox: Option<String>,
}

/// Newest first.
async fn list(State(osm): State<Shared>, Query(filter): Query<Filter>) -> Json<Value> {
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
    let inner = osm.lock();
    let all = inner.changesets.iter().enumerate().rev();
    let found = all
        .filter(|(_, one)| one.uid == filter.user)
        .filter(|(_, one)| filter.open.is_none_or(|open| one.is_open == open))
        .map(|(n, one)| one.view(FIRST + n))
        .filter(is_there)
        .take(filter.limit.unwrap_or(100));
    Json(json!({ "changesets": found.collect::<Vec<_>>() }))
}

async fn show(State(osm): State<Shared>, Path(id): Path<String>) -> Response {
    let id: usize = id.trim_end_matches(".json").parse().unwrap_or(0);
    match osm.lock().changesets.get(id.wrapping_sub(FIRST)) {
        Some(changeset) => Json(json!({ "changeset": changeset.view(id) })).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn download(State(osm): State<Shared>, Path(id): Path<usize>) -> Response {
    let inner = osm.lock();
    let Some(changeset) = inner.changesets.get(id.wrapping_sub(FIRST)) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let contents = changeset.uploads.first().filter(|_| !inner.is_behind);
    let empty = || r#"<osmChange version="0.6"/>"#.to_owned();
    contents.cloned().unwrap_or_else(empty).into_response()
}

async fn details(State(osm): State<Shared>, headers: HeaderMap) -> Response {
    let inner = osm.lock();
    let bearer = headers.get(header::AUTHORIZATION);
    let token = bearer.and_then(|it| it.to_str().ok()?.strip_prefix("Bearer "));
    let only_says_who = token.and_then(|token| inner.notes.get(token).copied());
    let id = match only_says_who.map_or_else(|| inner.may_edit(&headers), Ok) {
        Ok(id) => id,
        Err(refusal) if !inner.is_blocked => return refusal,
        // A blocked account can still say who it is.
        Err(_) => inner.who.0,
    };
    let name = if id == inner.who.0 {
        inner.who.1.as_str()
    } else {
        "Developer"
    };
    Json(json!({ "user": { "id": id, "display_name": name } })).into_response()
}

/// Asks for permission. OpenStreetMap does so every time, because the app cannot keep a secret.
async fn authorize(State(osm): State<Shared>, request: axum::http::Uri) -> Response {
    let query = request.query().unwrap_or_default();
    let page = format!("{}/oauth2/authorize?{query}", osm.site);
    let name = osm.lock().who.1.clone();
    let (back, no) = (osm.allow(&page), OpenStreetMap::deny(&page));
    // For pictures of the app without a phone, there is nobody who taps.
    if query.contains("&allow=yes") {
        return (StatusCode::SEE_OTHER, [(header::LOCATION, back)]).into_response();
    }
    // Like the real one, with a form and a redirect. Browsers treat that in another way than a link.
    let form = |back: &str, words: &str| {
        format!(
            "<form method=post><input type=hidden name=back value='{back}'>\
             <button style='font-size:2rem;margin:1rem 0'>{words}</button></form>"
        )
    };
    let (yes, no) = (form(&back, "Authorize"), form(&no, "Deny"));
    let what = match page.contains("write_api") {
        true => "edit",
        false => "know you",
    };
    let page = format!(
        "<!doctype html><meta name=viewport content='width=device-width'><title>Stand-in</title>\
         <h1>Not OpenStreetMap</h1><p>Allow Pinhole to {what} as {name}?</p>{yes}{no}"
    );
    Html(page).into_response()
}

async fn answered(Form(form): Form<HashMap<String, String>>) -> Response {
    let back = form["back"].clone();
    (StatusCode::FOUND, [(header::LOCATION, back)]).into_response()
}

async fn token(State(osm): State<Shared>, Form(form): Form<HashMap<String, String>>) -> Response {
    match osm.tokens(&form) {
        Some(tokens) => Json(tokens).into_response(),
        None => (StatusCode::BAD_REQUEST, r#"{"error":"invalid_grant"}"#).into_response(),
    }
}

async fn revoke(State(osm): State<Shared>, Form(form): Form<HashMap<String, String>>) {
    let mut inner = osm.lock();
    inner.notes.remove(&form["token"]);
    if inner.tokens.remove(&form["token"]).is_some() {
        inner.revoked += 1;
    }
}

async fn keys(State(osm): State<Shared>) -> Json<Value> {
    Json(osm.signer.keys())
}

pub(crate) fn routes<S: Clone + Send + Sync + 'static>(osm: &Shared) -> Router<S> {
    Router::new()
        .route("/oauth2/authorize", get(authorize).post(answered))
        .route("/oauth2/token", post(token))
        .route("/oauth2/revoke", post(revoke))
        .route("/oauth2/discovery/keys", get(keys))
        .route("/api/0.6/user/details.json", get(details))
        .route("/api/0.6/changeset/create", put(create))
        .route("/api/0.6/changeset/{id}/upload", post(upload))
        .route("/api/0.6/changeset/{id}/close", put(close))
        .route("/api/0.6/changeset/{id}/download", get(download))
        .route("/api/0.6/changeset/{id}", get(show))
        .route("/api/0.6/changesets.json", get(list))
        .route("/api/0.6/nodes.json", get(versions))
        .route("/api/0.6/ways.json", get(versions))
        .route("/api/0.6/relations.json", get(versions))
        .route("/api/0.6/{kind}/{id}", get(object))
        .layer(from_fn_with_state(Arc::clone(osm), between))
        .with_state(Arc::clone(osm))
}
