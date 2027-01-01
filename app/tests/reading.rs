//! Reading photos on the phone, against the real backend with a fake AI and a fake map server.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use common::{Backend, Phone, openai::Mood, until};
use pinhole::store::{self, budgets};
use pinhole_ai::chatgpt::{FINDS, READS};
use pinhole_core::{
    data::{ReadingState, Ticket, TicketState, Turn},
    record::Record,
};
use pinhole_phone::{
    ai::{Ai, Choice},
    chatgpt::{Plan as Connected, Stop, View, sign_in::Problem},
    library,
    local::Local,
    owner::GUEST,
    worker::{Command, News},
};
use rune::credentials::Credentials;

/// For a photo and its place.
const COST: i64 = 809 + 397;

#[test]
fn photos_are_read_and_their_places_found() {
    let backend = Backend::start(1.0);
    let phone = backend.phone("phone");
    phone.add(0..5);
    let tickets = phone.until_ready(5);
    assert!(tickets.iter().all(|t| t.facts.len() == 2));
    assert!(tickets.iter().all(|t| t.place.as_ref().unwrap().by_app));
    assert_eq!((backend.world.questions(), backend.spent()), (5, 5 * COST));
    // Android can stop the app now, and nothing is left behind.
    until("done", || phone.transfer.now().packed() == 0);
    // Of each photo, there is a copy in which small letters can be read, and a small one.
    until("copies", || {
        let photos = names(&backend, "phone");
        photos.len() == 10 && !photos.iter().any(|name| name.starts_with("original-"))
    });
    // The server forgets what it was asked.
    until("forgotten", || {
        backend.number("SELECT count(*) FROM ai_questions") == 0
    });
    // What is around a walk was read once for all of them, and by the phone.
    assert_eq!(backend.world.get(|world| world.maps), 1);
}

/// The photos in the folder of the mapper on a phone.
fn names(backend: &Backend, phone: &str) -> Vec<String> {
    let folder = backend
        .folder
        .path()
        .join(phone)
        .join("files/library/photos");
    let files = std::fs::read_dir(folder).into_iter().flatten();
    let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
    names.collect()
}

#[test]
fn an_app_that_was_stopped_goes_on_and_pays_once() {
    let backend = Backend::start(1.0);
    let world = &backend.world;
    world.change(|world| world.slowness = Duration::from_millis(1500));
    let phone = backend.phone("phone");
    phone.add(0..3);
    until("asked", || world.questions() == 3);
    phone.stop();
    let opened = Instant::now();
    let phone = backend.phone("phone");
    phone.until_ready(3);
    assert!(opened.elapsed() < Duration::from_secs(30));
    assert_eq!((world.questions(), backend.spent()), (3, 3 * COST));
}

#[test]
fn a_lost_connection_costs_nothing() {
    let backend = Backend::start(1.0);
    let world = &backend.world;
    world.change(|world| world.is_thinking = true);
    let phone = backend.phone("phone");
    phone.add(0..2);
    until("asked", || world.questions() == 2);
    let before = world.get(|world| world.paths.len());
    world.change(|world| {
        world.is_offline = true;
        world.is_thinking = false;
    });
    // Both answers get lost, and it tries again in vain.
    until("asked again", || {
        world.get(|world| {
            let asked = world.paths[before..].iter();
            let asked: HashSet<_> = asked.filter(|path| path.contains("/ai/")).collect();
            asked.len() == 2
        })
    });
    assert!(phone.transfer.now().left > 0, "it is not over");
    world.change(|world| world.is_offline = false);
    phone.until_ready(2);
    assert_eq!((world.questions(), backend.spent()), (2, 2 * COST));
}

#[test]
fn a_photo_that_failed_can_be_tried_again() {
    let backend = Backend::start(1.0);
    let phone = backend.phone("phone");
    backend.world.change(|world| world.ai = 400);
    phone.add(0..1);
    let stuck = phone.until("the end", |tickets| tickets.iter().any(|t| t.stuck));
    // The original is still there, because nothing else is.
    assert!(
        names(&backend, "phone")
            .iter()
            .any(|name| name.starts_with("original-"))
    );
    backend.world.change(|world| world.ai = 200);
    phone.send(Command::Read(stuck[0].id.clone()));
    phone.until_ready(1);
    until("tidied", || {
        !names(&backend, "phone")
            .iter()
            .any(|name| name.starts_with("original-"))
    });
}

