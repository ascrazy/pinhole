//! Publishing from the phone: never twice, and never lost, wherever the app or the connection ends. See
//! docs/publishing.md.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    collections::BTreeMap,
    thread,
    time::{Duration, Instant},
};

use common::{Backend, Phone, osm::Cut, permit, permit_of, until};
use pinhole_api::{Ticket, TicketState};
use pinhole_core::{
    edit::Payload,
    record::{Record, SentBy},
    words::{BLOCKED, NOT_CONNECTED, is_other_account},
};
use pinhole_phone::{
    decisions::Act,
    library,
    local::{Local, Walk},
    outbox::new_id,
    owner::GUEST,
    session::Trouble,
    worker::{Command, News},
};
use rune::credentials::Credentials;
use serde_json::Value;

/// What the server sent for these decisions before phones did it themselves. See tests/data/README.md.
struct Before {
    objects: Vec<Value>,
    cases: Vec<Case>,
}

struct Case {
    about: String,
    /// The ticket right before "Publish".
    record: Record,
    changeset: String,
    upload: String,
    /// The map afterwards.
    map: BTreeMap<String, Value>,
}

fn before() -> Before {
    let all: Value = serde_json::from_str(include_str!("../../tests/data/uploads.json")).unwrap();
    let get = |value: &Value| value.clone();
    let text = |value: &Value| value.as_str().unwrap().to_owned();
    let case = |case: &Value| Case {
        about: text(&case["about"]),
        record: serde_json::from_value(get(&case["record"])).unwrap(),
        changeset: text(&case["changeset"]),
        upload: text(&case["upload"]),
        map: serde_json::from_value(get(&case["map"])).unwrap(),
    };
    Before {
        objects: serde_json::from_value(get(&all["objects"])).unwrap(),
        cases: all["cases"].as_array().unwrap().iter().map(case).collect(),
    }
}

impl Before {
    fn case(&self, about: &str) -> &Case {
        self.cases.iter().find(|case| case.about == about).unwrap()
    }
}

/// A phone of the developer that has these tickets, and nothing else.
fn phone_with(backend: &Backend, name: &str, credentials: &Credentials, all: &[Record]) -> Phone {
    let local = Local::open(&library::folder(&backend.files(name))).unwrap();
    for record in all {
        let walk = Walk {
            id: record.walk_id.clone(),
            created_at: 1,
        };
        assert_eq!(local.add(&walk, record.clone()).unwrap(), None);
    }
    local.close();
    backend.connect_as(name, 1, "Developer");
    permit(credentials, 1, "fake");
    backend.open(name, credentials.clone())
}

fn publish(phone: &Phone) -> Ticket {
    let ticket = phone.until_one(TicketState::NeedsReview);
    phone.act(&ticket, Act::Done);
    ticket
}

/// The map without what only this stand-in counts in another way: the numbers of new places.
fn plain(map: &BTreeMap<String, Value>) -> Vec<Value> {
    let mut all: Vec<_> = map.values().cloned().collect();
    for object in &mut all {
        if object["id"].as_i64().unwrap() >= 1000 {
            object["id"] = Value::Null;
        }
    }
    all.sort_by_key(Value::to_string);
    all
}

fn is_signed_in(phone: &Phone, osm_id: i64, wanted: bool) {
    phone.publishes_for(osm_id, wanted);
}

#[test]
fn the_same_decisions_give_the_same_upload_as_on_the_server() {
    let backend = Backend::start(1.0);
    let before = before();
    for (n, case) in before.cases.iter().enumerate() {
        backend.osm.reset(&before.objects);
        let credentials = Credentials::memory();
        let record = std::slice::from_ref(&case.record);
        let phone = phone_with(&backend, &format!("phone-{n}"), &credentials, record);
        publish(&phone);
        phone.until_one(TicketState::Sent);
        phone.stop();
        let osm = backend.osm.lock();
        let [changeset] = &osm.changesets[..] else {
            panic!("{}", case.about)
        };
        let version = |text: &str| text.replace("Pinhole dev", "Pinhole VERSION");
        assert_eq!(
            version(&changeset.document),
            case.changeset,
            "{}",
            case.about
        );
        let upload = changeset.bodies[0].replace("changeset=\"5001\"", "changeset=\"1\"");
        assert_eq!(upload, case.upload, "{}", case.about);
        // The stand-in of that time took the members of a relation for the points of a line.
        if case.about != "a relation" {
            assert_eq!(plain(&osm.objects), plain(&case.map), "{}", case.about);
        }
    }
}

