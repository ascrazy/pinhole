//! Gets what is left to review ready while there is a connection, so that it can be reviewed without
//! one: the photos of recent walks, large copies of those to check, and the places around them.
//!
//! It has a thread of its own, and the worker only gives it something to do while nothing else goes on.
//! The worker also saves the results, because only it knows whose they are and if they are still right.
//! Pieces of the map are never fetched ahead: OpenStreetMap forbids that, see docs/openstreetmap.md.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use pinhole_api::{Location, Places, TicketState, Walk, WalkDetail};

use crate::{
    review::{order, to_check},
    server::{Error, Server},
};

/// How many photos are kept ready, about three walks. A large copy takes about 0.55 MB.
pub const PHOTOS: usize = 60;
/// How many large copies stay besides those, for looking at again.
const OTHERS: usize = 20;
/// How many originals stay until they are read, at about 4 MB each. The server has all of them.
const ORIGINALS: usize = 30;
const UNREAD: &str = "unread-";
/// The first pause after a failure. Each one doubles it.
const PAUSE: Duration = Duration::from_secs(5);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
/// After this many failures in a row, something is left out until the next start.
const TRIES: u32 = 3;

#[derive(Debug, Clone, PartialEq)]
pub enum Job {
    /// A walk that is another one than the phone knows, as it is in the list.
    Walk(Box<Walk>),
    Thumbnail {
        sha256: String,
        photo_id: String,
    },
    Places {
        ticket_id: String,
        at: Location,
    },
    Large {
        sha256: String,
        photo_id: String,
    },
}

#[derive(Debug)]
pub enum Found {
    Walk(Box<WalkDetail>),
    Places(Places),
    Photo(Vec<u8>),
    /// Something urgent came first, so it was given up.
    GivenUp,
}

pub fn walk_file(id: &str) -> String {
    format!("walk-{id}.json")
}

pub fn thumbnail_file(sha256: &str) -> String {
    format!("thumbnail-{sha256}.jpg")
}

pub fn large_file(sha256: &str) -> String {
    format!("large-{sha256}.jpg")
}

/// The original of a photo that was uploaded, and is not read yet.
pub fn unread_file(sha256: &str) -> String {
    format!("{UNREAD}{sha256}.photo")
}

/// The places around a photo are others when it has moved.
pub fn places_file(ticket_id: &str, at: Location) -> String {
    format!("places-{ticket_id}-{}_{}.json", at.lat, at.lon)
}

impl Job {
    /// The file in the cache that has the result.
    pub fn file(&self) -> String {
        match self {
            Self::Walk(walk) => walk_file(&walk.id),
            Self::Thumbnail { sha256, .. } => thumbnail_file(sha256),
            Self::Places { ticket_id, at } => places_file(ticket_id, *at),
            Self::Large { sha256, .. } => large_file(sha256),
        }
    }
}

/// What to fetch, most important first, and which files are needed.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub jobs: VecDeque<Job>,
    pub keep: HashSet<String>,
}

/// Plans for the walk on the screen, and then for the newest ones. `known` is what the phone has of a
/// walk. The photos of each are in the order in which they will be reviewed.
pub fn plan(
    walks: &[Walk],
    shown: Option<&str>,
    known: impl Fn(&str) -> Option<WalkDetail>,
) -> Plan {
    let mut plan = Plan::default();
    plan.keep
        .extend(walks.iter().map(|walk| walk_file(&walk.id)));
    let open = |walk: &Walk| (walk.to_check_count + walk.unread_count) as usize;
    let mut all: Vec<_> = walks.iter().filter(|walk| open(walk) > 0).collect();
    all.sort_by_key(|walk| Some(walk.id.as_str()) != shown);
    let mut coming = 0;
    all.retain(|walk| {
        let has_room = coming < PHOTOS;
        coming += open(walk);
        has_room
    });
    let mut left = PHOTOS;
    let mut photos = VecDeque::new();
    for walk in all {
        let is_shown = Some(walk.id.as_str()) == shown;
        let detail = known(&walk.id);
        // The one on the screen is fetched together with the list.
        if !is_shown && detail.as_ref().is_none_or(|detail| detail.walk != *walk) {
            plan.jobs.push_back(Job::Walk(Box::new(walk.clone())));
        }
        let Some(detail) = detail else { continue };
        let find = |id: &String| detail.tickets.iter().find(|ticket| ticket.id == *id);
        let order = order(&detail.tickets);
        let to_check = order.iter().filter_map(find).filter(|t| to_check(t));
        // What is still being read will have to be checked soon.
        let coming = detail.tickets.iter();
        let coming = coming.filter(|ticket| ticket.state == TicketState::Working);
        for ticket in to_check.chain(coming).take(left) {
            left -= 1;
            let is_coming = ticket.state == TicketState::Working;
            let mut jobs = Vec::new();
            for photo in ticket.photos.iter().take(1) {
                let (sha256, photo_id) = (photo.sha256.clone(), photo.id.clone());
                jobs.push(Job::Thumbnail { sha256, photo_id });
            }
            if let Some(at) = ticket.location {
                let ticket_id = ticket.id.clone();
                jobs.push(Job::Places { ticket_id, at });
            }
            for photo in ticket.photos.iter().take(1) {
                let (sha256, photo_id) = (photo.sha256.clone(), photo.id.clone());
                jobs.push(Job::Large { sha256, photo_id });
            }
            plan.keep.extend(jobs.iter().map(Job::file));
            if !is_coming {
                photos.extend(jobs);
            }
        }
    }
    plan.jobs.append(&mut photos);
    plan
}

