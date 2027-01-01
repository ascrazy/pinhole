//! Checking a photo that no AI has read, and what happens if one reads it later.
#![allow(clippy::unwrap_used)]

use pinhole_core::data::{
    AnswerPlace, Decide, Decision, Match, NewFact, ObjectId, Outcome, Owner, Photo, PlaceAnswer,
    ReadingState, Tags, Ticket, TicketState, Turn,
};
use pinhole_core::{
    places::{Element, overpass::Area},
    record::{CHANGED, EXAMPLE, Error, Reader, Record, Work},
};

const HERE: (f64, f64) = (52.0, 21.0);

fn tags(all: &[(&str, &str)]) -> Tags {
    let own = |(k, v): &(&str, &str)| ((*k).to_owned(), (*v).to_owned());
    all.iter().map(own).collect()
}

fn area() -> Area {
    let place = |id: i64, all: &[(&str, &str)]| Element {
        object: format!("node/{id}").parse().unwrap(),
        version: 3,
        lat: HERE.0,
        lon: HERE.1,
        tags: tags(all),
    };
    Area {
        points: vec![HERE],
        radius: 340,
        as_of: None,
        places: vec![
            place(
                1,
                &[
                    ("shop", "tea"),
                    ("name", "Tea"),
                    ("phone", "+48 22 111 22 33"),
                ],
            ),
            place(2, &[("shop", "books"), ("name", "Books")]),
        ],
        houses: None,
    }
}

fn record() -> Record {
    let photo = Photo {
        id: "p".into(),
        sha256: "a".repeat(64),
        width: 4,
        height: 3,
        captured_local: Some("2026-12-24T10:00:00".into()),
        captured_offset: None,
        read_by: None,
    };
    Record::new("t".into(), "w".into(), photo, HERE, "q".into(), 1)
}

fn at(id: i64) -> AnswerPlace {
    AnswerPlace {
        expected_revision: 0,
        answer: PlaceAnswer::Same,
        object: Some(format!("node/{id}").parse().unwrap()),
        replaces: None,
        location: None,
        kind: None,
    }
}

fn write(key: &str, value: &str) -> Decide {
    Decide {
        expected_revision: 0,
        key: key.into(),
        decision: Decision::Accepted,
        value: Some(value.into()),
    }
}

fn fact(kind: &str, text: &str) -> NewFact {
    NewFact {
        kind: kind.into(),
        text: Some(text.into()),
        hours: None,
        days_guessed: false,
        quote: None,
        owner: Owner::Business,
        certain: true,
        temporary: false,
        area: None,
    }
}

fn ids() -> impl FnMut() -> String {
    let mut n = 0;
    move || {
        n += 1;
        format!("id-{n}")
    }
}

fn shown(ticket: &Ticket) -> Vec<(&str, Option<&str>, Decision, &str)> {
    let changes = ticket.changes.iter();
    changes
        .map(|c| {
            (
                c.key.as_str(),
                c.value.as_deref(),
                c.decision,
                c.source.as_str(),
            )
        })
        .collect()
}

#[test]
fn a_photo_is_only_out_of_reach_while_an_ai_gets_to_it() {
    let of = |record: &Record, reader, is_running| {
        let ticket = record.view(reader, is_running);
        (ticket.state, ticket.turn)
    };
    use TicketState::{NeedsChoice, NeedsReview, Working};
    let mut record = record();
    assert_eq!(of(&record, Reader::None, false), (NeedsChoice, Turn::None));
    assert_eq!(of(&record, Reader::Ready, false), (Working, Turn::InLine));
    for reader in [Reader::UsedUp, Reader::Stopped] {
        assert_eq!(of(&record, reader, false), (NeedsChoice, Turn::Paused));
        assert_eq!(of(&record, reader, true).0, Working, "it is read right now");
    }
    // Asking twice does not lose its place in the line.
    record.retry("q".into(), 7).unwrap();
    record.retry("q".into(), 9).unwrap();
    assert_eq!(record.task.as_ref().unwrap().asked_at, 7);
    assert_eq!(of(&record, Reader::Ready, false), (Working, Turn::Next));

    let mut read = record.clone();
    read.read("m", vec![fact("name", "Tea")], ids(), 10);
    assert_eq!(read.task.as_ref().unwrap().asked_at, 7);
    // Places are still looked for without a budget, but not without the mapper's plan.
    assert_eq!(of(&read, Reader::UsedUp, false), (Working, Turn::None));
    assert_eq!(of(&read, Reader::Stopped, false), (NeedsChoice, Turn::None));

    // What the mapper began stays with them.
    record.answer_place(&at(1), Some(&area()), 11).unwrap();
    assert_eq!(of(&record, Reader::Ready, false), (NeedsReview, Turn::Next));
}

