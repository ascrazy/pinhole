//! The phone and the server follow the same rules: whatever happens to a photo, a [`Record`] ends up as
//! the same ticket as in the server's database.
#![allow(clippy::unwrap_used)]

mod common;

use std::{net::SocketAddr, sync::Arc};

use axum::{Router, body::Body, extract::ConnectInfo, http::Request};
use common::{BEARER, ME, PLACE, WALK};
use http_body_util::BodyExt;
use pinhole::{
    api::{self, Context},
    app,
    config::Config,
    osm::Object,
    places::{Element, overpass::Area},
    review,
    store::{Store, places as stored, sending},
    work,
};
use pinhole_ai::{find, read};
use pinhole_api::{
    AnswerPlace, AskForWork, Change, Decide, Decision, Location, Match, NewReading, ObjectId,
    Photo, PlaceAnswer, Places, Task, Ticket, TicketState,
};
use pinhole_core::{
    edit::Export,
    record::{Error, Record},
};
use serde_json::{Value, json};
use tower::ServiceExt;

/// Numbers that look random, but are the same each time.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % sides as u64) as usize
    }

    fn pick<'a, T>(&mut self, all: &'a [T]) -> &'a T {
        &all[self.roll(all.len())]
    }
}

fn tags(dice: &mut Dice) -> Value {
    let mut tags = json!({});
    let kinds = [
        ("shop", "bakery"),
        ("amenity", "cafe"),
        ("shop", "massage"),
        ("office", "insurance"),
    ];
    let (key, value) = *dice.pick(&kinds);
    tags[key] = json!(value);
    let details: [(&str, &[&str]); 9] = [
        ("name", &["Bakkerij", "Lira", "LIRA Massage", "Żabka"]),
        (
            "opening_hours",
            &["Mo-Fr 09:00-17:00", "24/7", "Mo-Fr 09:00-17:00; PH off"],
        ),
        ("phone", &["+48 799 111 997", "+31 20 555 0101"]),
        ("contact:phone", &["+48 22 111 22 33"]),
        (
            "website",
            &["https://lira.example", "http://www.bakkerij.example/"],
        ),
        ("brand", &["Lira"]),
        ("cuisine", &["coffee_shop"]),
        ("check_date", &["2026-12-01", "2027-01-01"]),
        ("internet_access", &["no", "wlan"]),
    ];
    for (key, values) in details {
        if dice.roll(2) == 0 {
            tags[key] = json!(dice.pick(values));
        }
    }
    tags
}

fn frame() -> Value {
    json!({ "left": 100, "top": 200, "right": 500, "bottom": 400 })
}

fn sign(dice: &mut Dice) -> Value {
    let words = |value: &str, certainty: &str| json!({ "value": value, "quote": value, "certainty": certainty, "box": frame() });
    let names = ["BAKKERIJ", "Lira", "Żabka", "Tea House", "Lira masaże"];
    let name = match dice.roll(6) {
        0 => Value::Null,
        n => words(names[n - 1], dice.pick(&["clear", "unsure"])),
    };
    let rule = |days: &[&str], open: &str, close: &str| {
        json!({ "days": days, "closed": false,
        "intervals": [{ "open": open, "close": close }] })
    };
    let week = ["Mo", "Tu", "We", "Th", "Fr"];
    let hours = match dice.roll(3) {
        0 => Value::Null,
        n => {
            let rules = [rule(&week, "09:00", ["17:00", "18:30"][n - 1])];
            json!({ "rules": rules, "quote": "Mo-Fr", "certainty": "clear", "days_guessed": n == 2,
                    "box": frame() })
        }
    };
    let mut facts = Vec::new();
    for (kind, value) in [
        ("phone", "799 111 997"),
        ("website", "lira.example"),
        ("email", "Hello@lira.example"),
        ("wifi", "Free WiFi"),
        ("payment", "Visa, Mastercard"),
    ] {
        if dice.roll(2) == 0 {
            facts.push(json!({ "kind": kind, "value": value, "quote": value,
                "owner": *dice.pick(&["business", "business", "someone_else"]),
                "certainty": "clear", "box": frame() }));
        }
    }
    json!({ "name": name, "category": "massage", "hours": hours, "facts": facts, "notices": [] })
}

struct Both {
    _dir: tempfile::TempDir,
    store: Arc<Store>,
    router: Router,
    area: Area,
    records: Vec<Record>,
    now: i64,
}