/// Deletes what is not needed any more, and returns the hashes of all large copies that are left.
/// Android empties the whole folder when it needs the space.
pub fn tidy(cache: &Path, keep: &HashSet<String>) -> HashSet<String> {
    let mut large = HashSet::new();
    let (mut others, mut originals) = (Vec::new(), Vec::new());
    let remove = |name: &str| {
        #[expect(clippy::let_underscore_must_use, reason = "it only takes up space")]
        let _ = fs::remove_file(cache.join(name));
    };
    for entry in fs::read_dir(cache).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_kept = keep.contains(&name);
        if let Some(sha256) = hash_of(&name) {
            if is_kept {
                large.insert(sha256.to_owned());
            } else {
                let changed = entry.metadata().and_then(|file| file.modified()).ok();
                others.push((changed, name));
            }
        } else if name.starts_with(UNREAD) {
            let changed = entry.metadata().and_then(|file| file.modified()).ok();
            originals.push((changed, name));
        } else if !is_kept
            && name.ends_with(".json")
            && (name.starts_with("places-") || name.starts_with("walk-"))
        {
            remove(&name);
        }
    }
    originals.sort_by(|a, b| b.cmp(a));
    for (_, name) in originals.iter().skip(ORIGINALS) {
        remove(name);
    }
    others.sort_by(|a, b| b.cmp(a));
    for (n, (_, name)) in others.iter().enumerate() {
        if n < OTHERS {
            large.extend(hash_of(name).map(str::to_owned));
        } else {
            remove(name);
        }
    }
    large
}

/// The hash of the photo whose large copy a file is.
fn hash_of(name: &str) -> Option<&str> {
    name.strip_prefix("large-")?.strip_suffix(".jpg")
}

pub struct Ahead {
    jobs: Sender<Job>,
    results: Receiver<(Job, Result<Found, Error>)>,
    /// Whether the mapper waits for another photo.
    hurry: Arc<AtomicBool>,
    pub current: Option<Job>,
    /// None if it has to be made again.
    pub plan: Option<Plan>,
    /// Files that were fetched or cannot be had. If saving one does not work, it is not fetched again
    /// and again.
    done: HashSet<String>,
    /// Walks as they were in the list when they were fetched, so that each state is fetched once.
    walks: HashMap<String, Walk>,
    failures: HashMap<String, u32>,
    /// How many there were in a row, and until when to wait after them.
    in_a_row: u32,
    pause: Option<Instant>,
}

impl Ahead {
    /// The thread ends when this is dropped, and nobody gets what it is fetching then.
    pub fn start(address: &str, session: Option<&str>) -> Self {
        let server = Server::new(address, session);
        let (jobs, todo) = channel::<Job>();
        let (tell, results) = channel();
        let hurry = Arc::new(AtomicBool::new(false));
        let gives_up = Arc::clone(&hurry);
        thread::spawn(move || {
            for job in todo {
                let found = fetch(&server, &job, &gives_up);
                if tell.send((job, found)).is_err() {
                    return;
                }
            }
        });
        Self {
            jobs,
            results,
            hurry,
            current: None,
            plan: None,
            done: HashSet::new(),
            walks: HashMap::new(),
            failures: HashMap::new(),
            in_a_row: 0,
            pause: None,
        }
    }

    /// The next thing that is worth fetching, if any.
    pub fn next(&mut self, cache: &Path) -> Option<Job> {
        let plan = self.plan.as_mut()?;
        while let Some(job) = plan.jobs.pop_front() {
            let is_new = match &job {
                Job::Walk(walk) => self.walks.get(&walk.id) != Some(walk),
                _ => !self.done.contains(&job.file()) && !cache.join(job.file()).exists(),
            };
            if is_new {
                return Some(job);
            }
        }
        None
    }