/// How it goes on after the connection has ended.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Then {
    /// The app is still there.
    GoesOn,
    /// Android has ended the app in the same moment.
    Restarts,
    /// The same, and an upload that was on its way arrives before the app is started again.
    ArrivesMeanwhile,
}

/// Publishes once for each request that this takes, and ends the connection there.
fn cut_everywhere(about: &str) {
    let backend = Backend::start(1.0);
    let before = before();
    let case = before.case(about);
    let mut runs = 0;
    for how in [Cut::Before, Cut::After, Cut::Held] {
        for then in [Then::GoesOn, Then::Restarts, Then::ArrivesMeanwhile] {
            if then == Then::ArrivesMeanwhile && how != Cut::Held {
                continue;
            }
            for at in 0.. {
                let step = format!("{about}, {how:?} request {at}, {then:?}");
                backend.osm.reset(&before.objects);
                backend.osm.cut_at(at, how);
                let credentials = Credentials::memory();
                let name = format!("phone-{runs}");
                let record = std::slice::from_ref(&case.record);
                let phone = phone_with(&backend, &name, &credentials, record);
                runs += 1;
                publish(&phone);
                until("cut off or over", || {
                    let is_over = backend
                        .osm
                        .lock()
                        .changesets
                        .first()
                        .is_some_and(|one| !one.is_open);
                    backend.osm.is_cut_off() || is_over
                });
                if !backend.osm.is_cut_off() {
                    // It needs no more requests than that.
                    assert!(at >= 4, "{step}");
                    phone.stop();
                    break;
                }
                let requests = backend.osm.lock().requests.clone();
                let is_upload = requests[at].ends_with("/upload");
                let phone = if then == Then::GoesOn {
                    backend.osm.mend();
                    phone
                } else {
                    phone.stop();
                    if then == Then::ArrivesMeanwhile {
                        backend.osm.arrive_late();
                    }
                    backend.osm.mend();
                    backend.open(&name, credentials.clone())
                };
                phone.send(Command::Visible(true));
                let sent = phone.until_one(TicketState::Sent);
                assert!(sent.map_url.is_some() && sent.problem.is_none(), "{step}");
                // Whatever is still on its way is refused now.
                if how == Cut::Held && is_upload && then != Then::ArrivesMeanwhile {
                    assert_eq!(backend.osm.arrive_late().unwrap().as_u16(), 409, "{step}");
                }
                phone.stop();
                let osm = backend.osm.lock();
                assert_eq!(osm.uploads(), 1, "{step}: {requests:?}");
                assert_eq!(plain(&osm.objects), plain(&case.map), "{step}");
            }
        }
    }
    assert!(runs > 20, "only {runs}");
}

#[test]
fn a_change_is_published_once_wherever_it_is_cut_off() {
    cut_everywhere("hours");
}

#[test]
fn a_building_is_published_once_wherever_it_is_cut_off() {
    cut_everywhere("a building");
}

#[test]
fn a_new_place_is_published_once_wherever_it_is_cut_off() {
    cut_everywhere("a new place");
}

#[test]
fn a_replaced_place_is_published_once_wherever_it_is_cut_off() {
    cut_everywhere("in place of another");
}

