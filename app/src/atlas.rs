//! The map: what is around a photo, from Overpass, and the pieces behind the pins, from a tile server. The
//! phone asks both itself, in the way that their usage policies want. See docs/openstreetmap.md.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

use pinhole_core::{
    data::Bounds,
    places::{Point, RADIUS, overpass},
    tiles::Notes,
};
use pinhole_protocol::Servers;
use serde::{Deserialize, Serialize};
use ureq::{Agent, Body, http::Response};

use crate::{
    cache,
    card_map::Quiet,
    map::{Piece, TileId},
    server::{self, IS_REAL, Server},
    tile_queue::TileQueue,
    worker::{News, Tell},
};

/// How long the addresses count before the phone asks for them again, and how long it waits after it got no
/// answer.
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const TRY_AGAIN: Duration = Duration::from_secs(60 * 60);
/// The most that an answer from Overpass can have. A street of 600 metres in Amsterdam has 4.6 MB.
const LARGEST: u64 = 64 * 1024 * 1024;
/// Enough for about 5,000 tiles.
const ROOM: u64 = 100_000_000;
/// How many tiles are stored before looking whether there is still room.
const SWEEP: u32 = 200;
/// How long to leave the tile server alone that has a problem, or that wants fewer requests.
const FIRST_REST: Duration = Duration::from_secs(2);
const REFUSED_REST: Duration = Duration::from_secs(60);
const LONGEST_REST: Duration = Duration::from_secs(60 * 60);

/// Why a server of the map gave nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    NoConnection(String),
    /// It has a problem, or wants to be left alone, perhaps for this long.
    Refused(u16, Option<Duration>, String),
}

fn agent(timeout: Duration) -> Agent {
    // Whoever runs these servers wants to know which app it is, and where to find whoever makes it.
    let version = server::VERSION.unwrap_or("dev");
    let user_agent = format!("Pinhole/{version} (Android; +{})", server::ADDRESS);
    Agent::config_builder()
        .user_agent(user_agent)
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(timeout))
        .build()
        .into()
}

fn answered(
    answer: Result<Response<Body>, ureq::Error>,
) -> Result<(Response<()>, Vec<u8>), Trouble> {
    let lost = |error: ureq::Error| Trouble::NoConnection(error.to_string());
    let answer = answer.map_err(lost)?;
    let wait = answer.headers().get("retry-after");
    let wait = wait.and_then(|wait| wait.to_str().ok()?.parse().ok());
    let (parts, mut body) = answer.into_parts();
    let body = body
        .with_config()
        .limit(LARGEST)
        .read_to_vec()
        .map_err(lost)?;
    let status = parts.status;
    if !status.is_success() && status != 304 {
        let start = String::from_utf8_lossy(&body[..body.len().min(200)]).into_owned();
        let wait = wait.map(Duration::from_secs);
        return Err(Trouble::Refused(status.as_u16(), wait, start));
    }
    Ok((Response::from_parts(parts, ()), body))
}

/// Which servers have the map. Our own server says it, so that they can change without an update of the app.
pub struct Atlas {
    server: Server,
    file: PathBuf,
    known: Mutex<Known>,
    overpass: Agent,
    /// Overpass belongs to volunteers, so it gets one request after the other, whoever asks.
    turn: Mutex<()>,
}

struct Known {
    servers: Servers,
    read_at: SystemTime,
    tried_at: Option<Instant>,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    servers: Servers,
    read_at: SystemTime,
}

/// An app for trying things out must not cost these servers anything.
fn may_ask(url: &str) -> bool {
    let start = if IS_REAL {
        "https://"
    } else {
        "http://127.0.0.1:"
    };
    url.starts_with(start)
}

impl Atlas {
    pub fn new(address: &str, files: &Path) -> Self {
        let file = files.join("servers.json");
        let saved = fs::read(&file).ok();
        let saved = saved.and_then(|saved| serde_json::from_slice::<Saved>(&saved).ok());
        // What counts until our server says something else.
        let usual = || Saved {
            servers: Servers {
                overpass_url: "https://overpass-api.de/api/interpreter".into(),
                tiles_url: "https://tile.openstreetmap.org/{z}/{x}/{y}.png".into(),
            },
            read_at: SystemTime::UNIX_EPOCH,
        };
        let Saved { servers, read_at } = saved.unwrap_or_else(usual);
        Self {
            server: Server::quick(address),
            file,
            known: Mutex::new(Known {
                servers,
                read_at,
                tried_at: None,
            }),
            overpass: agent(Duration::from_secs(90)),
            turn: Mutex::default(),
        }
    }

