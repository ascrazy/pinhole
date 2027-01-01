//! Publishing from the phone: never twice, and never lost, wherever the app or the connection ends. See
//! docs/publishing.md.
#![allow(clippy::unwrap_used)]

mod common;

use std::{collections::BTreeMap, thread, time::Duration};

use common::{
    Backend, Phone,
    osm::{Changeset, Cut},
    permit, permit_of, until,
};
use pinhole_core::data::{ObjectId, Ticket, TicketState};
use pinhole_core::{
    places::Element,
    record::{Record, SentBy, WITHOUT_PHOTO},
    words::{BLOCKED, NOT_CONNECTED, is_other_account},
};
use pinhole_phone::{
    decisions::{Act, Decided},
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
    let all: Value = serde_json::from_str(include_str!("data/uploads.json")).unwrap();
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

/// So that the map with the old places can leave them out.
#[test]
fn the_app_hears_which_places_an_edit_has_changed() {
    let backend = Backend::start(1.0);
    let before = before();
    for (n, about) in ["hours", "a new place", "in place of another"]
        .into_iter()
        .enumerate()
    {
        let case = before.case(about);
        backend.osm.reset(&before.objects);
        let credentials = Credentials::memory();
        let record = std::slice::from_ref(&case.record);
        let phone = phone_with(&backend, &format!("phone-{n}"), &credentials, record);
        publish(&phone);
        let mut heard = phone.hears("what was changed", |news| match news {
            News::Published(objects) => Some(objects),
            _ => None,
        });
        phone.stop();
        // Everything that is not as it was before, or gone.
        let osm = backend.osm.lock();
        let now: Vec<_> = osm.objects.values().collect();
        let new = now.iter().filter(|object| !before.objects.contains(object));
        let gone = before.objects.iter().filter(|old| {
            !now.iter()
                .any(|object| object["type"] == old["type"] && object["id"] == old["id"])
        });
        let mut changed: Vec<ObjectId> = new
            .copied()
            .chain(gone)
            .map(|object| format!("{}/{}", object["type"].as_str().unwrap(), object["id"]))
            .map(|name| name.parse().unwrap())
            .collect();
        heard.sort();
        changed.sort();
        assert_eq!(heard, changed, "{about}");
        assert!(!heard.is_empty(), "{about}");
    }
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

/// A changeset of the developer that no phone knows of.
fn unknown(made_with: &str, is_open: bool, uploads: Vec<String>) -> Changeset {
    Changeset {
        uid: 1,
        created_at: "2026-12-30T12:00:00Z".into(),
        tags: BTreeMap::from([("created_by".into(), made_with.into())]),
        is_open,
        document: String::new(),
        uploads,
        bodies: Vec::new(),
    }
}

/// The phone's list can be an older copy, or gone. So before a new place, it looks for it on the map.
#[test]
fn only_the_same_place_counts_as_sent_before() {
    let backend = Backend::start(1.0);
    let before = before();
    let case = before.case("a new place");
    let same = case
        .upload
        .replace(r#"id="-1" version="0""#, r#"id="900" version="1""#);
    let street = same.replace("52.5000000", "52.5002000");
    let fewer = same.replace(r#"<tag k="opening_hours" v="Mo 10:00-17:00"/>"#, "");
    assert!(street != same && fewer != same);
    for (n, (others, is_there)) in [
        // Another branch down the street, one with other details, and one by another app.
        (
            vec![
                unknown("Pinhole", false, vec![street]),
                unknown("Pinhole 0.1.60", false, vec![fewer]),
                unknown("iD 2.43.1", false, vec![same.clone()]),
            ],
            false,
        ),
        (
            vec![unknown("Pinhole 0.1.60", false, vec![same.clone()])],
            true,
        ),
        (
            vec![unknown("OSM Companion 0.1.2", false, vec![same])],
            true,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        backend.osm.reset(&before.objects);
        let known = others.len();
        backend.osm.lock().changesets = others;
        let record = std::slice::from_ref(&case.record);
        let name = format!("phone-{n}");
        let phone = phone_with(&backend, &name, &Credentials::memory(), record);
        publish(&phone);
        phone.until_one(TicketState::Sent);
        let new = backend.osm.lock().uploads() - known;
        assert_eq!(new, usize::from(!is_there), "{n}");
    }
}

#[test]
fn an_upload_that_nobody_knows_of_cannot_arrive_late() {
    let backend = Backend::start(1.0);
    let before = before();
    let case = before.case("a new place");
    backend.osm.reset(&before.objects);
    backend.osm.lock().changesets = vec![
        unknown("Pinhole 0.1.60", true, Vec::new()),
        unknown("iD 2.43.1", true, Vec::new()),
    ];
    let record = std::slice::from_ref(&case.record);
    let phone = phone_with(&backend, "phone", &Credentials::memory(), record);
    publish(&phone);
    phone.until_one(TicketState::Sent);
    let osm = backend.osm.lock();
    let is_open: Vec<_> = osm.changesets.iter().map(|one| one.is_open).collect();
    // What the mapper does with another app is none of our business.
    assert_eq!(is_open[..2], [false, true]);
    assert_eq!(osm.uploads(), 1);
    assert_eq!(plain(&osm.objects), plain(&case.map));
}

#[test]
fn without_knowing_what_was_sent_before_no_place_is_added() {
    let backend = Backend::start(1.0);
    let before = before();
    // Whatever the reason, it is no refusal of the place or of the mapper.
    for status in [500, 404, 403, 401] {
        backend.osm.reset(&before.objects);
        backend.osm.lock().list_status = Some(status);
        let credentials = Credentials::memory();
        let record = std::slice::from_ref(&before.case("a new place").record);
        let name = format!("phone-{status}");
        let phone = phone_with(&backend, &name, &credentials, record);
        publish(&phone);
        let waits = phone.until("it waits", |all| all[0].problem.is_some());
        assert_eq!(waits[0].state, TicketState::Ready, "{status}");
        assert!(waits[0].problem.as_ref().unwrap().contains("keeps trying"));
        assert_eq!(backend.osm.lock().uploads(), 0, "{status}");
        assert!(permit_of(&credentials, 1).is_some(), "{status}");
        backend.osm.lock().list_status = None;
        phone.send(Command::Visible(true));
        phone.until_one(TicketState::Sent);
        assert_eq!(backend.osm.lock().uploads(), 1, "{status}");
    }
    // Existing places do not need it, because OpenStreetMap checks their version.
    backend.osm.reset(&before.objects);
    backend.osm.lock().list_status = Some(500);
    let record = std::slice::from_ref(&before.case("hours").record);
    let phone = phone_with(&backend, "phone", &Credentials::memory(), record);
    publish(&phone);
    phone.until_one(TicketState::Sent);
}

#[test]
fn edits_by_others_are_kept() {
    let backend = Backend::start(1.0);
    let before = before();
    let case = before.case("hours");
    backend.osm.reset(&before.objects);
    backend.osm.set_mood(common::osm::Mood::Overtaken);
    let record = std::slice::from_ref(&case.record);
    let phone = phone_with(&backend, "phone", &Credentials::memory(), record);
    publish(&phone);
    phone.until_one(TicketState::Sent);
    let osm = backend.osm.lock();
    let there = &osm.objects["node/1"];
    assert_eq!(there["tags"]["name"], "Another name");
    let hours = &case.map["node/1"]["tags"]["opening_hours"];
    assert_eq!(&there["tags"]["opening_hours"], hours);
    assert_eq!(osm.uploads(), 1);
    let tries = osm.requests.iter().filter(|one| one.ends_with("/upload"));
    assert_eq!(tries.count(), 2, "the first one was refused");
}

#[test]
fn a_place_is_only_replaced_as_the_mapper_saw_it() {
    let backend = Backend::start(1.0);
    let before = before();
    let case = before.case("in place of another");
    for (why, words) in [
        ("changed", "map changed"),
        ("gone", "map changed"),
        ("used", "part of a building"),
    ] {
        backend.osm.reset(&before.objects);
        let record = std::slice::from_ref(&case.record);
        let name = format!("phone-{why}");
        let phone = phone_with(&backend, &name, &Credentials::memory(), record);
        let ticket = phone.until_one(TicketState::NeedsReview);
        {
            let mut osm = backend.osm.lock();
            match why {
                "gone" => drop(osm.objects.remove("node/4")),
                "used" => osm.change("node/4", |old| old["used"] = true.into()),
                _ => osm.change("node/4", |old| old["tags"]["name"] = "Older".into()),
            }
        }
        phone.act(&ticket, Act::Done);
        let back = phone.until_one(TicketState::NeedsChoice);
        assert!(back.problem.unwrap().contains(words), "{why}");
        assert!(back.place.is_none(), "{why}");
        let osm = backend.osm.lock();
        assert_eq!(osm.uploads(), 0, "{why}");
        assert_eq!(osm.objects.contains_key("node/4"), why != "gone");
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
    backend.osm.lock().upload_status = None;
    // Whatever the mapper does.
    until("sent", || {
        phone.send(Command::Visible(true));
        backend.osm.lock().uploads() == 1
    });
    phone.until_one(TicketState::Sent);
    let osm = backend.osm.lock();
    let all = || osm.requests.iter().zip(&osm.times);
    let uploads: Vec<_> = all()
        .filter(|(name, _)| name.ends_with("/upload"))
        .collect();
    assert!(uploads.len() > 1, "it was not refused: {:?}", osm.requests);
    for (name, refused) in &uploads[..uploads.len() - 1] {
        // Nothing but the end of that changeset.
        let close = name.replace("POST", "PUT").replace("/upload", "/close");
        let (next, time) = all()
            .find(|(name, time)| time > refused && **name != close)
            .unwrap();
        let rest = time.duration_since(**refused);
        assert!(rest >= Duration::from_secs(3), "{next} after {rest:?}");
    }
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
    until("Android need not wait for it", || {
        phone.transfer.now().packed() == 0
    });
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

/// As an app from before the update left it: finished, and perhaps sent by our server.
fn handed_over(record: &Record) -> Record {
    let mut record = record.clone();
    record.done(new_id(), 1, [], 5).unwrap();
    record.sending.as_mut().unwrap().by = SentBy::Server;
    record
}

/// Our server cannot be asked any more, and nobody else knows what became of such an edit. So it is never sent by
/// itself. If the mapper publishes it again, it is on the map once, whatever the server had done.
#[test]
fn an_edit_that_the_server_may_have_sent_waits_for_the_mapper() {
    let backend = Backend::start(1.0);
    let before = before();
    for about in ["hours", "a building", "a new place", "in place of another"] {
        let case = before.case(about);
        for was_sent in [false, true] {
            let step = format!("{about}, {was_sent}");
            backend.osm.reset(&before.objects);
            if was_sent {
                // In the name of the same mapper, and no phone knows of it.
                let record = std::slice::from_ref(&case.record);
                let credentials = Credentials::memory();
                let server = phone_with(
                    &backend,
                    &format!("server for {step}"),
                    &credentials,
                    record,
                );
                publish(&server);
                server.until_one(TicketState::Sent);
                server.stop();
            }
            let uploads = || backend.osm.lock().uploads();
            assert_eq!(uploads(), usize::from(was_sent), "{step}");
            let credentials = Credentials::memory();
            let old = handed_over(&case.record);
            let name = format!("phone for {step}");
            let phone = phone_with(&backend, &name, &credentials, std::slice::from_ref(&old));
            let waits = phone.until_one(TicketState::NeedsReview);
            assert!(waits.problem.unwrap().contains("on the map already"));
            assert_eq!(waits.changes.len(), case.record.changes.len(), "{step}");
            phone.send(Command::Visible(true));
            thread::sleep(Duration::from_millis(700));
            assert_eq!(uploads(), usize::from(was_sent), "{step}");
            phone.stop();
            // The same after a restart.
            let phone = backend.open(&name, credentials);
            publish(&phone);
            phone.until_one(TicketState::Sent);
            assert_eq!(uploads(), 1, "{step}");
            assert_eq!(
                plain(&backend.osm.lock().objects),
                plain(&case.map),
                "{step}"
            );
            phone.stop();
        }
    }
    let asked = backend.world.get(|world| world.paths.clone());
    assert!(
        asked.iter().all(|path| path.ends_with("/servers")),
        "{asked:?}"
    );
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

/// A place on the map as the mapper sees it there.
fn place(objects: &[Value], name: &str) -> Element {
    let object = objects
        .iter()
        .find(|object| format!("{}/{}", object["type"].as_str().unwrap(), object["id"]) == name);
    let object = object.unwrap();
    Element {
        object: name.parse().unwrap(),
        version: object["version"].as_i64().unwrap(),
        lat: object["lat"].as_f64().unwrap_or(52.0),
        lon: object["lon"].as_f64().unwrap_or(4.0),
        tags: serde_json::from_value(object["tags"].clone()).unwrap(),
    }
}

/// The mapper takes a place off the map.
fn remove(phone: &Phone, place: Element, osm_id: i64) {
    phone.send(Command::Act(Decided {
        id: new_id(),
        osm_id,
        order: 1,
        walk_id: WITHOUT_PHOTO.into(),
        ticket_id: new_id(),
        revision: 1,
        after: None,
        act: Act::RemovePlace(place),
    }));
}

#[test]
fn a_place_is_removed_once_wherever_it_is_cut_off() {
    let backend = Backend::start(1.0);
    let objects = before().objects;
    let mut runs = 0;
    for (name, kept) in [
        ("node/4", None),
        (
            "way/2",
            Some([("building", "yes"), ("note", "a \"b\" & <c>")]),
        ),
    ] {
        for how in [Cut::Before, Cut::After, Cut::Held] {
            for restarts in [false, true] {
                for at in 0.. {
                    let step = format!("{name}, {how:?} request {at}, restarts: {restarts}");
                    backend.osm.reset(&objects);
                    backend.osm.cut_at(at, how);
                    let credentials = Credentials::memory();
                    let folder = format!("phone-{runs}");
                    runs += 1;
                    let mut phone = phone_with(&backend, &folder, &credentials, &[]);
                    is_signed_in(&phone, 1, true);
                    remove(&phone, place(&objects, name), 1);
                    until("cut off or over", || {
                        let osm = backend.osm.lock();
                        let is_over = osm.changesets.first().is_some_and(|one| !one.is_open);
                        drop(osm);
                        backend.osm.is_cut_off() || is_over
                    });
                    let was_cut_off = backend.osm.is_cut_off();
                    if was_cut_off && restarts {
                        phone.stop();
                        backend.osm.mend();
                        phone = backend.open(&folder, credentials.clone());
                    }
                    backend.osm.mend();
                    phone.send(Command::Visible(true));
                    // The phone may still have to find out that it has arrived.
                    until("removed and written down", || {
                        let there = backend.osm.lock().objects.get(name).cloned();
                        let is_gone = there.is_none_or(|there| there["tags"].get("shop").is_none());
                        let files = library::folder(&backend.files(&folder));
                        is_gone && Local::open(&files).unwrap().records().is_empty()
                    });
                    phone.stop();
                    let osm = backend.osm.lock();
                    assert_eq!(osm.uploads(), 1, "{step}");
                    let there = osm.objects.get(name).map(|there| there["tags"].clone());
                    let kept = kept.map(|kept| serde_json::json!(BTreeMap::from(kept)));
                    assert_eq!(there, kept, "{step}");
                    assert_eq!(
                        osm.objects.len(),
                        objects.len() - usize::from(kept.is_none())
                    );
                    drop(osm);
                    let local = Local::open(&library::folder(&backend.files(&folder))).unwrap();
                    assert!(local.records().is_empty() && local.walks().is_empty());
                    if !was_cut_off {
                        assert!(at >= 4, "{step}");
                        break;
                    }
                }
            }
        }
    }
}

#[test]
fn a_place_is_only_removed_as_the_mapper_saw_it() {
    let backend = Backend::start(1.0);
    let objects = before().objects;
    for (why, words) in [
        ("changed", Some("Someone else has changed it")),
        ("used", Some("part of something larger")),
        ("gone", None),
    ] {
        backend.osm.reset(&objects);
        {
            let mut osm = backend.osm.lock();
            match why {
                "gone" => drop(osm.objects.remove("node/4")),
                "used" => osm.objects.get_mut("node/4").unwrap()["used"] = true.into(),
                _ => osm.change("node/4", |object| object["tags"]["name"] = "New".into()),
            }
        }
        let name = format!("phone-{why}");
        let phone = phone_with(&backend, &name, &Credentials::memory(), &[]);
        is_signed_in(&phone, 1, true);
        let place = place(&objects, "node/4");
        remove(&phone, place.clone(), 1);
        let heard = phone.hears("how it went", |news| match news {
            News::NotRemoved(there, why) => Some((there.object, Some(why))),
            // Somebody else was faster, so it has no pin any more either.
            News::Published(objects) => Some((objects[0], None)),
            _ => None,
        });
        assert_eq!(heard.0, place.object, "{why}");
        assert_eq!(heard.1.is_some(), words.is_some(), "{why}");
        assert!(heard.1.is_none_or(|heard| heard.contains(words.unwrap())));
        phone.hears("that nothing is on its way", |news| match news {
            News::Removals(removals) => removals.is_empty().then_some(()),
            _ => None,
        });
        phone.stop();
        assert_eq!(backend.osm.lock().uploads(), 0, "{why}");
    }
}

#[test]
fn a_removal_says_what_it_is_and_can_be_taken_back_by_who_is_there_now() {
    let backend = Backend::start(1.0);
    let objects = before().objects;
    backend.osm.reset(&objects);
    let phone = phone_with(&backend, "phone", &Credentials::memory(), &[]);
    is_signed_in(&phone, 1, true);
    remove(&phone, place(&objects, "node/4"), 7);
    let ticket = phone.hears("the removal", |news| match news {
        News::Removals(mut removals) => removals.pop(),
        _ => None,
    });
    assert!(is_other_account(ticket.problem.as_deref().unwrap()));
    assert!(ticket.photos.is_empty());
    phone.act(&ticket, Act::TakeBack);
    phone.hears("that it is taken back", |news| match news {
        News::Removals(removals) => removals.is_empty().then_some(()),
        _ => None,
    });
    assert_eq!(backend.osm.lock().uploads(), 0);
    remove(&phone, place(&objects, "node/4"), 1);
    phone.hears("that it is gone", |news| match news {
        News::Published(objects) => (objects == ["node/4".parse().unwrap()]).then_some(()),
        _ => None,
    });
    phone.stop();
    let osm = backend.osm.lock();
    let document = &osm.changesets[0].document;
    assert!(
        document.contains("which is not there any more"),
        "{document}"
    );
    assert!(document.contains("local knowledge"), "{document}");
}

#[test]
fn a_pin_edit_survives_restart_and_a_conflict_without_claiming_a_survey() {
    use pinhole_core::data::{Decide, Decision};
    let backend = Backend::start(1.0);
    let objects = before().objects;
    backend.osm.reset(&objects);
    let credentials = Credentials::memory();
    let phone = phone_with(&backend, "pin", &credentials, &[]);
    is_signed_in(&phone, 1, true);
    let original = place(&objects, "node/4");
    phone.send(Command::EditPlace(original.clone()));
    let ticket = phone.until_one(TicketState::NeedsReview);
    assert!(ticket.photos.is_empty() && ticket.changes.is_empty());
    phone.act(
        &ticket,
        Act::Decide(Decide {
            expected_revision: 0,
            key: "addr:street".into(),
            value: Some("Sea Lane".into()),
            decision: Decision::Accepted,
        }),
    );
    phone.hears("saved draft", |news| match news {
        News::Saved(t) if t.changes.len() == 1 => Some(()),
        _ => None,
    });
    phone.stop();
    let phone = backend.open("pin", credentials);
    is_signed_in(&phone, 1, true);
    phone.send(Command::EditPlace(original.clone()));
    let id = phone.hears("existing draft", |news| match news {
        News::Editing(id) => Some(id),
        _ => None,
    });
    assert_eq!(id, ticket.id);
    backend.osm.lock().change("node/4", |object| {
        object["tags"]["addr:street"] = "New".into()
    });
    publish(&phone);
    let back = phone.until("conflicting change", |tickets| {
        tickets
            .iter()
            .any(|ticket| ticket.state == TicketState::NeedsReview && ticket.problem.is_some())
    });
    assert_eq!(back[0].changes[0].old.as_deref(), Some("New"));
    assert_eq!(back[0].changes[0].value.as_deref(), Some("Sea Lane"));
    assert_eq!(backend.osm.lock().uploads(), 0);
    phone.act(&back[0], Act::Done);
    phone.hears("published", |news| match news {
        News::Published(places) if places.contains(&original.object) => Some(()),
        _ => None,
    });
    phone.stop();
    let osm = backend.osm.lock();
    assert_eq!(osm.uploads(), 1);
    let tags = &osm.changesets[0].tags;
    assert!(!tags.contains_key("source") && !tags["comment"].contains("sign"));
    assert_eq!(osm.objects["node/4"]["tags"]["addr:street"], "Sea Lane");
    assert!(
        Local::open(&library::folder(&backend.files("pin")))
            .unwrap()
            .records()
            .is_empty()
    );
}
