//! Sends what the mapper has published to OpenStreetMap, one place after the other, and reads what they have
//! changed there. How it is sent, and why never twice, is in `pinhole_core::send` and in docs/publishing.md.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender as Channel, channel},
    },
    thread,
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use pinhole_core::data::{Edit, EditSource, ObjectId};
use pinhole_core::{
    edits,
    osm::{self, Object, Osm, history::History},
    places::Element,
    record::{CHANGED, Record, SentBy},
    remote::RemoteError,
    send::{Journal, Outcome, REJECTED, SendError, Sender, Unfinished, Unsaved},
    words,
};

use crate::{
    background::Transfer,
    cache,
    connection::{Connection, Service},
    edits::{Answer, Wish},
    library,
    local::{self, Local, now_ms},
    osm::{Site, Wire, done, signature},
    photos::Photos,
    worker::{Home, News, Nudge, Tell},
};

const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(10 * 60);
/// How often to look whether a changeset has closed itself that the phone may not close.
const UNTIL_CLOSED: Duration = Duration::from_secs(5 * 60);

/// OpenStreetMap does not let the account edit, whatever it is signed in with.
const BLOCKED: &str = "blocked";

#[derive(Default)]
struct Shared {
    is_over: AtomicBool,
    /// OpenStreetMap does not accept the token any more.
    is_refused: AtomicBool,
}

pub struct Publisher {
    orders: Channel<()>,
    wishes: Channel<Vec<Wish>>,
    shared: Arc<Shared>,
}

struct Desk {
    /// Who is connected to OpenStreetMap, or was the last time. Only what they have published goes out.
    osm_id: i64,
    site: Site,
    /// None if nobody is connected. Then the phone only finds out what became of earlier uploads.
    token: Option<String>,
    osm: Osm<Wire>,
    /// Without a permission. It is enough to find out about the uploads of others.
    reads: Osm<Wire>,
    made_with: String,
    local: Arc<Local>,
    photos: Photos,
    connection: Arc<Connection>,
    transfer: Arc<Transfer>,
    nudge: Nudge,
    tell: Tell,
    shared: Arc<Shared>,
    /// OpenStreetMap wants to be left alone until then, whatever the mapper does.
    rests_until: Option<Instant>,
}

/// Why it does not go on now.
enum Stop {
    Failed(SendError),
    /// The token is over.
    Refused,
}

impl From<local::Error> for Stop {
    fn from(error: local::Error) -> Self {
        Self::Failed(unsaved(error).into())
    }
}

fn unsaved(error: impl ToString) -> Unsaved {
    Unsaved(error.to_string())
}

impl Publisher {
    /// For whoever is connected to OpenStreetMap, or for nobody. The threads end soon after this is dropped.
    pub fn start(
        home: &Home,
        osm_id: i64,
        token: Option<String>,
        local: &Arc<Local>,
        photos: &Photos,
        nudge: &Nudge,
    ) -> Self {
        let (orders, inbox) = channel();
        let (wishes, wanted) = channel();
        let shared = Arc::<Shared>::default();
        let desk = Desk {
            osm_id,
            osm: home.osm.editor(token.as_deref().unwrap_or_default()),
            reads: home.osm.editor(""),
            site: home.osm.clone(),
            token,
            made_with: signature(),
            local: Arc::clone(local),
            photos: photos.clone(),
            connection: Arc::clone(&home.connection),
            transfer: Arc::clone(&home.transfer),
            nudge: Arc::clone(nudge),
            tell: Arc::clone(&home.tell),
            shared: Arc::clone(&shared),
            rests_until: None,
        };
        thread::spawn(move || desk.run(&inbox));
        if osm_id != crate::owner::GUEST {
            let reader = Reader {
                osm_id,
                site: home.osm.url.clone(),
                history: home.osm.history(),
                file: edits_file(&home.cache, osm_id),
                local: Arc::clone(local),
                tell: Arc::clone(&home.tell),
                shared: Arc::clone(&shared),
            };
            thread::spawn(move || reader.run(&wanted));
        }
        Self {
            orders,
            wishes,
            shared,
        }
    }