#[test]
fn the_app_says_what_is_left_after_each_photo() {
    // Enough for two.
    let backend = Backend::start(0.0025);
    let phone = backend.phone("phone");
    let left = |wanted: u32| {
        phone.until_device("what is left", |device| device.photos_left == wanted);
    };
    left(2);
    phone.add(0..1);
    phone.until_ready(1);
    left(1);
    phone.add(1..2);
    phone.until_ready(2);
    left(0);
}

#[test]
fn a_used_up_budget_waits_for_more() {
    // Enough for one photo.
    let backend = Backend::start(0.0013);
    let phone = backend.phone("phone");
    phone.add(0..3);
    // The mapper need not wait for that, and can check them by hand.
    let is_waiting =
        |ticket: &Ticket| ticket.state == TicketState::NeedsChoice && ticket.turn == Turn::Paused;
    phone.until("one result", |tickets| {
        let waiting = tickets.iter().filter(|ticket| is_waiting(ticket)).count();
        tickets.len() == 3 && waiting == 2
    });
    assert_eq!(backend.world.questions(), 1);
    // Android need not keep the app running for that.
    until("rest", || phone.transfer.now().packed() == 0);
    backend.runtime.block_on(async {
        let mut db = store::connect(&backend.folder.path().join("server"))
            .await
            .unwrap();
        budgets::give(&mut db, 1, 1_000_000).await.unwrap();
    });
    // The app is opened, or asks again by itself after a while.
    phone.send(Command::Visible(true));
    phone.until("the others", |tickets| {
        tickets
            .iter()
            .all(|ticket| ticket.state != TicketState::Working && ticket.turn == Turn::None)
    });
    assert_eq!(backend.world.questions(), 3);
}

#[test]
fn what_the_mapper_asks_for_gets_the_last_free_photo() {
    // Enough for one.
    let backend = Backend::start(0.0013);
    let phone = backend.phone("phone");
    phone.send(Command::Deactivate);
    phone.has_pinhole(false);
    phone.add(0..5);
    let tickets = phone.until("photos to check", |tickets| tickets.len() == 5);
    assert!(tickets.iter().all(|ticket| ticket.turn == Turn::None));
    // Whichever comes last by itself.
    let last = tickets
        .iter()
        .min_by_key(|ticket| ticket.photos[0].captured_local.clone())
        .unwrap();
    phone.send(Command::Read(last.id.clone()));
    phone.send(Command::Activate);
    let tickets = phone.until("one result", |tickets| {
        let paused = tickets.iter().filter(|it| it.turn == Turn::Paused);
        let is_done =
            |it: &Ticket| it.photos[0].read_by.is_some() && it.state != TicketState::Working;
        paused.count() == 4 && tickets.iter().any(is_done)
    });
    let read: Vec<_> = tickets
        .iter()
        .filter(|ticket| ticket.photos[0].read_by.is_some())
        .map(|ticket| &ticket.id)
        .collect();
    assert_eq!(read, [&last.id]);
    assert_eq!(backend.world.questions(), 1);
}

#[test]
fn trying_again_does_not_wait_for_the_pause() {
    let backend = Backend::start(1.0);
    let world = &backend.world;
    // It would always end in the same way, so the mapper decides.
    world.change(|world| world.ai = 400);
    let phone = backend.phone("phone");
    phone.add(0..1);
    let tickets = phone.until("failure", |tickets| tickets.iter().any(|t| t.stuck));
    assert_eq!(
        (world.questions(), tickets[0].reading),
        (1, ReadingState::Failed)
    );
    world.change(|world| world.ai = 200);
    phone.send(Command::Read(tickets[0].id.clone()));
    phone.until_ready(1);
}

#[test]
fn the_ai_is_left_alone_while_it_has_no_money() {
    let backend = Backend::start(1.0);
    let world = &backend.world;
    world.change(|world| world.ai = 429);
    let phone = backend.phone("phone");
    phone.add(0..6);
    // It is said once for all of them.
    let told = phone.hears("why", |news| match news {
        News::Failing(why) => why,
        _ => None,
    });
    assert!(told.contains("spending limit"));
    let tickets = phone.until("all wait", |tickets| {
        tickets.len() == 6 && tickets.iter().all(|ticket| ticket.turn == Turn::Paused)
    });
    assert!(tickets.iter().all(|ticket| !ticket.stuck));
    std::thread::sleep(Duration::from_secs(1));
    // Only those that were on their way at once.
    assert!(world.questions() <= 3, "{}", world.questions());
    assert_eq!(backend.spent(), 0);
}