    fn known(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn servers(&self) -> Servers {
        let mut known = self.known();
        // The clock can go back.
        let is_new = known.read_at.elapsed().is_ok_and(|age| age < DAY);
        let has_tried = known.tried_at.is_some_and(|at| at.elapsed() < TRY_AGAIN);
        if !is_new && !has_tried {
            known.tried_at = Some(Instant::now());
            if let Ok(servers) = self.server.servers()
                && may_ask(&servers.overpass_url)
                && may_ask(&servers.tiles_url)
            {
                let read_at = SystemTime::now();
                known.servers = servers.clone();
                known.read_at = read_at;
                cache::write_json(&self.file, &Saved { servers, read_at });
            }
        }
        known.servers.clone()
    }

    fn forget_try(&self) {
        self.known().tried_at = None;
    }

    /// Every business and house around these points.
    pub fn around(&self, points: &[Point]) -> Result<overpass::Area, Trouble> {
        let body = self.search(overpass::query(points, RADIUS))?;
        overpass::read(&body, points, RADIUS).map_err(|why| Trouble::Refused(200, None, why))
    }

    /// Every business on a part of the map, and when it was last changed.
    pub fn within(&self, area: Bounds) -> Result<Vec<overpass::Dated>, Trouble> {
        let body = self.search(overpass::query_within(area))?;
        overpass::read_within(&body).map_err(|why| Trouble::Refused(200, None, why))
    }

    fn search(&self, query: String) -> Result<Vec<u8>, Trouble> {
        let _turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
        let url = self.servers().overpass_url;
        if !may_ask(&url) {
            self.forget_try();
            return Err(Trouble::NoConnection(
                "no server for places is known".into(),
            ));
        }
        use crate::diagnostics::{Attempt, Outcome, Stage};
        let attempt = Attempt::begin(Stage::Overpass);
        let result = answered(self.overpass.post(url).send(query));
        attempt.end(match &result {
            Ok(_) => Outcome::Ok,
            Err(Trouble::NoConnection(_)) => Outcome::Offline,
            Err(Trouble::Refused(..)) => Outcome::Rejected,
        });
        result.map(|(_, body)| body)
    }
}

struct Tile {
    image: Vec<u8>,
    notes: Notes,
}

fn seconds() -> u64 {
    let since = SystemTime::UNIX_EPOCH.elapsed();
    since.unwrap_or_default().as_secs()
}

impl Tile {
    /// In a file, the notes are the first line.
    fn from_file(bytes: &[u8]) -> Option<Self> {
        let end = bytes.iter().position(|byte| *byte == b'\n')?;
        Some(Self {
            notes: serde_json::from_slice(&bytes[..end]).ok()?,
            image: bytes[end + 1..].to_vec(),
        })
    }

    fn to_file(&self) -> Option<Vec<u8>> {
        let mut bytes = serde_json::to_vec(&self.notes).ok()?;
        bytes.push(b'\n');
        bytes.extend(&self.image);
        Some(bytes)
    }
}

/// Pieces of the map, kept for as long as the tile server allows.
struct Tiles {
    atlas: Arc<Atlas>,
    agent: Agent,
    folder: PathBuf,
    /// Until when the server is left alone, and how often it had a problem in a row.
    rest: Option<Instant>,
    failures: u32,
    stored: u32,
}

impl Tiles {
    fn path(&self, TileId { z, x, y }: TileId) -> PathBuf {
        self.folder.join(format!("{z}-{x}-{y}.tile"))
    }

    fn saved(&self, id: TileId) -> Option<Tile> {
        Tile::from_file(&fs::read(self.path(id)).ok()?)
    }

    /// The tile, and whether a newer one should be fetched afterwards. An old map is better than none.
    fn get(&mut self, id: TileId) -> Result<(Vec<u8>, bool), Trouble> {
        let known = self.saved(id);
        if let Some(known) = &known {
            let now = seconds();
            if now < known.notes.usable_until.max(known.notes.fresh_until) {
                return Ok((known.image.clone(), now >= known.notes.fresh_until));
            }
        }
        match self.renew(id) {
            Ok(image) => Ok((image, false)),
            Err(trouble) => known.map(|known| (known.image, false)).ok_or(trouble),
        }
    }

