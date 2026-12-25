//! Pieces of the map for the phone, kept for as long as the map server allows.
//!
//! The usage policy of OpenStreetMap's tile server asks a service like this one to say whom to
//! contact, to follow the caching headers, to ask for old tiles with a condition, and not to fetch
//! ahead: <https://operations.osmfoundation.org/policies/tiles/>

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use chrono::DateTime;
use reqwest::{
    StatusCode,
    header::{
        AGE, CACHE_CONTROL, DATE, ETAG, EXPIRES, HeaderMap, HeaderName, IF_MODIFIED_SINCE,
        IF_NONE_MATCH, LAST_MODIFIED,
    },
};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex as Turn, Semaphore};

use crate::remote::{self, RemoteError, Retry};

/// From the whole world, because an edit can be that large, to single doors.
const ZOOMS: std::ops::RangeInclusive<u8> = 0..=19;
/// What the policy asks for if the server says nothing about it.
const WEEK: u64 = 7 * 24 * 60 * 60;
/// The folder shares its disk with the database. This is enough for about 5,000 tiles.
const ROOM: u64 = 100_000_000;
/// How many tiles are stored before looking whether there is still room.
const SWEEP: usize = 200;
/// How long to leave a server alone that has a problem, or that wants fewer requests.
const FIRST_REST: Duration = Duration::from_secs(2);
const REFUSED_REST: Duration = Duration::from_secs(60);
const LONGEST_REST: Duration = Duration::from_secs(60 * 60);

pub struct Tiles {
    client: reqwest::Client,
    /// With `{z}`, `{x}` and `{y}`.
    url: String,
    folder: PathBuf,
    /// As many connections as a browser would use.
    turns: Semaphore,
    /// So that two phones do not fetch the same tile at once. Several tiles share one of these.
    alone: [Turn<()>; 64],
    rest: Mutex<Rest>,
    stored: AtomicUsize,
}

#[derive(Default)]
struct Rest {
    until: Option<Instant>,
    failures: u32,
}

#[derive(Debug, Clone, Copy)]
struct Id {
    z: u8,
    x: u32,
    y: u32,
}

#[derive(Debug, Clone)]
pub struct Tile {
    pub image: Vec<u8>,
    notes: Notes,
}

/// What the server said about a tile. Times are in seconds since 1970.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Notes {
    fresh_until: u64,
    /// Until then, it can be shown while a newer one is fetched.
    usable_until: u64,
    etag: Option<String>,
    last_modified: Option<String>,
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap_or_default().as_secs()
}

impl Tile {
    /// In seconds.
    pub fn fresh_for(&self) -> u64 {
        self.notes.fresh_until.saturating_sub(now())
    }

    /// In a file, the notes are the first line.
    fn from_file(bytes: &[u8]) -> Option<Self> {
        let end = bytes.iter().position(|byte| *byte == b'\n')?;
        Some(Self {
            notes: serde_json::from_slice(&bytes[..end]).ok()?,
            image: bytes[end + 1..].to_vec(),
        })
    }

    fn to_file(&self) -> io::Result<Vec<u8>> {
        let mut bytes = serde_json::to_vec(&self.notes)?;
        bytes.push(b'\n');
        bytes.extend(&self.image);
        Ok(bytes)
    }
}

impl Notes {
    fn new(headers: &HeaderMap, now: u64) -> Self {
        let text = |name: HeaderName| headers.get(name)?.to_str().ok();
        let control = text(CACHE_CONTROL).unwrap_or_default().to_lowercase();
        let rules: Vec<&str> = control.split(',').map(str::trim).collect();
        let seconds = |name: &str| -> Option<u64> {
            let mut values = rules.iter().filter_map(|rule| rule.split_once('='));
            let (_, value) = values.find(|(known, _)| *known == name)?;
            value.trim_matches('"').parse().ok()
        };
        let date = |name| {
            let date = DateTime::parse_from_rfc2822(text(name)?).ok()?;
            u64::try_from(date.timestamp()).ok()
        };
        let age = text(AGE).and_then(|age| age.parse().ok()).unwrap_or(0);
        let expires = || {
            // An invalid date means that it is old already.
            text(EXPIRES).map(|_| {
                let sent = date(DATE).unwrap_or(now);
                date(EXPIRES).unwrap_or(0).saturating_sub(sent)
            })
        };
        let always_ask = rules.contains(&"no-cache") || rules.contains(&"no-store");
        let fresh_for = if always_ask {
            0
        } else {
            match seconds("s-maxage").or_else(|| seconds("max-age")) {
                Some(most) => most.saturating_sub(age),
                None => expires().unwrap_or(WEEK),
            }
        };
        let fresh_until = now.saturating_add(fresh_for);
        let usable_for = seconds("stale-while-revalidate").filter(|_| !always_ask);
        Self {
            fresh_until,
            usable_until: fresh_until.saturating_add(usable_for.unwrap_or(0)),
            etag: text(ETAG).map(str::to_owned),
            last_modified: text(LAST_MODIFIED).map(str::to_owned),
        }
    }
}

