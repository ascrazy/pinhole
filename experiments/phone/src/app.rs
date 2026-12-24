//! One screen: three ways to pick photos, and what each one keeps.

use std::num::NonZeroUsize;

use rune::tok::{self, type_};
use rune::{
    App, AppSpec, Cx, El, FileHandle, Latest, PhotoPickerOptions, ScrollSpec, Share, Tx, col, el,
    row, text,
};

use crate::check::{Checked, Location, check};

/// `PhotoActivity.kt` tells the ways apart by the selection limit, the only number that reaches it.
const WAYS: [(&str, &str, usize); 3] = [
    ("1. Standard picker", "What Rune does by itself", 30),
    (
        "2. Picker, asking for location",
        "Needs a recent Android",
        31,
    ),
    (
        "3. Straight from the gallery",
        "Asks for photo access; takes the latest 15",
        32,
    ),
];
const SHARED: &str = "4. Shared to this app";

type Checks = Vec<Result<Checked, String>>;

pub struct Run {
    way: String,
    checks: Checks,
}

#[derive(Default)]
pub struct State {
    runs: Vec<Run>,
    message: String,
    latest: Latest<(String, Checks)>,
}

fn read(s: &mut State, way: String, files: Vec<FileHandle>) {
    s.message = format!("Reading {} photos…", files.len());
    s.latest.request((way, files), |(way, files)| {
        let checks = files
            .iter()
            .map(|file| {
                file.read_bytes()
                    .map(|b| check(&b))
                    .map_err(|e| e.to_string())
            })
            .collect();
        (way, checks)
    });
}

fn pick(tx: &mut Tx, way: &'static str, limit: usize) {
    let options = PhotoPickerOptions::new().selection_limit(NonZeroUsize::new(limit));
    tx.pick_photos(options, move |s: &mut State, answer, _| match answer {
        Ok(Some(files)) => read(s, way.to_owned(), files),
        Ok(None) => s.message = format!("{way}: nothing chosen"),
        Err(error) => s.message = format!("{way}: {error}"),
    });
}

fn summary(run: &Run) -> String {
    let good: Vec<_> = run.checks.iter().flatten().collect();
    let count = |f: fn(&Checked) -> bool| good.iter().filter(|c| f(c)).count();
    let failed = run.checks.len() - good.len();
    let mut line = format!(
        "Location in {} of {}. Time in {}, time zone in {}.",
        count(|c| c.location == Location::Present),
        run.checks.len(),
        count(|c| c.time),
        count(|c| c.offset),
    );
    let blanked = count(|c| c.location == Location::Blanked);
    if blanked > 0 {
        line += &format!(" Blanked out in {blanked}.");
    }
    if failed > 0 {
        line += &format!(" Could not read {failed}.");
    }
    line
}

