//! Everything between adding a photo and publishing it, which the phone does by itself: without an account, without
//! an AI, without a connection, and however often Android ends the app.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    fs,
    time::{Duration, Instant},
};

use common::{Backend, Phone, png, until};
use pinhole::store::{self, users};
use pinhole_ai::chatgpt::READS;
use pinhole_api::{
    AnswerPlace, Decide, Decision, Location, PlaceAnswer, ReadingState, Ticket, TicketState,
};
use pinhole_phone::{
    ai::{Ai, Choice},
    decisions::{Act, Decided, Decisions},
    edits::{Answer, Wish},
    outbox::{Outbox, new_id},
    owner::GUEST,
    session::{self, Trouble},
    worker::{Command, LeftOut, News},
};
use rune::{FileHandle, credentials::Credentials};

fn bakery() -> Act {
    Act::Place(AnswerPlace {
        expected_revision: 0,
        answer: PlaceAnswer::Same,
        object: Some("node/5".parse().unwrap()),
        replaces: None,
        location: None,
        kind: None,
    })
}

fn new_place(kind: Option<&str>) -> Act {
    Act::Place(AnswerPlace {
        expected_revision: 0,
        answer: PlaceAnswer::New,
        object: None,
        replaces: None,
        location: Some(Location {
            lat: 52.5,
            lon: 52.5,
        }),
        kind: kind.map(str::to_owned),
    })
}

fn write(key: &str, value: &str) -> Act {
    Act::Decide(Decide {
        expected_revision: 0,
        key: key.into(),
        decision: Decision::Accepted,
        value: Some(value.into()),
    })
}

fn value<'a>(ticket: &'a Ticket, key: &str) -> Option<&'a str> {
    let change = ticket.changes.iter().find(|change| change.key == key)?;
    change.value.as_deref()
}

/// Waits until what is around the photos is known, which comes by itself.
fn until_mapped(phone: &Phone, ticket: &Ticket) {
    phone.send(Command::Places(ticket.id.clone()));
    phone.hears("the places", |news| match news {
        News::Places(id, places) if id == ticket.id && !places.places.is_empty() => Some(()),
        _ => None,
    });
}

/// Does what the browser does, up to the address that opens the app.
fn sign_in(phone: &Phone, backend: &Backend, ticket_id: Option<&str>) -> String {
    phone.send(Command::SignIn(ticket_id.map(str::to_owned)));
    let page = phone.hears("the page", |news| match news {
        News::Browse(page) => Some(page),
        _ => None,
    });
    let agent = ureq::Agent::config_builder().max_redirects(0).build();
    let agent: ureq::Agent = agent.into();
    let reply = agent.get(&page).call().unwrap();
    let next = reply.headers()["location"].to_str().unwrap().to_owned();
    let state = next.split_once("state=").unwrap().1;
    let state = state.split('&').next().unwrap();
    let callback = format!(
        "http://{}/auth/callback?code=x&state={state}",
        backend.address
    );
    let mut reply = agent.get(callback).call().unwrap();
    let page = reply.body_mut().read_to_string().unwrap();
    let link = page.split_once("<a href=\"").unwrap().1;
    link.split_once('"').unwrap().0.replace("&amp;", "&")
}

fn invite(backend: &Backend, name: &str) {
    backend.runtime.block_on(async {
        let folder = backend.folder.path().join("server");
        let mut db = store::connect(&folder).await.unwrap();
        users::invite(&mut db, name, 1).await.unwrap();
    });
}

fn belongs_to(phone: &Phone, osm_id: i64, is_signed_in: bool) {
    phone.hears("the owner", |news| match news {
        News::Owner {
            owner,
            is_signed_in: is,
            ..
        } if owner.osm_id == osm_id && is == is_signed_in => Some(()),
        _ => None,
    });
}

