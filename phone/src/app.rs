//! Screens: the list of walks, and one walk.

use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::mpsc::{Receiver, Sender, channel},
};

use osm_companion_api::{Walk, WalkDetail};
use rune::{
    App, AppHandle, AppSpec, Cx, El, Image, ImageCache, PhotoPickerOptions, ScrollSpec, SurfaceFit,
    TextStyle, Tx, col, el, row, text,
    tok::{self, Theme},
};

use crate::{
    labels::{count, walk_details, walk_name},
    outbox::new_id,
    server,
    worker::{Command, News, WALKS_WITH_COVERS, Worker},
};

const HEADING: TextStyle = TextStyle::new(28.0, 700.0);
const NAME: TextStyle = TextStyle::new(17.0, 600.0);
const BODY: TextStyle = TextStyle::new(15.0, 400.0);
const SMALL: TextStyle = TextStyle::new(13.0, 500.0);

pub struct State {
    commands: Sender<Command>,
    /// Taken by the worker when the app starts.
    start: Option<(Receiver<Command>, AppHandle<State>)>,
    images: Option<ImageCache>,
    thumbnails: HashMap<String, Image>,
    walks: Vec<Walk>,
    details: HashMap<String, WalkDetail>,
    shown: Option<String>,
    waiting: BTreeMap<String, usize>,
    offline: Option<String>,
    notice: Option<String>,
}

impl State {
    pub fn new(handle: AppHandle<State>) -> Self {
        let (commands, receiver) = channel();
        Self {
            commands,
            start: Some((receiver, handle)),
            images: None,
            thumbnails: HashMap::new(),
            walks: Vec::new(),
            details: HashMap::new(),
            shown: None,
            waiting: BTreeMap::new(),
            offline: None,
            notice: None,
        }
    }

    fn send(&self, command: Command) {
        // Fails only while the app is closing.
        let _ = self.commands.send(command);
    }

    pub fn show(&mut self, walk: Option<String>) {
        self.send(Command::Show(walk.clone()));
        self.shown = walk;
    }

    pub fn apply(&mut self, news: News) {
        match news {
            News::Walks(walks) => self.walks = walks,
            News::Walk(detail) => {
                self.details.insert(detail.walk.id.clone(), detail);
            }
            News::Thumbnail(id, bytes) => {
                if let Some(images) = &self.images {
                    self.thumbnails.insert(id, images.load(bytes));
                }
            }
            News::Waiting(waiting) => self.waiting = waiting,
            News::Offline(why) => self.offline = why,
            News::Notice(text) => self.notice = Some(text),
        }
    }
}

fn pick(tx: &mut Tx, walk_id: Option<String>) {
    tx.pick_photos(
        PhotoPickerOptions::new().unlimited(),
        move |s: &mut State, answer, _| {
            match answer {
                Ok(Some(photos)) => {
                    let walk_id = walk_id.unwrap_or_else(new_id);
                    s.notice = None;
                    // Shows the right number at once; the worker confirms it when the photos are saved.
                    *s.waiting.entry(walk_id.clone()).or_default() += photos.len();
                    s.send(Command::Add {
                        walk_id: walk_id.clone(),
                        photos,
                    });
                    s.show(Some(walk_id));
                }
                Ok(None) => {}
                Err(error) => s.notice = Some(format!("The photo picker failed: {error}")),
            }
        },
    );
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let t = tok::theme(cx.system_dark());
    let [top, right, bottom, left] = cx.safe_area();
    let page = match &s.shown {
        Some(id) => walk_page(s, &t, id),
        None => home(s, &t),
    };
    col()
        .w_full()
        .h_full()
        .fill(t.bg)
        .pt(top)
        .pr(right)
        .pb(bottom)
        .pl(left)
        .child(page)
}

fn soft(t: &Theme, words: impl Into<String>) -> El {
    text(words.into())
        .font(BODY)
        .color(t.text_secondary)
        .w_full()
        .wrap()
}