/// The connection ends again and again, also while the phone finds out what became of the last try.
#[test]
fn a_bad_connection_all_the_time_publishes_once() {
    let backend = Backend::start(1.0);
    let before = before();
    for (n, about) in ["a new place", "hours"].into_iter().enumerate() {
        let case = before.case(about);
        for how in [Cut::Before, Cut::After] {
            backend.osm.reset(&before.objects);
            let credentials = Credentials::memory();
            let name = format!("phone-{n}-{how:?}");
            backend.osm.cut_at(0, how);
            let record = std::slice::from_ref(&case.record);
            let mut phone = phone_with(&backend, &name, &credentials, record);
            publish(&phone);
            // Each time, it gets one request further than before.
            for at in 1..14 {
                until("cut off or over", || {
                    backend.osm.is_cut_off() || backend.osm.lock().uploads() == 1
                });
                // It may still have to find out.
                thread::sleep(Duration::from_millis(100));
                phone.stop();
                backend.osm.mend();
                backend.osm.cut_at(at, how);
                phone = backend.open(&name, credentials.clone());
            }
            backend.osm.mend();
            phone.send(Command::Visible(true));
            phone.until_one(TicketState::Sent);
            let osm = backend.osm.lock();
            assert_eq!(osm.uploads(), 1, "{about} {how:?}");
            assert_eq!(plain(&osm.objects), plain(&case.map), "{about} {how:?}");
        }
    }
}

#[test]
fn a_copy_that_is_behind_does_not_mean_that_nothing_arrived() {
    let backend = Backend::start(1.0);
    let before = before();
    let case = before.case("a new place");
    backend.osm.reset(&before.objects);
    backend.osm.lock().is_behind = true;
    backend.osm.set_mood(common::osm::Mood::AnswerLost);
    let credentials = Credentials::memory();
    let record = std::slice::from_ref(&case.record);
    let phone = phone_with(&backend, "phone", &credentials, record);
    publish(&phone);
    until("cut off", || backend.osm.is_cut_off());
    backend.osm.mend();
    phone.send(Command::Visible(true));
    let waits = phone.until("it is uncertain", |all| {
        let words = all[0].problem.as_deref().unwrap_or_default();
        words.contains("finding out")
    });
    assert_eq!(waits[0].state, TicketState::Ready);
    thread::sleep(Duration::from_millis(1500));
    assert_eq!(backend.osm.lock().uploads(), 1);
    backend.osm.lock().is_behind = false;
    phone.send(Command::Visible(true));
    phone.until_one(TicketState::Sent);
    assert_eq!(backend.osm.lock().uploads(), 1);
}

#[test]
fn a_second_phone_with_the_same_place_adds_nothing() {
    let backend = Backend::start(1.0);
    let before = before();
    for about in ["a new place", "hours"] {
        let case = before.case(about);
        backend.osm.reset(&before.objects);
        for name in ["one", "two"] {
            let name = format!("{about}-{name}");
            let record = std::slice::from_ref(&case.record);
            let phone = phone_with(&backend, &name, &Credentials::memory(), record);
            publish(&phone);
            assert!(phone.until_one(TicketState::Sent).map_url.is_some());
        }
        let osm = backend.osm.lock();
        assert_eq!(osm.uploads(), 1, "{about}");
        assert_eq!(plain(&osm.objects), plain(&case.map), "{about}");
    }
}

#[test]
fn a_photo_that_is_on_the_map_can_go_and_its_edit_stays_known() {
    let backend = Backend::start(1.0);
    let before = before();
    let case = before.case("a new place");
    backend.osm.reset(&before.objects);
    let credentials = Credentials::memory();
    let record = std::slice::from_ref(&case.record);
    let phone = phone_with(&backend, "phone", &credentials, record);
    publish(&phone);
    let ticket = phone.until_one(TicketState::Sent);
    phone.act(&ticket, Act::Remove);
    phone.hears("it is removed", |news| match news {
        News::Removed(id) => (id == ticket.id).then_some(()),
        _ => None,
    });
    phone.stop();

    // After a restart, it is still gone, and nothing more was sent.
    let phone = backend.open("phone", credentials);
    is_signed_in(&phone, 1, true);
    phone.stop();
    let local = Local::open(&library::folder(&backend.files("phone"))).unwrap();
    assert!(local.records().is_empty() && local.walks().is_empty());
    // Otherwise, the next new place could be taken for this one.
    let is_from_it = |n| local.of_changeset(n).unwrap() == Some(ticket.id.clone());
    assert!((5001..5010).any(is_from_it));
    let osm = backend.osm.lock();
    assert_eq!(osm.uploads(), 1);
    assert_eq!(plain(&osm.objects), plain(&case.map));
}