#[test]
fn without_an_ai_the_mapper_does_everything() {
    let mut record = record();
    assert_eq!(
        record.view(Reader::Ready, false).state,
        TicketState::Working
    );
    let ticket = record.view(Reader::None, false);
    assert_eq!(
        (ticket.state, ticket.reading),
        (TicketState::NeedsChoice, ReadingState::Waiting)
    );

    record.answer_place(&at(1), Some(&area()), 2).unwrap();
    let ticket = record.view(Reader::None, false);
    assert_eq!(
        ticket.outcome(),
        Outcome::StillCorrect,
        "only the date of the check"
    );
    record
        .decide(&write("opening_hours", "Mo-Fr 09:00-17:00"), 3)
        .unwrap();
    record
        .decide(&write("website", "https://tea.example"), 3)
        .unwrap();
    let ticket = record.view(Reader::None, false);
    use Decision::Accepted;
    assert_eq!(
        shown(&ticket),
        [
            ("opening_hours", Some("Mo-Fr 09:00-17:00"), Accepted, "user"),
            ("website", Some("https://tea.example"), Accepted, "user"),
            ("check_date", Some("2026-12-24"), Accepted, "check_date"),
            (
                "check_date:opening_hours",
                Some("2026-12-24"),
                Accepted,
                "check_date"
            ),
        ]
    );
    assert!(ticket.changes[0].new_hours.is_some());

    // The rules for values are the same as for suggestions.
    for (key, value) in [
        ("opening_hours", "whenever"),
        ("name", "two\nlines"),
        ("shop", "books"),
    ] {
        assert!(record.decide(&write(key, value), 4).is_err(), "{key}");
    }
    // What the map says already is no change, and an empty line takes one back.
    record
        .decide(&write("phone", "+48 22 111 22 33"), 4)
        .unwrap();
    record.decide(&write("website", " "), 4).unwrap();
    assert_eq!(shown(&record.view(Reader::None, false)).len(), 3);

    record.done("edit".into(), 1, [], 5).unwrap();
    let sending = record.sending.unwrap();
    assert_eq!(sending.id, "edit");
    assert_eq!(
        sending.payload.object,
        Some("node/1".parse::<ObjectId>().unwrap())
    );
    assert_eq!(sending.payload.changes.len(), 3);
}

#[test]
fn another_name_asks_about_old_details_as_if_it_was_read() {
    let mut record = record();
    record.answer_place(&at(1), Some(&area()), 2).unwrap();
    record.decide(&write("name", "Coffee"), 3).unwrap();
    let ticket = record.view(Reader::None, false);
    assert_eq!(
        ticket.pending(),
        1,
        "the phone number may belong to the tea shop"
    );
    record.decide(&write("name", "Tea"), 4).unwrap();
    assert_eq!(record.view(Reader::None, false).pending(), 0);
    // Another kind is only a change if the mapper says so.
    let kind = AnswerPlace {
        kind: Some("shop=coffee".into()),
        ..at(1)
    };
    record.answer_place(&kind, Some(&area()), 5).unwrap();
    let ticket = record.view(Reader::None, false);
    assert_eq!(
        shown(&ticket)[0],
        (
            "shop",
            Some("shop=coffee").map(|_| "coffee"),
            Decision::Accepted,
            "place_answer"
        )
    );
    assert!(ticket.changes[0].issues.is_empty(), "it is no guess");
    record.answer_place(&at(2), Some(&area()), 6).unwrap();
    assert_eq!(
        shown(&record.view(Reader::None, false)).len(),
        1,
        "it was about the other place"
    );
}

#[test]
fn a_new_place_needs_what_it_is() {
    let mut record = record();
    let new = AnswerPlace {
        answer: PlaceAnswer::New,
        object: None,
        location: Some(pinhole_core::data::Location {
            lat: 52.0,
            lon: 21.0,
        }),
        ..at(1)
    };
    record.answer_place(&new, None, 2).unwrap();
    record.decide(&write("name", "Coffee"), 3).unwrap();
    assert!(matches!(
        record.done("e".into(), 1, [], 4),
        Err(Error::Invalid(_))
    ));
    let kind = AnswerPlace {
        kind: Some("shop=coffee".into()),
        ..new
    };
    record.answer_place(&kind, None, 5).unwrap();
    record.done("e".into(), 1, [], 6).unwrap();
    let changes = record.sending.unwrap().payload.changes;
    let keys: Vec<_> = changes.iter().map(|change| change.key.as_str()).collect();
    assert_eq!(keys, ["shop", "name", "check_date"]);
}