#[test]
fn a_new_mapper_does_everything_by_hand_and_signs_in_to_publish() {
    let backend = Backend::start(1.0);
    let credentials = Credentials::memory();
    let phone = backend.open("phone", credentials.clone());
    belongs_to(&phone, GUEST, false);
    phone.add(0..1);
    let ticket = phone.until_one(TicketState::NeedsChoice);
    assert_eq!(ticket.reading, ReadingState::Waiting);
    until_mapped(&phone, &ticket);
    let first = phone.act(&ticket, bakery());
    // Taps are faster than answers.
    let second = phone.decided(
        &ticket,
        write("opening_hours", "Mo-Fr 09:00-17:00"),
        Some(&first),
    );
    phone.send(Command::Act(second));
    let ready = phone.until("hours", |all| value(&all[0], "opening_hours").is_some());
    assert_eq!(ready[0].pending(), 0);
    // Our server has heard nothing of all that, except for the question where the map is.
    let paths = backend.world.get(|world| world.paths.clone());
    assert!(
        paths.iter().all(|path| path == "/api/v1/servers"),
        "{paths:?}"
    );

    // Android closes the app while the browser is open, and the mapper is not invited.
    let link = sign_in(&phone, &backend, Some(&ticket.id));
    phone.stop();
    let phone = backend.open("phone", credentials.clone());
    phone.send(Command::Return(link));
    let trouble = phone.hears("the refusal", |news| match news {
        News::NotSignedIn(trouble) => Some(trouble),
        _ => None,
    });
    assert_eq!(trouble, Trouble::NotInvited("Anna".into()));
    phone.until("everything", |all| {
        all.len() == 1 && value(&all[0], "opening_hours").is_some()
    });

    invite(&backend, "Anna");
    let link = sign_in(&phone, &backend, Some(&ticket.id));
    phone.send(Command::Return(link));
    let took_over = phone.hears("Anna", |news| match news {
        News::Owner {
            owner, took_over, ..
        } => (owner.name == "Anna").then_some(took_over),
        _ => None,
    });
    assert!(took_over);
    let at = phone.hears("where they were", |news| match news {
        News::GoOn(id) => Some(id),
        _ => None,
    });
    assert_eq!(at, ticket.id);
    let ticket = phone.until_one(TicketState::NeedsReview);
    phone.act(&ticket, Act::Done);
    let sent = phone.until_one(TicketState::Sent);
    assert!(sent.map_url.unwrap().ends_with("/node/5"));
    let uploads = backend.world.get(|world| world.uploads.clone());
    assert!(uploads.len() == 1 && uploads[0].contains("Mo-Fr 09:00-17:00"));
    // Nobody asked for an AI.
    assert_eq!(
        (backend.world.questions(), backend.openai.asked(READS)),
        (0, 0)
    );
    assert!(!backend.files("phone").join("user-0").exists());
}

#[test]
fn everything_up_to_publishing_works_without_a_connection() {
    let backend = Backend::start(1.0);
    let phone = backend.phone("phone");
    phone.hears("the account", |news| {
        matches!(news, News::Account(_)).then_some(())
    });
    backend.world.change(|world| {
        world.is_offline = true;
        world.map = 503;
        world.ai = 503;
    });
    phone.send(Command::ChooseAi(Choice {
        is_pinhole_on: false,
        first: Ai::Pinhole,
    }));
    phone.add(0..2);
    let tickets = phone.until("tickets", |all| {
        all.len() == 2 && all.iter().all(|one| one.state == TicketState::NeedsChoice)
    });
    // Without knowing what is on the map, a new place can still be put there.
    phone.act(&tickets[0], new_place(Some("shop=tea")));
    let shown = phone.until("a place", |all| all[0].state == TicketState::NeedsReview);
    phone.act(&shown[0], write("name", "Tea"));
    let shown = phone.until("a name", |all| value(&all[0], "name") == Some("Tea"));
    phone.act(&shown[0], Act::Done);
    phone.act(&shown[1], Act::Skip);
    phone.until("both", |all| {
        all[0].state == TicketState::Ready && all[1].state == TicketState::Skipped
    });
    phone.hears("no connection", |news| {
        matches!(news, News::Offline(Some(_))).then_some(())
    });
    phone.stop();

    let phone = backend.phone("phone");
    phone.until("the same", |all| {
        all.len() == 2 && all[0].state == TicketState::Ready && all[1].state == TicketState::Skipped
    });
    phone.hears("no connection", |news| {
        matches!(news, News::Offline(Some(_))).then_some(())
    });
    assert_eq!(backend.world.uploads(), 0);
    backend.world.change(|world| world.is_offline = false);
    phone.hears("a connection", |news| {
        matches!(news, News::Offline(None)).then_some(())
    });
    phone.until("it is sent", |all| all[0].state == TicketState::Sent);
    assert_eq!(backend.world.uploads(), 1);
}