fn button(t: &Theme, key: &str, words: &str) -> El {
    el().key(key.to_owned())
        .label(words.to_owned())
        .w_full()
        .h(52.0)
        .center()
        .radius(14.0)
        .fill(t.text)
        .press_scale(0.98)
        .child(text(words.to_owned()).font(NAME).color(t.bg))
}

/// What went wrong, if anything. Tapping a notice hides it.
fn messages(s: &State, t: &Theme) -> El {
    let mut list = col().w_full().px(16.0).gap(8.0);
    let card = |key: &str| {
        col()
            .key(key.to_owned())
            .w_full()
            .padding(12.0)
            .gap(2.0)
            .radius(12.0)
            .fill(t.card)
    };
    if let Some(why) = &s.offline {
        list = list.child(
            card("offline")
                .child(text("Can't reach the server").font(SMALL).color(t.text))
                .child(
                    text(format!(
                        "Photos wait on this phone until it's back. ({why})"
                    ))
                    .font(SMALL)
                    .color(t.text_secondary)
                    .w_full()
                    .wrap(),
                ),
        );
    }
    if let Some(notice) = &s.notice {
        list = list.child(
            card("notice")
                .label(format!("Hide: {notice}"))
                .child(
                    text(notice.clone())
                        .font(SMALL)
                        .color(t.text)
                        .w_full()
                        .wrap(),
                )
                .on_press(|s: &mut State| s.notice = None),
        );
    }
    list
}

fn thumbnail(s: &State, t: &Theme, id: &str, radius: f32) -> El {
    let square = el()
        .key(format!("photo-{id}"))
        .w_full()
        .aspect_ratio(1.0)
        .radius(radius)
        .fill(t.control_track);
    match s.thumbnails.get(id) {
        Some(image) => square.pixels_fit(image.pixels(), SurfaceFit::Fill),
        None => square,
    }
}

fn home(s: &State, t: &Theme) -> El {
    let mut list = col().w_full().gap(10.0).px(16.0).pb(16.0);
    // Walks that only exist on this phone so far come first.
    let known = |id: &str| s.walks.iter().any(|walk| walk.id == id);
    for (id, waiting) in s.waiting.iter().rev().filter(|(id, _)| !known(id)) {
        list = list.child(walk_card(s, t, id, None, *waiting, false));
    }
    // A walk stays empty if all of its photos were in another walk already.
    let with_photos = s
        .walks
        .iter()
        .filter(|w| w.photo_count > 0 || s.waiting.contains_key(&w.id));
    let mut any = !s.waiting.is_empty();
    for (n, walk) in with_photos.enumerate() {
        let waiting = s.waiting.get(&walk.id).copied().unwrap_or(0);
        list = list.child(walk_card(
            s,
            t,
            &walk.id,
            Some(walk),
            waiting,
            n < WALKS_WITH_COVERS,
        ));
        any = true;
    }
    if !any {
        list = list.child(soft(t, "Add the photos from a walk to start."));
    }
    col()
        .key("home")
        .w_full()
        .h_full()
        .gap(12.0)
        .child(
            col()
                .w_full()
                .px(16.0)
                .pt(16.0)
                .child(text("Walks").font(HEADING).color(t.text)),
        )
        .child(messages(s, t))
        .child(
            col()
                .key("walks")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(list),
        )
        .child(col().w_full().px(16.0).pb(16.0).child(
            button(t, "add", "Add photos").on_press(|_: &mut State, tx: &mut Tx| pick(tx, None)),
        ))
}

