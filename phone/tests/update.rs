//! The update from an app whose photos, places and decisions were on the server. Nothing gets lost, and nothing is
//! published twice.
#![allow(clippy::unwrap_used)]

mod common;

use std::{fs, time::Duration};

use common::{Backend, png, until};
use pinhole_ai::photo::hash;
use pinhole_api::{Decide, Decision, Ticket, TicketState};
use pinhole_phone::{
    decisions::{Act, Decided, Decisions},
    outbox::{Outbox, new_id},
    worker::{Command, News},
};

const WALK: &str = "0193f0c2-0000-7000-8000-000000000001";

/// Gives the server what it had for this mapper, and their phone the pictures of the same photos.
fn before(backend: &Backend) {
    let rows = include_str!("../../tests/data/before.sql");
    let user = "(SELECT id FROM users WHERE osm_id = 1)";
    let rows = rows.replace("'the-user'", user);
    backend.change(format!(
        "PRAGMA defer_foreign_keys = ON; BEGIN; {rows}; COMMIT;"
    ));
    let folder = backend.files("phone").join("user-1/photos");
    fs::create_dir_all(&folder).unwrap();
    for shade in 1..=6 {
        let photo = png(shade);
        fs::write(folder.join(format!("original-{}", hash(&photo))), &photo).unwrap();
    }
}

fn all_uploads(backend: &Backend) -> Vec<String> {
    let osm = backend.osm.lock();
    let all = osm.changesets.iter().flat_map(|one| one.uploads.clone());
    all.collect()
}