#[test]
fn an_ai_that_comes_later_overwrites_nothing() {
    let mut record = record();
    record.answer_place(&at(1), Some(&area()), 2).unwrap();
    record.decide(&write("name", "Tea & Co"), 3).unwrap();
    // It is only read if the mapper wants that.
    assert_eq!(record.due(9), None);
    let seen = record.revision;
    record.retry("q2".into(), 4).unwrap();
    let task = record.due(9).unwrap();
    assert_eq!(
        (task.work, task.question.as_str()),
        (Work::Read, "q"),
        "never paid twice"
    );
    let facts = vec![
        fact("name", "TEA HOUSE"),
        fact("website", "tea.example"),
        fact("phone", "22 999 88 77"),
    ];
    record.read("m", facts, ids(), 5);
    assert_eq!(record.task, None, "its place is known");
    let ticket = record.view(Reader::Ready, false);
    assert_eq!(ticket.place.as_ref().unwrap().object, at(1).object);
    let all = shown(&ticket);
    assert!(all.contains(&("name", Some("Tea & Co"), Decision::Accepted, "user")));
    assert!(all.contains(&(
        "website",
        Some("https://tea.example"),
        Decision::Pending,
        "fact"
    )));
    let name = ticket
        .changes
        .iter()
        .find(|change| change.key == "name")
        .unwrap();
    assert_eq!(name.fact_id, Some(ticket.facts[0].id.clone()));
    // What the mapper decided at the same moment still counts.
    let skip = record.handle("c", seen, |record| record.skip(6));
    assert_eq!(skip, Ok(seen + 1));
}

#[test]
fn a_place_that_was_chosen_while_the_ai_looked_for_it_stays() {
    let mut record = record();
    record.read("m", vec![fact("name", "Books")], ids(), 2);
    let seen = record.revision;
    record
        .handle("c", seen, |r| r.answer_place(&at(1), Some(&area()), 3))
        .unwrap();
    let found = Match {
        model: "typesafe/jev-1.14.0".into(),
        places: vec![("node/2".parse().unwrap(), 0.99)],
        none_chance: 0.01,
        renamed: false,
        kind: None,
    };
    record.found(Some(&found), false, &area(), 4);
    assert_eq!(record.place.unwrap().object, at(1).object);
}

#[test]
fn each_decision_counts_once_and_completely() {
    let mut record = record();
    record.answer_place(&at(1), Some(&area()), 2).unwrap();
    let seen = record.revision;
    let after = record
        .handle("a", seen, |r| r.decide(&write("name", "New"), 3))
        .unwrap();
    let before = record.clone();
    // The app was stopped before it could forget the decision.
    assert_eq!(record.handle("a", seen, |r| r.skip(4)), Ok(after));
    assert_eq!(
        record.handle("b", seen, |r| r.skip(4)),
        Err(Error::Outdated)
    );
    let half = |record: &mut Record| {
        record.skip(5)?;
        Err(Error::Undecided)
    };
    assert_eq!(record.handle("c", after, half), Err(Error::Undecided));
    assert_eq!(record, before);
    // It is the same after it was stored.
    let json = serde_json::to_string(&record).unwrap();
    assert_eq!(serde_json::from_str::<Record>(&json).unwrap(), record);
}

#[test]
fn a_task_that_stops_the_app_each_time_is_given_up() {
    let mut record = record();
    assert_eq!((0..10).filter(|_| record.start()).count(), 10);
    assert!(!record.start());
    let ticket = record.view(Reader::Ready, false);
    assert!(ticket.stuck && ticket.problem_is_error && ticket.reading == ReadingState::Failed);
    record.retry("q2".into(), 3).unwrap();
    assert_eq!(record.due(9).unwrap().question, "q2");
    record.failed("unavailable", Some(100), true, None);
    assert!(record.due(99).is_none() && record.due(100).unwrap().failures == 1);
    assert!(record.is_waiting());
}

