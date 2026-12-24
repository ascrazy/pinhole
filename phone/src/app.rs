//! What the app knows, and how news from the worker changes it.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
};

use osm_companion_api::{Photo, Ticket, Walk, WalkDetail};
use rune::{
    App, AppHandle, AppSpec, Cx, El, Image, ImageCache, PhotoPickerOptions, Tx,
    tok::{self, Theme},
};
use rune_kit::{Kit, NavigationPage, NavigationStack, NavigationStackState};

use crate::{
    outbox::new_id,
    screens::{photo, walk, walks},
    server,
    worker::{Command, LocalPhoto, News, Status, Worker},
};

#[derive(Debug, Clone, PartialEq)]
pub enum Page {
    Walks,
    Walk(String),
    Photo { walk_id: String, ticket_id: String },
}

/// The part of the photo that the photo screen shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Look {
    /// Where the facts are.
    #[default]
    Facts,
    Whole,
    /// One fact, by its number.
    Fact(usize),
}

pub struct State {
    pub pages: NavigationStackState<Page>,
    commands: Sender<Command>,
    /// Taken by the worker when the app starts.
    start: Option<(Receiver<Command>, AppHandle<State>)>,
    images: Option<ImageCache>,
    /// By the photo's hash.
    pub thumbnails: HashMap<String, Image>,
    /// The photo on the photo screen, by its hash.
    pub large: Option<(String, Image)>,
    pub look: Look,
    pub walks: Vec<Walk>,
    pub details: HashMap<String, WalkDetail>,
    pub local: Vec<LocalPhoto>,
    /// Photos picked a moment ago that the worker is still copying, by walk.
    pub picked: HashMap<String, usize>,
    pub offline: Option<String>,
    pub notice: Option<String>,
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
            large: None,
            look: Look::default(),
            walks: Vec::new(),
            details: HashMap::new(),
            local: Vec::new(),
            picked: HashMap::new(),
            offline: None,
            notice: None,
        }
    }

    pub fn send(&self, command: Command) {
        // Fails only while the app is closing.
        let _ = self.commands.send(command);
    }

    pub fn open_walk(&mut self, walk_id: String, tx: &mut Tx) {
        // A second tap while the page slides in must not open it twice.
        if *self.pages.top() == Page::Walks {
            self.send(Command::Show(Some(walk_id.clone())));
            NavigationStack::push(&mut self.pages, Page::Walk(walk_id), tx);
        }
    }

    pub fn open_photo(&mut self, ticket_id: String, tx: &mut Tx) {
        let Page::Walk(walk_id) = self.pages.top().clone() else {
            return;
        };
        let Some(photo) = self
            .ticket(&walk_id, &ticket_id)
            .and_then(|t| t.photos.first())
        else {
            return;
        };
        let (sha256, photo_id) = (photo.sha256.clone(), photo.id.clone());
        if self
            .large
            .as_ref()
            .is_none_or(|(shown, _)| *shown != sha256)
        {
            self.large = None;
            self.send(Command::Enlarge { sha256, photo_id });
        }
        self.look = Look::default();
        NavigationStack::push(&mut self.pages, Page::Photo { walk_id, ticket_id }, tx);
    }

    pub fn back(&mut self, tx: &mut Tx) {
        if let Some(left) = NavigationStack::pop(&mut self.pages, tx) {
            self.left(&left);
        }
    }

    fn left(&mut self, page: &Page) {
        if matches!(page, Page::Walk(_)) {
            self.send(Command::Show(None));
        }
    }

    pub fn ticket(&self, walk_id: &str, ticket_id: &str) -> Option<&Ticket> {
        let tickets = &self.details.get(walk_id)?.tickets;
        tickets.iter().find(|ticket| ticket.id == ticket_id)
    }

    pub fn photos<'a>(&'a self, walk_id: &str) -> impl Iterator<Item = &'a Photo> + use<'a> {
        let tickets = self
            .details
            .get(walk_id)
            .into_iter()
            .flat_map(|detail| &detail.tickets);
        tickets.flat_map(|ticket| &ticket.photos)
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
            News::Large(sha256, bytes) => {
                if let Some(images) = &self.images {
                    self.large = Some((sha256, images.load(bytes)));
                }
            }
            News::Offline(why) => self.offline = why,
            News::Notice(text) => self.notice = Some(text),
        }
    }

    pub fn local<'a>(&'a self, walk_id: &str) -> impl Iterator<Item = &'a LocalPhoto> + use<'a> {
        let walk_id = walk_id.to_owned();
        self.local
            .iter()
            .filter(move |photo| photo.walk_id == walk_id)
    }

    /// Photos that still have to reach the server.
    pub fn left_to_upload(&self, walk_id: &str) -> usize {
        let local = self
            .local(walk_id)
            .filter(|photo| photo.status != Status::Uploaded);
        local.count() + self.picked.get(walk_id).copied().unwrap_or(0)
    }
}

/// Lets the mapper choose photos for a walk, or for a new one.
pub fn pick(tx: &mut Tx, walk_id: Option<String>) {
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
                s.open_walk(walk_id, tx);
            }
            Ok(None) => {}
            Err(error) => s.notice = Some(format!("The photo picker failed: {error}")),
        },
    );
}