impl Tiles {
    pub fn new(url: &str, folder: PathBuf) -> anyhow::Result<Self> {
        Ok(Self {
            client: remote::osm_client(Duration::from_secs(20))?,
            url: url.to_owned(),
            folder,
            turns: Semaphore::new(4),
            alone: std::array::from_fn(|_| Turn::new(())),
            rest: Mutex::default(),
            stored: AtomicUsize::new(0),
        })
    }

    /// None if there is no such tile.
    pub async fn get(self: &Arc<Self>, z: u8, x: u32, y: u32) -> Result<Option<Tile>, RemoteError> {
        if !ZOOMS.contains(&z) || x >= 1 << z || y >= 1 << z {
            return Ok(None);
        }
        let id = Id { z, x, y };
        if let Some(known) = self.read(id).await {
            let now = now();
            if now < known.notes.fresh_until {
                return Ok(Some(known));
            }
            if now < known.notes.usable_until {
                // Nobody has to wait for it. The next one who looks sees the new one.
                let tiles = Arc::clone(self);
                tokio::spawn(async move { tiles.renew(id).await });
                return Ok(Some(known));
            }
        }
        self.renew(id).await.map(Some)
    }

    async fn renew(&self, id: Id) -> Result<Tile, RemoteError> {
        let lane = (id.x as usize * 8 + id.y as usize) % self.alone.len();
        let _alone = self.alone[lane].lock().await;
        // Someone else may have fetched it in the meantime.
        let known = self.read(id).await;
        if let Some(known) = known.as_ref().filter(|known| known.fresh_for() > 0) {
            return Ok(known.clone());
        }
        match self.fetch(id, known.as_ref()).await {
            Ok((tile, keep)) => {
                if keep {
                    self.store(id, &tile).await;
                }
                Ok(tile)
            }
            // An old map is better than none.
            Err(error) => known.ok_or(error),
        }
    }

