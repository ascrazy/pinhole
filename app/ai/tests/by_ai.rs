//! Checking a photo that an AI has read: what the app settles by itself, and what the mapper decides.
#![allow(clippy::unwrap_used)]

use Decision::{Accepted, Pending, Rejected};
use pinhole_ai::read;
use pinhole_core::data::{
    AnswerPlace, Decide, Decision, Location, Match, Outcome, Photo, PlaceAnswer, Ticket,
    TicketState,
};
use pinhole_core::{
    places::{Element, overpass::Area},
    record::{Error, Reader, Record},
};
use serde_json::{Value, json};

const HERE: (f64, f64) = (52.37, 4.89);

/// A place so many degrees north of [`HERE`].
fn place(id: i64, north: f64, tags: Value) -> Element {
    Element {
        object: format!("node/{id}").parse().unwrap(),
        version: 3,
        lat: HERE.0 + north,
        lon: HERE.1,
        tags: serde_json::from_value(tags).unwrap(),
    }
}

fn around(places: &[Element]) -> Area {
    Area {
        points: vec![HERE],
        radius: 340,
        as_of: None,
        places: places.to_vec(),
        houses: None,
    }
}

fn sign(name: &str, open: &str) -> Value {
    let frame = json!({ "left": 100, "top": 200, "right": 500, "bottom": 400 });
    json!({
        "name": { "value": name, "quote": name, "certainty": "clear", "box": frame },
        "category": "massage salon",
        "hours": { "quote": "x", "certainty": "clear", "box": frame, "not_representable": null,
            "rules": [{ "days": ["Mo", "Tu", "We", "Th", "Fr"], "closed": false,
                        "intervals": [{ "open": open, "close": "17:00" }] }] },
        "facts": [{ "kind": "phone", "value": "22 668 60 06", "quote": "22 668 60 06",
                    "owner": "business", "certainty": "unsure", "box": frame },
                  { "kind": "wifi", "value": "available", "quote": "wifi",
                    "owner": "business", "certainty": "clear", "box": frame }],
        "notices": [],
    })
}

/// What a model says: the chance of each place, and that it is none of them.
fn chances(places: &[(i64, f64)], none_chance: f64) -> Match {
    let chance = |(id, chance): &(i64, f64)| (format!("node/{id}").parse().unwrap(), *chance);
    Match {
        model: "m".into(),
        places: places.iter().map(chance).collect(),
        none_chance,
        renamed: false,
        kind: Some("shop=massage".into()),
    }
}

/// A photo that was read, and for which the AI looked for the place.
fn found(id: &str, sign: &Value, found: Option<&Match>, area: &Area) -> Record {
    let photo = Photo {
        id: format!("p{id}"),
        sha256: "a".repeat(64),
        width: 4,
        height: 3,
        captured_local: Some("2026-12-20T14:03:11".into()),
        captured_offset: None,
        read_by: None,
    };
    let mut record = Record::new(id.into(), "w".into(), photo, HERE, "q".into(), 1);
    let mut n = 0;
    let ids = || {
        n += 1;
        format!("{id}-{n}")
    };
    record.read("m", read::facts(&sign.to_string()).unwrap(), ids, 2);
    record.found(found, found.is_none(), area, 3);
    record
}

fn see(record: &Record) -> Ticket {
    record.view(Reader::Ready, false)
}

fn values(record: &Record) -> Vec<(String, Option<String>, Decision)> {
    let changes = see(record).changes.into_iter();
    let mut all: Vec<_> = changes
        .map(|change| (change.key, change.value, change.decision))
        .collect();
    all.sort_by(|(a, ..), (b, ..)| a.cmp(b));
    all
}

fn own(key: &str, value: Option<&str>, decision: Decision) -> (String, Option<String>, Decision) {
    (key.into(), value.map(str::to_owned), decision)
}

fn decide(record: &mut Record, key: &str, decision: Decision, value: Option<&str>) {
    try_decide(record, key, decision, value).unwrap();
}

fn try_decide(
    record: &mut Record,
    key: &str,
    decision: Decision,
    value: Option<&str>,
) -> Result<(), Error> {
    let wanted = Decide {
        expected_revision: 0,
        key: key.into(),
        decision,
        value: value.map(str::to_owned),
    };
    record.decide(&wanted, 5)
}

