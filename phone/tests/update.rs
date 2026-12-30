//! The update from an app whose photos, places and decisions were on the server. Nothing gets lost, and nothing is
//! published twice.
#![allow(clippy::unwrap_used)]

mod common;

use std::{fs, time::Duration};

use common::{Backend, SIGN, png, until};
use pinhole::{
    app,
    review::{self, Answer, Command as Decision_},
    store::{self, places, users},
    work,
};
use pinhole_ai::{
    photo::{describe, hash},
    read,
};
use pinhole_api::{
    AskForWork, Decide, Decision, NewReading, PlaceAnswer, Taken, Ticket, TicketState,
};
use pinhole_core::places::{Element, overpass::Area};
use pinhole_phone::{
    ai::{Ai, Choice},
    decisions::{Act, Decided, Decisions},
    outbox::{Outbox, new_id},
    worker::{Command, News},
};

const WALK: &str = "0193f0c2-0000-7000-8000-000000000001";

/// What the server did for older apps.
struct Old<'a> {
    backend: &'a Backend,
    user: String,
}

impl<'a> Old<'a> {
    fn new(backend: &'a Backend) -> Self {
        let user = backend.runtime.block_on(async {
            let folder = backend.folder.path().join("server");
            let mut db = store::connect(&folder).await.unwrap();
            let user = users::by_name(&mut db, "Developer").await.unwrap().unwrap();
            app::put_walk(&backend.store, &user, WALK, None, 1)
                .await
                .unwrap();
            let area = Area {
                points: vec![(52.5, 52.5)],
                radius: 340,
                as_of: None,
                places: vec![Element {
                    object: "node/5".parse().unwrap(),
                    version: 1,
                    lat: 52.5,
                    lon: 52.5,
                    tags: [
                        ("shop".into(), "bakery".into()),
                        ("name".into(), "Bakkerij".into()),
                    ]
                    .into(),
                }],
                houses: None,
            };
            let mut tx = backend.store.write().await.unwrap();
            places::set_area(&mut tx, &app::new_id(), WALK, &area, app::now())
                .await
                .unwrap();
            tx.commit().await.unwrap();
            user
        });
        Self { backend, user }
    }

    /// Adds a photo, which is also on the phone.
    fn add(&self, shade: u8) -> String {
        let photo = png(shade);
        let at = Taken::of_photo(&photo).location().unwrap();
        let new = describe(&photo, at).unwrap();
        let folder = self.backend.files("phone").join("user-1/photos");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(format!("original-{}", hash(&photo))), &photo).unwrap();
        let added = app::add_photo(&self.backend.store, WALK, &new, 1);
        self.backend.runtime.block_on(added).unwrap().ticket_id
    }

    /// The same, and it is read and its place left to the mapper.
    fn read(&self, shade: u8) -> String {
        let id = self.add(shade);
        self.backend.runtime.block_on(async {
            let store = &self.backend.store;
            for _ in 0..2 {
                let ask = AskForWork {
                    phone: new_id(),
                    photos: vec![hash(&png(shade))],
                    reads: 1,
                    finds: 1,
                    ..AskForWork::default()
                };
                let budget = pinhole::config::Config::default().budget().unwrap();
                let models = Default::default();
                let work =
                    work::hand_out(store, &self.user, &ask, &budget, models, true, app::now());
                let task = work.await.unwrap().tasks.remove(0);
                let Some(photo) = &task.photo else {
                    work::found(store, &self.user, &task.id, None, 3)
                        .await
                        .unwrap();
                    continue;
                };
                let reading = NewReading {
                    photo_id: photo.id.clone(),
                    model: "m".into(),
                    prompt_version: 1,
                    schema_version: 1,
                    sent_sha256: "a".repeat(64),
                    sent_width: 1,
                    sent_height: 1,
                    facts: read::facts(SIGN).unwrap(),
                };
                work::read(store, &self.user, &task.id, &reading, 2)
                    .await
                    .unwrap();
            }
        });
        id
    }

    fn revision(&self, id: &str) -> i64 {
        self.backend.runtime.block_on(async {
            let mut tx = self.backend.store.read().await.unwrap();
            let sql = "SELECT revision FROM tickets WHERE id = ?1";
            sqlx::query_scalar(sql)
                .bind(id)
                .fetch_one(&mut *tx)
                .await
                .unwrap()
        })
    }

    /// A new place with this name.
    fn place(&self, id: &str, name: &str) {
        let answer = Answer {
            answer: PlaceAnswer::New,
            object: None,
            replaces: None,
            location: Some((52.5, 52.5)),
            kind: Some("shop=bakery".into()),
        };
        let store = &self.backend.store;
        let at = self.revision(id);
        let placed = review::answer_place(store, id, at.into(), &answer, 4);
        self.backend.runtime.block_on(placed).unwrap();
        self.name(id, name, None);
    }

    /// Returns the revision that it was decided at.
    fn name(&self, id: &str, name: &str, command: Option<&str>) -> i64 {
        let store = &self.backend.store;
        let at = self.revision(id);
        let command = Decision_ {
            id: command,
            expected_revision: at,
        };
        let accepted = Decision::Accepted;
        let decided = review::decide(store, id, command, "name", accepted, Some(name), 5);
        self.backend.runtime.block_on(decided).unwrap();
        at
    }

    fn done(&self, id: &str) {
        let store = &self.backend.store;
        let at = self.revision(id);
        let done = review::done(store, id, at.into(), 6);
        self.backend.runtime.block_on(done).unwrap();
        self.backend.wake.notify_one();
    }
}