#[test]
fn a_withdrawn_permission_loses_nothing() {
    let backend = Backend::start(1.0);
    let before = before();
    let case = before.case("hours");
    backend.osm.reset(&before.objects);
    backend.osm.lock().tokens.clear();
    let credentials = Credentials::memory();
    let record = std::slice::from_ref(&case.record);
    let phone = phone_with(&backend, "phone", &credentials, record);
    is_signed_in(&phone, 1, true);
    publish(&phone);
    is_signed_in(&phone, 1, false);
    let waits = phone.until("it waits", |all| {
        all[0].problem.as_deref() == Some(NOT_CONNECTED)
    });
    assert_eq!(waits[0].state, TicketState::Ready);
    assert_eq!(permit_of(&credentials, 1), None);
    phone.stop();
    let phone = backend.open("phone", credentials.clone());
    is_signed_in(&phone, 1, false);
    backend.osm.lock().who = (1, "Developer".into());
    phone.sign_in(&backend.osm);
    phone.until_one(TicketState::Sent);
    assert_eq!(backend.osm.lock().uploads(), 1);
    // Nobody asked our server for anything: it never knew this mapper.
    let paths = backend.world.get(|world| world.paths.clone());
    assert!(
        paths.iter().all(|path| path.ends_with("/servers")),
        "{paths:?}"
    );
}

/// It was uploaded, nobody knows how that ended, and then the permission was gone.
#[test]
fn what_is_uncertain_is_found_out_without_a_permission() {
    let backend = Backend::start(1.0);
    let before = before();
    let case = before.case("a new place");
    backend.osm.reset(&before.objects);
    backend.osm.set_mood(common::osm::Mood::AnswerLost);
    let record = std::slice::from_ref(&case.record);
    let phone = phone_with(&backend, "phone", &Credentials::memory(), record);
    publish(&phone);
    until("cut off", || backend.osm.is_cut_off());
    backend.osm.lock().tokens.clear();
    backend.osm.mend();
    phone.send(Command::Visible(true));
    is_signed_in(&phone, 1, false);
    phone.until("it waits", |all| {
        all[0].problem.as_deref() == Some(NOT_CONNECTED)
    });
    // An hour later, the changeset has closed itself.
    backend.osm.lock().changesets[0].is_open = false;
    phone.send(Command::Visible(true));
    phone.until_one(TicketState::Sent);
    assert_eq!(backend.osm.lock().uploads(), 1);
}

#[test]
fn a_blocked_account_waits_and_need_not_sign_in_again() {
    let backend = Backend::start(1.0);
    let before = before();
    backend.osm.reset(&before.objects);
    backend.osm.lock().is_blocked = true;
    let credentials = Credentials::memory();
    let record = std::slice::from_ref(&before.case("hours").record);
    let phone = phone_with(&backend, "phone", &credentials, record);
    publish(&phone);
    phone.until("it says why", |all| {
        all[0].problem.as_deref() == Some(BLOCKED) && all[0].problem_is_error
    });
    assert!(permit_of(&credentials, 1).is_some());
    backend.osm.lock().is_blocked = false;
    phone.send(Command::Visible(true));
    phone.until_one(TicketState::Sent);
}