    /// There is probably something to send, or it may work now.
    pub fn look(&self) {
        #[expect(clippy::let_underscore_must_use, reason = "the permission is over")]
        let _ = self.orders.send(());
    }

    /// Whether the mapper has to sign in again.
    pub fn is_refused(&self) -> bool {
        self.shared.is_refused.load(Ordering::Relaxed)
    }

    /// All that the pages about the mapper's edits want now, most urgent first.
    pub fn want_edits(&self, wishes: Vec<Wish>) {
        #[expect(clippy::let_underscore_must_use, reason = "nobody is signed in")]
        let _ = self.wishes.send(wishes);
    }
}

impl Drop for Publisher {
    fn drop(&mut self) {
        self.shared.is_over.store(true, Ordering::Relaxed);
        self.look();
    }
}

impl Desk {
    fn run(mut self, inbox: &Receiver<()>) {
        let mut next = Some(Instant::now());
        let mut pause = FIRST_PAUSE;
        loop {
            let next_or_rest = next.map(|at| self.rests_until.map_or(at, |rest| rest.max(at)));
            let ordered = match next_or_rest {
                Some(at) => {
                    match inbox.recv_timeout(at.saturating_duration_since(Instant::now())) {
                        Ok(()) => true,
                        Err(RecvTimeoutError::Timeout) => false,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                None => match inbox.recv() {
                    Ok(()) => true,
                    Err(_) => return,
                },
            };
            if self.shared.is_over.load(Ordering::Relaxed) {
                return;
            }
            if ordered {
                pause = FIRST_PAUSE;
                next = Some(Instant::now());
                if self.rests_until.is_some_and(|rest| rest > Instant::now()) {
                    // Android need not keep the app awake for that.
                    self.transfer.sending_fails();
                }
                continue;
            }
            self.rests_until = None;
            let start = Instant::now();
            next = match self.send_all() {
                Ok(wait) => {
                    if self.connection.works(Service::OpenStreetMap) {
                        (self.nudge)();
                    }
                    self.transfer.sending_works();
                    pause = FIRST_PAUSE;
                    wait.map(|wait| Instant::now() + wait)
                }
                Err(Stop::Refused) => {
                    self.shared.is_refused.store(true, Ordering::Relaxed);
                    (self.nudge)();
                    return;
                }
                Err(Stop::Failed(error)) => {
                    // An answer, even a bad one, means that there is a connection.
                    if error.status().is_none() && !matches!(error, SendError::Unsaved(_)) {
                        let why = error.detail();
                        self.connection.fails(Service::OpenStreetMap, start, &why);
                    } else {
                        self.connection.works(Service::OpenStreetMap);
                    }
                    self.transfer.sending_fails();
                    (self.nudge)();
                    self.rests_until = error.wait().map(|wait| Instant::now() + wait);
                    let wait = pause;
                    pause = (pause * 2).min(LONGEST_PAUSE);
                    Some(Instant::now() + wait)
                }
            };
        }
    }

    /// Whether this edit may go out now: in the name of its author, and of nobody else.
    fn may_send(&self, record: &Record) -> bool {
        let author = record.on_its_way().and_then(|sending| sending.author);
        self.token.is_some() && author == Some(self.osm_id)
    }

    /// Sends all there is, in the order in which it was published, up to the first problem that the others would
    /// have as well. Says when to look again, if there is a reason.
    fn send_all(&self) -> Result<Option<Duration>, Stop> {
        let mut ready = self.local.each(|record| {
            let sending = record.on_its_way()?;
            let is_ours = sending.by == SentBy::Phone;
            // Without its author, there is nothing to do for what was never uploaded.
            let is_possible = self.may_send(record) || sending.changeset.is_some();
            (is_ours && is_possible).then(|| record.clone())
        });
        ready.sort_by(|a, b| (a.updated_at, &a.id).cmp(&(b.updated_at, &b.id)));
        let mut again = None;
        while !ready.is_empty() {
            if self.shared.is_over.load(Ordering::Relaxed) {
                return Ok(None);
            }
            let record = ready.remove(0);
            use crate::diagnostics::{Attempt, Outcome as Status, Stage};
            let attempt = Attempt::begin(Stage::Publish);
            let Err(error) = self.send(&record) else {
                attempt.end(Status::Ok);
                continue;
            };
            attempt.end(if error.is_final() {
                Status::Rejected
            } else {
                Status::Failed
            });
            if !self.may_send(&record) {
                // The next one can be another case.
                self.waits(&record, &error)?;
                again = Some(UNTIL_CLOSED);
                continue;
            }
            if error.is_final() {
                // It would wait forever, and nothing of it is on the map.
                if record.removes {
                    self.stays(&record, REJECTED)?;
                    continue;
                }
                self.change(&record.id, |record| record.refused(REJECTED, now_ms()))?;
                continue;
            }
            self.waits(&record, &error)?;
            for other in ready.iter().filter(|other| self.may_send(other)) {
                let code = match code(&error) {
                    "uncertain" => "unavailable",
                    code => code,
                };
                self.change(&other.id, |record| record.waits(Some(code)))?;
            }
            return Err(if error.status() == Some(401) {
                Stop::Refused
            } else {
                Stop::Failed(error)
            });
        }
        Ok(again)
    }

    fn waits(&self, record: &Record, error: &SendError) -> local::Result<()> {
        self.change(&record.id, |record| record.waits(Some(code(error))))
    }

    /// A place could not be removed. The mapper entered nothing that could get lost, so they only hear of it, and can
    /// start again from the map.
    fn stays(&self, record: &Record, why: &str) -> local::Result<()> {
        self.local.remove(&record.id)?;
        if let Some(place) = &record.object {
            (self.tell)(News::NotRemoved(place.clone(), words::why_not_removed(why)));
        }
        (self.nudge)();
        Ok(())
    }

    fn change(&self, id: &str, step: impl FnOnce(&mut Record)) -> local::Result<()> {
        let changed = self.local.change(id, |record| {
            step(record);
            Ok(())
        });
        match changed {
            Err(local::Trouble::Failed(error)) => return Err(error),
            Err(local::Trouble::Gone | local::Trouble::Refused(_)) => {}
            Ok(_) => (self.nudge)(),
        }
        Ok(())
    }

    fn send(&self, record: &Record) -> Result<Outcome, SendError> {
        let Some(sending) = record.on_its_way() else {
            return Ok(Outcome::Nothing);
        };
        let may_send = self.may_send(record);
        let sender = Sender {
            osm: if may_send { &self.osm } else { &self.reads },
            journal: &Page { desk: self, record },
            payload: &sending.payload,
            mapper: self.osm_id,
            made_with: &self.made_with,
        };
        let before = sending.changeset.map(|changeset| Unfinished {
            upload: (),
            changeset: Some(changeset),
        });
        match &before {
            before if may_send => done(sender.send(before.as_ref())),
            // Only to find out what became of it.
            Some(before) => done(sender.look_up(before)).map(|_| Outcome::Nothing),
            None => Ok(Outcome::Nothing),
        }
    }
}

/// What is stored with a ticket that waits, for the mapper.
fn code(error: &SendError) -> &'static str {
    match error {
        SendError::Uncertain(_) => error.code(),
        // It is blocked, or has to look at the terms. Signing in again would not help.
        _ if error.status() == Some(403) => BLOCKED,
        _ => error.code(),
    }
}

/// Takes in that an edit is back, and how the place is on the map now.
fn came_back(
    local: &Local,
    record: &Record,
    why: &str,
    there: Option<&Element>,
) -> local::Result<()> {
    let seen = record.object.as_ref().map(|object| object.object);
    let gone = seen.filter(|_| there.is_none() && why == CHANGED);
    // What the map says now comes first. If the app is stopped in between, it is asked again.
    local.change_areas(gone, there)?;
    let id = record.sending.as_ref().map(|sending| sending.id.clone());
    let changed = local.change(&record.id, |record| {
        if record.on_its_way().map(|sending| &sending.id) == id.as_ref() {
            record.check_again(there, why, now_ms());
        }
        Ok(())
    });
    match changed {
        Err(local::Trouble::Failed(error)) => Err(error),
        _ => Ok(()),
    }
}

/// Takes in that an edit is on the map.
fn is_there(
    local: &Local,
    photos: &Photos,
    record: &Record,
    url: Option<String>,
    there: Option<&Element>,
) -> local::Result<()> {
    let payload = record.sending.as_ref().map(|sending| &sending.payload);
    let replaced = payload.and_then(|payload| payload.replaces.as_ref());
    let removed = payload.filter(|payload| payload.removes && there.is_none());
    let removed = removed.and_then(|payload| payload.object);
    local.change_areas(replaced.map(|old| old.object).or(removed), there)?;
    if record.walk_id == pinhole_core::record::WITHOUT_PHOTO {
        // There is no photo that it would belong to.
        return local.remove(&record.id);
    }
    let changed = local.change(&record.id, |record| {
        record.sent(url, now_ms());
        Ok(())
    });
    if let Err(local::Trouble::Failed(error)) = changed {
        return Err(error);
    }
    // Nobody reads it any more, so the large copy is enough.
    for photo in &record.photos {
        photos.was_read(&photo.sha256);
    }
    Ok(())
}

/// Where it is written down how one edit gets on: in its ticket.
struct Page<'a> {
    desk: &'a Desk,
    record: &'a Record,
}