fn same(id: i64) -> AnswerPlace {
    AnswerPlace {
        expected_revision: 0,
        answer: PlaceAnswer::Same,
        object: format!("node/{id}").parse().ok(),
        replaces: None,
        location: None,
        kind: None,
    }
}

fn new_at(lat: f64, lon: f64) -> AnswerPlace {
    AnswerPlace {
        answer: PlaceAnswer::New,
        object: None,
        location: Some(Location { lat, lon }),
        ..same(1)
    }
}

fn accept_all(record: &mut Record) {
    for change in see(record).changes {
        if change.decision == Pending {
            decide(record, &change.key, Accepted, None);
        }
    }
}

#[test]
fn a_clear_match_goes_straight_to_review() {
    let shop = json!({ "shop": "massage", "name": "Tao", "opening_hours": "Mo-Fr 09:00-17:00" });
    let area = around(&[place(2, 0.001, shop)]);
    let clear = chances(&[(2, 0.97)], 0.03);
    let record = found("t", &sign("Tao", "10:00"), Some(&clear), &area);
    let ticket = see(&record);
    assert_eq!(
        (ticket.state, ticket.outcome()),
        (TicketState::NeedsReview, Outcome::Changes)
    );
    let place = ticket.place.as_ref().unwrap();
    assert!(place.by_app && place.answer == PlaceAnswer::Same);
    assert_eq!(place.object.unwrap().to_string(), "node/2");
    let day = Some("2026-12-20");
    assert_eq!(
        values(&record),
        [
            own("check_date", day, Accepted),
            own("check_date:opening_hours", day, Accepted),
            own("internet_access", Some("wlan"), Rejected),
            own("opening_hours", Some("Mo-Fr 10:00-17:00"), Pending),
            own("phone", Some("+48 22 668 60 06"), Pending),
        ]
    );
    let hours = ticket.changes.iter().find(|c| c.key == "opening_hours");
    let hours = hours.unwrap();
    assert_eq!(
        hours.old_hours.as_ref().unwrap()[0].intervals[0].open,
        "09:00"
    );
    assert_eq!(
        hours.new_hours.as_ref().unwrap()[0].intervals[0].open,
        "10:00"
    );
    let suggestion = ticket.suggestion.unwrap();
    assert_eq!(
        (
            suggestion.places[0].chance,
            suggestion.places[0].same_hours,
            suggestion.no_budget
        ),
        (Some(0.97), Some(false), false)
    );
}

#[test]
fn the_mapper_decides_and_the_result_is_frozen() {
    let shop = json!({ "shop": "massage", "name": "Tao", "phone": "+48 22 111 11 11" });
    let area = around(&[place(1, 0.001, shop)]);
    let clear = chances(&[(1, 0.99)], 0.01);
    let mut record = found("t", &sign("Tao", "10:00"), Some(&clear), &area);
    assert_eq!(record.done("e".into(), 1, [], 4), Err(Error::Undecided));
    let wrong = try_decide(&mut record, "opening_hours", Accepted, Some("at noon"));
    assert!(matches!(wrong, Err(Error::Invalid(_))));
    assert!(try_decide(&mut record, "shop", Accepted, None).is_err());
    let hours = Some("Mo-Fr 10:00-18:00");
    decide(&mut record, "opening_hours", Accepted, hours);
    // The number that is on the map already is no change.
    decide(&mut record, "phone", Accepted, Some("+48 22 111 11 11"));
    assert_eq!(see(&record).pending(), 0);
    decide(&mut record, "internet_access", Accepted, None);

    record.done("e".into(), 1, [], 6).unwrap();
    let payload = &record.sending.as_ref().unwrap().payload;
    assert_eq!(
        (payload.object, payload.version),
        ("node/1".parse().ok(), Some(3))
    );
    let keys: Vec<_> = payload.changes.iter().map(|c| c.key.as_str()).collect();
    let expected = [
        "opening_hours",
        "internet_access",
        "check_date",
        "check_date:opening_hours",
    ];
    assert_eq!(keys, expected);
    // From here on, it is on its way to the map.
    assert_eq!(record.reopen(7), Err(Error::AlreadySent));
    assert_eq!(record.check_removable(), Err(Error::Sending));
    assert!(record.skip(7).is_err());
    assert!(record.answer_place(&same(1), Some(&area), 7).is_err());
}

