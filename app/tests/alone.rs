//! Everything between adding a photo and publishing it, which the phone does by itself: without an account, without
//! an AI, without a connection, and however often Android ends the app.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    fs,
    time::{Duration, Instant},
};

use common::{Backend, Phone, osm::Cut, permit_of, png, until};
use pinhole_ai::chatgpt::READS;
use pinhole_core::data::{
    AnswerPlace, Decide, Decision, Location, PlaceAnswer, ReadingState, Ticket, TicketState,
};
use pinhole_phone::{
    decisions::{Act, Decided, Decisions},
    device,
    edits::{Answer, Wish},
    outbox::{Outbox, new_id},
    owner::GUEST,
    session::Trouble,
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

/// Who publishes with this phone, and whether they can.
fn belongs_to(phone: &Phone, osm_id: i64, is_signed_in: bool) {
    phone.publishes_for(osm_id, is_signed_in);
}

/// Everything about the example is a part of the app. So nobody hears of it, whatever is connected.
#[test]
fn the_example_needs_nobody_and_is_never_published() {
    let backend = Backend::start(1.0);
    for (name, is_connected) in [("alone", false), ("connected", true)] {
        let open = |credentials: &Credentials| backend.open(name, credentials.clone());
        let credentials = Credentials::memory();
        let phone = if is_connected {
            backend.phone_with(name, credentials.clone())
        } else {
            open(&credentials)
        };
        phone.hears("the start", |news| {
            matches!(news, News::Accounts { .. }).then_some(())
        });
        backend.world.change(|world| world.paths.clear());
        // A second tap changes nothing.
        phone.send(Command::AddExample);
        phone.send(Command::AddExample);
        phone.until("it is read", |all| {
            all.len() == 1 && all[0].reading == ReadingState::Reading
        });
        // Android can end the app in the middle.
        phone.stop();
        let phone = open(&credentials);
        let ticket = phone.until_one(TicketState::NeedsReview);
        assert!(ticket.is_example);
        let values =
            ["opening_hours", "phone", "internet_access", "dog"].map(|it| value(&ticket, it));
        let hours = "Mo-Fr 07:30-18:00; Sa,Su 09:00-17:00";
        let phone_number = "+442079460142";
        assert_eq!(
            values,
            [Some(hours), Some(phone_number), Some("wlan"), Some("yes")]
        );
        assert_eq!(ticket.pending(), 2, "the rest is no question");
        phone.send(Command::Places(ticket.id.clone()));
        let around = phone.hears("the places", |news| match news {
            News::Places(_, places) => Some(places.places.len()),
            _ => None,
        });
        assert_eq!(around, 5);

        let mut shown = ticket;
        for key in ["opening_hours", "phone"] {
            let text = value(&shown, key).unwrap().to_owned();
            let revision = shown.revision;
            phone.act(&shown, write(key, &text));
            shown = phone
                .until("an answer", |all| all[0].revision > revision)
                .remove(0);
        }
        phone.act(&shown, Act::Done);
        let done = phone.until_one(TicketState::Sent);
        assert!(done.map_url.is_none());
        phone.stop();
        let phone = open(&credentials);
        let done = phone.until_one(TicketState::Sent);
        phone.act(&done, Act::Remove);
        phone.until("nothing", <[Ticket]>::is_empty);
        // It can be tried again.
        phone.send(Command::AddExample);
        phone.until_one(TicketState::NeedsReview);
        phone.stop();

        let paths = backend.world.get(|world| world.paths.clone());
        let asks = |path: &&String| path.contains("/ai/");
        assert_eq!(paths.iter().filter(asks).count(), 0, "{paths:?}");
        assert!(is_connected || paths.is_empty(), "{paths:?}");
        assert_eq!(backend.world.questions(), 0);
        assert_eq!(backend.world.get(|world| world.maps), 0);
        assert_eq!(backend.world.uploads(), 0);
    }
}

/// Our server is not there at all, from the first start up to the published place.
#[test]
fn a_new_mapper_publishes_without_our_server() {
    let backend = Backend::start(1.0);
    backend.world.change(|world| world.is_offline = true);
    // The app has addresses of its own for the map, which only a published app can reach.
    fs::create_dir_all(backend.files("phone")).unwrap();
    let servers = serde_json::json!({
        "servers": { "overpass_url": backend.overpass, "tiles_url": backend.overpass },
        "read_at": { "secs_since_epoch": 0, "nanos_since_epoch": 0 },
    });
    fs::write(
        backend.files("phone").join("servers.json"),
        servers.to_string(),
    )
    .unwrap();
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

    // Android closes the app while the browser is open.
    let link = phone.browse(&backend.osm, Command::SignIn(Some(ticket.id.clone())));
    phone.stop();
    let phone = backend.open("phone", credentials.clone());
    phone.send(Command::Return(link));
    phone.hears("Anna", |news| match news {
        News::Accounts {
            owner,
            is_signed_in: true,
            has_pinhole: false,
        } => (owner.name == "Anna").then_some(()),
        _ => None,
    });
    let at = phone.hears("where they were", |news| match news {
        News::GoOn(id) => Some(id),
        _ => None,
    });
    assert_eq!(at, ticket.id);
    let ticket = phone.until_one(TicketState::NeedsReview);
    phone.act(&ticket, Act::Done);
    let sent = phone.until_one(TicketState::Sent);
    assert!(sent.map_url.unwrap().ends_with("/osm/node/5"));
    {
        let osm = backend.osm.lock();
        assert_eq!((osm.uploads(), osm.changesets[0].uid), (1, 42));
        let bakery = &osm.objects["node/5"];
        assert_eq!(bakery["tags"]["opening_hours"], "Mo-Fr 09:00-17:00");
    }
    until("closed", || !backend.osm.lock().changesets[0].is_open);
    // Nobody asked for an AI, or told our server anything. It was only asked where the map is.
    assert_eq!(
        (backend.world.questions(), backend.openai.asked(READS)),
        (0, 0)
    );
    let paths = backend.world.get(|world| world.paths.clone());
    let is_map = |path: &String| path == "/api/v1/servers";
    assert!(paths.iter().all(is_map), "{paths:?}");
    assert!(!backend.files("phone").join("user-0").exists());

    // "My changesets" works as well, and leads back to the photo.
    phone.send(Command::Edits(vec![Wish::Newest]));
    let edits = phone.hears("the edits", |news| match news {
        News::Edits(Wish::Newest, Answer::Edits(Ok(edits))) => Some(edits.edits),
        _ => None,
    });
    let source = edits[0].source.as_ref().unwrap();
    assert!(edits.len() == 1 && edits[0].by_pinhole && source.ticket_id == ticket.id);
    phone.send(Command::Edits(vec![Wish::Detail(edits[0].id)]));
    let detail = phone.hears("the edit", |news| match news {
        News::Edits(_, Answer::Detail(detail)) => detail.ok(),
        _ => None,
    });
    assert!(detail.edit.source.is_some());
    let change = &detail.objects[0].changes[0];
    assert_eq!((change.key.as_str(), &change.old), ("opening_hours", &None));
}

#[test]
fn saying_no_changes_nothing_and_nobody_else_can_sign_in() {
    let backend = Backend::start(1.0);
    let credentials = Credentials::memory();
    let phone = backend.open("phone", credentials.clone());
    let trouble = |phone: &Phone, link: String| {
        phone.send(Command::Return(link));
        phone.hears("the trouble", |news| match news {
            News::NotSignedIn(trouble) => Some(trouble),
            _ => None,
        })
    };
    phone.send(Command::SignIn(None));
    let page = phone.hears("the page", |news| match news {
        News::Browse(page) => Some(page),
        _ => None,
    });
    let denied = common::osm::OpenStreetMap::deny(&page);
    assert_eq!(trouble(&phone, denied.clone()), Trouble::Denied);
    // The same link again, and one that somebody else made up.
    assert_eq!(trouble(&phone, denied), Trouble::Expired);
    let link = phone.browse(&backend.osm, Command::SignIn(None));
    let (start, _) = link.split_once("&state=").unwrap();
    let forged = format!("{start}&state=guessed");
    assert_eq!(trouble(&phone, forged), Trouble::Expired);
    assert_eq!(permit_of(&credentials, 42), None);
    // The real one still works after that, but only once.
    phone.send(Command::Return(link.clone()));
    belongs_to(&phone, 42, true);
    assert_eq!(trouble(&phone, link), Trouble::Expired);
    assert!(permit_of(&credentials, 42).is_some());
}

#[test]
fn pinhole_ai_needs_no_account_and_starts_only_once() {
    let backend = Backend::start(0.0025);
    let credentials = Credentials::memory();
    let phone = backend.open("phone", credentials.clone());
    phone.add(0..1);
    phone.until_one(TicketState::NeedsChoice);
    assert_eq!(backend.world.questions(), 0, "nobody has agreed to that");
    let left = |phone: &Phone| {
        phone.hears("what is left", |news| match news {
            News::Device(device) => Some((device.photos_left, device.code)),
            _ => None,
        })
    };
    let trouble = |phone: &Phone| {
        phone.hears("the trouble", |news| match news {
            News::NotActivated(trouble) => Some(trouble),
            _ => None,
        })
    };
    // Our server is away.
    backend.world.change(|world| world.is_offline = true);
    phone.send(Command::Activate);
    assert_eq!(trouble(&phone), device::Trouble::Unreachable);
    backend.world.change(|world| world.is_offline = false);

    phone.send(Command::Activate);
    phone.has_pinhole(true);
    let (_, code) = left(&phone);
    let ticket = phone.until_ready(1).remove(0);
    assert_eq!(backend.world.questions(), 1);

    // Whoever publishes has nothing to do with it.
    backend.osm.lock().who = (42, "Anna".into());
    phone.sign_in(&backend.osm);
    belongs_to(&phone, 42, true);
    let level = phone.act(&ticket, write("level", "1"));
    let done = phone.decided(&ticket, Act::Done, Some(&level));
    phone.send(Command::Act(done));
    phone.until_one(TicketState::Sent);
    phone.send(Command::SignOut);
    belongs_to(&phone, GUEST, false);
    phone.stop();
    let phone = backend.open("phone", credentials);
    phone.has_pinhole(true);
    let (before, _) = left(&phone);

    // Turning it off and on again gives no new photos.
    phone.send(Command::Deactivate);
    phone.has_pinhole(false);
    assert_eq!(backend.number("SELECT count(*) FROM ai_questions"), 0);
    phone.send(Command::Activate);
    phone.has_pinhole(true);
    assert_eq!(left(&phone), (before, code.clone()));
    // Another phone has its own.
    let other = backend.open("other", Credentials::memory());
    other.send(Command::Activate);
    other.has_pinhole(true);
    let (others, others_code) = left(&other);
    assert!(others > before && others_code != code);

    // If the server does not know the phone any more, only Pinhole AI ends.
    backend.change("UPDATE devices SET token_sha256 = NULL");
    phone.send(Command::Visible(true));
    phone.has_pinhole(false);
    phone.until_one(TicketState::Sent);
}

#[test]
fn everything_up_to_publishing_works_without_a_connection() {
    let backend = Backend::start(1.0);
    let phone = backend.phone_without_ai("phone");
    belongs_to(&phone, 1, true);
    let offline = |is: bool| {
        backend.world.change(|world| {
            world.is_offline = is;
            world.map = 503;
            world.ai = 503;
        });
        if is {
            backend.osm.cut_at(0, Cut::Before);
        } else {
            backend.osm.mend();
        }
    };
    offline(true);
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

    let phone = backend.phone_without_ai("phone");
    phone.until("the same", |all| {
        all.len() == 2 && all[0].state == TicketState::Ready && all[1].state == TicketState::Skipped
    });
    phone.hears("no connection", |news| {
        matches!(news, News::Offline(Some(_))).then_some(())
    });
    assert_eq!(backend.world.uploads(), 0);
    offline(false);
    phone.send(Command::Visible(true));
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

    // The plan stays, whoever signs in.
    backend.osm.lock().who = (1, "Developer".into());
    phone.sign_in(&backend.osm);
    belongs_to(&phone, 1, true);
    assert!(phone.chatgpt.plan().is_some());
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
fn photos_and_the_plan_stay_whoever_signs_in() {
    let backend = Backend::start(1.0);
    let credentials = Credentials::memory();
    let phone = backend.open("phone", credentials.clone());
    phone.add(0..1);
    phone.until_one(TicketState::NeedsChoice);
    phone.send(Command::ConnectPlan { another: false });
    let page = phone.hears("the page", |news| match news {
        News::Browse(page) => Some(page),
        _ => None,
    });
    ureq::get(format!("{page}&allow=yes")).call().unwrap();
    phone.until_ready(1);
    let has_both = |all: &[Ticket]| all.len() == 2;
    for (n, who) in [(42, "Anna"), (1, "Developer"), (42, "Anna")] {
        backend.osm.lock().who = (n, who.into());
        phone.sign_in(&backend.osm);
        belongs_to(&phone, n, true);
        phone.add(1..2);
        phone.until("both", has_both);
        assert!(phone.chatgpt.plan().is_some());
    }
    phone.send(Command::SignOut);
    belongs_to(&phone, GUEST, false);
    phone.until("both", has_both);
    assert_eq!(permit_of(&credentials, 42), None);
    until("both tokens are given back", || {
        backend.osm.lock().tokens.values().all(|id| *id != 42)
    });
    phone.stop();
    let phone = backend.open("phone", credentials);
    belongs_to(&phone, GUEST, false);
    phone.until("both", has_both);
    assert!(phone.chatgpt.plan().is_some());
    assert_eq!(backend.openai.lock().revoked, 0);
}

#[test]
fn deleting_everything_leaves_the_connections() {
    let backend = Backend::start(1.0);
    let credentials = Credentials::memory();
    let phone = backend.phone_with("phone", credentials.clone());
    phone.add(0..3);
    let all = phone.until_ready(3);
    phone.act(&all[0], Act::Skip);
    phone.send(Command::Hold(phone.decided(&all[1], Act::Done, None)));
    // Some are still on their way.
    phone.add(3..8);
    phone.send(Command::DeleteAll);
    phone.hears("it is done", |news| (news == News::Deleted).then_some(()));
    phone.until("nothing", <[Ticket]>::is_empty);
    std::thread::sleep(Duration::from_millis(500));
    let library = backend.files("phone").join("library");
    let names: Vec<_> = fs::read_dir(&library)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| !name.starts_with("pinhole.db") && !name.ends_with(".json"))
        .collect();
    assert_eq!(names, [""; 0], "no late thread has written anything");
    phone.stop();
    let phone = backend.open("phone", credentials);
    belongs_to(&phone, 1, true);
    phone.add(0..1);
    phone.until_ready(1);
    assert_eq!(backend.world.uploads(), 0);

    // Pinhole AI goes without the photos.
    phone.send(Command::Deactivate);
    phone.has_pinhole(false);
    phone.until("the same", |all| all.len() == 1);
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
    backend.osm.lock().change("node/5", |bakery| {
        bakery["tags"]["name"] = "Bakker".into();
        bakery["tags"]["website"] = "b.example".into();
    });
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
    let there = backend.osm.lock().objects["node/5"]["tags"].clone();
    assert_eq!(world.uploads(), 1);
    assert_eq!(
        (&there["name"], &there["website"]),
        (&"Bakkerij Een".into(), &"b.example".into())
    );
    assert_eq!(world.get(|world| world.maps), maps);

    // One that OpenStreetMap refuses comes back, too, and all decisions are kept.
    phone.add(1..2);
    let is_new = |one: &&Ticket| one.state == TicketState::NeedsReview;
    let ticket = phone.until("another photo", |all| {
        all.iter().filter(is_new).count() == 1
    });
    let ticket = ticket.iter().find(is_new).unwrap();
    let id = ticket.id.clone();
    let first = phone.act(ticket, write("level", "1"));
    backend.osm.lock().upload_status = Some(400);
    phone.send(Command::Act(phone.decided(ticket, Act::Done, Some(&first))));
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
    let decisions = Decisions::new(&backend.files("phone"));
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
    let decisions = Decisions::new(&backend.files("phone"));
    assert_eq!(decisions.waiting().unwrap(), (vec![], 0));
    assert_eq!(backend.world.uploads(), 0);
    // Removing deletes the picture as well.
    phone.act(&ticket, Act::Remove);
    phone.until("nothing", <[Ticket]>::is_empty);
    let photos = fs::read_dir(backend.files("phone").join("library/photos")).unwrap();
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
    let outbox = Outbox::new(backend.files("phone").join("library/outbox"));
    let photos = backend.files("phone").join("library/photos");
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
}

#[test]
fn identical_files_with_different_names_are_queued_once() {
    let backend = Backend::start(1.0);
    let phone = backend.open("phone", Credentials::memory());
    let walk_id = new_id();
    phone.send(Command::Add {
        walk_id: walk_id.clone(),
        photos: vec![
            FileHandle::from_bytes("first.png", png(1)),
            FileHandle::from_bytes("copy.png", png(1)),
            FileHandle::from_bytes("other.png", png(2)),
        ],
    });
    phone.hears("two different photos", |news| match news {
        News::Everything {
            added_to: Some(id),
            local,
            ..
        } if id == walk_id => {
            assert_eq!(local.len(), 2);
            assert_ne!(local[0].sha256, local[1].sha256);
            Some(())
        }
        _ => None,
    });
    phone.hears("one duplicate", |news| match news {
        News::Notice(words) => words.contains("Skipped 1 photo added before").then_some(()),
        _ => None,
    });
}

#[test]
fn picking_a_skipped_photo_again_reopens_the_same_ticket() {
    let backend = Backend::start(1.0);
    let credentials = Credentials::memory();
    let phone = backend.phone_with("phone", credentials.clone());
    phone.add(0..1);
    let ticket = phone.until_one(TicketState::NeedsReview);
    phone.act(&ticket, Act::Skip);
    phone.until_one(TicketState::Skipped);
    phone.stop();

    let phone = backend.open("phone", credentials);
    phone.until_one(TicketState::Skipped);
    let again = phone.add(0..1);
    phone.hears("no second copy waiting", |news| match news {
        News::Everything {
            added_to: Some(id),
            local,
            ..
        } if id == again => {
            assert!(local.is_empty());
            Some(())
        }
        _ => None,
    });
    let reopened = phone.until_one(TicketState::NeedsReview);
    assert_eq!(reopened.id, ticket.id);
    assert_eq!(backend.world.questions(), 1);
}

#[test]
fn picking_a_published_photo_again_leaves_it_done() {
    let backend = Backend::start(1.0);
    let phone = backend.phone("phone");
    phone.add(0..1);
    let ticket = phone.until_one(TicketState::NeedsReview);
    let change = phone.act(&ticket, write("level", "1"));
    phone.send(Command::Act(phone.decided(
        &ticket,
        Act::Done,
        Some(&change),
    )));
    let sent = phone.until_one(TicketState::Sent);

    phone.add(0..1);
    phone.hears("duplicate", |news| match news {
        News::Notice(words) => words.contains("added before").then_some(()),
        _ => None,
    });
    assert_eq!(phone.until_one(TicketState::Sent).id, sent.id);
    assert_eq!(backend.world.questions(), 1);
    assert_eq!(backend.world.uploads(), 1);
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
    let outbox = Outbox::new(backend.files("phone").join("library/outbox"));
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
        Decisions::new(&old.files("phone")).waiting().unwrap().0 == [decided.clone()]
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
