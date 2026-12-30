//! The update from an app whose photos, places and decisions were on the server. Nothing gets lost, and nothing is
//! published twice.
#![allow(clippy::unwrap_used)]

mod common;

use std::{fs, time::Duration};

use common::{Backend, png, until};
use pinhole_ai::photo::hash;
use pinhole_api::{Decide, Decision, Ticket, TicketState};
use pinhole_phone::{
    ai::{Ai, Choice},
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
    let decisions = Decisions::new(&files, 1);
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
