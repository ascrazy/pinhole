//! The update from older apps. Nothing gets lost, and nothing is published twice.
#![allow(clippy::unwrap_used)]

mod common;

use std::fs;

use common::{Backend, OLD_SESSIONS, sign_in_as_before, until};
use pinhole_core::data::{Ticket, TicketState};
use pinhole_phone::{
    decisions::{Act, Decided, Decisions},
    outbox::new_id,
};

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

/// With an older app, Pinhole AI needed an account. What is left of that is forgotten, and no photo goes to the AI
/// before the mapper agrees again.
#[test]
fn a_session_from_before_is_forgotten_and_the_photos_stay() {
    let backend = Backend::start(1.0);
    let credentials = backend.restore("phone", "guest");
    let files = backend.files("phone");
    fs::rename(files.join("user-0"), files.join("user-1")).unwrap();
    sign_in_as_before(&credentials);
    // About a photo that only the server had.
    let lost = Decided {
        id: new_id(),
        osm_id: 1,
        order: 1,
        walk_id: "w".into(),
        ticket_id: new_id(),
        revision: 1,
        after: None,
        act: Act::Skip,
    };
    Decisions::new(&files).save(&lost).unwrap();
    fs::rename(
        files.join("library/decisions"),
        files.join("user-1/decisions"),
    )
    .unwrap();
    fs::remove_dir_all(files.join("library")).unwrap();
    let phone = backend.open("phone", credentials.clone());
    // They were signed in, but have not given this phone a permission yet.
    phone.publishes_for(1, false);
    phone.until("all", |all| all.len() == 2);
    until("the decision is over", || {
        Decisions::new(&files).waiting().unwrap().0.is_empty()
    });
    for service in OLD_SESSIONS {
        assert!(credentials.read(service).unwrap().is_none(), "{service}");
    }
    phone.stop();
    let phone = backend.open("phone", credentials);
    phone.has_pinhole(false);
    phone.until("the same", |all| all.len() == 2);
    assert_eq!(backend.world.questions(), 0);
    let asked = backend.world.get(|world| world.paths.clone());
    assert!(
        asked.iter().all(|path| path.ends_with("/servers")),
        "{asked:?}"
    );
}