#[test]
fn an_ai_reads_what_nobody_has_touched_and_overwrites_nothing() {
    let backend = Backend::start(1.0);
    let credentials = Credentials::memory();
    let phone = backend.open("phone", credentials.clone());
    phone.add(0..3);
    let tickets = phone.until("photos", |all| {
        all.len() == 3 && all.iter().all(|one| one.state == TicketState::NeedsChoice)
    });
    phone.act(&tickets[0], new_place(Some("shop=tea")));
    let shown = phone.until("a place", |all| all[0].state == TicketState::NeedsReview);
    phone.act(&shown[0], write("name", "My Tea"));
    phone.until("a name", |all| value(&all[0], "name") == Some("My Tea"));

    phone.send(Command::ConnectPlan { another: false });
    let page = phone.hears("the page", |news| match news {
        News::Browse(page) => Some(page),
        _ => None,
    });
    ureq::get(format!("{page}&allow=yes")).call().unwrap();
    let shown = phone.until("the others", |all| {
        all[1..]
            .iter()
            .all(|one| one.photos[0].read_by.is_some() && one.place.is_some())
    });
    assert_eq!(backend.openai.asked(READS), 2, "not the first one");
    assert_eq!(shown[0].reading, ReadingState::Waiting);
    // Our own AI is for people with an account.
    assert_eq!(backend.world.questions(), 0);

    phone.send(Command::Read(shown[0].id.clone()));
    let shown = phone.until("the first", |all| all[0].photos[0].read_by.is_some());
    let place = shown[0].place.as_ref().unwrap();
    assert_eq!(
        (place.answer, value(&shown[0], "name")),
        (PlaceAnswer::New, Some("My Tea"))
    );
    assert_eq!(
        (shown[0].state, shown[0].facts.len()),
        (TicketState::NeedsReview, 2)
    );

    // The plan belongs to whoever signs in, and stays.
    backend.world.change(|world| world.who = (1, "Developer"));
    let link = sign_in(&phone, &backend, None);
    phone.send(Command::Return(link));
    belongs_to(&phone, 1, true);
    assert!(phone.chatgpt.plan(1).is_some() && phone.chatgpt.plan(GUEST).is_none());
    phone.add(3..4);
    phone.until("the next", |all| {
        all.len() == 4 && all.iter().all(|one| one.photos[0].read_by.is_some())
    });
    assert_eq!(
        (backend.openai.asked(READS), backend.world.questions()),
        (4, 0)
    );
}

#[test]
fn everyone_has_their_own_photos() {
    let backend = Backend::start(1.0);
    invite(&backend, "Anna");
    let credentials = Credentials::memory();
    let phone = backend.open("phone", credentials.clone());
    phone.add(0..1);
    phone.until_one(TicketState::NeedsChoice);
    let come_in = |phone: &Phone, osm_id| {
        let link = sign_in(phone, &backend, None);
        phone.send(Command::Return(link));
        belongs_to(phone, osm_id, true);
    };
    come_in(&phone, 42);
    phone.until("hers", |all| all.len() == 1);
    phone.add(1..2);
    phone.until("both", |all| all.len() == 2);

    // Nobody sees them until she is back.
    phone.send(Command::SignOut);
    belongs_to(&phone, GUEST, false);
    phone.until("nothing", <[Ticket]>::is_empty);
    assert!(session::load(&credentials).unwrap().is_none());
    phone.stop();
    let phone = backend.open("phone", credentials.clone());
    belongs_to(&phone, GUEST, false);
    phone.add(2..3);
    phone.until("one of a guest", |all| all.len() == 1);
    // What was added without an account goes to whoever signs in.
    backend.world.change(|world| world.who = (1, "Developer"));
    come_in(&phone, 1);
    phone.until("only that one", |all| all.len() == 1);
    phone.send(Command::SignOut);
    belongs_to(&phone, GUEST, false);
    backend.world.change(|world| world.who = (42, "Anna"));
    come_in(&phone, 42);
    phone.until("hers again", |all| all.len() == 2);

    // Deleting the account takes everything along, here and there.
    phone.send(Command::DeleteAccount);
    belongs_to(&phone, GUEST, false);
    until("gone", || !backend.files("phone").join("user-42").exists());
    assert!(backend.files("phone").join("user-1/pinhole.db").exists());
    come_in(&phone, 42);
    phone.until("nothing", <[Ticket]>::is_empty);
}