#[test]
fn a_doubtful_match_waits_for_the_mapper() {
    let area = around(&[
        place(
            1,
            0.001,
            json!({ "shop": "massage", "name": "Tao", "phone": "+48 1" }),
        ),
        place(
            2,
            0.002,
            json!({ "shop": "books", "name": "Lira", "opening_hours": "Mo-Fr 10:00-17:00" }),
        ),
    ]);
    let doubtful = chances(&[(1, 0.3), (2, 0.1)], 0.6);
    let mut record = found("t", &sign("Thaim", "10:00"), Some(&doubtful), &area);
    let ticket = see(&record);
    assert_eq!(
        (ticket.outcome(), ticket.place),
        (Outcome::NeedsChoice, None)
    );
    let suggestion = ticket.suggestion.unwrap();
    assert_eq!(suggestion.answer, Some(PlaceAnswer::New));
    assert_eq!(suggestion.kind.as_deref(), Some("shop=massage"));
    let near = record.around(Some(&area)).places;
    assert_eq!(near[1].object.to_string(), "node/2");
    assert_eq!((near[0].same_hours, near[1].same_hours), (None, Some(true)));

    // A new place needs a position.
    let nowhere = AnswerPlace {
        location: None,
        ..new_at(0.0, 0.0)
    };
    assert!(record.answer_place(&nowhere, Some(&area), 4).is_err());
    let here = new_at(52.1, 4.9);
    record.answer_place(&here, Some(&area), 4).unwrap();
    let place = see(&record).place.unwrap();
    assert_eq!(
        (place.object, place.kind.as_deref()),
        (None, Some("shop=massage"))
    );
    assert!(values(&record).contains(&own("shop", Some("massage"), Pending)));

    // Changing one's mind starts over, but keeps decisions that still fit.
    decide(&mut record, "phone", Accepted, None);
    let other = AnswerPlace {
        kind: Some("amenity=cafe".into()),
        ..same(2)
    };
    record.answer_place(&other, Some(&area), 5).unwrap();
    let changes = values(&record);
    for expected in [
        // The mapper chose the kind, so that is no question.
        own("amenity", Some("cafe"), Accepted),
        own("shop", None, Accepted),
        own("name", Some("Thaim"), Pending),
        own("phone", Some("+48 22 668 60 06"), Accepted),
    ] {
        assert!(changes.contains(&expected), "{expected:?} in {changes:?}");
    }
    let unknown = record.answer_place(&same(99), Some(&area), 6);
    assert_eq!(unknown, Err(Error::UnknownPlace));
}

#[test]
fn another_name_is_never_settled_by_the_app() {
    let shop = json!({
        "shop": "butcher", "name": "Boucherie de Varsovie", "website": "https://boucherie.pl" });
    let area = around(&[place(1, 0.001, shop)]);
    let clear = chances(&[(1, 0.99)], 0.01);
    let mut record = found("t", &sign("Buczeria", "10:00"), Some(&clear), &area);
    assert_eq!(see(&record).outcome(), Outcome::NeedsChoice);
    let answer = see(&record).suggestion.unwrap().answer;
    assert_eq!(answer, Some(PlaceAnswer::Same));
    record.answer_place(&same(1), Some(&area), 4).unwrap();
    let of_name = |record: &Record| -> Vec<_> {
        let keys = ["name", "shop", "website"];
        let all = values(record).into_iter();
        let all = all.filter(|(key, ..)| keys.contains(&key.as_str()));
        all.map(|(_, _, decision)| decision).collect()
    };
    assert_eq!(of_name(&record), [Pending, Pending, Pending]);
    // Without the new name, there is no reason to doubt the rest.
    decide(&mut record, "name", Rejected, None);
    assert_eq!(of_name(&record), [Rejected, Rejected, Rejected]);
    decide(&mut record, "name", Accepted, None);
    assert_eq!(of_name(&record), [Accepted, Pending, Pending]);
    // Saying it again takes nothing back.
    decide(&mut record, "website", Rejected, None);
    decide(&mut record, "name", Accepted, None);
    assert_eq!(of_name(&record), [Accepted, Pending, Rejected]);
}