#[test]
fn a_connected_plan_does_everything_and_costs_nobody_else_anything() {
    // Our own AI could not even read one photo.
    let backend = Backend::start(0.0);
    let credentials = Credentials::memory();
    backend.connect(&credentials);
    let phone = backend.phone_with("phone", credentials);
    phone.add(0..4);
    let tickets = phone.until_ready(4);
    assert!(tickets.iter().all(|t| t.place.as_ref().unwrap().by_app));
    let openai = &backend.openai;
    assert_eq!((openai.asked(READS), openai.asked(FINDS)), (4, 4));
    // Several threads needed access at once, and only one got it for all.
    assert_eq!(openai.lock().renewed, 1);
    assert_eq!((backend.world.questions(), backend.spent()), (0, 0));
    let folder = backend.folder.path().join("phone/files/library/answers");
    until("no answers left", || {
        std::fs::read_dir(&folder).unwrap().count() == 0
    });
    until("done", || phone.transfer.now().packed() == 0);
    // Access that ends early is renewed.
    openai.end_access();
    phone.add(4..5);
    phone.until_ready(5);
    assert_eq!(openai.lock().renewed, 2);
}

#[test]
fn an_answer_of_the_plan_is_saved_before_anything_else_happens() {
    let backend = Backend::start(0.0);
    let credentials = Credentials::memory();
    backend.connect(&credentials);
    backend.openai.lock().is_thinking = true;
    let phone = backend.phone_with("phone", credentials.clone());
    phone.add(0..2);
    until("asked", || backend.openai.asked(READS) == 2);
    // Nothing can be written down about a photo any more, so the app gets no further than to the answers.
    let library = library::folder(&backend.files("phone"));
    let db = rusqlite::Connection::open(library.join("pinhole.db")).unwrap();
    let full =
        "CREATE TRIGGER full BEFORE UPDATE ON tickets BEGIN SELECT RAISE(ABORT, 'full'); END";
    db.execute_batch(full).unwrap();
    backend.openai.lock().is_thinking = false;
    until("saved", || answers(&backend).len() == 2);
    // Android ends the app there.
    phone.stop();
    db.execute_batch("DROP TRIGGER full").unwrap();
    let phone = backend.phone_with("phone", credentials);
    phone.until_ready(2);
    assert_eq!(backend.openai.asked(READS), 2);
}

/// The IDs of the questions whose answers from the plan are still needed.
fn answers(backend: &Backend) -> Vec<String> {
    let folder = library::folder(&backend.files("phone")).join("answers");
    let files = std::fs::read_dir(folder).into_iter().flatten();
    let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
    names
        .filter_map(|name| Some(name.strip_suffix(".json")?.to_owned()))
        .collect()
}

#[test]
fn an_answer_of_the_plan_counts_wherever_the_app_ends_after_it() {
    for after in [0, 5, 10, 20, 40, 80] {
        let backend = Backend::start(0.0);
        let credentials = Credentials::memory();
        backend.connect(&credentials);
        let phone = backend.phone_with("phone", credentials.clone());
        phone.add(0..2);
        until("asked", || backend.openai.asked(READS) == 2);
        // Once both have arrived, the app may be anywhere. Whatever is slower only ends it at another step.
        let library = library::folder(&backend.files("phone"));
        until("arrived", || {
            let answers = answers(&backend);
            let all = Local::open(&library).unwrap().records();
            let has_arrived = |record: &Record| {
                let question = record.task.as_ref().map(|task| &task.question);
                record.photos[0].read_by.is_some()
                    || question.is_some_and(|it| answers.contains(it))
            };
            all.iter().all(has_arrived)
        });
        std::thread::sleep(Duration::from_millis(after));
        phone.stop();
        let phone = backend.phone_with("phone", credentials);
        phone.until_ready(2);
        assert_eq!(backend.openai.asked(READS), 2, "ended after {after} ms");
    }
}

#[test]
fn a_reached_limit_pauses_everything_without_our_ai() {
    let backend = Backend::start(1.0);
    let credentials = Credentials::memory();
    backend.connect(&credentials);
    backend.openai.lock().mood = Mood::LimitUntil;
    let phone = backend.phone_with("phone", credentials.clone());
    phone.add(0..5);
    until("limited", || {
        matches!(
            phone.stop_of_plan(),
            Some(Stop::Limit { until: Some(_), .. })
        )
    });
    let waiting = |tickets: &[Ticket]| {
        let waits = |ticket: &Ticket| {
            ticket.turn == Turn::Paused && ticket.state == TicketState::NeedsChoice && !ticket.stuck
        };
        tickets.len() == 5 && tickets.iter().all(waits)
    };
    phone.until("waiting photos", waiting);
    // Android need not keep the app running for that.
    until("rest", || phone.transfer.now().packed() == 0);
    // It is still known after a restart.
    phone.stop();
    let phone = backend.phone_with("phone", credentials);
    phone.until("waiting photos", waiting);
    assert_eq!((backend.world.questions(), backend.spent()), (0, 0));
    assert_eq!(backend.openai.asked(READS), 0);

    backend.openai.lock().mood = Mood::Well;
    phone.chatgpt.try_again();
    phone.send(Command::Visible(true));
    phone.until_ready(5);
    assert_eq!((phone.stop_of_plan(), backend.spent()), (None, 0));
}