#[test]
fn a_session_that_ended_takes_nothing_away() {
    let backend = Backend::start(1.0);
    let credentials = Credentials::memory();
    let phone = backend.phone_with("phone", credentials.clone());
    phone.add(0..1);
    let ticket = phone.until_ready(1).remove(0);
    backend.runtime.block_on(async {
        let folder = backend.folder.path().join("server");
        let mut db = store::connect(&folder).await.unwrap();
        assert!(users::uninvite(&mut db, "Developer").await.unwrap());
    });
    phone.send(Command::Visible(true));
    belongs_to(&phone, 1, false);
    let same = phone.until_ready(1).remove(0);
    assert_eq!(same.id, ticket.id);
    // It is still hers after a restart, and she can go on.
    phone.stop();
    let phone = backend.open("phone", credentials);
    belongs_to(&phone, 1, false);
    let ticket = phone.until_ready(1).remove(0);
    phone.act(&ticket, write("website", "https://b.example"));
    let ticket = phone.until("a website", |all| value(&all[0], "website").is_some());
    phone.act(&ticket[0], Act::Done);
    let waits = phone.until_one(TicketState::Ready);
    assert!(waits.problem_is_error && waits.problem.unwrap().contains("Sign in"));

    invite(&backend, "Developer");
    backend.world.change(|world| world.who = (1, "Developer"));
    let link = sign_in(&phone, &backend, None);
    phone.send(Command::Return(link));
    phone.until_one(TicketState::Sent);
    assert_eq!(backend.world.uploads(), 1);
}

#[test]
fn an_edit_is_published_once_whatever_happens_to_the_connection() {
    let backend = Backend::start(1.0);
    let world = &backend.world;
    let phone = backend.phone("phone");
    phone.add(0..1);
    let ticket = phone.until_ready(1).remove(0);
    phone.act(&ticket, new_place(Some("shop=bakery")));
    let ticket = phone.until("a new place", |all| {
        all[0].place.as_ref().unwrap().object.is_none()
    });
    phone.act(&ticket[0], write("name", "Bakkerij Twee"));
    let ticket = phone.until("a name", |all| all[0].pending() == 0);
    // The server gets it, and no answer comes back.
    world.change(|world| world.loses_answers = true);
    phone.act(&ticket[0], Act::Done);
    until("published", || world.uploads() == 1);
    std::thread::sleep(Duration::from_millis(1500));
    phone.stop();
    // Not after a restart either.
    let phone = backend.phone("phone");
    phone.until_one(TicketState::Ready);
    std::thread::sleep(Duration::from_millis(1500));
    world.change(|world| world.loses_answers = false);
    let sent = phone.until_one(TicketState::Sent);
    assert!(sent.map_url.unwrap().ends_with("/node/1001"));
    assert_eq!(world.uploads(), 1);
    let approvals = backend.number("SELECT count(*) FROM approvals");
    assert_eq!(approvals, 1);

    // Then its photo can go, and what is on the map stays.
    let ticket = phone.until_one(TicketState::Sent);
    phone.act(&ticket, Act::Remove);
    phone.hears("it is removed", |news| match news {
        News::Removed(id) => (id == ticket.id).then_some(()),
        _ => None,
    });
    phone.stop();
    let phone = backend.phone("phone");
    // Without its photo, only the next one is there.
    phone.add(1..2);
    let left = phone.until_ready(1);
    assert!(left.len() == 1 && left[0].id != ticket.id);
    assert_eq!(world.uploads(), 1);
}