    /// Also says whether the tile may be stored.
    async fn fetch(&self, id: Id, known: Option<&Tile>) -> Result<(Tile, bool), RemoteError> {
        let _turn = self.turns.acquire().await;
        if let Some(wait) = self.resting() {
            return Err(RemoteError::new(
                "unavailable",
                Retry::Later(Some(wait)),
                "the map server is left alone for a while",
            ));
        }
        let url = [("{z}", u32::from(id.z)), ("{x}", id.x), ("{y}", id.y)]
            .iter()
            .fold(self.url.clone(), |url, (name, n)| {
                url.replace(name, &n.to_string())
            });
        let mut request = self.client.get(url);
        if let Some(Tile { notes, .. }) = known {
            if let Some(etag) = &notes.etag {
                request = request.header(IF_NONE_MATCH, etag);
            }
            if let Some(date) = &notes.last_modified {
                request = request.header(IF_MODIFIED_SINCE, date);
            }
        }
        let answer = remote::answer(request).await;
        self.learn(answer.as_ref().err());
        let answer = answer?;
        let mut notes = Notes::new(&answer.headers, now());
        let control = answer.headers.get(CACHE_CONTROL);
        let keep = !control
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.to_lowercase().contains("no-store"));
        if answer.status != StatusCode::NOT_MODIFIED {
            let image = answer.body;
            return Ok((Tile { image, notes }, keep));
        }
        let known = known.ok_or_else(|| RemoteError::unavailable("nothing was asked for"))?;
        notes.etag = notes.etag.or_else(|| known.notes.etag.clone());
        let date = &known.notes.last_modified;
        notes.last_modified = notes.last_modified.or_else(|| date.clone());
        let image = known.image.clone();
        Ok((Tile { image, notes }, keep))
    }

    fn resting(&self) -> Option<Duration> {
        let rest = self.rest.lock().unwrap_or_else(PoisonError::into_inner);
        let left = rest.until?.saturating_duration_since(Instant::now());
        (!left.is_zero()).then_some(left)
    }

    /// After a failure, all tiles wait: for as long as the server says, and longer each time.
    fn learn(&self, error: Option<&RemoteError>) {
        let mut rest = self.rest.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(error) = error else {
            *rest = Rest::default();
            return;
        };
        let Retry::Later(asked) = error.retry else {
            return;
        };
        // Requests that failed together count once.
        if rest.until.is_some_and(|until| until > Instant::now()) && asked.is_none() {
            return;
        }
        let first = match error.status {
            Some(401..=403 | 429) => REFUSED_REST,
            _ => FIRST_REST,
        };
        let pause = first.saturating_mul(1 << rest.failures.min(12));
        let pause = pause.min(LONGEST_REST).max(asked.unwrap_or_default());
        rest.failures += 1;
        rest.until = Instant::now().checked_add(pause);
        tracing::warn!(
            code = error.code,
            detail = error.detail,
            ?pause,
            "the map server is left alone"
        );
    }

    fn path(&self, Id { z, x, y }: Id) -> PathBuf {
        self.folder.join(format!("{z}-{x}-{y}.tile"))
    }

    async fn read(&self, id: Id) -> Option<Tile> {
        let bytes = tokio::fs::read(self.path(id)).await.ok()?;
        Tile::from_file(&bytes)
    }

    /// Without a copy, the tile is fetched again the next time.
    async fn store(&self, id: Id, tile: &Tile) {
        let path = self.path(id);
        let partial = path.with_extension("partial");
        let stored = async {
            tokio::fs::create_dir_all(&self.folder).await?;
            tokio::fs::write(&partial, tile.to_file()?).await?;
            tokio::fs::rename(&partial, &path).await
        };
        if let Err(error) = stored.await {
            tracing::warn!(%error, "cannot keep a piece of the map");
        }
        // Also after the first one, since the service often starts anew.
        if self
            .stored
            .fetch_add(1, Ordering::Relaxed)
            .is_multiple_of(SWEEP)
        {
            let folder = self.folder.clone();
            tokio::task::spawn_blocking(move || {
                if let Err(error) = sweep(&folder, ROOM) {
                    tracing::warn!(%error, "cannot make room for the map");
                }
            });
        }
    }
}