    pub fn fetch(&mut self, job: Job) {
        self.hurry.store(false, Ordering::Relaxed);
        if let Job::Walk(walk) = &job {
            self.walks.insert(walk.id.clone(), walk.as_ref().clone());
        }
        // Fails only if the thread has ended, which it does not before this is dropped.
        if self.jobs.send(job.clone()).is_ok() {
            self.current = Some(job);
        }
    }

    pub fn finished(&mut self) -> Option<(Job, Result<Found, Error>)> {
        let result = self.results.try_recv().ok()?;
        self.current = None;
        Some(result)
    }

    pub fn is_fetching_large(&self, wanted: &str) -> bool {
        matches!(&self.current, Some(Job::Large { sha256, .. }) if sha256 == wanted)
    }

    /// The mapper waits for another photo. What is almost there comes anyway.
    pub fn hurry(&self) {
        self.hurry.store(true, Ordering::Relaxed);
    }

    pub fn worked(&mut self, job: &Job) {
        self.in_a_row = 0;
        self.pause = None;
        if !matches!(job, Job::Walk(_)) {
            self.done.insert(job.file());
        }
    }

    /// The result is not right any more, or did not come.
    pub fn again(&mut self, job: &Job) {
        if let Job::Walk(walk) = job {
            self.walks.remove(&walk.id);
        }
        self.plan = None;
    }

    /// The server has a problem, or there is no connection.
    pub fn failed(&mut self, job: &Job, now: Instant) {
        let pause = PAUSE * 2_u32.pow(self.in_a_row.min(8));
        self.in_a_row += 1;
        self.pause = Some(now + pause.min(LONGEST_PAUSE));
        let failures = self.failures.entry(job.file()).or_default();
        *failures += 1;
        if *failures < TRIES {
            self.again(job);
        } else {
            self.done.insert(job.file());
        }
    }

    /// Until when it rests. None if it does not.
    pub fn rests_until(&self, now: Instant) -> Option<Instant> {
        self.pause.filter(|until| *until > now)
    }
}