/// A ticket in there, or a decision.
fn id(n: u32) -> String {
    format!("0193f0c2-0000-7000-8000-000000000{n}")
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
    before(&backend);
    let [sent, on_its_way, half, skipped, to_choose, unread] =
        [101, 102, 103, 104, 105, 106].map(id);
    // Nothing is sent before the update.
    backend.osm.lock().status = Some(503);

    // The mapper had chosen another name and "Publish" without a connection. The first one had arrived, and only
    // the answer was lost.
    let files = backend.files("phone");
    let decisions = Decisions::new(&files);
    let first = id(201);
    let decided = |order, id: &str, after: Option<&str>, act| Decided {
        id: id.into(),
        osm_id: 1,
        order,
        walk_id: WALK.into(),
        ticket_id: half.clone(),
        revision: 5,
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
    // That app had a folder for each mapper.
    fs::rename(
        files.join("library/decisions"),
        files.join("user-1/decisions"),
    )
    .unwrap();
    fs::remove_dir_all(files.join("library")).unwrap();
    // A new photo had not reached the server at all.
    let outbox = Outbox::new(files.join("user-1/outbox"));
    outbox.add(WALK, &png(7)).unwrap();
    let choice = r#"{"is_pinhole_on":true,"first":"pinhole"}"#;
    fs::write(files.join("user-1/ai.json"), choice).unwrap();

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
    backend.osm.lock().status = None;
    // The server would try again by itself, some minutes later.
    backend.wake.notify_one();
    let all = phone.until("both are sent", |all| {
        [&on_its_way, &half]
            .iter()
            .all(|id| state(all, id) == Some(TicketState::Sent))
    });
    assert_eq!(all.len(), 7);
    let uploads = all_uploads(&backend);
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
        (1, 1, 0, 2)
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
    before(&backend);
    let (to_choose, unread) = (id(105), id(106));
    let other = backend.phone("other");
    let all = other.until("all", |all| all.len() == 6);
    assert_eq!(state(&all, &to_choose), Some(TicketState::NeedsChoice));
    std::thread::sleep(Duration::from_secs(1));
    // It cannot read what it does not have, and Android need not keep it awake for that.
    assert_eq!(backend.world.questions(), 0);
    until("nothing to do", || other.transfer.now().packed() == 0);
    // Adding the photo here brings its picture to the place that is there.
    other.add(6..7);
    let all = other.until("it is read", |all| {
        all.iter()
            .any(|ticket| ticket.id == unread && ticket.photos[0].read_by.is_some())
    });
    assert_eq!(all.len(), 6);
}

/// Which names went to the map in whose name.
fn published(backend: &Backend) -> Vec<(i64, String)> {
    let osm = backend.osm.lock();
    let names = |upload: &String| {
        let (_, rest) = upload.split_once("k=\"name\" v=\"")?;
        Some(rest.split_once('"')?.0.to_owned())
    };
    let all = osm.changesets.iter().flat_map(|one| {
        let names = one.uploads.iter().filter_map(names);
        names.map(|name| (one.uid, name))
    });
    let mut all: Vec<_> = all.collect();
    all.sort();
    all
}

/// Changeset 5002, whose upload had arrived without an answer.
fn uncertain_one(backend: &Backend) {
    let mut osm = backend.osm.lock();
    let upload = r#"<osmChange version="0.6"><create><node id="1002" version="1" lat="52.5" lon="52.5">
        <tag k="shop" v="tea"/><tag k="name" v="Uncertain by Anna"/></node></create></osmChange>"#;
    for (uploads, is_open) in [(vec![], false), (vec![upload.to_owned()], false)] {
        osm.changesets.push(common::osm::Changeset {
            uid: 42,
            created_at: "2026-12-31T06:00:00Z".into(),
            tags: Default::default(),
            is_open,
            document: String::new(),
            uploads,
            bodies: Vec::new(),
        });
    }
}

/// What the app before this one left, see tests/data/phones/README.md. She was signed in with a plan.
#[test]
fn a_mapper_goes_on_after_the_update_without_signing_in() {
    let backend = Backend::start(1.0);
    uncertain_one(&backend);
    backend.osm.lock().tokens.insert("token-42-0".into(), 42);
    let credentials = backend.restore("phone", "mapper");
    let phone = backend.open("phone", credentials.clone());
    phone.publishes_for(42, true);
    let sent = |all: &[Ticket]| {
        let is_sent = |ticket: &&Ticket| ticket.state == TicketState::Sent;
        all.iter().filter(is_sent).count()
    };
    let all = phone.until("both that were on their way", |all| sent(all) == 3);
    assert_eq!(all.len(), 5);
    let only_once = [
        (42, "Uncertain by Anna".to_owned()),
        (42, "Waiting by Anna".to_owned()),
    ];
    assert_eq!(published(&backend), only_once);
    let plan = phone.chatgpt.plan().unwrap();
    assert_eq!(
        (plan.email.as_str(), plan.stop),
        ("someone@example.org", None)
    );
    let old = credentials.read_account("me.ascrazy.pinhole.chatgpt", "user-42");
    assert!(old.unwrap().is_none());
    // Nobody had to ask our server for anything.
    let asked = backend.world.get(|world| world.paths.clone());
    assert!(
        asked.iter().all(|path| path.ends_with("/servers")),
        "{asked:?}"
    );
    phone.stop();
    let phone = backend.open("phone", credentials);
    phone.until("the same", |all| all.len() == 5 && sent(all) == 3);
    assert_eq!(published(&backend), only_once);
}

/// The developer was signed in, after Anna. "Publish" counts that they tapped right before the app was closed.
#[test]
fn everyone_who_used_a_phone_publishes_only_their_own() {
    let backend = Backend::start(1.0);
    uncertain_one(&backend);
    backend.osm.lock().tokens.insert("token-1-1".into(), 1);
    let credentials = backend.restore("phone", "two-mappers");
    let phone = backend.open("phone", credentials);
    phone.publishes_for(1, true);
    let is = |all: &[Ticket], state| all.iter().filter(|one| one.state == state).count();
    // Hers that may have arrived is looked up, too. The other one waits for her.
    let all = phone.until("theirs", |all| {
        is(all, TicketState::Sent) == 4 && is(all, TicketState::Ready) == 1
    });
    assert_eq!(all.len(), 7);
    let mut expected = vec![
        (1, "Held by the developer".to_owned()),
        (1, "Waiting by the developer".to_owned()),
        (42, "Uncertain by Anna".to_owned()),
    ];
    assert_eq!(published(&backend), expected);
    let waits = all
        .iter()
        .find(|one| one.state == TicketState::Ready)
        .unwrap();
    let words = waits.problem.as_ref().unwrap();
    assert!(pinhole_core::words::is_other_account(words), "{words}");
    backend.osm.lock().who = (42, "Anna".into());
    phone.sign_in(&backend.osm);
    phone.until("hers", |all| is(all, TicketState::Sent) == 5);
    expected.push((42, "Waiting by Anna".to_owned()));
    assert_eq!(published(&backend), expected);
}

#[test]
fn someone_who_had_signed_out_finds_everything_again() {
    let backend = Backend::start(1.0);
    for (state, count) in [("signed-out", 8), ("guest", 2)] {
        let credentials = backend.restore(state, state);
        let phone = backend.open(state, credentials);
        phone.publishes_for(0, false);
        phone.until("all", |all| all.len() == count);
        phone.stop();
        assert_eq!(backend.osm.lock().uploads(), 0, "nobody is signed in");
    }
}

/// The app before this one had a switch for Pinhole AI.
#[test]
fn whoever_had_pinhole_ai_off_is_disconnected_from_it() {
    for (is_on, had_everything) in [(true, true), (false, true), (false, false)] {
        let backend = Backend::start(1.0);
        before(&backend);
        let credentials = backend.restore("phone", "guest");
        let files = backend.files("phone");
        // Without the pictures of what the server has.
        fs::remove_dir_all(files.join("user-1")).unwrap();
        fs::rename(files.join("user-0"), files.join("user-1")).unwrap();
        let choice = format!(r#"{{"is_pinhole_on":{is_on},"first":"pinhole"}}"#);
        fs::write(files.join("user-1/ai.json"), choice).unwrap();
        if had_everything {
            let db = rusqlite::Connection::open(files.join("user-1/pinhole.db")).unwrap();
            db.execute("INSERT INTO notes VALUES ('imported', 'yes')", [])
                .unwrap();
            db.execute("INSERT INTO notes VALUES ('knows changesets', 'yes')", [])
                .unwrap();
        }
        let session = backend.session();
        pinhole_phone::session::save(&credentials, &session).unwrap();
        let phone = backend.open("phone", credentials.clone());
        let name = phone.hears("Pinhole AI", |news| match news {
            News::Accounts { pinhole, .. } => Some(pinhole),
            _ => None,
        });
        assert_eq!(name.is_some(), is_on);
        // What the server had comes anyway, once.
        // One of their photos is among those of the server.
        let count = if had_everything { 2 } else { 7 };
        phone.until("all", |all| all.len() == count);
        if !is_on {
            until("the session is over", || {
                backend.number("SELECT count(*) FROM sessions") == 0
            });
            assert!(
                pinhole_phone::session::load(&credentials)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(backend.world.questions(), 0);
        }
        phone.stop();
        let phone = backend.open("phone", credentials);
        phone.until("the same", |all| all.len() == count);
    }
}

/// From before phones kept everything, and without a session. Our server is only asked for that.
#[test]
fn signing_in_to_publish_fetches_once_what_the_server_had() {
    let backend = Backend::start(1.0);
    before(&backend);
    let credentials = backend.restore("phone", "guest");
    let files = backend.files("phone");
    fs::remove_dir_all(files.join("user-1")).unwrap();
    fs::rename(files.join("user-0"), files.join("user-1")).unwrap();
    backend.connect_as("phone", 1, "Developer");
    let phone = backend.open("phone", credentials.clone());
    phone.publishes_for(1, false);
    phone.until("two", |all| all.len() == 2);
    backend.osm.lock().who = (1, "Developer".into());
    phone.sign_in(&backend.osm);
    let pinhole = phone.hears("the connection", |news| match news {
        News::Accounts {
            is_signed_in: true,
            pinhole,
            ..
        } => Some(pinhole),
        _ => None,
    });
    assert_eq!(pinhole, None, "that is another connection");
    phone.until("all", |all| all.len() == 7);
    // Only the one of the tests is left.
    until("the session is over", || {
        backend.number("SELECT count(*) FROM sessions") == 1
    });
    let exports = || {
        let is_it = |path: &&String| path.ends_with("/export");
        backend
            .world
            .get(|world| world.paths.iter().filter(is_it).count())
    };
    assert_eq!(exports(), 1);
    phone.send(Command::SignOut);
    phone.publishes_for(0, false);
    phone.sign_in(&backend.osm);
    phone.publishes_for(1, true);
    phone.stop();
    let phone = backend.open("phone", credentials);
    phone.until("the same", |all| all.len() == 7);
    assert_eq!(exports(), 1);
}