fn walk_card(
    s: &State,
    t: &Theme,
    id: &str,
    walk: Option<&Walk>,
    waiting: usize,
    covers: bool,
) -> El {
    let captured = walk.and_then(|walk| walk.first_captured_local.as_deref());
    let name = walk_name(walk.and_then(|walk| walk.title.as_deref()), captured);
    let mut heading = row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(8.0)
        .child(
            text(name.clone())
                .font(NAME)
                .color(t.text)
                .shrink()
                .truncate(),
        );
    if waiting > 0 {
        heading = heading.child(
            el().px(9.0)
                .py(3.0)
                .radius(99.0)
                .fill(t.text)
                .child(text(format!("{waiting} to upload")).font(SMALL).color(t.bg)),
        );
    }
    let photos = walk.map_or(waiting as u32, |walk| walk.photo_count);
    let mut card = col()
        .key(format!("walk-{id}"))
        .label(name)
        .w_full()
        .padding(14.0)
        .gap(4.0)
        .radius(16.0)
        .fill(t.card)
        .press_scale(0.99)
        .child(heading)
        .child(soft(t, walk_details(captured, photos)));
    if let Some(walk) = walk.filter(|_| covers) {
        let mut strip = row().w_full().pt(6.0).gap(6.0).equal_columns(6);
        for photo in &walk.cover_photo_ids {
            strip = strip.child(thumbnail(s, t, photo, 8.0));
        }
        card = card.child(strip);
    }
    let id = id.to_owned();
    card.on_press(move |s: &mut State| s.show(Some(id.clone())))
}

fn walk_page(s: &State, t: &Theme, id: &str) -> El {
    let detail = s.details.get(id);
    let walk = detail
        .map(|detail| &detail.walk)
        .or_else(|| s.walks.iter().find(|walk| walk.id == id));
    let waiting = s.waiting.get(id).copied().unwrap_or(0);
    let captured = walk.and_then(|walk| walk.first_captured_local.as_deref());
    let name = walk_name(walk.and_then(|walk| walk.title.as_deref()), captured);

    let mut list = col().w_full().px(16.0).pb(16.0).gap(12.0);
    if waiting > 0 {
        list = list.child(soft(
            t,
            format!("{} left to upload", count(waiting, "photo")),
        ));
    }
    if let Some(detail) = detail.filter(|detail| !detail.tickets.is_empty()) {
        let lost = detail
            .tickets
            .iter()
            .filter(|ticket| ticket.location.is_none())
            .count();
        list = list.child(soft(
            t,
            match lost {
                0 => "Every photo has its location.".to_owned(),
                _ => format!("{} without a location.", count(lost, "photo")),
            },
        ));
        list = list.child(
            row()
                .w_full()
                .justify_between()
                .child(text("Not read yet").font(NAME).color(t.text))
                .child(
                    text(detail.tickets.len().to_string())
                        .font(BODY)
                        .color(t.text_secondary),
                ),
        );
        let mut grid = row().w_full().gap(6.0).equal_columns(3);
        for photo in detail.tickets.iter().flat_map(|ticket| &ticket.photos) {
            grid = grid.child(thumbnail(s, t, &photo.id, 10.0));
        }
        list = list.child(grid);
    }
    let more = id.to_owned();
    col()
        .key("walk")
        .w_full()
        .h_full()
        .gap(10.0)
        .on_escape(|s: &mut State, _| s.show(None))
        .child(
            row().w_full().px(8.0).pt(8.0).child(
                el().key("back")
                    .label("Back to walks")
                    .h(44.0)
                    .px(8.0)
                    .center()
                    .child(text("‹ Walks").font(NAME).color(t.text_secondary))
                    .on_press(|s: &mut State| s.show(None)),
            ),
        )
        .child(
            col()
                .w_full()
                .px(16.0)
                .gap(2.0)
                .child(text(name).font(HEADING).color(t.text).w_full().wrap())
                .child(soft(
                    t,
                    walk_details(captured, walk.map_or(0, |walk| walk.photo_count)),
                )),
        )
        .child(messages(s, t))
        .child(
            col()
                .key("photos")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(list),
        )
        .child(
            col().w_full().px(16.0).pb(16.0).child(
                button(t, "add", "Add more photos")
                    .on_press(move |_: &mut State, tx: &mut Tx| pick(tx, Some(more.clone()))),
            ),
        )
}