#[test]
fn what_changed_on_the_map_comes_back_to_the_phone() {
    let backend = Backend::start(1.0);
    let world = &backend.world;
    let phone = backend.phone("phone");
    phone.add(0..1);
    let ticket = phone.until_ready(1).remove(0);
    phone.act(&ticket, new_place(None));
    let ticket = phone.until("another", |all| {
        all[0].place.as_ref().unwrap().object.is_none()
    });
    phone.act(&ticket[0], bakery());
    let ticket = phone.until("the bakery", |all| {
        all[0].place.as_ref().unwrap().object.is_some()
    });
    // Somebody else gives it a website and another name in the meantime.
    phone.act(&ticket[0], write("name", "Bakkerij Een"));
    let ticket = phone.until("a name", |all| value(&all[0], "name").is_some());
    let theirs = serde_json::json!({ "shop": "bakery", "name": "Bakker", "website": "b.example" });
    world.change(|world| world.bakery = (2, theirs));
    phone.act(&ticket[0], Act::Done);
    let back = phone.until("it is back", |all| {
        all[0].state == TicketState::NeedsReview && all[0].problem.is_some()
    });
    assert!(back[0].problem.as_ref().unwrap().contains("map changed"));
    let place = back[0].place.as_ref().unwrap();
    assert_eq!(place.tags["website"], "b.example", "as it is now");
    assert_eq!(world.uploads(), 0);
    // The next photo sees it as well, without asking the map server again.
    let maps = world.get(|world| world.maps);
    // What the mapper wrote is still what they want.
    assert_eq!(back[0].pending(), 0);
    assert_eq!(value(&back[0], "name"), Some("Bakkerij Een"));
    phone.act(&back[0], Act::Done);
    phone.until_one(TicketState::Sent);
    let uploads = world.get(|world| world.uploads.clone());
    assert!(
        uploads.len() == 1
            && uploads[0].contains("Bakkerij Een")
            && uploads[0].contains("b.example")
    );
    assert_eq!(world.get(|world| world.maps), maps);

    // One that OpenStreetMap refuses comes back, too, and all decisions are kept.
    phone.add(1..2);
    let is_new = |one: &&Ticket| one.state == TicketState::NeedsReview;
    let ticket = phone.until("another photo", |all| {
        all.iter().filter(is_new).count() == 1
    });
    let ticket = ticket.iter().find(is_new).unwrap();
    world.change(|world| world.osm = 400);
    phone.act(ticket, Act::Done);
    let id = ticket.id.clone();
    let back = phone.until("a refusal", |all| {
        all.iter()
            .any(|one| one.id == id && one.problem_is_error && is_new(&one))
    });
    assert_eq!(back.len(), 2);
}

#[test]
fn decisions_count_once_and_in_order_after_a_restart() {
    let backend = Backend::start(1.0);
    let phone = backend.phone("phone");
    phone.add(0..2);
    let tickets = phone.until_ready(2);
    // The app is stopped after they are saved, and before anything else happens with them.
    let first = phone.decided(&tickets[0], new_place(Some("shop=tea")), None);
    let second = phone.decided(&tickets[0], write("name", "Tea"), Some(&first));
    let taken_back = phone.decided(&tickets[1], Act::Done, None);
    let decisions = Decisions::new(&backend.files("phone"), 1);
    phone.send(Command::Hold(taken_back.clone()));
    phone.send(Command::TakeBack(taken_back));
    phone.hears("it is taken back", |news| {
        matches!(news, News::TakenBack(_)).then_some(())
    });
    phone.stop();
    for decided in [&first, &second] {
        decisions.save(decided).unwrap();
    }
    let phone = backend.phone("phone");
    let unsent = phone.hears("what waits", |news| match news {
        News::Unsent(waiting) => Some(waiting.len()),
        _ => None,
    });
    assert_eq!(unsent, 2);
    let tickets = phone.until("both", |all| {
        all.iter().any(|one| value(one, "name") == Some("Tea"))
    });
    until("no files", || decisions.waiting().unwrap().0.is_empty());
    phone.stop();
    // One of the files is still there, because the app was stopped before it was deleted.
    decisions.save(&second).unwrap();
    let phone = backend.phone("phone");
    let again = phone.until("the same", |all| all.len() == 2);
    until("no files", || decisions.waiting().unwrap().0.is_empty());
    assert_eq!(again, tickets);

    // "Publish" counts after a restart, unless it was taken back.
    let changed = again
        .iter()
        .find(|one| value(one, "name").is_some())
        .unwrap();
    phone.send(Command::Hold(phone.decided(changed, Act::Done, None)));
    until("saved", || decisions.waiting().unwrap().0.len() == 1);
    phone.stop();
    assert_eq!(backend.world.uploads(), 0);
    let phone = backend.phone("phone");
    phone.until("one is sent", |all| {
        all.iter()
            .filter(|one| one.state == TicketState::Sent)
            .count()
            == 1
    });
    assert_eq!(backend.world.uploads(), 1);
}