#[test]
fn each_trouble_with_a_plan_is_told_apart() {
    let backend = Backend::start(1.0);
    let stop = |mood| {
        let credentials = Credentials::memory();
        backend.connect(&credentials);
        backend.openai.lock().mood = mood;
        let phone = backend.phone_with(&format!("{mood:?}"), credentials);
        phone.add(0..1);
        until("stopped", || phone.stop_of_plan().is_some());
        let stop = phone.stop_of_plan();
        phone.stop();
        stop
    };
    let limit = stop(Mood::Limit);
    assert!(matches!(limit, Some(Stop::Limit { until: None, .. })));
    assert_eq!(stop(Mood::Ended), Some(Stop::Ended));
    assert_eq!(stop(Mood::NotAllowed), Some(Stop::NotAllowed));
    assert_eq!(stop(Mood::Unsupported), Some(Stop::Unsupported));
    // Our own AI never took over.
    assert_eq!((backend.world.questions(), backend.spent()), (0, 0));
}

#[test]
fn a_photo_can_fail_without_the_plan() {
    for (mood, is_final, words) in [
        (Mood::Refuses, true, "refused"),
        (Mood::BreaksOff, false, "did not answer"),
        (Mood::Down, false, "did not answer"),
    ] {
        let backend = Backend::start(1.0);
        let credentials = Credentials::memory();
        backend.connect(&credentials);
        backend.openai.lock().mood = mood;
        let phone = backend.phone_with("phone", credentials);
        phone.add(0..1);
        let failed = phone.until("failure", |tickets| {
            tickets.iter().any(|ticket| ticket.problem.is_some())
        });
        let problem = failed[0].problem.as_deref().unwrap();
        assert!(problem.contains(words), "{mood:?}: {problem}");
        assert_eq!(failed[0].stuck, is_final, "{mood:?}");
        assert_eq!((phone.stop_of_plan(), backend.spent()), (None, 0));
    }
}

/// Signs in to ChatGPT in the browser, and waits until the app shows how that went.
fn sign_in(phone: &Phone, another: bool, answer: &str) -> View {
    phone.send(Command::ConnectPlan { another });
    let page = phone.hears("the page", |news| match news {
        News::Browse(page) => Some(page),
        _ => None,
    });
    // The way back leads to the app, and says how it went.
    let mut end = ureq::get(format!("{page}&allow={answer}")).call().unwrap();
    let end = end.body_mut().read_to_string().unwrap();
    assert!(end.contains("me.ascrazy.pinhole://chatgpt"), "{end}");
    phone.hears("the plan", |news| match news {
        News::Plan(view) if !view.is_connecting => Some(view),
        _ => None,
    })
}

#[test]
fn photos_that_waited_for_the_budget_go_on_with_a_plan() {
    let backend = Backend::start(0.0);
    let credentials = Credentials::memory();
    let phone = backend.phone_with("phone", credentials.clone());
    phone.add(0..2);
    phone.until("waiting photos", |tickets| {
        let waits = |ticket: &Ticket| ticket.reading == ReadingState::Waiting;
        tickets.len() == 2 && tickets.iter().all(waits)
    });
    let view = sign_in(&phone, false, "yes");
    let plan = Connected {
        email: "someone@example.org".into(),
        account_id: "someone".into(),
        stop: None,
        is_unreachable: false,
    };
    assert_eq!((view.plan.as_ref(), view.problem), (Some(&plan), None));
    phone.until_ready(2);
    assert_eq!(
        (backend.world.questions(), backend.openai.asked(READS)),
        (0, 2)
    );

    // Only disconnecting it ends it.
    phone.send(Command::SignOut);
    phone.publishes_for(GUEST, false);
    assert!(phone.chatgpt.plan().is_some());
    phone.send(Command::DisconnectPlan);
    until("revoked", || backend.openai.lock().revoked == 1);
    assert_eq!(phone.chatgpt.view(), View::default());
}

