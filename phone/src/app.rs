//! Screens: the list of walks, and one walk that slides over it.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
};

use osm_companion_api::{Cover, Photo, Walk, WalkDetail};
use rune::{
    App, AppHandle, AppSpec, Color, Cx, El, Image, ImageCache, PhotoPickerOptions, ScrollSpec,
    SurfaceFit, TextStyle, Tx, col, el, row, text,
    tok::{self, Theme},
};
use rune_kit::{Kit, NavigationPage, NavigationStack, NavigationStackState, Spinner};

use crate::{
    cells::{Cell, cells},
    labels::{count, walk_details, walk_name},
    outbox::new_id,
    server,
    worker::{Command, LocalPhoto, News, Status, WALKS_WITH_COVERS, Worker},
};

const HEADING: TextStyle = TextStyle::new(28.0, 700.0);
const NAME: TextStyle = TextStyle::new(17.0, 600.0);
const BODY: TextStyle = TextStyle::new(15.0, 400.0);
const SMALL: TextStyle = TextStyle::new(13.0, 500.0);
const COVERS: usize = 6;

#[derive(Debug, Clone, PartialEq)]
pub enum Page {
    Walks,
    Walk(String),
}

pub struct State {
    pages: NavigationStackState<Page>,
    commands: Sender<Command>,
    /// Taken by the worker when the app starts.
    start: Option<(Receiver<Command>, AppHandle<State>)>,
    images: Option<ImageCache>,
    /// By the photo's hash.
    thumbnails: HashMap<String, Image>,
    walks: Vec<Walk>,
    details: HashMap<String, WalkDetail>,
    local: Vec<LocalPhoto>,
    /// Photos picked a moment ago that the worker is still copying, by walk.
    picked: HashMap<String, usize>,
    offline: Option<String>,
    notice: Option<String>,
}

impl State {
    pub fn new(handle: AppHandle<State>) -> Self {
        let (commands, receiver) = channel();
        Self {
            pages: NavigationStackState::new(Page::Walks),
            commands,
            start: Some((receiver, handle)),
            images: None,
            thumbnails: HashMap::new(),
            walks: Vec::new(),
            details: HashMap::new(),
            local: Vec::new(),
            picked: HashMap::new(),
            offline: None,
            notice: None,
        }
    }

    fn send(&self, command: Command) {
        // Fails only while the app is closing.
        let _ = self.commands.send(command);
    }

    fn open(&mut self, walk_id: String, tx: &mut Tx) {
        // A second tap while the page slides in must not open it twice.
        if *self.pages.top() == Page::Walks {
            self.send(Command::Show(Some(walk_id.clone())));
            NavigationStack::push(&mut self.pages, Page::Walk(walk_id), tx);
        }
    }

    pub fn apply(&mut self, news: News) {
        match news {
            News::Server {
                walks,
                details,
                local,
            } => {
                self.walks = walks;
                for detail in details {
                    self.details.insert(detail.walk.id.clone(), detail);
                }
                self.local = local;
            }
            News::Remembered(detail) => {
                self.details.entry(detail.walk.id.clone()).or_insert(detail);
            }
            News::Local { photos, added_to } => {
                self.local = photos;
                if let Some(walk_id) = added_to {
                    self.picked.remove(&walk_id);
                }
            }
            News::Thumbnail(sha256, bytes) => {
                if let Some(images) = &self.images {
                    self.thumbnails.insert(sha256, images.load(bytes));
                }
            }
            News::Offline(why) => self.offline = why,
            News::Notice(text) => self.notice = Some(text),
        }
    }

    fn local(&self, walk_id: &str) -> impl Iterator<Item = &LocalPhoto> {
        self.local
            .iter()
            .filter(move |photo| photo.walk_id == walk_id)
    }

    /// Photos that still have to reach the server.
    fn left(&self, walk_id: &str) -> usize {
        let local = self
            .local(walk_id)
            .filter(|photo| photo.status != Status::Uploaded);
        local.count() + self.picked.get(walk_id).copied().unwrap_or(0)
    }
}