#[test]
fn edits_of_older_rules_are_made_again() {
    let shop = json!({ "shop": "massage", "name": "Tao", "opening_hours": "Mo-Fr 09:00-17:00" });
    let area = around(&[place(1, 0.001, shop)]);
    let clear = chances(&[(1, 0.99)], 0.01);
    let mut record = found("t", &sign("Tao", "10:00"), Some(&clear), &area);
    decide(&mut record, "phone", Accepted, None);
    let before = record.clone();
    assert!(!record.refresh(9) && record == before);
    // Older rules accepted clear hours by themselves.
    record.rules = 1;
    for decided in &mut record.changes {
        if decided.change.key == "opening_hours" {
            decided.change.decision = Accepted;
            decided.by_user = false;
        }
    }
    assert!(record.refresh(9));
    assert_eq!(values(&record), values(&before));
    assert!(record.revision > before.revision && !record.refresh(9));
}

#[test]
fn two_photos_do_not_add_the_same_place_twice() {
    let area = around(&[]);
    let none = chances(&[], 1.0);
    let ready = |id: &str, name: &str, east: f64| {
        let mut record = found(id, &sign(name, "10:00"), Some(&none), &area);
        let here = new_at(52.1, 4.9 + east);
        record.answer_place(&here, Some(&area), 4).unwrap();
        accept_all(&mut record);
        record
    };
    let mut first = ready("a", "Thaim", 0.0);
    let mut second = ready("b", "THAIM", 0.0001);
    let mut third = ready("c", "Lira", 0.0002);
    first.done("1".into(), 1, [&second, &third], 5).unwrap();
    // Neither while the other is on its way nor afterwards.
    let twice = second.done("2".into(), 1, [&first, &third], 5);
    assert!(matches!(twice, Err(Error::Invalid(_))));
    first.sent(None, 6);
    assert!(second.done("2".into(), 1, [&first], 7).is_err());
    third.done("3".into(), 1, [&first, &second], 7).unwrap();
}

#[test]
fn only_a_single_pin_can_be_replaced() {
    let mut outline = place(2, 0.001, json!({ "shop": "books", "name": "Lira" }));
    outline.object = "way/2".parse().unwrap();
    let tea = place(1, 0.0, json!({ "shop": "tea", "name": "Tea" }));
    let area = around(&[tea, outline]);
    let none = chances(&[], 1.0);
    let mut record = found("t", &sign("Thaim", "10:00"), Some(&none), &area);
    let replace = |object: &str| AnswerPlace {
        answer: PlaceAnswer::New,
        object: None,
        replaces: object.parse().ok(),
        ..same(1)
    };
    let building = record.answer_place(&replace("way/2"), Some(&area), 4);
    assert!(matches!(building, Err(Error::Invalid(_))));
    let pin = record.answer_place(&replace("node/1"), Some(&area), 4);
    pin.unwrap();
    let placed = record.place.clone().unwrap();
    assert_eq!(
        (placed.location, placed.replaces),
        (Some(HERE), "node/1".parse().ok()),
        "it is where the old one was"
    );
    accept_all(&mut record);
    record.done("e".into(), 1, [], 5).unwrap();
    let old = record.sending.unwrap().payload.replaces.unwrap();
    assert_eq!(old.tags["name"], "Tea");
}

#[test]
fn without_a_budget_the_mapper_still_chooses_and_publishes() {
    let area = around(&[place(1, 0.001, json!({ "shop": "massage", "name": "Tao" }))]);
    let mut record = found("t", &sign("Tao", "10:00"), None, &area);
    let ticket = see(&record);
    assert_eq!(ticket.state, TicketState::NeedsChoice);
    let suggestion = ticket.suggestion.unwrap();
    assert!(suggestion.no_budget && suggestion.answer.is_none());
    assert_eq!(suggestion.places[0].object.to_string(), "node/1");
    record.answer_place(&same(1), Some(&area), 4).unwrap();
    accept_all(&mut record);
    record.done("e".into(), 1, [], 5).unwrap();
    assert_eq!(record.state, TicketState::Ready);
}