fn fetch(server: &Server, job: &Job, gives_up: &AtomicBool) -> Result<Found, Error> {
    Ok(match job {
        Job::Walk(walk) => Found::Walk(Box::new(server.walk(&walk.id)?)),
        Job::Thumbnail { photo_id, .. } => Found::Photo(server.thumbnail(photo_id)?),
        Job::Places { ticket_id, .. } => Found::Places(server.places(ticket_id)?),
        Job::Large { photo_id, .. } => server
            .large_unless(photo_id, gives_up)?
            .map_or(Found::GivenUp, Found::Photo),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use pinhole_api::{Photo, PlaceAnswer, Ticket};

    use super::*;
    use crate::review::tests::{answered, ticket};

    fn walk(id: &str, to_check: u32) -> Walk {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": null, "created_at": "2026-12-24T19:00:00.000Z",
            "first_captured_local": null, "photo_count": 9, "unread_count": 0,
            "to_check_count": to_check, "covers": [],
        }))
        .unwrap()
    }

    fn with_photo(ticket: Ticket) -> Ticket {
        let photo = Photo {
            id: format!("id-{}", ticket.id),
            sha256: ticket.id.clone(),
            width: 3,
            height: 4,
            captured_local: None,
            captured_offset: None,
        };
        Ticket {
            photos: vec![photo],
            ..ticket
        }
    }

    fn large(plan: &Plan) -> Vec<&str> {
        let large = plan.jobs.iter().filter_map(|job| match job {
            Job::Large { sha256, .. } => Some(sha256.as_str()),
            _ => None,
        });
        large.collect()
    }

    #[test]
    fn photos_come_in_the_order_in_which_they_are_reviewed() {
        let walks = [walk("new", 1), walk("done", 0), walk("open", 2)];
        let known = |id: &str| {
            let tickets = match id {
                "new" => vec![ticket("n", TicketState::NeedsChoice)],
                "open" => vec![
                    answered("correct", PlaceAnswer::Same, vec![]),
                    ticket("sent", TicketState::Sent),
                    ticket("read", TicketState::Working),
                    ticket("choose", TicketState::NeedsChoice),
                ],
                _ => panic!("nobody needs {id}"),
            };
            Some(WalkDetail {
                walk: walks.iter().find(|walk| walk.id == id)?.clone(),
                tickets: tickets.into_iter().map(with_photo).collect(),
            })
        };
        let all = plan(&walks, Some("open"), known);
        assert_eq!(large(&all), ["choose", "correct", "n"]);
        // Everything about a photo comes before the next one.
        let files: Vec<_> = all.jobs.iter().take(4).map(Job::file).collect();
        assert_eq!(files[0], "thumbnail-choose.jpg");
        assert!(files[1].starts_with("places-choose-52_21"));
        assert_eq!(files[2..], ["large-choose.jpg", "thumbnail-correct.jpg"]);
        assert_eq!(large(&plan(&walks, None, known))[0], "n");
        // What the phone made of a photo that is still being read stays.
        let has = |name: &str| all.keep.contains(name);
        assert!(has("large-read.jpg") && has("walk-done.json") && !has("large-sent.jpg"));
    }

    #[test]
    fn only_walks_that_changed_are_fetched_and_not_too_many() {
        let walks: Vec<_> = (0..9).map(|n| walk(&format!("w{n}"), 25)).collect();
        let nothing = plan(&walks, Some("w1"), |_| None);
        let ids = nothing.jobs.iter().map(|job| match job {
            Job::Walk(walk) => walk.id.as_str(),
            _ => panic!("{job:?}"),
        });
        // The open one comes with the list.
        assert_eq!(ids.collect::<Vec<_>>(), ["w0", "w2"]);

        let known = |id: &str| {
            let tickets = (0..25).map(|n| ticket(&format!("{id}-{n}"), TicketState::NeedsChoice));
            Some(WalkDetail {
                walk: walk(id, if id == "w2" { 24 } else { 25 }),
                tickets: tickets.map(with_photo).collect(),
            })
        };
        let all = plan(&walks, None, known);
        assert_eq!(large(&all).len(), PHOTOS);
        assert_eq!(all.jobs[0], Job::Walk(Box::new(walk("w2", 25))));
        assert!(!matches!(all.jobs[1], Job::Walk(_)));
    }

    #[test]
    fn nothing_is_fetched_twice() {
        let folder = tempfile::tempdir().unwrap();
        let mut ahead = Ahead::start("http://127.0.0.1:1", None);
        let job = |sha256: &str| Job::Large {
            sha256: sha256.into(),
            photo_id: "p".into(),
        };
        let listed = || Job::Walk(Box::new(walk("w", 3)));
        let jobs = || VecDeque::from([listed(), job("a"), job("b"), job("c")]);
        let again = |ahead: &mut Ahead| {
            ahead.plan = Some(Plan {
                jobs: jobs(),
                ..Plan::default()
            });
            ahead.next(folder.path())
        };
        assert_eq!(again(&mut ahead), Some(listed()));
        ahead.fetch(listed());
        fs::write(folder.path().join("large-a.jpg"), "a").unwrap();
        assert_eq!(again(&mut ahead), Some(job("b")));
        // The disk may be full, so it is not there afterwards.
        ahead.worked(&job("b"));
        assert_eq!(again(&mut ahead), Some(job("c")));

        // Failures are followed by longer and longer pauses, and are given up some time.
        let now = Instant::now();
        let mut last = now;
        for _ in 0..TRIES {
            ahead.failed(&job("c"), now);
            let next = ahead.rests_until(now).unwrap();
            assert!(next > last);
            last = next;
        }
        assert_eq!(again(&mut ahead), None);
        assert_eq!(ahead.rests_until(last), None);
    }

    #[test]
    fn the_folder_does_not_grow_without_end() {
        let folder = tempfile::tempdir().unwrap();
        let put = |name: &str| fs::write(folder.path().join(name), "x").unwrap();
        for n in 0..OTHERS + 5 {
            put(&format!("large-old{n}.jpg"));
        }
        for name in ["large-now", "thumbnail-old"] {
            put(&format!("{name}.jpg"));
        }
        for n in 0..ORIGINALS + 5 {
            put(&unread_file(&n.to_string()));
        }
        for name in ["places-old", "places-now", "walk-gone", "walk-w", "walks"] {
            put(&format!("{name}.json"));
        }
        let keep = ["large-now.jpg", "places-now.json", "walk-w.json"];
        let left = tidy(folder.path(), &keep.map(String::from).into());
        assert_eq!(left.len(), OTHERS + 1);
        assert!(left.contains("now"));
        let there = |name: &str| folder.path().join(name).exists();
        assert!(keep.iter().all(|name| there(name)));
        assert!(there("thumbnail-old.jpg") && there("walks.json"));
        assert!(!there("places-old.json") && !there("walk-gone.json"));
        let files = fs::read_dir(folder.path()).unwrap().count();
        assert_eq!(files, OTHERS + 1 + 4 + ORIGINALS);
    }
}