#[test]
fn a_sign_in_that_does_not_work_says_why() {
    let backend = Backend::start(1.0);
    let phone = backend.phone("phone");
    let view = sign_in(&phone, false, "no");
    assert_eq!((view.plan, view.problem), (None, Some(Problem::Denied)));
    backend.openai.lock().allows_plan = false;
    let view = sign_in(&phone, false, "yes");
    assert_eq!(
        (view.plan, view.problem),
        (None, Some(Problem::WithoutPlan))
    );
    backend.openai.lock().allows_plan = true;
    assert!(sign_in(&phone, false, "yes").plan.is_some());

    // The browser is signed in to another account now.
    phone.send(Command::DisconnectPlan);
    until("disconnected", || phone.chatgpt.plan().is_none());
    backend.openai.lock().subject = "another";
    let view = sign_in(&phone, false, "yes");
    assert_eq!(
        (view.plan, view.problem),
        (None, Some(Problem::OtherAccount))
    );
    let view = sign_in(&phone, true, "yes");
    assert_eq!(view.plan.unwrap().email, "another@example.org");

    // Without the browser.
    phone.send(Command::DisconnectPlan);
    phone.send(Command::ConnectPlan { another: false });
    until("connecting", || phone.chatgpt.is_connecting());
    phone.send(Command::GiveUpPlan);
    until("given up", || !phone.chatgpt.view().is_connecting);
    assert_eq!(phone.chatgpt.view().problem, None);
}

#[test]
fn a_plan_stays_without_our_ai() {
    let backend = Backend::start(1.0);
    let credentials = Credentials::memory();
    let phone = backend.phone_with("phone", credentials.clone());
    assert!(sign_in(&phone, false, "yes").plan.is_some());
    phone.send(Command::Deactivate);
    phone.has_pinhole(false);
    phone.add(0..1);
    phone.until_ready(1);
    assert_eq!(backend.openai.asked(READS), 1);
    assert_eq!(backend.openai.lock().revoked, 0);
}

#[test]
fn the_first_ai_does_everything_and_the_mapper_can_change_which_one_that_is() {
    let backend = Backend::start(1.0);
    let phone = backend.phone("phone");
    let asked = || (backend.world.questions(), backend.openai.asked(READS));
    let models = |tickets: &[Ticket]| -> Vec<_> {
        let photos = tickets.iter().flat_map(|ticket| &ticket.photos);
        photos
            .map(|photo| Ai::of_model(photo.read_by.as_deref().unwrap()))
            .collect()
    };
    // Whoever connects a plan wants to use it.
    assert!(sign_in(&phone, false, "yes").plan.is_some());
    phone.add(0..1);
    assert_eq!(models(&phone.until_ready(1)), [Ai::ChatGpt]);
    assert_eq!(asked(), (0, 1));

    phone.send(Command::ChooseAi(Choice::default()));
    phone.add(1..2);
    assert_eq!(models(&phone.until_ready(2)), [Ai::ChatGpt, Ai::Pinhole]);
    assert_eq!(asked(), (1, 1));

    // Without ours, the plan is the only one, whatever comes first.
    phone.send(Command::Deactivate);
    phone.add(2..3);
    phone.until_ready(3);
    assert_eq!(asked(), (1, 2));

    // Without any, the mapper checks photos by hand, until there is one again.
    phone.send(Command::DisconnectPlan);
    until("disconnected", || phone.chatgpt.plan().is_none());
    phone.add(3..4);
    let is_by_hand = |ticket: &Ticket| {
        ticket.reading == ReadingState::Waiting && ticket.state == TicketState::NeedsChoice
    };
    phone.until("a photo to check", |tickets| {
        tickets.len() == 4 && tickets.iter().any(is_by_hand)
    });
    until("rest", || phone.transfer.now().packed() == 0);
    assert_eq!(asked(), (1, 2));
    phone.send(Command::Activate);
    phone.until_ready(4);
    assert_eq!(asked(), (2, 2));
}

#[test]
fn an_answer_that_was_paid_before_is_used_first() {
    let backend = Backend::start(1.0);
    let world = &backend.world;
    world.change(|world| world.is_thinking = true);
    let credentials = Credentials::memory();
    let phone = backend.phone_with("phone", credentials.clone());
    phone.add(0..1);
    until("asked", || world.questions() == 1);
    phone.stop();
    world.change(|world| world.is_thinking = false);
    backend.connect(&credentials);
    let phone = backend.phone_with("phone", credentials);
    phone.until_ready(1);
    assert_eq!((world.questions(), backend.openai.asked(READS)), (1, 0));
    assert_eq!(backend.openai.asked(FINDS), 1);
}