impl Page<'_> {
    /// OpenStreetMap does not say where an outline is.
    fn element(&self, object: &Object) -> Element {
        let seen = self.record.object.as_ref();
        let position = seen.map(|seen| (seen.lat, seen.lon));
        object.element(position.or(self.record.location).unwrap_or_default())
    }

    /// Everything on the map that this edit has changed. OpenStreetMap does not always say what is there now.
    fn changed(&self, there: Option<&Element>) -> Vec<ObjectId> {
        let payload = self.record.sending.as_ref().map(|sending| &sending.payload);
        let known = payload.and_then(|payload| payload.object);
        let replaced = payload.and_then(|payload| payload.replaces.as_ref());
        let there = there.map(|there| there.object).or(known);
        there
            .into_iter()
            .chain(replaced.map(|old| old.object))
            .collect()
    }
}

impl Journal for Page<'_> {
    type Upload = ();

    /// Until something is uploaded, there is nothing to remember.
    async fn begin(&self, _: &str) -> Result<(), Unsaved> {
        Ok(())
    }

    async fn goes_into(&self, (): &(), changeset: i64) -> Result<(), Unsaved> {
        let id = self.record.sending.as_ref().map(|sending| &sending.id);
        let id = id.map(String::as_str).unwrap_or_default();
        let written = self.desk.local.goes_into(&self.record.id, id, changeset);
        written.map_err(unsaved)
    }

    async fn failed(&self, (): &(), _: &str) -> Result<(), Unsaved> {
        let id = self
            .record
            .sending
            .as_ref()
            .map(|sending| sending.id.clone());
        let change = |record: &mut Record| {
            record.goes_into(&id.unwrap_or_default(), None);
        };
        self.desk.change(&self.record.id, change).map_err(unsaved)
    }

    async fn arrived(&self, upload: Option<&()>, object: Option<&Object>) -> Result<(), Unsaved> {
        let there = object.map(|object| self.element(object));
        let url = object.map(|object| osm::page(&self.desk.site.url, object.name()));
        let (local, photos) = (&self.desk.local, &self.desk.photos);
        is_there(local, photos, self.record, url, there.as_ref()).map_err(unsaved)?;
        // What was there already is as old as before. A place that somebody else has removed is gone as well.
        if upload.is_some() || self.record.removes {
            (self.desk.tell)(News::Published(self.changed(there.as_ref())));
        }
        (self.desk.nudge)();
        Ok(())
    }

    async fn back(&self, object: Option<&Object>, why: &'static str) -> Result<(), Unsaved> {
        let there = object.map(|object| self.element(object));
        if self.record.removes {
            let gone = self.record.object.as_ref().map(|object| object.object);
            let gone = gone.filter(|_| there.is_none() && why == CHANGED);
            let changed = self.desk.local.change_areas(gone, there.as_ref());
            let told = changed.and_then(|()| self.desk.stays(self.record, why));
            return told.map_err(unsaved);
        }
        let written = came_back(&self.desk.local, self.record, why, there.as_ref());
        written.map_err(unsaved)?;
        (self.desk.nudge)();
        Ok(())
    }

    async fn knows(&self, changeset: i64) -> Result<bool, Unsaved> {
        let known = self.desk.local.of_changeset(changeset);
        Ok(known.map_err(unsaved)?.is_some())
    }
}