#[test]
fn what_is_not_possible_is_refused_with_all_that_builds_on_it() {
    let backend = Backend::start(1.0);
    let phone = backend.phone("phone");
    phone.add(0..1);
    let ticket = phone.until_ready(1).remove(0);
    let mut old = phone.decided(&ticket, write("name", "Old"), None);
    old.revision -= 1;
    let done = phone.decided(&ticket, Act::Done, Some(&old));
    phone.send(Command::Act(old));
    phone.send(Command::Act(done));
    for _ in 0..2 {
        let real = phone.hears("a refusal", |news| match news {
            News::NotSaved(_, real) => Some(real),
            _ => None,
        });
        assert_eq!(real.unwrap().state, TicketState::NeedsReview);
    }
    let decisions = Decisions::new(&backend.files("phone"), 1);
    assert_eq!(decisions.waiting().unwrap(), (vec![], 0));
    assert_eq!(backend.world.uploads(), 0);
    // Removing deletes the picture as well.
    phone.act(&ticket, Act::Remove);
    phone.until("nothing", <[Ticket]>::is_empty);
    let photos = fs::read_dir(backend.files("phone").join("user-1/photos")).unwrap();
    assert_eq!(photos.count(), 0);
}

#[test]
fn an_app_that_is_ended_all_the_time_finishes_and_pays_once() {
    let backend = Backend::start(1.0);
    let world = &backend.world;
    world.change(|world| world.slowness = Duration::from_millis(400));
    let credentials = Credentials::memory();
    let start = || {
        let phone = backend.phone_with("phone", credentials.clone());
        phone.send(Command::Visible(true));
        phone
    };
    let phone = start();
    phone.add(0..4);
    // Not on the disk yet when it ends for the first time, but picked.
    let outbox = Outbox::new(backend.files("phone").join("user-1/outbox"));
    let photos = backend.files("phone").join("user-1/photos");
    until("copied", || {
        let taken = fs::read_dir(&photos).into_iter().flatten().flatten();
        let taken =
            taken.filter(|file| file.file_name().to_string_lossy().starts_with("original-"));
        outbox.waiting().unwrap().len() + taken.count() >= 4
    });
    phone.stop();
    // In every phase, at moments that are not the same each time.
    for n in 0..14_u64 {
        let phone = start();
        std::thread::sleep(Duration::from_millis(37 * (n % 7) + 20 * n));
        phone.stop();
    }
    let phone = start();
    let tickets = phone.until_ready(4);
    until("settled", || backend.spent() > 0);
    assert_eq!((world.questions(), backend.spent()), (4, 4 * (809 + 397)));

    // The same while publishing.
    for (n, ticket) in tickets[..3].iter().enumerate() {
        let change = phone.act(ticket, write(&format!("note:{n}"), "x"));
        let done = phone.decided(ticket, Act::Done, Some(&change));
        phone.send(Command::Act(done));
    }
    phone.stop();
    for n in 0..10_u64 {
        let phone = start();
        std::thread::sleep(Duration::from_millis(31 * n));
        phone.stop();
    }
    let phone = start();
    phone.until("three are sent", |all| {
        all.iter()
            .filter(|one| one.state == TicketState::Sent)
            .count()
            == 3
    });
    assert_eq!(world.uploads(), 3);
    assert_eq!(backend.number("SELECT count(*) FROM approvals"), 3);
}