fn details(run: &Run) -> String {
    let line = |(n, result): (usize, &Result<Checked, String>)| match result {
        Ok(c) => format!(
            "{}. {} {:.1} MB, location {}{}",
            n + 1,
            c.format,
            c.megabytes,
            match c.location {
                Location::Present => "yes",
                Location::Blanked => "blanked",
                Location::Missing => "no",
            },
            c.camera
                .as_ref()
                .map(|c| format!(", {c}"))
                .unwrap_or_default(),
        ),
        Err(error) => format!("{}. cannot read: {error}", n + 1),
    };
    run.checks
        .iter()
        .enumerate()
        .map(line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn report(s: &State) -> String {
    let part = |run: &Run| format!("{}\n{}\n{}", run.way, summary(run), details(run));
    s.runs.iter().map(part).collect::<Vec<_>>().join("\n\n")
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let t = tok::theme(cx.system_dark());
    let [top, right, bottom, left] = cx.safe_area();
    let plain = |words: &str| {
        text(words.to_owned())
            .font(type_::BODY)
            .color(t.text_secondary)
            .w_full()
            .wrap()
    };
    let button = |key: &str| {
        el().key(key.to_owned())
            .w_full()
            .padding(14.0)
            .radius(12.0)
            .fill(t.control_off)
    };
    let mut list = col().w_full().gap(12.0);
    list = list
        .child(text("Photo location test").font(type_::TITLE).color(t.text))
        .child(plain(
            "Pick the same few photos each way. This app only looks; it sends nothing.",
        ));
    for (way, note, limit) in WAYS {
        list = list.child(
            button(way)
                .label(way)
                .child(
                    col()
                        .gap(2.0)
                        .child(text(way).font(type_::LABEL).color(t.text))
                        .child(plain(note)),
                )
                .on_press(move |_: &mut State, tx: &mut Tx| pick(tx, way, limit)),
        );
    }
    list = list.child(plain(
        "4. In your gallery app, select photos and share them to \"Photo test\".",
    ));
    if !s.message.is_empty() {
        list = list.child(plain(&s.message));
    }
    for (n, run) in s.runs.iter().enumerate() {
        list = list.child(
            col()
                .key(format!("run-{n}"))
                .w_full()
                .gap(4.0)
                .padding(14.0)
                .radius(12.0)
                .fill(t.card)
                .child(text(run.way.clone()).font(type_::LABEL).color(t.text))
                .child(
                    text(summary(run))
                        .font(type_::BODY)
                        .color(t.text)
                        .w_full()
                        .wrap(),
                )
                .child(plain(&details(run))),
        );
    }
    if !s.runs.is_empty() {
        list = list.child(
            button("share")
                .label("Share report")
                .child(
                    row()
                        .w_full()
                        .center()
                        .child(text("Share report").font(type_::LABEL).color(t.text)),
                )
                .on_press(|s: &mut State, tx: &mut Tx| {
                    tx.share(
                        Share::new().text(report(s)),
                        "share",
                        |_: &mut State, _, _| {},
                    );
                }),
        );
    }
    col().w_full().h_full().fill(t.bg).child(
        col()
            .key("page")
            .w_full()
            .h_full()
            .pt(16.0 + top)
            .pr(16.0 + right)
            .pb(16.0 + bottom)
            .pl(16.0 + left)
            .scroll(ScrollSpec::default())
            .child(list),
    )
}

fn poll(s: &mut State) -> bool {
    let Some((way, checks)) = s.latest.take() else {
        return false;
    };
    s.message.clear();
    s.runs.retain(|run| run.way != way);
    s.runs.push(Run { way, checks });
    true
}

pub fn start() {
    let mut spec = AppSpec::new("Photo test", (390.0, 844.0), State::default, view);
    spec.setup = Some(|s: &mut State, waker| s.latest.set_waker(waker));
    spec.poll = Some(|s: &mut State, _, _: &mut Tx| poll(s));
    App::new(spec)
        .on_share(|s: &mut State, content, _| read(s, SHARED.to_owned(), content.files))
        .run();
}

#[cfg(test)]
mod tests {
    use rune::{Env, Runtime};

    use super::*;

    #[test]
    fn a_picked_photo_is_reported() {
        let mut state = State::default();
        let bytes = include_bytes!("../../m0/fixtures/sign-rotated-gps.jpg").to_vec();
        read(
            &mut state,
            SHARED.into(),
            vec![FileHandle::from_bytes("a.jpg", bytes)],
        );
        while !poll(&mut state) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            report(&state).contains("Location in 1 of 1"),
            "{}",
            report(&state)
        );
        let env = Env {
            system_dark: false,
            scale: 2.0,
        };
        let mut rt = Runtime::new(state, view, (390.0, 844.0), env);
        rt.frame(0.0);
        assert!(rt.find("run-0").is_some() && rt.find("share").is_some());
        for (way, ..) in WAYS {
            assert!(rt.find(way).is_some(), "{way}");
        }
    }
}