/// Deletes what is no tile, such as those of older versions. If the others need more than `room`,
/// it deletes the ones that were fetched first, until a quarter is free.
fn sweep(folder: &Path, room: u64) -> io::Result<()> {
    const LEFT_BEHIND: Duration = Duration::from_secs(60 * 60);
    let mut tiles = Vec::new();
    for entry in fs::read_dir(folder)? {
        let (path, about) = match entry.and_then(|entry| Ok((entry.path(), entry.metadata()?))) {
            Ok(found) => found,
            // Another request has just renamed it.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let fetched = about.modified()?;
        if path.extension().is_some_and(|end| end == "tile") {
            tiles.push((fetched, about.len(), path));
        } else if about.is_file() && fetched.elapsed().is_ok_and(|age| age > LEFT_BEHIND) {
            fs::remove_file(path)?;
        }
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use axum::{
        Router,
        extract::State,
        http::{HeaderMap as Headers, Uri},
        response::{IntoResponse, Response},
    };
    use tempfile::TempDir;

    use super::*;

    /// A map server that answers with these headers, and with "not modified" if it can.
    struct Fake {
        status: StatusCode,
        headers: Vec<(&'static str, &'static str)>,
        asked: Vec<(String, Headers)>,
    }

    type World = Arc<Mutex<Fake>>;

    async fn answer(State(world): State<World>, uri: Uri, headers: Headers) -> Response {
        // Long enough for others to ask at the same time.
        tokio::time::sleep(Duration::from_millis(20)).await;
        let mut fake = world.lock().unwrap();
        let known = headers.get("if-none-match").cloned();
        fake.asked.push((uri.to_string(), headers));
        let etag = fake.headers.iter().find(|(name, _)| *name == "etag");
        let same =
            known.is_some() && known.as_ref().map(|e| e.as_bytes()) == etag.map(|e| e.1.as_bytes());
        let status = if same {
            StatusCode::NOT_MODIFIED
        } else {
            fake.status
        };
        let body = if same {
            String::new()
        } else {
            format!("tile {uri}")
        };
        let mut answer = (status, body).into_response();
        for (name, value) in &fake.headers {
            answer.headers_mut().insert(*name, value.parse().unwrap());
        }
        answer
    }

    struct Service {
        world: World,
        tiles: Arc<Tiles>,
        folder: TempDir,
    }

    impl Service {
        async fn new(headers: &[(&'static str, &'static str)]) -> Self {
            let world = Arc::new(Mutex::new(Fake {
                status: StatusCode::OK,
                headers: headers.to_vec(),
                asked: Vec::new(),
            }));
            let routes = Router::new()
                .fallback(answer)
                .with_state(Arc::clone(&world));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let url = format!("http://{address}/{{z}}/{{x}}/{{y}}.png");
            tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
            let folder = tempfile::tempdir().unwrap();
            let tiles = Arc::new(Tiles::new(&url, folder.path().join("tiles")).unwrap());
            Self {
                world,
                tiles,
                folder,
            }
        }

        async fn get(&self, x: u32) -> Result<Tile, RemoteError> {
            Ok(self.tiles.get(18, x, 6).await?.unwrap())
        }

        fn asked(&self) -> usize {
            self.world.lock().unwrap().asked.len()
        }

        /// As if a tile had been stored this long ago.
        async fn age(&self, x: u32, seconds: u64) {
            let id = Id { z: 18, x, y: 6 };
            let mut tile = self.tiles.read(id).await.unwrap();
            tile.notes.fresh_until -= seconds;
            tile.notes.usable_until -= seconds;
            tokio::fs::write(self.tiles.path(id), tile.to_file().unwrap())
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn a_tile_is_fetched_once() {
        let service = Service::new(&[("cache-control", "max-age=100")]).await;
        // At the same time, and later.
        let (a, b, c) = tokio::join!(service.get(5), service.get(5), service.get(5));
        for tile in [a, b, c, service.get(5).await] {
            let tile = tile.unwrap();
            assert_eq!(tile.image, b"tile /18/5/6.png");
            assert!((90..=100).contains(&tile.fresh_for()));
        }
        assert_eq!(service.asked(), 1);
        for (z, x, y) in [(20, 1, 1), (0, 1, 0), (12, 4096, 1), (12, 1, 4096)] {
            assert!(service.tiles.get(z, x, y).await.unwrap().is_none());
        }
        let world = service.world.lock().unwrap();
        let headers = &world.asked[0].1;
        assert!(
            headers["user-agent"]
                .to_str()
                .unwrap()
                .starts_with("pinhole/")
        );
        for name in ["referer", "cache-control", "pragma", "if-none-match"] {
            assert!(!headers.contains_key(name), "{name}");
        }
    }

    #[tokio::test]
    async fn an_old_tile_is_only_downloaded_again_if_it_changed() {
        let service = Service::new(&[("cache-control", "max-age=100"), ("etag", "\"one\"")]).await;
        service.get(5).await.unwrap();
        service.age(5, 200).await;
        // Nothing came with the answer, and the tile is fresh again.
        let tile = service.get(5).await.unwrap();
        assert_eq!(tile.image, b"tile /18/5/6.png");
        assert!(tile.fresh_for() > 90);
        service.get(5).await.unwrap();
        assert_eq!(service.asked(), 2);
        let world = service.world.lock().unwrap();
        assert_eq!(world.asked[1].1["if-none-match"], "\"one\"");
    }

    #[tokio::test]
    async fn nobody_waits_for_a_newer_tile_if_the_server_allows_it() {
        let headers = [(
            "cache-control",
            "max-age=100, stale-while-revalidate=604800",
        )];
        let service = Service::new(&headers).await;
        service.get(5).await.unwrap();
        service.age(5, 200).await;
        assert_eq!(service.get(5).await.unwrap().fresh_for(), 0);
        for _ in 0..200 {
            if service.get(5).await.unwrap().fresh_for() > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(service.get(5).await.unwrap().fresh_for() > 90);
        // Everyone who looked in the meantime shares one request.
        assert_eq!(service.asked(), 2);
    }

    #[tokio::test]
    async fn a_server_with_a_problem_is_left_alone() {
        let service = Service::new(&[("cache-control", "max-age=100")]).await;
        service.get(5).await.unwrap();
        service.age(5, 200).await;
        service.world.lock().unwrap().status = StatusCode::TOO_MANY_REQUESTS;
        assert_eq!(service.get(6).await.unwrap_err().status, Some(429));
        assert!(service.tiles.resting().unwrap() > Duration::from_secs(50));
        assert!(service.get(7).await.is_err());
        // An old map is better than none.
        assert_eq!(service.get(5).await.unwrap().image, b"tile /18/5/6.png");
        assert_eq!(service.asked(), 2);
        // Afterwards, it goes on as before.
        service.world.lock().unwrap().status = StatusCode::OK;
        service.tiles.rest.lock().unwrap().until = None;
        assert!(service.get(7).await.is_ok() && service.get(6).await.is_ok());
        assert_eq!(service.tiles.rest.lock().unwrap().failures, 0);
    }

    #[test]
    fn a_rest_is_as_long_as_the_server_says_or_longer_each_time() {
        let tiles = Tiles::new("", PathBuf::new()).unwrap();
        let fail = |status, wait: Option<u64>| {
            let retry = Retry::Later(wait.map(Duration::from_secs));
            let error = RemoteError {
                status,
                ..RemoteError::new("x", retry, "")
            };
            tiles.rest.lock().unwrap().until = None;
            tiles.learn(Some(&error));
            tiles.resting().unwrap().as_secs_f32().round() as u32
        };
        assert_eq!([fail(None, None), fail(Some(503), None)], [2, 4]);
        assert_eq!(fail(Some(429), Some(7200)), 7200);
        tiles.learn(None);
        assert!(tiles.resting().is_none());
        assert_eq!([fail(Some(403), None), fail(Some(403), None)], [60, 120]);
        for _ in 0..40 {
            assert!(fail(Some(403), None) <= 3600);
        }
    }

    #[test]
    fn the_headers_say_how_long_a_tile_is_fresh() {
        let notes = |all: &[(&'static str, &str)]| {
            let mut headers = HeaderMap::new();
            for (name, value) in all {
                headers.insert(*name, value.parse().unwrap());
            }
            let notes = Notes::new(&headers, 1_000);
            (notes.fresh_until - 1_000, notes.usable_until - 1_000)
        };
        // As tile.openstreetmap.org answered on 2026-12-25. The date is older than the answer.
        let real = [
            (
                "cache-control",
                "max-age=12513, stale-while-revalidate=604800, stale-if-error=604800",
            ),
            ("expires", "Thu, 24 Dec 2026 23:35:41 GMT"),
            ("date", "Fri, 25 Dec 2026 22:36:09 GMT"),
            ("age", "730"),
        ];
        assert_eq!(notes(&real), (11_783, 616_583));
        let dates = [
            ("expires", "Fri, 25 Dec 2026 23:36:09 GMT"),
            ("date", "Fri, 25 Dec 2026 22:36:09 GMT"),
        ];
        assert_eq!(notes(&dates), (3_600, 3_600));
        assert_eq!(notes(&[("expires", "0")]).0, 0);
        let ask = "no-cache, max-age=9, stale-while-revalidate=9";
        assert_eq!(notes(&[("cache-control", ask)]), (0, 0));
        assert_eq!(notes(&[]).0, WEEK);
    }

    #[tokio::test]
    async fn the_folder_does_not_grow_forever() {
        let service = Service::new(&[("cache-control", "max-age=100")]).await;
        let folder = service.folder.path();
        let old = SystemTime::now() - Duration::from_secs(10_000);
        let add = |name: &str, minutes: u64| {
            let file = fs::File::create(folder.join(name)).unwrap();
            file.set_len(100).unwrap();
            let time = old + Duration::from_secs(60 * minutes);
            file.set_modified(time).unwrap();
        };
        add("18-1-1.png", 0);
        for n in 0..10 {
            add(&format!("18-{n}-1.tile"), n);
        }
        let left = || {
            let files = fs::read_dir(folder).unwrap();
            let mut names: Vec<_> = files
                .map(|file| file.unwrap().file_name().into_string().unwrap())
                .filter(|name| name.contains('.'))
                .collect();
            names.sort();
            names
        };
        sweep(folder, 1_000).unwrap();
        assert_eq!(left().len(), 10, "only the one of an older version is gone");
        sweep(folder, 800).unwrap();
        assert_eq!((left().len(), left()[0].as_str()), (6, "18-4-1.tile"));
    }
}