#[test]
fn a_hundred_photos_are_added_although_the_app_is_stopped() {
    let backend = Backend::start(1.0);
    let credentials = Credentials::memory();
    let mut phone = backend.open("phone", credentials.clone());
    let photo = |shade| FileHandle::from_bytes("photo.png", png(shade));
    let all = Command::Add {
        walk_id: new_id(),
        photos: (0..100).map(photo).collect(),
    };
    phone.send(all);
    let outbox = Outbox::new(backend.files("phone").join("user-0/outbox"));
    until("picked", || {
        outbox.waiting().is_ok_and(|all| all.len() > 30)
    });
    for _ in 0..4 {
        phone.stop();
        phone = backend.open("phone", credentials.clone());
        std::thread::sleep(Duration::from_millis(40));
    }
    // What was not copied before the first stop is still in the gallery.
    phone.send(Command::Add {
        walk_id: new_id(),
        photos: (0..100).map(photo).collect(),
    });
    phone.until("all of them", |all| all.len() == 100);
    phone.hears("the rest was there", |news| match news {
        News::Notice(words) => words.contains("added before").then_some(()),
        _ => None,
    });
    assert!(outbox.waiting().unwrap().is_empty());
}

#[test]
fn photos_without_a_location_are_left_out() {
    let backend = Backend::start(1.0);
    let phone = backend.open("phone", Credentials::memory());
    let mut plain = std::io::Cursor::new(Vec::new());
    let picture = image::RgbImage::new(8, 6);
    picture
        .write_to(&mut plain, image::ImageFormat::Png)
        .unwrap();
    phone.send(Command::Add {
        walk_id: new_id(),
        photos: vec![
            FileHandle::from_bytes("a.png", plain.into_inner()),
            FileHandle::from_bytes("b.png", png(1)),
        ],
    });
    let left_out = phone.hears("what is left out", |news| match news {
        News::LeftOut(left_out) => Some(left_out),
        _ => None,
    });
    assert_eq!(
        left_out,
        LeftOut {
            photos: 1,
            blank: 0
        }
    );
    phone.until("the other one", |all| all.len() == 1);
}

#[test]
fn an_app_that_is_too_old_keeps_everything_for_the_next_one() {
    use axum::{Router, http::StatusCode};
    let backend = Backend::start(1.0);
    let runtime = &backend.runtime;
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let address = listener.local_addr().unwrap();
    let routes = Router::new().fallback(async || StatusCode::UPGRADE_REQUIRED);
    runtime.spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let credentials = Credentials::memory();
    let old = Backend { address, ..backend };
    let phone = old.phone_with("phone", credentials.clone());
    phone.hears("the update", |news| (news == News::TooOld).then_some(()));
    let decided = Decided {
        id: new_id(),
        osm_id: 1,
        order: 1,
        walk_id: "w".into(),
        ticket_id: "t".into(),
        revision: 1,
        after: None,
        act: Act::Skip,
    };
    phone.send(Command::Act(decided.clone()));
    until("saved", || {
        Decisions::new(&old.files("phone"), 1).waiting().unwrap().0 == [decided.clone()]
    });
}

#[test]
fn edits_are_remembered_for_the_next_time() {
    let backend = Backend::start(1.0);
    let ask = |phone: &Phone| {
        phone.send(Command::Edits(vec![Wish::Newest]));
        phone.hears("edits", |news| match news {
            News::RememberedEdits(_) => Some(true),
            News::Edits(Wish::Newest, Answer::Edits(Ok(_))) => Some(false),
            _ => None,
        })
    };
    let phone = backend.phone("phone");
    assert!(!ask(&phone));
    phone.stop();
    let phone = backend.phone("phone");
    assert!(ask(&phone), "they are there at once");
}

#[test]
fn the_map_is_left_alone_after_a_refusal_and_comes_when_the_mapper_looks() {
    let backend = Backend::start(1.0);
    let world = &backend.world;
    world.change(|world| world.map = 429);
    let phone = backend.open("phone", Credentials::memory());
    phone.add(0..3);
    let tickets = phone.until("photos", |all| all.len() == 3);
    until("asked", || world.get(|world| world.maps) > 0);
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        phone.send(Command::Visible(true));
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(world.get(|world| world.maps) <= 2);
    world.change(|world| world.map = 200);
    until_mapped(&phone, &tickets[0]);
    // It was read for all photos of the walk.
    let maps = world.get(|world| world.maps);
    until_mapped(&phone, &tickets[2]);
    assert_eq!(world.get(|world| world.maps), maps);
}