    /// Asks the server. A tile that has not changed is an empty answer.
    fn renew(&mut self, id: TileId) -> Result<Vec<u8>, Trouble> {
        if let Some(until) = self.rest.filter(|until| *until > Instant::now()) {
            let wait = until.saturating_duration_since(Instant::now());
            return Err(Trouble::Refused(0, Some(wait), "it is left alone".into()));
        }
        let url = self.atlas.servers().tiles_url;
        if !may_ask(&url) {
            self.atlas.forget_try();
            return Err(Trouble::NoConnection(
                "no server for the map is known".into(),
            ));
        }
        let url = [("{z}", u32::from(id.z)), ("{x}", id.x), ("{y}", id.y)]
            .iter()
            .fold(url, |url, (name, n)| url.replace(name, &n.to_string()));
        let known = self.saved(id);
        let mut request = self.agent.get(url);
        if let Some(Tile { notes, .. }) = &known {
            if let Some(etag) = &notes.etag {
                request = request.header("if-none-match", etag);
            }
            if let Some(date) = &notes.last_modified {
                request = request.header("if-modified-since", date);
            }
        }
        let answer = answered(request.call());
        self.learn(answer.as_ref().err());
        let (head, image) = answer?;
        let header = |name: &str| head.headers().get(name)?.to_str().ok();
        let notes = Notes::new(header, seconds());
        let may_keep =
            !header("cache-control").is_some_and(|it| it.to_lowercase().contains("no-store"));
        let tile = match known {
            Some(known) if head.status() == 304 => Tile {
                notes: notes.after(known.notes),
                image: known.image,
            },
            _ => Tile { image, notes },
        };
        if may_keep && let Some(file) = tile.to_file() {
            cache::write(&self.path(id), &file);
            if self.stored.is_multiple_of(SWEEP) {
                #[expect(clippy::let_underscore_must_use, reason = "the next one tries again")]
                let _ = sweep(&self.folder, ROOM);
            }
            self.stored += 1;
        }
        Ok(tile.image)
    }

    /// After a refusal, all tiles wait: for as long as the server says, and longer each time.
    fn learn(&mut self, trouble: Option<&Trouble>) {
        let Some(trouble) = trouble else {
            (self.rest, self.failures) = (None, 0);
            return;
        };
        let (first, asked) = match trouble {
            // Whoever is offline costs the server nothing.
            Trouble::NoConnection(_) => return,
            Trouble::Refused(401..=403 | 429, wait, _) => (REFUSED_REST, *wait),
            Trouble::Refused(_, wait, _) => (FIRST_REST, *wait),
        };
        let pause = first.saturating_mul(1 << self.failures.min(12));
        let pause = pause.min(LONGEST_REST).max(asked.unwrap_or_default());
        self.failures += 1;
        self.rest = Instant::now().checked_add(pause);
    }
}

/// If the tiles need more than `room`, this deletes those that were fetched first, until a quarter is free.
fn sweep(folder: &Path, room: u64) -> io::Result<()> {
    let mut tiles = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let about = entry.metadata()?;
        tiles.push((about.modified()?, about.len(), entry.path()));
    }
    let mut used: u64 = tiles.iter().map(|(_, size, _)| size).sum();
    if used <= room {
        return Ok(());
    }
    tiles.sort();
    for (_, size, path) in tiles {
        if used <= room / 4 * 3 {
            break;
        }
        fs::remove_file(path)?;
        used -= size;
    }
    Ok(())
}

/// Gets the pieces of the map that are on the screen, one after the other, on a thread of its own.
pub struct Painter(Sender<Vec<Piece>>);

impl Painter {
    /// The thread ends when this is dropped.
    pub fn start(atlas: Arc<Atlas>, cache: &Path, tell: Tell) -> Self {
        let (wants, inbox) = channel();
        let tiles = Tiles {
            atlas,
            agent: agent(Duration::from_secs(20)),
            folder: cache.join("tiles"),
            rest: None,
            failures: 0,
            stored: 0,
        };
        thread::spawn(move || paint(tiles, &inbox, &tell));
        Self(wants)
    }