#[test]
fn only_what_is_on_its_way_comes_back() {
    let mut record = record();
    record.answer_place(&at(1), Some(&area()), 2).unwrap();
    record.decide(&write("name", "Tea & Co"), 3).unwrap();
    let before = record.clone();
    assert_eq!(record.check_again(None, CHANGED, 4), None);
    record.sent(None, 4);
    record.refused("rejected", 4);
    assert_eq!(record, before);

    record
        .decide(
            &Decide {
                decision: Decision::Accepted,
                value: None,
                ..write("name", "")
            },
            4,
        )
        .unwrap();
    record.decide(&write("name", "Tea & Co"), 4).unwrap();
    record.done("e".into(), 1, [], 5).unwrap();
    assert_eq!(record.reopen(6), Err(Error::AlreadySent));
    assert_eq!(record.check_removable(), Err(Error::Sending));
    // Whoever published it can take it back, unless something of it may be on the map.
    assert_eq!(record.sending.as_ref().unwrap().author, Some(1));
    let mut back = record.clone();
    assert!(back.goes_into("e", Some(7)));
    assert_eq!(back.take_back(6), Err(Error::Sending));
    assert!(back.goes_into("e", None));
    back.take_back(6).unwrap();
    assert_eq!(
        (back.state, &back.sending),
        (TicketState::NeedsReview, &None)
    );
    back.done("f".into(), 2, [], 7).unwrap();
    assert_eq!(back.sending.unwrap().author, Some(2));
    let mut sent = record.clone();
    sent.sent(Some("https://example.org/node/1".into()), 6);
    assert_eq!(sent.reopen(7), Err(Error::AlreadySent));
    assert_eq!(sent.check_removable(), Ok(()));
    let mut now = area().places[0].clone();
    now.tags.insert("name".into(), "Tea Two".into());
    record.check_again(Some(&now), CHANGED, 6);
    let ticket = record.view(Reader::Ready, false);
    assert_eq!(ticket.state, TicketState::NeedsReview);
    assert!(shown(&ticket).contains(&("name", Some("Tea & Co"), Decision::Accepted, "user")));
    assert_eq!(
        ticket.changes[0].old.as_deref(),
        Some("Tea Two"),
        "against the map as it is now"
    );
    assert!(ticket.problem.unwrap().contains("map changed"));
}

#[test]
fn the_example_ends_without_anything_to_send() {
    let mut example = Record {
        walk_id: EXAMPLE.into(),
        ..record()
    };
    assert!(example.finish_example(2).is_err(), "it has no place yet");
    example.answer_place(&at(1), Some(&area()), 2).unwrap();
    let before = example.clone();
    assert!(example.done("e".into(), 1, [], 3).is_err());
    assert_eq!(example, before, "nobody can publish it");
    example.finish_example(3).unwrap();
    assert_eq!(example.state, TicketState::Sent);
    assert!(example.sending.is_none() && example.on_its_way().is_none());

    let mut own = record();
    own.answer_place(&at(1), Some(&area()), 2).unwrap();
    assert!(own.finish_example(3).is_err(), "it has to be published");
}

#[test]
fn a_pin_edit_only_changes_the_chosen_tags_and_keeps_them_if_the_place_disappears() {
    let place = area().places.remove(0);
    let mut record = Record::map_edit("pin".into(), place.clone(), 1);
    assert!(matches!(
        record.done("e".into(), 1, [], 2),
        Err(Error::Undecided)
    ));
    record.decide(&write("name", "Coffee"), 3).unwrap();
    let kind = AnswerPlace {
        kind: Some("shop=coffee".into()),
        ..at(1)
    };
    record.answer_place(&kind, None, 4).unwrap();
    let ticket = record.view(Reader::None, false);
    assert_eq!(ticket.pending(), 0);
    assert_eq!(ticket.changes.len(), 2);
    assert!(
        ticket
            .changes
            .iter()
            .all(|c| matches!(c.key.as_str(), "name" | "shop"))
    );
    record.done("e".into(), 1, [], 5).unwrap();
    assert_eq!(record.check_again(None, CHANGED, 6), Some(place.object));
    let gone = record.view(Reader::None, false);
    assert_eq!(gone.changes, ticket.changes);
    assert_eq!(
        gone.problem.as_deref(),
        Some(pinhole_core::words::PLACE_GONE)
    );
    assert!(matches!(
        record.done("f".into(), 1, [], 7),
        Err(Error::Undecided)
    ));
}