fn state(tickets: &[Ticket], id: &str) -> Option<TicketState> {
    tickets
        .iter()
        .find(|ticket| ticket.id == id)
        .map(|ticket| ticket.state)
}

#[test]
fn everything_from_before_is_there_and_goes_on() {
    let backend = Backend::start(1.0);
    let world = &backend.world;
    let old = Old::new(&backend);
    // Nothing is sent before the update.
    world.change(|world| world.osm = 503);
    let sent = old.read(1);
    old.place(&sent, "Sent");
    old.done(&sent);
    world.change(|world| world.osm = 200);
    until("the first upload", || world.uploads() == 1);
    world.change(|world| world.osm = 503);

    let on_its_way = old.read(2);
    old.place(&on_its_way, "On its way");
    old.done(&on_its_way);
    let half = old.read(3);
    old.place(&half, "Draft");
    let skipped = old.read(4);
    let at = old.revision(&skipped);
    backend
        .runtime
        .block_on(review::skip(&backend.store, &skipped, at.into(), 7))
        .unwrap();
    let to_choose = old.read(5);
    let unread = old.add(6);

    // The mapper had chosen another name and "Publish" without a connection. The first one had arrived, and only
    // the answer was lost.
    let files = backend.files("phone");
    let decisions = Decisions::new(&files, 1);
    let first = new_id();
    let seen = old.name(&half, "Final", Some(&first));
    let decided = |order, id: &str, after: Option<&str>, act| Decided {
        id: id.into(),
        osm_id: 1,
        order,
        walk_id: WALK.into(),
        ticket_id: half.clone(),
        revision: seen,
        after: after.map(str::to_owned),
        act,
    };
    let name = Act::Decide(Decide {
        expected_revision: 0,
        key: "name".into(),
        decision: Decision::Accepted,
        value: Some("Final".into()),
    });
    decisions.save(&decided(1, &first, None, name)).unwrap();
    decisions
        .save(&decided(2, &new_id(), Some(&first), Act::Done))
        .unwrap();
    // A new photo had not reached the server at all.
    let outbox = Outbox::new(files.join("user-1/outbox"));
    outbox.add(WALK, &png(7)).unwrap();
    let pinhole = Choice {
        is_pinhole_on: true,
        first: Ai::Pinhole,
    };
    pinhole.save(&files, 1);

    // The update is opened without a connection first.
    world.change(|world| world.is_offline = true);
    let phone = backend.phone("phone");
    let is_partial = phone.hears("the new photo", |news| match news {
        News::Everything {
            walks, is_partial, ..
        } if walks.len() == 1 => Some(is_partial),
        _ => None,
    });
    assert!(is_partial, "the app knows that there is more");
    std::thread::sleep(Duration::from_millis(500));
    phone.stop();
    assert_eq!(
        decisions.waiting().unwrap().0.len(),
        2,
        "they wait for their ticket"
    );

    world.change(|world| world.is_offline = false);
    let phone = backend.phone("phone");
    let all = phone.until("everything", |all| all.len() == 7);
    assert_eq!(state(&all, &sent), Some(TicketState::Sent));
    assert_eq!(state(&all, &skipped), Some(TicketState::Skipped));
    assert_eq!(state(&all, &to_choose), Some(TicketState::NeedsChoice));
    let published = all.iter().find(|ticket| ticket.id == sent).unwrap();
    assert!(published.map_url.as_ref().unwrap().ends_with("/node/1001"));
    // OpenStreetMap is back. Each of the two goes there once.
    world.change(|world| world.osm = 200);
    let all = phone.until("both are sent", |all| {
        [&on_its_way, &half]
            .iter()
            .all(|id| state(all, id) == Some(TicketState::Sent))
    });
    assert_eq!(all.len(), 7);
    let uploads = world.get(|world| world.uploads.clone());
    let with = |name: &str| {
        uploads
            .iter()
            .filter(|upload| upload.contains(name))
            .count()
    };
    assert_eq!(
        (
            with("On its way"),
            with("Final"),
            with("Draft"),
            uploads.len()
        ),
        (1, 1, 0, 3)
    );
    // What was not read yet is read here, and so is the new one.
    phone.until("the rest is read", |all| {
        all.iter().all(|ticket| ticket.photos[0].read_by.is_some())
    });
    assert_eq!(world.questions(), 2);
    assert_ne!(state(&all, &unread), None);

    let exports = || {
        let is_it = |path: &&String| path.ends_with("/export");
        world.get(|world| world.paths.iter().filter(is_it).count())
    };
    let before = exports();
    // It is fetched only once. The server's copy is still there, and nobody looks at it any more.
    phone.act(
        all.iter().find(|ticket| ticket.id == to_choose).unwrap(),
        Act::Remove,
    );
    phone.until("one less", |all| all.len() == 6);
    phone.stop();
    let phone = backend.phone("phone");
    phone.until("the same", |all| all.len() == 6);
    phone.send(Command::Visible(true));
    std::thread::sleep(Duration::from_millis(500));
    phone.until("the same", |all| all.len() == 6);
    assert_eq!(exports(), before);
    assert_eq!(backend.number("SELECT count(*) FROM tickets"), 6);
}

#[test]
fn a_second_phone_gets_the_places_without_their_pictures() {
    let backend = Backend::start(1.0);
    let old = Old::new(&backend);
    let read = old.read(1);
    let unread = old.add(2);
    let other = backend.phone("other");
    let all = other.until("both", |all| all.len() == 2);
    assert_eq!(state(&all, &read), Some(TicketState::NeedsChoice));
    std::thread::sleep(Duration::from_secs(1));
    // It cannot read what it does not have, and Android need not keep it awake for that.
    assert_eq!(backend.world.questions(), 0);
    until("nothing to do", || other.transfer.now().packed() == 0);
    // Adding the photo here brings its picture to the place that is there.
    other.add(2..3);
    let all = other.until("it is read", |all| {
        all.iter()
            .any(|ticket| ticket.id == unread && ticket.photos[0].read_by.is_some())
    });
    assert_eq!(all.len(), 2);
}