    /// All that is on the screen now. What was wanted before is not needed any more.
    pub fn want(&self, pieces: Vec<Piece>) {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "it does not end before this"
        )]
        let _ = self.0.send(pieces);
    }
}

fn paint(mut tiles: Tiles, inbox: &Receiver<Vec<Piece>>, tell: &Tell) {
    let mut queue = TileQueue::default();
    // Those on the screen of which there may be newer ones.
    let mut old: Vec<Piece> = Vec::new();
    loop {
        let now = Instant::now();
        let next = queue.next(now);
        let news = if next.is_some() || !old.is_empty() {
            inbox.recv_timeout(Duration::ZERO)
        } else if let Some(until) = queue.rests_until() {
            inbox.recv_timeout(until.saturating_duration_since(now))
        } else {
            inbox.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match news {
            Ok(pieces) => {
                old.retain(|piece| pieces.contains(piece));
                queue.want(pieces, now);
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if let Some(piece) = next {
            match tiles.get(piece.id) {
                Ok((image, is_old)) => {
                    queue.done(piece, Instant::now());
                    show(piece, image, tell);
                    if is_old {
                        old.push(piece);
                    }
                }
                // There is no such piece.
                Err(Trouble::Refused(404, ..)) => queue.done(piece, Instant::now()),
                Err(_) => queue.rest(Instant::now()),
            }
        } else if let Some(piece) = old.pop()
            && let Ok(image) = tiles.renew(piece.id)
        {
            show(piece, image, tell);
        }
    }
}

fn show(piece: Piece, image: Vec<u8>, tell: &Tell) {
    if !piece.is_quiet {
        tell(News::Tile(piece.id, image));
    } else if let Some(quiet) = Quiet::new(&image) {
        tell(News::QuietTile(piece.id, quiet));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    use super::*;

    /// Answers each request with the next of these, and tells what was asked.
    fn world(answers: Vec<String>) -> (String, Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (tell, asked) = channel();
        thread::spawn(move || {
            for answer in answers {
                let (mut line, _) = listener.accept().unwrap();
                let mut request = [0; 8192];
                let length = line.read(&mut request).unwrap();
                let request = String::from_utf8_lossy(&request[..length]).to_lowercase();
                // Only the servers' addresses are the same each time.
                tell.send(request).unwrap();
                let answer = answer.replace("ADDRESS", &address.to_string());
                line.write_all(answer.as_bytes()).unwrap();
            }
        });
        (format!("http://{address}"), asked)
    }

    fn says(status: &str, headers: &str, body: &str) -> String {
        let length = body.len() + body.matches("ADDRESS").count() * ("127.0.0.1:12345".len() - 7);
        format!(
            "HTTP/1.1 {status}\r\nconnection: close\r\n{headers}content-length: {length}\r\n\r\n{body}"
        )
    }

    fn servers() -> String {
        let text =
            r#"{"overpass_url":"http://ADDRESS/map","tiles_url":"http://ADDRESS/{z}/{x}/{y}.png"}"#;
        says("200 OK", "", text)
    }

    fn tiles(address: &str, folder: &Path) -> Tiles {
        Tiles {
            atlas: Arc::new(Atlas::new(address, folder)),
            agent: agent(Duration::from_secs(5)),
            folder: folder.join("tiles"),
            rest: None,
            failures: 0,
            stored: 0,
        }
    }

    const ID: TileId = TileId { z: 18, x: 5, y: 6 };

    fn age(tiles: &Tiles, by: u64) {
        let mut tile = tiles.saved(ID).unwrap();
        tile.notes.fresh_until -= by;
        tile.notes.usable_until -= by;
        fs::write(tiles.path(ID), tile.to_file().unwrap()).unwrap();
    }

    #[test]
    fn a_tile_is_kept_and_asked_for_again_with_a_condition() {
        let headers =
            "cache-control: max-age=100, stale-while-revalidate=1000\r\netag: \"one\"\r\n";
        let (address, asked) = world(vec![
            servers(),
            says("200 OK", headers, "tile"),
            says("304 Not Modified", headers, ""),
        ]);
        let folder = tempfile::tempdir().unwrap();
        let mut tiles = tiles(&address, folder.path());
        for _ in 0..3 {
            assert_eq!(tiles.get(ID).unwrap(), (b"tile".to_vec(), false));
        }
        assert!(asked.recv().unwrap().starts_with("get /api/v1/servers"));
        let request = asked.recv().unwrap();
        assert!(request.starts_with("get /18/5/6.png"), "{request}");
        assert!(request.contains("user-agent: pinhole/"));
        for header in ["referer:", "no-cache", "pragma:", "if-none-match"] {
            assert!(!request.contains(header), "{header}");
        }
        age(&tiles, 200);
        // It can be shown, and a newer one comes afterwards.
        assert_eq!(tiles.get(ID).unwrap(), (b"tile".to_vec(), true));
        assert_eq!(tiles.renew(ID).unwrap(), b"tile");
        assert!(asked.recv().unwrap().contains("if-none-match: \"one\""));
        assert_eq!(tiles.get(ID).unwrap(), (b"tile".to_vec(), false));
        // Without a connection, the old one has to do. The addresses are still known.
        age(&tiles, 5000);
        assert_eq!(tiles.get(ID).unwrap().0, b"tile");
        assert_eq!(
            Atlas::new("", folder.path()).servers(),
            tiles.atlas.servers()
        );
    }

    #[test]
    fn a_tile_server_that_refuses_is_left_alone() {
        let folder = tempfile::tempdir().unwrap();
        let mut tiles = tiles("http://127.0.0.1:1", folder.path());
        let mut fail = |status, wait: Option<u64>| {
            let wait = wait.map(Duration::from_secs);
            tiles.learn(Some(&Trouble::Refused(status, wait, String::new())));
            let rest = tiles
                .rest
                .unwrap()
                .saturating_duration_since(Instant::now());
            rest.as_secs_f32().round() as u32
        };
        assert_eq!([fail(500, None), fail(503, None)], [2, 4]);
        assert_eq!(fail(429, Some(7200)), 7200);
        for _ in 0..40 {
            assert!(fail(403, None) <= 3600);
        }
        tiles.learn(None);
        tiles.learn(Some(&Trouble::NoConnection(String::new())));
        assert_eq!(tiles.rest, None);
    }

    #[test]
    fn overpass_is_asked_once_with_the_name_of_the_app() {
        let shop = r#"{"elements":[{"type":"node","id":7,"version":1,"lat":52.0,"lon":21.0,"tags":{"shop":"tea"}}]}"#;
        let busy = says("429 Too Many Requests", "retry-after: 9\r\n", "slow down");
        let partly = says("200 OK", "", r#"{"elements":[],"remark":"runtime error"}"#);
        let (address, asked) = world(vec![servers(), says("200 OK", "", shop), busy, partly]);
        let folder = tempfile::tempdir().unwrap();
        let atlas = Atlas::new(&address, folder.path());
        let area = atlas.around(&[(52.0, 21.0)]).unwrap();
        assert_eq!((area.places.len(), area.radius), (1, RADIUS));
        asked.recv().unwrap();
        let request = asked.recv().unwrap();
        assert!(request.starts_with("post /map") && request.contains("user-agent: pinhole/"));
        let wait = Some(Duration::from_secs(9));
        let busy = Trouble::Refused(429, wait, "slow down".into());
        assert_eq!(atlas.around(&[(52.0, 21.0)]), Err(busy));
        let partly = Trouble::Refused(200, None, "runtime error".into());
        assert_eq!(atlas.around(&[(52.0, 21.0)]), Err(partly));
    }

    #[test]
    fn an_app_for_trying_things_out_asks_no_real_server() {
        let folder = tempfile::tempdir().unwrap();
        let atlas = Atlas::new("http://127.0.0.1:1", folder.path());
        assert!(matches!(
            atlas.around(&[(52.0, 21.0)]),
            Err(Trouble::NoConnection(_))
        ));
    }

    #[test]
    fn the_folder_does_not_grow_forever() {
        let folder = tempfile::tempdir().unwrap();
        for n in 0..10_u64 {
            let file = fs::File::create(folder.path().join(format!("18-{n}-1.tile"))).unwrap();
            file.set_len(100).unwrap();
            let time = SystemTime::now() - Duration::from_secs(1000 - n);
            file.set_modified(time).unwrap();
        }
        let left = || fs::read_dir(folder.path()).unwrap().count();
        sweep(folder.path(), 1_000).unwrap();
        assert_eq!(left(), 10);
        sweep(folder.path(), 800).unwrap();
        assert_eq!(left(), 6);
        assert!(!folder.path().join("18-0-1.tile").exists());
    }
}