fn pick(tx: &mut Tx, walk_id: Option<String>) {
    tx.pick_photos(
        PhotoPickerOptions::new().unlimited(),
        move |s: &mut State, answer, tx| match answer {
            Ok(Some(photos)) => {
                let walk_id = walk_id.unwrap_or_else(new_id);
                s.notice = None;
                *s.picked.entry(walk_id.clone()).or_default() += photos.len();
                s.send(Command::Add {
                    walk_id: walk_id.clone(),
                    photos,
                });
                s.open(walk_id, tx);
            }
            Ok(None) => {}
            Err(error) => s.notice = Some(format!("The photo picker failed: {error}")),
        },
    );
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = cx.system_dark();
    let t = tok::theme(dark);
    let kit = Kit::neutral(dark);
    let top = cx.safe_area()[0];
    NavigationStack::new("pages", &s.pages)
        .with_cx(cx)
        .page(|page| {
            let (key, title, content) = match page {
                Page::Walks => ("walks".to_owned(), "Walks", walks_page(s, &t)),
                Page::Walk(id) => (
                    format!("walk-page-{id}"),
                    "Walk",
                    walk_page(s, &t, &kit, id),
                ),
            };
            NavigationPage::new(key, title, content.pt(top))
                .hide_bar(true)
                .background(t.bg)
        })
        .bind(|s: &mut State| &mut s.pages)
        .on_pop(|s: &mut State, _, _| s.send(Command::Show(None)))
        .build(&kit)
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
fn messages(s: &State, t: &Theme, page: &str) -> El {
    let mut list = col().w_full().px(16.0).gap(8.0);
    let card = |key: &str| {
        col()
            .key(format!("{page}-{key}"))
            .w_full()
            .padding(12.0)
            .gap(2.0)
            .radius(12.0)
            .fill(t.card)
    };
    if let Some(why) = &s.offline {
        let detail = format!("Photos wait on this phone until it's back. ({why})");
        list = list.child(
            card("offline")
                .child(text("Can't reach the server").font(SMALL).color(t.text))
                .child(
                    text(detail)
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

fn thumbnail(s: &State, t: &Theme, page: &str, cell: &Cell, radius: f32) -> El {
    let square = el()
        .key(format!("{page}-{}", cell.sha256))
        .w_full()
        .aspect_ratio(1.0)
        .radius(radius)
        .fill(t.control_track);
    match s.thumbnails.get(&cell.sha256) {
        Some(image) => square.pixels_fit(image.pixels(), SurfaceFit::Fill),
        None => square,
    }
}

/// Covers a photo until it has reached the server.
fn overlay(cell: &Cell, kit: &Kit) -> Option<El> {
    let sign = match cell.status {
        Status::Uploaded => return None,
        Status::Waiting => text("↑")
            .font(TextStyle::new(20.0, 600.0))
            .color(Color::WHITE),
        Status::Sending => Spinner::new().size(22.0).color(Color::WHITE).build(kit),
    };
    Some(
        el().key(format!("overlay-{}", cell.sha256))
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .radius(10.0)
            .fill(Color::BLACK.alpha(0.5))
            .center()
            .child(sign),
    )
}

/// The first photo's time, from the photos themselves, so a new walk has its name at once.
fn first_time(cells: &[Cell]) -> Option<&str> {
    cells.first()?.captured_local.as_deref()
}

fn walks_page(s: &State, t: &Theme) -> El {
    let mut list = col().w_full().gap(10.0).px(16.0).pb(16.0);
    let mut shown = 0;
    // Walks that only exist on this phone so far come first.
    let mut new: Vec<_> = s
        .local
        .iter()
        .map(|photo| &photo.walk_id)
        .chain(s.picked.keys())
        .collect();
    new.sort_unstable();
    new.dedup();
    new.retain(|id| !s.walks.iter().any(|walk| walk.id == **id));
    for id in new.into_iter().rev() {
        list = list.child(walk_card(s, t, id, None, true));
        shown += 1;
    }
    for walk in &s.walks {
        // A walk stays empty if all of its photos were in another walk already.
        if walk.photo_count > 0 || s.left(&walk.id) > 0 {
            list = list.child(walk_card(
                s,
                t,
                &walk.id,
                Some(walk),
                shown < WALKS_WITH_COVERS,
            ));
            shown += 1;
        }
    }
    if shown == 0 {
        list = list.child(soft(t, "Add the photos from a walk to start."));
    }
    col()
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
        .child(messages(s, t, "walks"))
        .child(
            col()
                .key("walks-list")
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

fn walk_card(s: &State, t: &Theme, id: &str, walk: Option<&Walk>, with_covers: bool) -> El {
    let no_covers: &[Cover] = &[];
    let photos = cells(walk.map_or(no_covers, |walk| &walk.covers), s.local(id));
    let captured = first_time(&photos);
    let name = walk_name(walk.and_then(|walk| walk.title.as_deref()), captured);
    let left = s.left(id);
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
    if left > 0 {
        heading = heading.child(
            el().px(9.0)
                .py(3.0)
                .radius(99.0)
                .fill(t.text)
                .child(text(format!("{left} to upload")).font(SMALL).color(t.bg)),
        );
    }
    let on_server = walk.map_or(0, |walk| walk.photo_count as usize);
    let total = on_server + s.local(id).count() + s.picked.get(id).copied().unwrap_or(0);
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
        .child(soft(t, walk_details(captured, total)));
    if with_covers {
        let mut strip = row().w_full().pt(6.0).gap(6.0).equal_columns(COVERS);
        for cell in photos.iter().take(COVERS) {
            strip = strip.child(thumbnail(s, t, "cover", cell, 8.0));
        }
        card = card.child(strip);
    }
    let id = id.to_owned();
    card.on_press(move |s: &mut State, tx: &mut Tx| s.open(id.clone(), tx))
}

fn walk_page(s: &State, t: &Theme, kit: &Kit, id: &str) -> El {
    let detail = s.details.get(id);
    let on_server: Vec<&Photo> = detail
        .iter()
        .flat_map(|detail| &detail.tickets)
        .flat_map(|ticket| &ticket.photos)
        .collect();
    let photos = cells(on_server.iter().copied(), s.local(id));
    let picked = s.picked.get(id).copied().unwrap_or(0);
    let total = photos.len() + picked;
    let captured = first_time(&photos);
    let title = detail.and_then(|detail| detail.walk.title.as_deref());

    // One line that is always there, so that nothing below it moves.
    let left = s.left(id);
    let lost = detail.map_or(0, |detail| {
        detail
            .tickets
            .iter()
            .filter(|ticket| ticket.location.is_none())
            .count()
    });
    let status = match (left, lost) {
        _ if total == 0 => String::new(),
        (0, 0) => "Every photo has its location.".to_owned(),
        (0, _) => format!("{} without a location.", count(lost, "photo")),
        _ => format!("{} of {} uploaded", total - left, count(total, "photo")),
    };
    let mut grid = row().w_full().gap(6.0).equal_columns(3);
    for cell in &photos {
        grid = grid.child(thumbnail(s, t, "photo", cell, 10.0).children(overlay(cell, kit)));
    }
    // Photos that are still being copied from the gallery.
    for n in 0..picked {
        let empty = el().key(format!("picked-{n}")).w_full().aspect_ratio(1.0);
        grid = grid.child(empty.radius(10.0).fill(t.control_track));
    }
    let list = col()
        .w_full()
        .px(16.0)
        .pb(16.0)
        .gap(12.0)
        .child(soft(t, status))
        .child(
            row()
                .w_full()
                .justify_between()
                .child(text("Not read yet").font(NAME).color(t.text))
                .child(text(total.to_string()).font(BODY).color(t.text_secondary)),
        )
        .child(grid);
    let more = id.to_owned();
    col()
        .w_full()
        .h_full()
        .gap(10.0)
        .child(
            row().w_full().px(8.0).pt(8.0).child(
                el().key("back")
                    .label("Back to walks")
                    .h(44.0)
                    .px(8.0)
                    .center()
                    .child(text("‹ Walks").font(NAME).color(t.text_secondary))
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        if NavigationStack::pop(&mut s.pages, tx).is_some() {
                            s.send(Command::Show(None));
                        }
                    }),
            ),
        )
        .child(
            col()
                .w_full()
                .px(16.0)
                .gap(2.0)
                .child(
                    text(walk_name(title, captured))
                        .font(HEADING)
                        .color(t.text)
                        .w_full()
                        .wrap(),
                )
                .child(soft(t, walk_details(captured, total))),
        )
        .child(messages(s, t, "walk"))
        .child(
            col()
                .key(format!("photos-{id}"))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(list),
        )
        .child(
            col().w_full().px(16.0).pb(16.0).child(
                button(t, "add-more", "Add more photos")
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
            let tell = Arc::new(move |news| handle.update(move |s, _| s.apply(news)));
            let worker = Worker::new(server::ADDRESS, files, cache, tell);
            std::thread::spawn(move || worker.run(&commands));
        }
    });
    // Ends the slide between pages.
    spec.poll = Some(|s: &mut State, _, tx: &mut Tx| s.pages.poll(tx.clock()));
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
    use osm_companion_api::{Location, Ticket, TicketState};
    use rune::{Env, Runtime};

    use super::*;

    const EVENING: &str = "2026-12-24T19:58:03";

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
        let cover = |n| Cover {
            id: format!("id-{n}"),
            sha256: format!("{id}{n}"),
            captured_local: Some(EVENING.into()),
        };
        Walk {
            id: id.into(),
            title: None,
            created_at: "2026-12-24T19:00:00.000Z".into(),
            first_captured_local: Some(EVENING.into()),
            photo_count: photos,
            covers: (0..photos.min(6)).map(cover).collect(),
        }
    }

    fn detail(id: &str, photos: u32) -> WalkDetail {
        let ticket = |n| Ticket {
            id: format!("t{n}"),
            state: TicketState::Working,
            revision: 1,
            location: Some(Location { lat: 1.0, lon: 2.0 }),
            photos: vec![Photo {
                id: format!("id-{n}"),
                sha256: format!("{id}{n}"),
                width: 3,
                height: 4,
                captured_local: Some(EVENING.into()),
                captured_offset: None,
            }],
        };
        WalkDetail {
            walk: walk(id, photos),
            tickets: (0..photos).map(ticket).collect(),
        }
    }

    fn local(walk_id: &str, n: u32, status: Status) -> LocalPhoto {
        LocalPhoto {
            walk_id: walk_id.into(),
            sha256: format!("{walk_id}{n}"),
            captured_local: Some(EVENING.into()),
            status,
        }
    }

    fn tell(rt: &mut Runtime<State>, news: News) {
        rt.update(|s, _| s.apply(news));
        rt.frame(1.0 / 60.0);
    }

    fn tap(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }

    fn settle(rt: &mut Runtime<State>) {
        rt.update(|s, tx| {
            s.pages.poll(tx.clock() + 10.0);
        });
        rt.settle_all();
        rt.frame(1.0 / 60.0);
    }

    fn left_edge(rt: &Runtime<State>, key: &str) -> f32 {
        rt.presented(key).unwrap_or_else(|| panic!("no {key}")).0[0]
    }

    #[test]
    fn a_walk_slides_in_from_the_right_and_back_out() {
        let mut rt = runtime();
        let walks = vec![walk("a", 15), walk("empty", 0)];
        tell(
            &mut rt,
            News::Server {
                walks,
                details: vec![],
                local: vec![local("b", 0, Status::Waiting)],
            },
        );
        assert!(rt.find("walk-a").is_some() && rt.find("walk-b").is_some());
        assert!(rt.find("walk-empty").is_none(), "nothing to see there");
        settle(&mut rt);
        tap(&mut rt, "walk-a");
        tell(&mut rt, News::Remembered(detail("a", 4)));
        let start = left_edge(&rt, "add-more");
        for _ in 0..6 {
            rt.frame(1.0 / 60.0);
        }
        let middle = left_edge(&rt, "add-more");
        settle(&mut rt);
        let end = left_edge(&rt, "add-more");
        assert!(start > middle && middle > end, "{start} → {middle} → {end}");
        assert!((end - 16.0).abs() < 0.5);
        assert_eq!(*rt.state.pages.top(), Page::Walk("a".into()));
        assert!(rt.find("photo-a3").is_some());

        tap(&mut rt, "back");
        for _ in 0..6 {
            rt.frame(1.0 / 60.0);
        }
        assert!(
            left_edge(&rt, "add-more") > 16.0,
            "it leaves the way it came"
        );
        settle(&mut rt);
        assert!(rt.find("add-more").is_none() && rt.find("walk-a").is_some());
    }

    #[test]
    fn photos_do_not_move_while_they_are_uploaded() {
        let mut rt = runtime();
        rt.update(|s, tx| {
            s.picked.insert("w".into(), 5);
            s.open("w".into(), tx);
        });
        settle(&mut rt);
        let place = |rt: &Runtime<State>, key: &str| rt.presented(key).unwrap().0;
        let empty: Vec<_> = (0..5).map(|n| place(&rt, &format!("picked-{n}"))).collect();
        let places = |rt: &Runtime<State>| -> Vec<_> {
            (0..5).map(|n| place(rt, &format!("photo-w{n}"))).collect()
        };
        let mut photos: Vec<_> = (0..5).map(|n| local("w", n, Status::Waiting)).collect();
        tell(
            &mut rt,
            News::Local {
                photos: photos.clone(),
                added_to: Some("w".into()),
            },
        );
        settle(&mut rt);
        assert_eq!(places(&rt), empty, "photos take the places held for them");
        assert!(rt.find("overlay-w4").is_some());
        for n in 0..5 {
            photos[n].status = Status::Sending;
            tell(
                &mut rt,
                News::Local {
                    photos: photos.clone(),
                    added_to: None,
                },
            );
            assert_eq!(places(&rt), empty);
            photos[n].status = Status::Uploaded;
            tell(
                &mut rt,
                News::Local {
                    photos: photos.clone(),
                    added_to: None,
                },
            );
            assert_eq!(places(&rt), empty);
        }
        let news = News::Server {
            walks: vec![walk("w", 5)],
            details: vec![detail("w", 5)],
            local: vec![],
        };
        tell(&mut rt, news);
        assert_eq!(places(&rt), empty, "nor when the server takes over");
        settle(&mut rt);
        assert!(rt.find("overlay-w4").is_none());
    }

    #[test]
    fn a_notice_goes_away_when_tapped() {
        let mut rt = runtime();
        tell(&mut rt, News::Notice("Skipped 1 photo added before".into()));
        tell(&mut rt, News::Offline(Some("no route".into())));
        settle(&mut rt);
        assert!(rt.find("walks-offline").is_some());
        tap(&mut rt, "walks-notice");
        settle(&mut rt);
        assert!(rt.find("walks-notice").is_none());
    }
}