/// Private folders for waiting photos and for the cache.
fn folders() -> (PathBuf, PathBuf) {
    #[cfg(target_os = "android")]
    if let Some(folders) = rune::android::files_dir().zip(rune::android::cache_dir()) {
        return folders;
    }
    match rune::dirs::AppDirs::new("osm-companion") {
        Some(dirs) => (dirs.data().to_owned(), dirs.cache().to_owned()),
        None => ("osm-companion".into(), "osm-companion/cache".into()),
    }
}

pub fn start() {
    let mut spec = AppSpec::new("OSM Companion", (390.0, 844.0), || unreachable!(), view);
    spec.setup = Some(|s: &mut State, waker| {
        s.images = Some(ImageCache::new(waker));
        if let Some((commands, handle)) = s.start.take() {
            let (files, cache) = folders();
            let tell = Box::new(move |news| handle.update(move |s, _| s.apply(news)));
            let worker = Worker::new(server::ADDRESS, files, cache, tell);
            std::thread::spawn(move || worker.run(&commands));
        }
    });
    let app = App::new(spec);
    let handle = app.handle();
    app.init(move || State::new(handle))
        .on_visibility(|s: &mut State, visible, _| {
            if visible {
                s.send(Command::Refresh);
            }
        })
        .run();
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use osm_companion_api::{Location, Photo, Ticket, TicketState};
    use rune::{Env, Runtime};

    use super::*;

    fn runtime() -> Runtime<State> {
        let app = App::new(AppSpec::new(
            "test",
            (390.0, 844.0),
            || unreachable!(),
            view,
        ));
        let env = Env {
            system_dark: false,
            scale: 2.0,
        };
        let mut rt = Runtime::new(State::new(app.handle()), view, (390.0, 844.0), env);
        rt.frame(0.0);
        rt
    }

    fn walk(id: &str, photos: u32) -> Walk {
        Walk {
            id: id.into(),
            title: None,
            created_at: "2026-12-24T19:00:00.000Z".into(),
            first_captured_local: Some("2026-12-24T19:58:03".into()),
            photo_count: photos,
            cover_photo_ids: (0..photos.min(6)).map(|n| format!("{id}-{n}")).collect(),
        }
    }

    fn tap(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn a_walk_opens_from_the_home_screen_and_closes_again() {
        let mut rt = runtime();
        rt.update(|s, _| s.apply(News::Walks(vec![walk("a", 15), walk("empty", 0)])));
        rt.update(|s, _| s.apply(News::Waiting([("b".to_owned(), 3)].into())));
        rt.frame(0.1);
        assert!(rt.find("walk-a").is_some() && rt.find("walk-b").is_some());
        assert!(rt.find("walk-empty").is_none(), "nothing to see there");
        assert!(rt.find("photo-a-5").is_some());
        tap(&mut rt, "walk-a");
        assert_eq!(rt.state.shown.as_deref(), Some("a"));
        let photo = Photo {
            id: "p".into(),
            width: 3,
            height: 4,
            captured_local: None,
            captured_offset: None,
        };
        rt.update(|s, _| {
            s.apply(News::Walk(WalkDetail {
                walk: walk("a", 1),
                tickets: vec![Ticket {
                    id: "t".into(),
                    state: TicketState::Working,
                    revision: 1,
                    location: Some(Location { lat: 1.0, lon: 2.0 }),
                    photos: vec![photo],
                }],
            }))
        });
        rt.frame(0.2);
        assert!(rt.find("photo-p").is_some());
        tap(&mut rt, "back");
        assert!(rt.state.shown.is_none() && rt.find("walk-a").is_some());
    }

    #[test]
    fn a_notice_goes_away_when_tapped() {
        let mut rt = runtime();
        rt.update(|s, _| s.apply(News::Notice("Skipped 1 photo added before".into())));
        rt.update(|s, _| s.apply(News::Offline(Some("no route".into()))));
        rt.frame(0.1);
        assert!(rt.find("offline").is_some());
        tap(&mut rt, "notice");
        assert!(rt.find("notice").is_none());
    }
}