/// What every screen needs to draw itself.
pub struct Ui {
    pub theme: Theme,
    pub kit: Kit,
    /// Width of the window.
    pub width: f32,
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = cx.system_dark();
    let ui = Ui {
        theme: tok::theme(dark),
        kit: Kit::neutral(dark),
        width: cx.window_size().0,
    };
    let top = cx.safe_area()[0];
    NavigationStack::new("pages", &s.pages)
        .with_cx(cx)
        .page(|page| {
            let (key, title, content) = match page {
                Page::Walks => ("walks".to_owned(), "Walks", walks::screen(s, &ui)),
                Page::Walk(id) => (format!("walk-page-{id}"), "Walk", walk::screen(s, &ui, id)),
                Page::Photo { walk_id, ticket_id } => (
                    format!("photo-page-{ticket_id}"),
                    "Photo",
                    photo::screen(s, &ui, walk_id, ticket_id),
                ),
            };
            NavigationPage::new(key, title, content.pt(top))
                .hide_bar(true)
                .background(ui.theme.bg)
        })
        .bind(|s: &mut State| &mut s.pages)
        .on_pop(|s: &mut State, page, _| s.left(page))
        .build(&ui.kit)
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
        .on_visibility(|s: &mut State, visible, _| s.send(Command::Visible(visible)))
        .run();
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use osm_companion_api::{Area, Cover, Fact, Location, Owner, ReadingState, TicketState};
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
            unread_count: 0,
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
            reading: ReadingState::Waiting,
            problem: None,
            facts: vec![],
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
        let walks = vec![walk("a", 15)];
        tell(
            &mut rt,
            News::Server {
                walks,
                details: vec![],
                local: vec![local("b", 0, Status::Waiting)],
            },
        );
        assert!(rt.find("walk-a").is_some() && rt.find("walk-b").is_some());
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

        tap(&mut rt, "walk-back");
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
            s.open_walk("w".into(), tx);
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

    fn read(mut detail: WalkDetail) -> WalkDetail {
        for (n, ticket) in detail.tickets.iter_mut().enumerate() {
            let fact = |kind: &str, text: &str, y| Fact {
                id: String::new(),
                photo_id: String::new(),
                kind: kind.into(),
                text: Some(text.into()),
                hours: None,
                quote: None,
                owner: Owner::Business,
                certain: true,
                temporary: false,
                area: Some(Area {
                    x: 0.4,
                    y,
                    w: 0.2,
                    h: 0.05,
                }),
            };
            ticket.reading = ReadingState::Done;
            ticket.facts = vec![
                fact("name", &format!("Shop {n}"), 0.2),
                fact("phone", "22 1", 0.8),
            ];
        }
        detail
    }

    #[test]
    fn a_photo_opens_over_its_walk_and_a_fact_zooms_in() {
        let mut rt = runtime();
        let server = |detail| News::Server {
            walks: vec![walk("a", 4)],
            details: vec![detail],
            local: vec![],
        };
        tell(&mut rt, server(detail("a", 4)));
        tap(&mut rt, "walk-a");
        settle(&mut rt);
        let place = rt.presented("photo-a2").unwrap().0;
        assert!(rt.find("chip-a2").is_some(), "it is being read");
        tell(&mut rt, server(read(detail("a", 4))));
        settle(&mut rt);
        assert_eq!(
            rt.presented("photo-a2").unwrap().0,
            place,
            "it stays where it was"
        );
        assert!(rt.find("chip-a2").is_none() && rt.find("caption-a2").is_some());

        tap(&mut rt, "photo-a2");
        settle(&mut rt);
        let page = Page::Photo {
            walk_id: "a".into(),
            ticket_id: "t2".into(),
        };
        assert_eq!(*rt.state.pages.top(), page);
        let height = |rt: &Runtime<State>| rt.presented("viewer-photo").unwrap().0[3];
        let both = height(&rt);
        tap(&mut rt, "fact-1");
        settle(&mut rt);
        assert_eq!(rt.state.look, Look::Fact(1));
        assert!(
            height(&rt) > both * 1.5,
            "one fact is seen closer than both"
        );
        let (viewer, frame) = (
            rt.presented("viewer").unwrap().0,
            rt.presented("viewer-frame").unwrap().0,
        );
        assert!(frame[1] >= viewer[1] && frame[1] + frame[3] <= viewer[1] + viewer[3]);
        tap(&mut rt, "fact-1");
        settle(&mut rt);
        assert_eq!((rt.state.look, height(&rt)), (Look::Facts, both));

        // Back leads to the walk first, and then home.
        tap(&mut rt, "photo-back");
        settle(&mut rt);
        assert_eq!(*rt.state.pages.top(), Page::Walk("a".into()));
        tap(&mut rt, "walk-back");
        settle(&mut rt);
        assert_eq!(*rt.state.pages.top(), Page::Walks);
    }

    #[test]
    fn a_failed_reading_can_be_tried_again() {
        let mut rt = runtime();
        let mut failed = detail("a", 1);
        failed.tickets[0].reading = ReadingState::Failed;
        failed.tickets[0].problem = Some("The AI service did not answer.".into());
        tell(
            &mut rt,
            News::Server {
                walks: vec![walk("a", 1)],
                details: vec![failed],
                local: vec![],
            },
        );
        tap(&mut rt, "walk-a");
        settle(&mut rt);
        tap(&mut rt, "photo-a0");
        settle(&mut rt);
        tap(&mut rt, "retry");
        let sent: Vec<_> = rt.state.start.as_ref().unwrap().0.try_iter().collect();
        assert!(matches!(&sent[..], [.., Command::Retry(id)] if id == "t0"));
        assert!(
            sent.iter()
                .any(|c| matches!(c, Command::Enlarge { photo_id, .. } if photo_id == "id-0"))
        );
    }
}