#[test]
fn openstreetmap_is_left_alone_for_as_long_as_it_wants() {
    let backend = Backend::start(1.0);
    let before = before();
    backend.osm.reset(&before.objects);
    backend.osm.lock().upload_status = Some(429);
    let record = std::slice::from_ref(&before.case("hours").record);
    let phone = phone_with(&backend, "phone", &Credentials::memory(), record);
    publish(&phone);
    phone.until("it says so", |all| {
        let words = all[0].problem.as_deref().unwrap_or_default();
        words.contains("wants a break")
    });
    let refused = Instant::now();
    backend.osm.lock().upload_status = None;
    // Whatever the mapper does.
    while refused.elapsed() < Duration::from_secs(2) {
        phone.send(Command::Visible(true));
        thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(backend.osm.lock().uploads(), 0);
    phone.until_one(TicketState::Sent);
    assert!(refused.elapsed() > Duration::from_millis(2500));
}

#[test]
fn an_edit_waits_for_its_author_and_nobody_else_sends_it() {
    let backend = Backend::start(1.0);
    let before = before();
    backend.osm.reset(&before.objects);
    backend.osm.cut_at(0, Cut::Before);
    let credentials = Credentials::memory();
    let record = std::slice::from_ref(&before.case("hours").record);
    let phone = phone_with(&backend, "phone", &credentials, record);
    publish(&phone);
    until("cut off", || backend.osm.is_cut_off());
    // Without a connection, the permission cannot be given back yet.
    phone.send(Command::SignOut);
    is_signed_in(&phone, GUEST, false);
    let waits = |words: &str| {
        phone.until("it waits", |all| {
            let problem = all.first().and_then(|one| one.problem.as_deref());
            all.len() == 1 && problem.is_some_and(|problem| problem.contains(words))
        })
    };
    waits(NOT_CONNECTED);
    assert_eq!(permit_of(&credentials, 1), None);
    assert!(backend.osm.lock().tokens.contains_key("fake"));
    phone.stop();
    backend.osm.mend();
    let phone = backend.open("phone", credentials.clone());
    until("given back", || backend.osm.lock().revoked == 1);

    // Someone else signs in, and sees the same photo.
    backend.osm.lock().who = (42, "Anna".into());
    phone.sign_in(&backend.osm);
    is_signed_in(&phone, 42, true);
    phone.until("it waits for its author", |all| {
        let problem = all.first().and_then(|one| one.problem.as_deref());
        problem.is_some_and(|it| is_other_account(it) && it.contains("as Developer"))
    });
    phone.send(Command::Visible(true));
    thread::sleep(Duration::from_millis(1500));
    assert_eq!(backend.osm.lock().uploads(), 0);
    assert_eq!(
        phone.transfer.now().packed(),
        0,
        "Android need not wait for it"
    );
    // The first one comes back, without the second one signing out.
    backend.osm.lock().who = (1, "Developer".into());
    phone.sign_in(&backend.osm);
    is_signed_in(&phone, 1, true);
    phone.until_one(TicketState::Sent);
    assert_eq!(permit_of(&credentials, 42), None);
    until("Anna's is given back", || backend.osm.lock().revoked == 2);
    let osm = backend.osm.lock();
    assert_eq!(osm.uploads(), 1);
    assert!(osm.changesets.iter().all(|one| one.uid == 1));
}

/// It was uploaded, nobody knows how that ended, and then somebody else signed in.
#[test]
fn what_is_uncertain_of_somebody_else_is_only_looked_up() {
    let backend = Backend::start(1.0);
    let before = before();
    backend.osm.reset(&before.objects);
    backend.osm.set_mood(common::osm::Mood::AnswerLost);
    let record = std::slice::from_ref(&before.case("a new place").record);
    let phone = phone_with(&backend, "phone", &Credentials::memory(), record);
    publish(&phone);
    until("cut off", || backend.osm.is_cut_off());
    backend.osm.mend();
    // Before the phone tries again.
    backend.osm.lock().status = Some(503);
    backend.osm.lock().who = (42, "Anna".into());
    let link = phone.browse(&backend.osm, Command::SignIn(None));
    backend.osm.lock().status = None;
    phone.send(Command::Return(link));
    is_signed_in(&phone, 42, true);
    thread::sleep(Duration::from_millis(1000));
    let ready = phone.until_one_of(&[TicketState::Ready, TicketState::Sent]);
    if ready.state == TicketState::Ready {
        // Nobody can take it back, because it may be on the map.
        phone.act(&ready, Act::TakeBack);
        phone.hears("that it stays", |news| {
            matches!(news, News::NotSaved(..)).then_some(())
        });
        backend.osm.lock().changesets[0].is_open = false;
        phone.send(Command::Visible(true));
    }
    phone.until_one(TicketState::Sent);
    let osm = backend.osm.lock();
    assert_eq!(osm.uploads(), 1);
    assert!(osm.changesets.iter().all(|one| one.uid == 1));
}

#[test]
fn whoever_is_there_now_can_take_an_edit_back_and_publish_it_themselves() {
    let backend = Backend::start(1.0);
    let before = before();
    backend.osm.reset(&before.objects);
    backend.osm.cut_at(0, Cut::Before);
    let record = std::slice::from_ref(&before.case("hours").record);
    let phone = phone_with(&backend, "phone", &Credentials::memory(), record);
    publish(&phone);
    until("cut off", || backend.osm.is_cut_off());
    let ready = phone.until_one(TicketState::Ready);
    // As long as its author is signed in, it is on its way.
    phone.act(&ready, Act::TakeBack);
    phone.hears("that it stays", |news| {
        matches!(news, News::NotSaved(..)).then_some(())
    });
    phone.send(Command::SignOut);
    is_signed_in(&phone, GUEST, false);
    backend.osm.mend();
    backend.osm.lock().who = (42, "Anna".into());
    phone.sign_in(&backend.osm);
    is_signed_in(&phone, 42, true);
    let ready = phone.until_one(TicketState::Ready);
    phone.act(&ready, Act::TakeBack);
    publish(&phone);
    phone.until_one(TicketState::Sent);
    let osm = backend.osm.lock();
    assert_eq!(osm.uploads(), 1);
    assert!(osm.changesets.iter().all(|one| one.uid == 42));
}

#[test]
fn signing_in_again_soon_keeps_the_permission() {
    let backend = Backend::start(1.0);
    let before = before();
    backend.osm.reset(&before.objects);
    backend.osm.lock().who = (1, "Developer".into());
    let credentials = Credentials::memory();
    let record = std::slice::from_ref(&before.case("hours").record);
    let phone = phone_with(&backend, "phone", &credentials, record);
    phone.sign_in(&backend.osm);
    until("another token", || {
        permit_of(&credentials, 1).as_deref() != Some("fake")
    });
    // OpenStreetMap has trouble while they sign out, and may give the same token again afterwards.
    backend.osm.lock().status = Some(503);
    phone.send(Command::SignOut);
    is_signed_in(&phone, GUEST, false);
    let link = phone.browse(&backend.osm, Command::SignIn(None));
    backend.osm.lock().status = None;
    phone.send(Command::Return(link));
    is_signed_in(&phone, 1, true);
    let token = permit_of(&credentials, 1).unwrap();
    // Longer than the phone tries to give back the old one.
    thread::sleep(Duration::from_secs(3));
    assert!(backend.osm.lock().tokens.contains_key(&token));
    publish(&phone);
    phone.until_one(TicketState::Sent);
}

/// As an app from before the update left it: finished, and perhaps handed over.
fn handed_over(record: &Record, id: &str) -> Record {
    let mut record = record.clone();
    record.done(id.to_owned(), 1, [], 5).unwrap();
    record.sending.as_mut().unwrap().by = SentBy::Server;
    record
}

#[test]
fn an_edit_from_before_the_update_is_sent_by_one_of_both() {
    let backend = Backend::start(1.0);
    let before = before();
    backend.osm.reset(&before.objects);
    backend.world.change(|world| world.is_offline = true);
    let (old, new) = (before.case("hours"), before.case("a building"));
    let old = handed_over(&old.record, &new_id());
    let credentials = Credentials::memory();
    let phone = phone_with(
        &backend,
        "phone",
        &credentials,
        &[old.clone(), new.record.clone()],
    );
    let is = |id: &str, state| {
        let id = id.to_owned();
        move |all: &[Ticket]| all.iter().any(|one| one.id == id && one.state == state)
    };
    let all = phone.until("both", |all| all.len() == 2);
    let next = all.iter().find(|one| one.id == new.record.id).unwrap();
    phone.act(next, Act::Done);
    // The new one goes out without our server. The old one waits, because only that knows.
    phone.until("the new one", is(&new.record.id, TicketState::Sent));
    thread::sleep(Duration::from_millis(1500));
    assert_eq!(backend.osm.lock().uploads(), 1);
    phone.until("the old one waits", is(&old.id, TicketState::Ready));
    // It never got it.
    backend.world.change(|world| world.is_offline = false);
    phone.send(Command::Visible(true));
    phone.until("the old one", is(&old.id, TicketState::Sent));
    assert_eq!(backend.osm.lock().uploads(), 2);
}

/// Everything about one edit that the server has, as before the update.
fn give_to_server(backend: &Backend, id: &str, record: &Record, payload: &Payload) {
    let payload = serde_json::to_string(payload).unwrap().replace('\'', "''");
    let (walk, ticket) = (&record.walk_id, &record.id);
    backend.change(format!(
        "PRAGMA foreign_keys = OFF;
         INSERT INTO walks (id, created_at, user_id)
             SELECT '{walk}', 1, id FROM users WHERE osm_id = 1;
         INSERT INTO tickets (id, walk_id, state, place_answer, place_answered_by, target_type, target_id,
                              created_at, updated_at)
             VALUES ('{ticket}', '{walk}', 'ready', 'same', 'user', 'node', 1, 1, 1);
         INSERT INTO edits (id, ticket_id, rules_version, status, created_at, updated_at)
             VALUES ('edit', '{ticket}', 1, 'approved', 1, 1);
         INSERT INTO approvals (id, ticket_id, edit_id, payload_json, approved_at)
             VALUES ('{id}', '{ticket}', 'edit', '{payload}', 1);"
    ));
}

#[test]
fn what_the_server_has_is_finished_there_or_comes_back() {
    let before = before();
    let case = before.case("hours");
    for can_send in [true, false] {
        let backend = Backend::start(1.0);
        backend.osm.reset(&before.objects);
        let id = new_id();
        let old = handed_over(&case.record, &id);
        let payload = &old.sending.as_ref().unwrap().payload;
        if !can_send {
            // The mapper has withdrawn the permission that the server had.
            backend.change("UPDATE users SET osm_token = NULL");
        }
        give_to_server(&backend, &id, &old, payload);
        backend.wake.notify_one();
        let phone = phone_with(&backend, "phone", &Credentials::memory(), &[old]);
        phone.send(Command::Visible(true));
        let sent = phone.until_one(TicketState::Sent);
        assert!(sent.map_url.unwrap().ends_with("/node/1"));
        let osm = backend.osm.lock();
        assert_eq!(osm.uploads(), 1);
        assert_eq!(plain(&osm.objects), plain(&case.map));
        let by_phone = osm.changesets[0].tags["created_by"] == "Pinhole dev";
        assert_eq!(by_phone, !can_send);
    }
}

#[test]
fn android_hears_of_what_is_on_its_way_and_can_wake_the_app_for_it() {
    let backend = Backend::start(1.0);
    let before = before();
    backend.osm.reset(&before.objects);
    backend.osm.cut_at(0, Cut::Before);
    let record = std::slice::from_ref(&before.case("hours").record);
    let phone = phone_with(&backend, "phone", &Credentials::memory(), record);
    let ticket = phone.until_one(TicketState::NeedsReview);
    let sending = || phone.transfer.now().sending;
    assert_eq!(sending(), 0);
    // As soon as "Publish" is tapped, although it can still be taken back.
    let done = phone.decided(&ticket, Act::Done, None);
    phone.send(Command::Hold(done.clone()));
    until("it counts", || sending() == 1);
    phone.send(Command::TakeBack(done));
    until("it does not count", || sending() == 0);
    let done = phone.decided(&ticket, Act::Done, None);
    phone.send(Command::Hold(done.clone()));
    phone.send(Command::Release(done));
    until("it does not work", || phone.transfer.now().cannot_send);
    assert_eq!(sending(), 1);
    // There is a network again, which Android notices before the app would try it.
    backend.osm.mend();
    phone.transfer.send_again();
    phone.until_one(TicketState::Sent);
    until("nothing is left", || sending() == 0);
}

#[test]
fn a_sign_in_without_a_code_that_works_says_so() {
    let backend = Backend::start(1.0);
    let phone = backend.open("phone", Credentials::memory());
    let link = phone.browse(&backend.osm, Command::SignIn(None));
    let (_, rest) = link.split_once("code=").unwrap();
    let state = rest.split_once("&state=").unwrap().1;
    let link = format!("me.ascrazy.pinhole://openstreetmap?code=wrong&state={state}");
    phone.send(Command::Return(link));
    let trouble = phone.hears("the trouble", |news| match news {
        News::NotSignedIn(trouble) => Some(trouble),
        _ => None,
    });
    assert_eq!(trouble, Trouble::Expired);
}