/// Where the newest edits of a mapper are, to show them at once the next time.
pub fn edits_file(cache: &Path, osm_id: i64) -> PathBuf {
    library::folder(cache).join(format!("edits-{osm_id}.json"))
}

/// Reads what the mapper has changed on the map, for the pages about that. Everyone can read it, so that needs no
/// permission.
struct Reader {
    osm_id: i64,
    site: String,
    history: History<Wire>,
    file: PathBuf,
    local: Arc<Local>,
    tell: Tell,
    shared: Arc<Shared>,
}

impl Reader {
    fn run(self, wanted: &Receiver<Vec<Wish>>) {
        let mut wishes = Vec::new();
        let mut pause = FIRST_PAUSE;
        loop {
            // The newest list replaces the others.
            let news = if wishes.is_empty() {
                wanted.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                wanted.recv_timeout(Duration::ZERO)
            };
            match news {
                Ok(new) => {
                    wishes = new;
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {}
            }
            let wish: Wish = wishes[0].clone();
            let answer = self.answer(&wish);
            if self.shared.is_over.load(Ordering::Relaxed) {
                return;
            }
            if let Some(answer) = answer {
                wishes.remove(0);
                pause = FIRST_PAUSE;
                if let (Wish::Newest, Answer::Edits(Ok(edits))) = (&wish, &answer) {
                    cache::write_json(&self.file, edits);
                }
                (self.tell)(News::Edits(wish, answer));
                continue;
            }
            match wanted.recv_timeout(pause) {
                Ok(new) => wishes = new,
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {}
            }
            pause = (pause * 2).min(Duration::from_secs(60));
        }
    }

    /// What the mapper gets to see, also if it is a refusal. None without a connection, after which it is tried
    /// again.
    fn answer(&self, wish: &Wish) -> Option<Answer> {
        let page = |before: Option<DateTime<Utc>>| {
            let page = done(edits::page(&self.history, &self.site, self.osm_id, before));
            let page = page.map(|mut page| {
                page.edits.iter_mut().for_each(|edit| self.add_source(edit));
                page
            });
            told(page).map(Answer::Edits)
        };
        match wish {
            Wish::Newest => page(None),
            Wish::Before(time) => page(time.parse().ok()),
            Wish::Detail(id) => {
                let detail = done(edits::detail(&self.history, &self.site, self.osm_id, *id));
                let detail = told(detail)?.and_then(|detail| {
                    let mut detail = detail.ok_or("There is no such edit.")?;
                    self.add_source(&mut detail.edit);
                    Ok(Box::new(detail))
                });
                Some(Answer::Detail(detail))
            }
        }
    }

    /// Adds which photo an edit came from, if that is on this phone.
    fn add_source(&self, edit: &mut Edit) {
        let ticket = self.local.of_changeset(edit.id).ok().flatten();
        let record = ticket.and_then(|id| self.local.record(&id));
        edit.source = record.map(|record| EditSource {
            walk_id: record.walk_id,
            ticket_id: record.id,
        });
    }
}

fn told<T>(answer: Result<T, RemoteError>) -> Option<Result<T, String>> {
    match answer {
        Ok(answer) => Some(Ok(answer)),
        Err(error) if error.status.is_none() => None,
        Err(_) => Some(Err("OpenStreetMap did not answer.".into())),
    }
}