impl Both {
    async fn new(dice: &mut Dice) -> Self {
        let (dir, store) = common::store().await;
        let store = Arc::new(store);
        let context = Context::new(Arc::clone(&store), &Config::default()).unwrap();
        app::put_walk(&store, ME, WALK, None, 1).await.unwrap();
        let place = |id: usize, dice: &mut Dice| Element {
            object: format!("{}/{}", dice.pick(&["node", "node", "way"]), id + 1)
                .parse()
                .unwrap(),
            version: 3,
            lat: PLACE.0 + dice.roll(30) as f64 * 1e-4,
            lon: PLACE.1,
            tags: serde_json::from_value(tags(dice)).unwrap(),
        };
        let area = Area {
            points: vec![PLACE],
            radius: 340,
            as_of: None,
            places: (0..dice.roll(9)).map(|id| place(id, dice)).collect(),
            houses: None,
        };
        let mut tx = store.write().await.unwrap();
        stored::set_area(&mut tx, &app::new_id(), WALK, &area, app::now())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        Self {
            _dir: dir,
            router: api::router(Arc::new(context)),
            store,
            area,
            records: Vec::new(),
            now: 1000,
        }
    }

    async fn get(&self, path: &str) -> Value {
        let request = Request::builder()
            .uri(format!("/api/v1{path}"))
            .header("host", "localhost")
            .header("authorization", BEARER)
            .extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))))
            .body(Body::empty())
            .unwrap();
        let answer = self.router.clone().oneshot(request).await.unwrap();
        assert!(answer.status().is_success(), "{path}");
        let body = answer.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&body).unwrap()
    }

    async fn task(&self) -> Task {
        let ask = AskForWork {
            phone: "0193f0c2-0000-7000-8000-0000000000aa".into(),
            photos: (0..9).map(|n| format!("{n:064x}")).collect(),
            reads: 1,
            finds: 1,
            ..AskForWork::default()
        };
        let budget = Config::default().budget().unwrap();
        let work = work::hand_out(
            &self.store,
            ME,
            &ask,
            &budget,
            Default::default(),
            true,
            self.now,
        );
        work.await.unwrap().tasks.remove(0)
    }

    /// A new photo that is read and whose place is looked for.
    async fn add(&mut self, dice: &mut Dice) {
        let n = self.records.len();
        let new = common::photo(n, PLACE);
        let added = app::add_photo(&self.store, WALK, &new, self.now);
        let added = added.await.unwrap();
        let photo = Photo {
            id: added.photo_id.clone(),
            sha256: new.sha256,
            width: new.width,
            height: new.height,
            captured_local: new.captured_local,
            captured_offset: None,
            read_by: None,
            on_server: false,
        };
        let id = added.ticket_id;
        let mut record = Record::new(id, WALK.into(), photo, PLACE, "q".into(), self.now);

        let facts = read::facts(&sign(dice).to_string()).unwrap();
        let task = self.task().await;
        let reading = NewReading {
            photo_id: added.photo_id,
            model: "m".into(),
            prompt_version: 1,
            schema_version: 1,
            sent_sha256: "a".repeat(64),
            sent_width: 1,
            sent_height: 1,
            facts: facts.clone(),
        };
        work::read(&self.store, ME, &task.id, &reading, self.now)
            .await
            .unwrap();
        record.read("m", facts, app::new_id, self.now);

        let task = self.task().await;
        let near = work::to_find(&self.store, &record.id)
            .await
            .unwrap()
            .unwrap();
        let has_words = !find::sign(&near.facts).is_empty();
        let found = (dice.roll(5) > 0 && has_words).then(|| {
            let mut chances = Vec::new();
            for place in &near.places {
                chances.push((place.object, dice.roll(101) as f64 / 100.0));
            }
            Match {
                model: (*dice.pick(&["typesafe/jev-1.14.0", "gpt-6-luna"])).into(),
                places: chances,
                none_chance: dice.roll(101) as f64 / 100.0,
                renamed: dice.roll(3) == 0,
                kind: Some("shop=massage".into()),
            }
        });
        work::found(&self.store, ME, &task.id, found.as_ref(), self.now)
            .await
            .unwrap();
        record.found(
            found.as_ref(),
            found.is_none() && has_words,
            &self.area,
            self.now,
        );
        self.records.push(record);
    }

    async fn ticket(&self, id: &str) -> Ticket {
        serde_json::from_value(self.get(&format!("/tickets/{id}")).await).unwrap()
    }

    /// Both have the same tickets. Only the IDs of facts and the numbers of revisions are their own.
    async fn compare(&self, what: &str) {
        for record in &self.records {
            let server = self.ticket(&record.id).await;
            let mut phone = record.view(true, false);
            phone.revision = server.revision;
            assert_eq!(phone.facts.len(), server.facts.len());
            let ids: Vec<_> = phone.facts.iter().map(|fact| fact.id.clone()).collect();
            for (ours, theirs) in phone.facts.iter_mut().zip(&server.facts) {
                ours.id.clone_from(&theirs.id);
            }
            for id in phone.changes.iter_mut().filter_map(|c| c.fact_id.as_mut()) {
                let n = ids.iter().position(|known| known == id).unwrap();
                id.clone_from(&server.facts[n].id);
            }
            // Whose account it is does not matter here.
            if server.state == TicketState::Ready {
                phone.problem.clone_from(&server.problem);
                phone.problem_is_error = server.problem_is_error;
            }
            let parts = |ticket: &Ticket| {
                let ticket = serde_json::to_value(ticket).unwrap();
                ticket.as_object().unwrap().clone()
            };
            // Only what differs, because a ticket is long.
            for (part, theirs) in parts(&server) {
                assert_eq!(parts(&phone)[&part], theirs, "{part} after {what}");
            }
            let around = self.get(&format!("/tickets/{}/places", record.id)).await;
            let around: Places = serde_json::from_value(around).unwrap();
            assert_eq!(record.around(Some(&self.area)), around);
        }
    }

    /// Something that a mapper can do. Both do it or refuse it.
    async fn act(&mut self, dice: &mut Dice) -> String {
        let n = dice.roll(self.records.len());
        let mut record = self.records[n].clone();
        let id = record.id.clone();
        let server = self.ticket(&id).await;
        let (now, seen) = (self.now, record.revision);
        let command = app::new_id();
        let at = review::Command {
            id: Some(&command),
            expected_revision: server.revision,
        };
        let store = &self.store;
        let (what, theirs, ours) = match dice.roll(16) {
            0..=2 => {
                let object = |dice: &mut Dice| match self.area.places.as_slice() {
                    [] => "node/99".parse::<ObjectId>().unwrap(),
                    all => dice.pick(all).object,
                };
                let is_new = dice.roll(2) == 0;
                let answer = AnswerPlace {
                    expected_revision: 0,
                    answer: if is_new {
                        PlaceAnswer::New
                    } else {
                        PlaceAnswer::Same
                    },
                    object: (!is_new).then(|| object(dice)),
                    replaces: (is_new && dice.roll(2) == 0).then(|| object(dice)),
                    location: (dice.roll(3) > 0).then_some(Location {
                        lat: PLACE.0 + 1e-4,
                        lon: PLACE.1,
                    }),
                    kind: (is_new && dice.roll(2) == 0).then(|| "amenity=cafe".into()),
                };
                let same = review::Answer {
                    answer: answer.answer,
                    object: answer.object,
                    replaces: answer.replaces,
                    location: answer.location.map(|at| (at.lat, at.lon)),
                    kind: answer.kind.clone(),
                };
                let theirs = review::answer_place(store, &id, at, &same, now).await;
                let area = Some(&self.area);
                let ours = record.handle(&command, seen, |r| r.answer_place(&answer, area, now));
                (format!("{answer:?}"), theirs, ours)
            }
            3..=7 if !server.changes.is_empty() => {
                let change = dice.pick(&server.changes).clone();
                let decisions = [Decision::Accepted, Decision::Rejected, Decision::Pending];
                let mut values = vec![None, None, Some("Mo 10:00-11:00".to_owned())];
                values.extend([Some("two\nlines".into()), Some(String::new()), change.old]);
                let decide = Decide {
                    expected_revision: 0,
                    key: change.key,
                    decision: *dice.pick(&decisions),
                    value: dice.pick(&values).clone(),
                };
                let (key, value) = (&decide.key, decide.value.as_deref());
                let theirs = review::decide(store, &id, at, key, decide.decision, value, now).await;
                let ours = record.handle(&command, seen, |r| r.decide(&decide, now));
                (format!("{decide:?}"), theirs, ours)
            }
            8 => {
                let theirs = review::skip(store, &id, at, now).await;
                let ours = record.handle(&command, seen, |r| r.skip(now));
                ("skip".into(), theirs, ours)
            }
            9 => {
                let theirs = review::reopen(store, &id, at, now).await;
                let ours = record.handle(&command, seen, |r| r.reopen(now));
                ("reopen".into(), theirs, ours)
            }
            10.. if server.state == TicketState::Ready => {
                self.come_back(n, dice).await;
                return "coming back".into();
            }
            _ => {
                // Otherwise, there is nearly always something left to decide.
                let is_open = server.state == TicketState::NeedsReview && dice.roll(4) > 0;
                let pending = |c: &&Change| is_open && c.decision == Decision::Pending;
                for change in server.changes.iter().filter(pending) {
                    let decide = Decide {
                        expected_revision: 0,
                        key: change.key.clone(),
                        decision: Decision::Rejected,
                        value: None,
                    };
                    let now_at = self.ticket(&id).await.revision;
                    let (key, to) = (&decide.key, decide.decision);
                    review::decide(store, &id, now_at.into(), key, to, None, now)
                        .await
                        .unwrap();
                    record.decide(&decide, now).unwrap();
                }
                let (now_at, seen) = (self.ticket(&id).await.revision, record.revision);
                let theirs = review::done(store, &id, now_at.into(), now).await;
                let others = self.records.clone();
                let ours = record.handle(&command, seen, |r| r.done(command.clone(), &others, now));
                ("done".into(), theirs, ours)
            }
        };
        let words = |error: &Error| error.to_string();
        match (&theirs, &ours) {
            (Ok(_), Ok(_)) => {}
            (Err(theirs), Err(ours)) => assert_eq!(theirs.to_string(), words(ours), "{what}"),
            _ => panic!("{what}: the server says {theirs:?}, and the phone {ours:?}"),
        }
        self.records[n] = record;
        if let Some(sending) = &self.records[n].sending {
            let mut tx = self.store.read().await.unwrap();
            let ready = sending::ready(&mut tx, &id).await.unwrap();
            if let Some(ready) = ready {
                assert_eq!(ready.payload, sending.payload, "after {what}");
            }
        }
        what
    }

    /// The map has changed, or OpenStreetMap refuses the edit.
    async fn come_back(&mut self, n: usize, dice: &mut Dice) {
        let (id, now) = (self.records[n].id.clone(), self.now);
        let mut tx = self.store.write().await.unwrap();
        if dice.roll(3) == 0 {
            review::refused(&mut tx, &id, now).await.unwrap();
            self.records[n].refused("rejected", now);
        } else {
            let place = self.records[n].place.clone().unwrap();
            let name = place.object.or(place.replaces).filter(|_| dice.roll(3) > 0);
            let object = name.map(|name| Object {
                kind: name.kind,
                id: name.id,
                version: 4,
                lat: Some(PLACE.0),
                lon: Some(PLACE.1),
                tags: serde_json::from_value(tags(dice)).unwrap(),
                nodes: Vec::new(),
                members: Vec::new(),
            });
            let why = if object.is_none() && dice.roll(2) == 0 {
                review::IN_USE
            } else {
                review::CHANGED
            };
            review::check_again(&mut tx, &id, object.as_ref(), why, now)
                .await
                .unwrap();
            let element = object.map(|object| object.element(PLACE));
            let gone = self.records[n].check_again(element.as_ref(), why, now);
            self.area.change(gone, element.as_ref());
        }
        tx.commit().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn whatever_happens_to_a_photo_ends_in_the_same_ticket() {
    let seeds = std::env::var("SEEDS").map_or(40_u64, |seeds| seeds.parse().unwrap());
    let (mut done, mut back) = (0, 0);
    for seed in 1..=seeds {
        let mut dice = Dice(0x9e37_79b9_7f4a_7c15_u64.wrapping_mul(seed));
        let mut both = Both::new(&mut dice).await;
        let mut all = vec![format!("seed {seed}")];
        for _ in 0..3 {
            both.add(&mut dice).await;
        }
        both.compare(&format!("adding, {all:?}")).await;
        for step in 0..14 {
            if step == 7 {
                // From here on, the phone goes on with what it got from the server.
                let export: Export = serde_json::from_value(both.get("/export").await).unwrap();
                let walk = export.walks.into_iter().next().unwrap();
                assert_eq!((walk.id.as_str(), walk.tickets.len()), (WALK, 3));
                for record in &mut both.records {
                    let mut tickets = walk.tickets.iter();
                    let same = tickets.find(|ticket| ticket.id == record.id).unwrap();
                    record.clone_from(same);
                }
                both.compare(&format!("the export of\n{}", all.join("\n")))
                    .await;
            }
            both.now += 1;
            all.push(both.act(&mut dice).await);
            both.compare(&all.join("\n")).await;
            back += usize::from(all.last().is_some_and(|what| what == "coming back"));
        }
        let is_ready = |record: &&Record| record.sending.is_some();
        done += both.records.iter().filter(is_ready).count();
    }
    // Otherwise, this would say little about the last steps.
    println!("{done} done, {back} came back");
    assert!(done >= 5 && back >= 5, "{done} {back}");
}
