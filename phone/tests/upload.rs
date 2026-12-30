//! The phone's worker against the real backend.
#![allow(clippy::unwrap_used)]

use std::{
    collections::{BTreeSet, HashSet},
    io::Cursor,
    net::{SocketAddr, TcpListener},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use axum::{
    extract::Request,
    http::{Method, StatusCode},
    middleware::{Next, from_fn},
    response::{IntoResponse, Response},
};
use exif::{Field, In, Rational, Tag, Value, experimental::Writer};
use image::{ImageEncoder, codecs::png::PngEncoder};
use pinhole::{
    api::{self, Context},
    config::Config,
    store::{self, Store, users},
};
use pinhole_api::{
    COMMAND_HEADER, GENERATION, REVISION_HEADER, SignedIn, Ticket, TicketState, WalkDetail,
};
use pinhole_phone::{
    background::Transfer,
    chatgpt::ChatGpt,
    decisions::{Decided, Decisions},
    edits::{Answer, Wish},
    outbox::{Outbox, new_id},
    server::{Act, Server},
    session::{self, Trouble},
    worker::{Command, Home, LeftOut, News, Status, Worker},
};
use rune::{FileHandle, credentials::Credentials};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

/// A plain picture with this latitude, as parts of 1, and none if that is None.
fn picture(shade: u8, lat: Option<[(u32, u32); 3]>) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = PngEncoder::new(&mut bytes);
    if let Some(lat) = lat {
        let field = |tag, value| Field {
            tag,
            ifd_num: In::PRIMARY,
            value,
        };
        let degrees = lat.map(|(num, denom)| Rational { num, denom }).to_vec();
        let letter = |letter: &[u8]| Value::Ascii(vec![letter.to_vec()]);
        let fields = [
            field(Tag::GPSLatitudeRef, letter(b"N")),
            field(Tag::GPSLatitude, Value::Rational(degrees.clone())),
            field(Tag::GPSLongitudeRef, letter(b"E")),
            field(Tag::GPSLongitude, Value::Rational(degrees)),
        ];
        let mut writer = Writer::new();
        for field in &fields {
            writer.push_field(field);
        }
        let mut exif = Cursor::new(Vec::new());
        writer.write(&mut exif, false).unwrap();
        encoder.set_exif_metadata(exif.into_inner()).unwrap();
    }
    image::RgbImage::from_pixel(8, 6, image::Rgb([shade, 0, 0]))
        .write_with_encoder(encoder)
        .unwrap();
    bytes
}

fn png(shade: u8) -> Vec<u8> {
    picture(shade, Some([(52, 1), (30, 1), (0, 1)]))
}

/// As Android passes on a photo whose location it hides.
fn blank(shade: u8) -> Vec<u8> {
    picture(shade, Some([(0, 0); 3]))
}

fn photos(shades: impl IntoIterator<Item = u8>) -> Vec<FileHandle> {
    let photo = |shade| FileHandle::from_bytes("photo.png", png(shade));
    shades.into_iter().map(photo).collect()
}

/// Serves until the runtime is dropped.
fn serve(listener: TcpListener, folder: &Path) -> tokio::runtime::Runtime {
    serve_all_over(listener, folder, Arc::default())
}

fn serve_all_over(
    listener: TcpListener,
    folder: &Path,
    network: Arc<Network>,
) -> tokio::runtime::Runtime {
    let server = serve_over(listener, folder, &Config::default(), network);
    // Everyone in these tests has the same session.
    server.block_on(async {
        let mut db = store::connect(folder).await.unwrap();
        let count = "SELECT count(*) FROM sessions";
        let known: i64 = sqlx::query_scalar(count).fetch_one(&mut db).await.unwrap();
        if known == 0 {
            let token = pinhole::accounts::dev_session(
                &mut db,
                &pinhole::vault::Vault::open(folder).unwrap(),
                None,
            )
            .await
            .unwrap();
            std::fs::write(folder.join("session"), token).unwrap();
        }
    });
    server
}

fn serve_with(listener: TcpListener, folder: &Path, config: &Config) -> tokio::runtime::Runtime {
    serve_over(listener, folder, config, Arc::default())
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Line {
    #[default]
    Good,
    /// Nothing reaches the server.
    Down,
    /// Requests do, but the answers to decisions get lost on the way back.
    LosesAnswers,
    /// The server is an older one, which knows no IDs of decisions.
    OldServer,
}

/// What is between the phone and the server.
#[derive(Default)]
struct Network {
    line: Mutex<Line>,
    /// How many decisions have reached the server.
    decisions: AtomicUsize,
    /// Everything that was asked for, except lists and decisions.
    asked: Mutex<Vec<String>>,
    /// After this many large photos, the line goes down.
    last_large: Mutex<Option<usize>>,
    /// How long a large photo takes.
    slowness: Mutex<Duration>,
}

impl Network {
    fn is(&self, line: Line) {
        *self.line.lock().unwrap() = line;
    }

    /// How often each large photo was asked for.
    fn large(&self) -> Vec<usize> {
        let mut times = std::collections::BTreeMap::new();
        for path in self.asked.lock().unwrap().iter() {
            if path.ends_with("/large") {
                *times.entry(path.clone()).or_default() += 1;
            }
        }
        times.into_values().collect()
    }

    async fn pass(&self, mut request: Request, next: Next) -> Response {
        let path = request.uri().path().to_owned();
        let is_large = path.ends_with("/large");
        if is_large {
            let slowness = *self.slowness.lock().unwrap();
            tokio::time::sleep(slowness).await;
            let mut last = self.last_large.lock().unwrap();
            if *last == Some(0) {
                *last = None;
                self.is(Line::Down);
            }
            *last = last.map(|left| left - 1);
        }
        let line = *self.line.lock().unwrap();
        let is_decision =
            request.uri().path().contains("/tickets/") && request.method() != Method::GET;
        if line == Line::Down {
            return StatusCode::BAD_GATEWAY.into_response();
        }
        if request.method() == Method::GET && !path.ends_with("/walks") {
            self.asked.lock().unwrap().push(path);
        }
        if line == Line::OldServer {
            request.headers_mut().remove(COMMAND_HEADER);
        }
        let mut answer = next.run(request).await;
        if line == Line::OldServer {
            answer.headers_mut().remove(REVISION_HEADER);
        }
        if is_decision {
            self.decisions.fetch_add(1, Ordering::SeqCst);
            if line == Line::LosesAnswers {
                return StatusCode::BAD_GATEWAY.into_response();
            }
        }
        answer
    }
}

fn serve_over(
    listener: TcpListener,
    folder: &Path,
    config: &Config,
    network: Arc<Network>,
) -> tokio::runtime::Runtime {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = runtime.block_on(Store::open(folder)).unwrap();
    let router = api::router(Arc::new(Context::new(Arc::new(store), config).unwrap()));
    let router = router.layer(from_fn(move |request, next| {
        let network = Arc::clone(&network);
        async move { network.pass(request, next).await }
    }));
    listener.set_nonblocking(true).unwrap();
    runtime.spawn(async move {
        let listener = tokio::net::TcpListener::from_std(listener).unwrap();
        let service = router.into_make_service_with_connect_info::<SocketAddr>();
        axum::serve(listener, service).await.unwrap();
    });
    runtime
}

struct Phone {
    commands: Sender<Command>,
    news: Receiver<News>,
    worker: JoinHandle<()>,
    transfer: Arc<Transfer>,
}

impl Phone {
    /// Signed in, if the server was started before.
    fn start(address: SocketAddr, storage: &Path) -> Self {
        let credentials = Credentials::memory();
        let token = storage.parent().unwrap().join("server/session");
        let session = SignedIn {
            token: std::fs::read_to_string(token).unwrap_or_default(),
            osm_id: 1,
            name: "Developer".into(),
        };
        session::save(&credentials, &session).unwrap();
        Self::start_with(address, storage, credentials)
    }

    fn start_with(address: SocketAddr, storage: &Path, credentials: Credentials) -> Self {
        let (commands, receiver) = channel();
        let (tell, news) = channel();
        let tell = Arc::new(move |item| drop(tell.send(item)));
        let transfer = Arc::<Transfer>::default();
        let home = Home {
            chatgpt: Arc::new(ChatGpt::new(
                Some("http://127.0.0.1:1"),
                credentials.clone(),
            )),
            transfer: Arc::clone(&transfer),
            address: format!("http://{address}"),
            files: storage.join("files"),
            cache: storage.join("cache"),
            credentials,
            tell,
        };
        let worker = std::thread::spawn(move || Worker::run(home, &receiver));
        Self {
            commands,
            news,
            worker,
            transfer,
        }
    }

    /// Everything that is only in memory is gone.
    fn stop(self) {
        drop(self.commands);
        self.worker.join().unwrap();
    }

    /// Collects news until one fits.
    fn until(&self, what: &str, fits: impl Fn(&News) -> bool) -> Vec<News> {
        let (mut seen, end) = (Vec::new(), Instant::now() + Duration::from_secs(20));
        loop {
            match self
                .news
                .recv_timeout(end.saturating_duration_since(Instant::now()))
            {
                Ok(news) => {
                    seen.push(news);
                    if fits(&seen[seen.len() - 1]) {
                        return seen;
                    }
                }
                Err(_) => panic!("no {what} in {seen:#?}"),
            }
        }
    }
}

fn is_in(news: &News, who: &str) -> bool {
    matches!(news, News::SignedIn { name, .. } if name == who)
}

/// The server has all photos of a walk, and the phone knows it.
fn walk_with(n: usize) -> impl Fn(&News) -> bool {
    move |news| matches!(news, News::Server { details, local, .. } if local.is_empty() && details.iter().any(|d| d.tickets.len() == n))
}

/// Asks for the walk on the screen again.
fn phone_with_walk(phone: &Phone) -> WalkDetail {
    phone.commands.send(Command::Visible(true)).unwrap();
    let mut news = phone.until("walk", walk_with(3));
    match news.pop() {
        Some(News::Server { mut details, .. }) => details.remove(0),
        _ => unreachable!(),
    }
}

/// How many different photos the phone and the server have together, whenever that changes.
fn known(news: &[News]) -> Vec<usize> {
    let (mut on_server, mut counts) = (HashSet::new(), Vec::new());
    for news in news {
        let local = match news {
            News::Local { photos, .. } => photos,
            News::Server { details, local, .. } => {
                let photos = details
                    .iter()
                    .flat_map(|d| &d.tickets)
                    .flat_map(|t| &t.photos);
                on_server = photos.map(|photo| photo.sha256.clone()).collect();
                local
            }
            _ => continue,
        };
        let mut all = on_server.clone();
        all.extend(local.iter().map(|photo| photo.sha256.clone()));
        counts.push(all.len());
    }
    counts
}

#[test]
fn picked_photos_reach_the_server_and_keep_their_place() {
    let folder = TempDir::new().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let _server = serve(listener, &folder.path().join("server"));
    let phone = Phone::start(address, &folder.path().join("phone"));
    let walk_id = new_id();
    phone
        .commands
        .send(Command::Add {
            walk_id: walk_id.clone(),
            photos: photos(0..3),
        })
        .unwrap();
    phone
        .commands
        .send(Command::Show(Some(walk_id.clone())))
        .unwrap();
    let news = phone.until("full walk", walk_with(3));
    let added = news
        .iter()
        .position(|n| matches!(n, News::Local { added_to: Some(id), .. } if *id == walk_id))
        .unwrap();
    // Without an AI, nothing is left to do, so Android can stop the app now.
    let mut left = phone.transfer.now().packed();
    while left != 0 {
        left = phone.transfer.next(left);
    }
    // The originals stay for as long as nobody has read them, and nothing waits any more.
    let files = folder.path().join("phone/files/user-1");
    assert_eq!(names(&files.join("photos"), "original-").len(), 3);
    assert!(
        Outbox::new(files.join("outbox"))
            .waiting()
            .unwrap()
            .is_empty()
    );
    // Once all are in the list, none of the three is ever missing.
    let counts = known(&news[added..]);
    assert!(counts.iter().all(|n| *n == 3), "{counts:?}");
    // Nobody has to wait for the last one to see the first.
    let part = |n: &News| matches!(n, News::Server { details, local, .. } if !local.is_empty() && details.iter().any(|d| !d.tickets.is_empty()));
    assert!(news.iter().any(part));
    assert!(
        news.iter()
            .all(|n| !matches!(n, News::Offline(Some(_)) | News::Notice(_)))
    );

    // Picking one of them again is harmless, and a broken photo does not block the others.
    let mut again = photos([1]);
    let mut broken = png(7);
    broken.truncate(broken.len() - 30);
    again.push(FileHandle::from_bytes("broken.png", broken));
    // Only its first part looks like a photo.
    again.push(FileHandle::from_bytes("cut.png", png(8)[..90].to_vec()));
    again.extend(photos([9]));
    phone
        .commands
        .send(Command::Add {
            walk_id,
            photos: again,
        })
        .unwrap();
    let news = phone.until("fourth photo", walk_with(4));
    let mut notices: Vec<_> = news
        .iter()
        .filter_map(|n| {
            if let News::Notice(text) = n {
                Some(text.as_str())
            } else {
                None
            }
        })
        .collect();
    notices.sort_unstable();
    assert_eq!(notices.len(), 2, "{notices:?}");
    assert!(notices[0].contains("not accepted: the photo is damaged"));
    assert!(notices[1].contains("1 photo added before"));

    // A removed one is gone, and so is its picture. Asking twice, as after a lost answer, is harmless.
    let Some(News::Server { details, .. }) = news.last() else {
        panic!("{news:?}")
    };
    let ticket = details[0].tickets[0].clone();
    for _ in 0..2 {
        let decided = Decided {
            id: new_id(),
            osm_id: 1,
            order: 1,
            walk_id: details[0].walk.id.clone(),
            ticket_id: ticket.id.clone(),
            revision: ticket.revision,
            after: None,
            act: Act::Remove,
        };
        phone.commands.send(Command::Act(decided)).unwrap();
        phone.until(
            "removal",
            |n| matches!(n, News::Removed(id) if *id == ticket.id),
        );
    }
    phone.until("three photos", walk_with(3));
    let sha256 = &ticket.photos[0].sha256;
    let left = names(&folder.path().join("phone/files/user-1/photos"), "");
    assert!(left.len() >= 3 && !left.iter().any(|name| name.contains(sha256.as_str())));
}

/// The files in a folder whose names start like this.
fn names(folder: &Path, start: &str) -> Vec<String> {
    let files = std::fs::read_dir(folder).into_iter().flatten();
    let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
    names.filter(|name| name.starts_with(start)).collect()
}

fn left_out(news: &[News]) -> Vec<LeftOut> {
    let all = news.iter().filter_map(|news| match news {
        News::LeftOut(left_out) => Some(*left_out),
        _ => None,
    });
    all.collect()
}

#[test]
fn photos_without_a_location_stay_on_the_phone_and_stop_no_others() {
    let folder = TempDir::new().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let network = Arc::new(Network::default());
    let server = folder.path().join("server");
    let _server = serve_all_over(listener, &server, Arc::clone(&network));
    let storage = folder.path().join("phone");
    // An older version of the app had this one to upload.
    let walk_id = new_id();
    let outbox = Outbox::new(storage.join("files/user-1/outbox"));
    outbox.add(&walk_id, &picture(1, None)).unwrap();
    let phone = Phone::start(address, &storage);
    let news = phone.until("an old one", |news| matches!(news, News::LeftOut(_)));
    assert_eq!(
        left_out(&news),
        [LeftOut {
            photos: 1,
            blank: 0
        }]
    );
    phone.until(
        "nothing local",
        |news| matches!(news, News::Local { photos, .. } if photos.is_empty()),
    );

    let mut some = photos(2..4);
    some.insert(1, FileHandle::from_bytes("blank.png", blank(4)));
    some.push(FileHandle::from_bytes("plain.png", picture(5, None)));
    let add = |photos| Command::Add {
        walk_id: walk_id.clone(),
        photos,
    };
    phone.commands.send(add(some)).unwrap();
    phone
        .commands
        .send(Command::Show(Some(walk_id.clone())))
        .unwrap();
    let news = phone.until("the other two", walk_with(2));
    assert_eq!(
        left_out(&news),
        [LeftOut {
            photos: 2,
            blank: 1
        }]
    );
    assert!(!news.iter().any(|news| matches!(news, News::Notice(_))));

    // The app does not wait for photos of which none is left.
    let none = vec![FileHandle::from_bytes("blank.png", blank(6))];
    phone.commands.send(add(none)).unwrap();
    phone.until(
        "an empty answer",
        |news| matches!(news, News::Local { added_to: Some(_), photos } if photos.is_empty()),
    );
    phone.stop();
    assert!(outbox.waiting().unwrap().is_empty());
}

#[test]
fn pictures_are_only_on_the_phone_that_added_them() {
    let folder = TempDir::new().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let network = Arc::<Network>::default();
    let server = folder.path().join("server");
    let _server = serve_all_over(listener, &server, Arc::clone(&network));
    let walk_id = new_id();
    let phone = Phone::start(address, &folder.path().join("phone"));
    let add = |walk_id: &str| Command::Add {
        walk_id: walk_id.into(),
        photos: photos(0..3),
    };
    let small = |phone: &Phone| {
        let mut hashes = BTreeSet::new();
        while hashes.len() < 3 {
            let mut news = phone.until("thumbnail", |n| matches!(n, News::Thumbnail(..)));
            if let Some(News::Thumbnail(hash, bytes)) = news.pop() {
                assert!(image::load_from_memory(&bytes).is_ok());
                hashes.insert(hash);
            }
        }
        hashes
    };
    phone.commands.send(add(&walk_id)).unwrap();
    let made = small(&phone);
    let show = |phone: &Phone| {
        let show = Command::Show(Some(walk_id.clone()));
        phone.commands.send(show).unwrap();
    };
    show(&phone);
    phone.until("full walk", walk_with(3));
    let photo = phone_with_walk(&phone).tickets[0].photos[0].clone();
    assert!(!photo.on_server);
    let enlarge = || Command::Enlarge {
        sha256: photo.sha256.clone(),
        photo_id: None,
    };
    // Made once, and then there, also after Android has emptied the cache.
    for _ in 0..2 {
        phone.commands.send(enlarge()).unwrap();
        let mut news = phone.until("large photo", |n| matches!(n, News::Large(..)));
        let Some(News::Large(hash, path, bytes)) = news.pop() else {
            unreachable!()
        };
        assert_eq!(hash, photo.sha256);
        assert!(image::load_from_memory(&bytes).is_ok());
        assert_eq!(std::fs::read(path).unwrap(), bytes);
        std::fs::remove_dir_all(folder.path().join("phone/cache/user-1")).unwrap();
    }

    // Another phone shows the same photos without their pictures, and asks nobody for them.
    let other = Phone::start(address, &folder.path().join("other"));
    show(&other);
    let photos = phone_with_walk(&other).tickets;
    let photos = photos.iter().flat_map(|ticket| &ticket.photos);
    let photos = photos.map(|photo| (photo.sha256.clone(), None)).collect();
    let wish = Command::Thumbnails { osm_id: 1, photos };
    other.commands.send(wish).unwrap();
    other.commands.send(enlarge()).unwrap();
    std::thread::sleep(Duration::from_millis(700));
    let is_picture = |news: News| match news {
        News::Thumbnail(..) | News::Large(..) => true,
        News::Here(here) => !here.any.is_empty(),
        _ => false,
    };
    assert!(!other.news.try_iter().any(is_picture));
    let asked = network.asked.lock().unwrap().clone();
    assert!(
        !asked.iter().any(|path| path.contains("/photos/")),
        "{asked:?}"
    );

    // Adding them there, too, makes no new tickets, but then it has the pictures.
    other.commands.send(add(&new_id())).unwrap();
    assert_eq!(small(&other), made);
    let news = other.until("skipped", |news| matches!(news, News::Notice(_)));
    let Some(News::Notice(words)) = news.last() else {
        unreachable!()
    };
    assert!(words.contains("3 photos added before"));
    other.until("the same walk", walk_with(3));
    let photos = folder.path().join("other/files/user-1/photos");
    assert_eq!(names(&photos, "original-").len(), 3);

    // Removing one on one phone removes its picture from the other as well.
    let ticket = phone_with_walk(&phone).tickets[0].clone();
    let decided = Decided {
        id: new_id(),
        osm_id: 1,
        order: 1,
        walk_id: walk_id.clone(),
        ticket_id: ticket.id.clone(),
        revision: ticket.revision,
        after: None,
        act: Act::Remove,
    };
    phone.commands.send(Command::Act(decided)).unwrap();
    phone.until("removal", |news| matches!(news, News::Removed(_)));
    other.commands.send(Command::Visible(true)).unwrap();
    other.until(
        "two photos",
        |news| matches!(news, News::Here(here) if here.any.len() == 2),
    );
    let left = names(&photos, "");
    assert!(!left.iter().any(|name| name.contains(&photo.sha256)));
    // Nothing has failed, so there is nothing to try again.
    other.commands.send(Command::Retry("nope".into())).unwrap();
    other.until("notice", |n| matches!(n, News::Notice(_)));
}

/// What an app from before pictures stayed on the phone leaves behind: a photo that it had uploaded, whose
/// original waits in the cache until it is read, and one that it was still going to upload.
#[test]
fn an_update_loses_no_photos_of_the_old_app() {
    let folder = TempDir::new().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let _server = serve(listener, &folder.path().join("server"));
    let storage = folder.path().join("phone");
    let walk_id = new_id();
    let outbox = Outbox::new(storage.join("files/user-1/outbox"));
    outbox.add(&walk_id, &png(1)).unwrap();
    let uploaded = pinhole_ai::photo::hash(&png(2));
    let cache = storage.join("cache/user-1");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join(format!("unread-{uploaded}.photo")), png(2)).unwrap();
    let old = Server::new(
        &format!("http://{address}"),
        Some(&std::fs::read_to_string(folder.path().join("server/session")).unwrap()),
    );
    old.create_walk(&walk_id).unwrap();
    let at = pinhole_api::Taken::of_photo(&png(2)).location().unwrap();
    let described = pinhole_ai::photo::describe(&png(2), at).unwrap();
    old.add_photo(&walk_id, &described).unwrap();

    let phone = Phone::start(address, &storage);
    phone.commands.send(Command::Show(Some(walk_id))).unwrap();
    phone.until("both", walk_with(2));
    assert!(outbox.waiting().unwrap().is_empty());
    let photos = storage.join("files/user-1/photos");
    let file = |shade| {
        let hash = pinhole_ai::photo::hash(&png(shade));
        std::fs::read(photos.join(format!("original-{hash}"))).unwrap()
    };
    assert_eq!((file(1), file(2)), (png(1), png(2)));
}

/// Many at once, while the app is stopped again and again.
#[test]
fn a_hundred_photos_arrive_although_the_app_is_stopped() {
    let folder = TempDir::new().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let _server = serve(listener, &folder.path().join("server"));
    let storage = folder.path().join("phone");
    let walk_id = new_id();
    let phone = Phone::start(address, &storage);
    phone
        .commands
        .send(Command::Add {
            walk_id: walk_id.clone(),
            photos: photos(0..100),
        })
        .unwrap();
    phone.until("the list", |news| {
        matches!(
            news,
            News::Local {
                added_to: Some(_),
                ..
            }
        )
    });
    phone.stop();
    let outbox = Outbox::new(storage.join("files/user-1/outbox"));
    let photos = storage.join("files/user-1/photos");
    for pause in [700, 1500, 2500] {
        let phone = Phone::start(address, &storage);
        std::thread::sleep(Duration::from_millis(pause));
        phone.stop();
        // Each is always in one of the two places.
        let left = outbox.waiting().unwrap().len();
        assert_eq!(left + names(&photos, "original-").len(), 100);
    }
    let phone = Phone::start(address, &storage);
    phone.commands.send(Command::Show(Some(walk_id))).unwrap();
    phone.until("all of them", walk_with(100));
    assert_eq!(names(&photos, "original-").len(), 100);
}

#[test]
fn photos_picked_offline_are_added_after_the_app_was_closed() {
    let folder = TempDir::new().unwrap();
    let storage = folder.path().join("phone");
    // Reserve an address that nothing listens on yet.
    let address = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let walk_id = new_id();
    let phone = Phone::start(address, &storage);
    phone
        .commands
        .send(Command::Add {
            walk_id: walk_id.clone(),
            photos: photos(0..2),
        })
        .unwrap();
    phone.until("offline", |news| matches!(news, News::Offline(Some(_))));
    drop(phone);

    let _server = serve(
        TcpListener::bind(address).unwrap(),
        &folder.path().join("server"),
    );
    let phone = Phone::start(address, &storage);
    phone.commands.send(Command::Show(Some(walk_id))).unwrap();
    let news = phone.until("walk", walk_with(2));
    assert_eq!(known(&news)[0], 2, "they are shown at once");
    drop(phone);

    // The next start shows the last known walks at once.
    let phone = Phone::start(address, &storage);
    let news = phone.until("walks", |news| matches!(news, News::Server { .. }));
    assert!(
        matches!(&news[news.len() - 1], News::Server { walks, .. } if walks[0].photo_count == 2)
    );
    drop(phone);

    // Without a connection, it still has the walk and the small photos.
    let nowhere = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let phone = Phone::start(nowhere, &storage);
    let news = phone.until("walk", walk_with(2));
    let Some(News::Server { details, .. }) = news.last() else {
        unreachable!()
    };
    let photo = &details[0].tickets[0].photos[0];
    let photos = vec![(photo.sha256.clone(), Some(photo.id.clone()))];
    let wish = Command::Thumbnails { osm_id: 1, photos };
    phone.commands.send(wish).unwrap();
    phone.until("thumbnail", |news| matches!(news, News::Thumbnail(..)));
}

/// A site on which "Anna" is logged in and allows everything.
fn fake_osm() -> (String, tokio::runtime::Runtime) {
    use axum::{Json, Router, routing};
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let site = format!("http://{}", listener.local_addr().unwrap());
    let json = |text: &'static str| Json(serde_json::from_str::<serde_json::Value>(text).unwrap());
    let token = move || async move { json(r#"{"access_token":"t0ken"}"#) };
    let anna = move || async move { json(r#"{"user":{"id":42,"display_name":"Anna"}}"#) };
    let routes = Router::new()
        .route("/oauth2/token", routing::post(token))
        .route("/oauth2/revoke", routing::post(|| async {}))
        .route("/api/0.6/user/details.json", routing::get(anna));
    runtime.spawn(async move { axum::serve(listener, routes).await.unwrap() });
    (site, runtime)
}

/// Does what the browser does, up to the address that opens the app.
fn browse(news: &[News], address: SocketAddr) -> String {
    let Some(News::Browse(page)) = news.last() else {
        panic!("{news:?}")
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .build()
        .into();
    let reply = agent.get(page).call().unwrap();
    let next = reply.headers()["location"].to_str().unwrap().to_owned();
    let state = next
        .split_once("state=")
        .unwrap()
        .1
        .split('&')
        .next()
        .unwrap();
    let callback = format!("http://{address}/auth/callback?code=x&state={state}");
    let mut reply = agent.get(callback).call().unwrap();
    let page = reply.body_mut().read_to_string().unwrap();
    let link = page.split_once("<a href=\"").unwrap().1;
    link.split_once('"').unwrap().0.replace("&amp;", "&")
}

#[test]
fn a_mapper_signs_in_and_out_and_leaves_nothing_to_others() {
    let folder = TempDir::new().unwrap();
    let storage = folder.path().join("phone");
    // A photo from before there were accounts waits on the phone.
    let old = pinhole_phone::outbox::Outbox::new(storage.join("files/outbox"));
    let walk_id = new_id();
    old.add(&walk_id, &png(1)).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (site, _osm) = fake_osm();
    let config = Config {
        osm_url: Some(site),
        osm_client_id: Some("client".into()),
        public_url: Some(format!("http://{address}")),
        ..Config::default()
    };
    let server = serve_with(listener, &folder.path().join("server"), &config);
    let credentials = Credentials::memory();
    let phone = Phone::start_with(address, &storage, credentials.clone());
    let out = |news: &News| matches!(news, News::SignedOut(_));
    phone.until("nobody", out);
    // A link that nobody asked for does nothing.
    let link = "me.ascrazy.pinhole://signed-in?code=x".to_owned();
    phone.commands.send(Command::Return(link)).unwrap();
    assert_eq!(
        phone.until("nobody", out).last(),
        Some(&News::SignedOut(None))
    );

    let sign_in = |phone: &Phone| {
        phone.commands.send(Command::SignIn).unwrap();
        let news = phone.until("page", |news| matches!(news, News::Browse(_)));
        let link = browse(&news, address);
        phone.commands.send(Command::Return(link)).unwrap();
    };
    sign_in(&phone);
    let tom = News::SignedOut(Some(Trouble::NotInvited("Anna".into())));
    assert_eq!(phone.until("refusal", out).last(), Some(&tom));
    server.block_on(async {
        let mut db = store::connect(&folder.path().join("server")).await.unwrap();
        users::invite(&mut db, "Anna", 1).await.unwrap();
    });
    sign_in(&phone);
    phone.until("Anna", |news| is_in(news, "Anna"));
    phone.commands.send(Command::Show(Some(walk_id))).unwrap();
    let news = phone.until("the old photo", walk_with(1));
    let Some(News::Server { account, .. }) = news.last() else {
        unreachable!()
    };
    assert!(account.as_ref().unwrap().can_send);
    drop(phone);

    // After a restart, she is still signed in.
    let phone = Phone::start_with(address, &storage, credentials.clone());
    phone.until("Anna", |news| is_in(news, "Anna"));
    phone.commands.send(Command::SignOut).unwrap();
    phone.until("nobody", out);
    assert!(session::load(&credentials).unwrap().is_none());
    // Her photo is nowhere else, so it stays for her.
    let hers = names(&storage.join("files/user-42/photos"), "original-");
    assert_eq!(hers.len(), 1);
    // Nothing of hers is shown any more.
    phone.commands.send(Command::Visible(true)).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(phone.news.try_iter().collect::<Vec<_>>(), []);

    // Deleting the account takes everything along, here and there.
    sign_in(&phone);
    phone.until(
        "walks",
        |news| matches!(news, News::Server { account: Some(_), walks, .. } if walks.len() == 1),
    );
    phone.commands.send(Command::DeleteAccount).unwrap();
    phone.until("nobody", out);
    assert!(!storage.join("cache/user-42").exists());
    assert!(names(&storage.join("files/user-42/photos"), "").is_empty());
    sign_in(&phone);
    phone.until(
        "no walks",
        |news| matches!(news, News::Server { account: Some(_), walks, .. } if walks.is_empty()),
    );
}

#[test]
fn a_session_that_ended_leads_back_to_the_start() {
    let folder = TempDir::new().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = serve(listener, &folder.path().join("server"));
    let phone = Phone::start(address, &folder.path().join("phone"));
    let here = |news: &News| {
        matches!(
            news,
            News::Server {
                account: Some(_),
                ..
            }
        )
    };
    phone.until("answer", here);
    server.block_on(async {
        let mut db = store::connect(&folder.path().join("server")).await.unwrap();
        assert!(users::uninvite(&mut db, "Developer").await.unwrap());
    });
    phone.commands.send(Command::Visible(true)).unwrap();
    phone.until("nobody", |news| *news == News::SignedOut(None));
}

#[test]
fn photos_wait_while_the_server_has_moved() {
    let folder = TempDir::new().unwrap();
    let storage = folder.path().join("phone");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let old = listener.local_addr().unwrap();
    let config = Config {
        moved: true,
        ..Config::default()
    };
    let _old = serve_with(listener, &folder.path().join("old"), &config);
    let phone = Phone::start(old, &storage);
    let walk_id = new_id();
    phone
        .commands
        .send(Command::Add {
            walk_id: walk_id.clone(),
            photos: photos(0..2),
        })
        .unwrap();
    phone.until("offline", |news| matches!(news, News::Offline(Some(_))));
    drop(phone);

    // The updated app knows the new address.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let new = listener.local_addr().unwrap();
    let _new = serve(listener, &folder.path().join("server"));
    let phone = Phone::start(new, &storage);
    phone.commands.send(Command::Show(Some(walk_id))).unwrap();
    phone.until("both photos", walk_with(2));
}

#[test]
fn photos_wait_for_the_update_when_the_app_is_too_old() {
    use axum::{Router, http::HeaderMap};
    let folder = TempDir::new().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let address = listener.local_addr().unwrap();
    let routes = Router::new().fallback(async |headers: HeaderMap| {
        assert_eq!(headers["x-app-generation"], GENERATION.to_string());
        StatusCode::UPGRADE_REQUIRED
    });
    runtime.spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let storage = folder.path().join("phone");
    let phone = Phone::start(address, &storage);
    phone.until("the update", |news| *news == News::TooOld);
    let walk_id = new_id();
    let add = Command::Add {
        walk_id,
        photos: photos(0..2),
    };
    phone.commands.send(add).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let news: Vec<_> = phone.news.try_iter().collect();
    let sent = |news: &News| {
        matches!(news, News::Local { photos, .. }
            if photos.iter().any(|photo| photo.status != Status::Waiting))
    };
    assert!(!news.iter().any(sent), "{news:?}");
    let waiting = pinhole_phone::outbox::Outbox::new(storage.join("files/user-1/outbox"));
    assert_eq!(waiting.waiting().unwrap().len(), 2);
}

/// Has one edit of the made-up mapper, until it is down.
fn fake_history(is_down: Arc<AtomicBool>) -> (String, tokio::runtime::Runtime) {
    use axum::{Json, Router, routing};
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let site = format!("http://{}", listener.local_addr().unwrap());
    let one = serde_json::json!({
        "id": 5, "uid": 1, "created_at": "2026-12-24T18:58:03Z", "open": false, "changes_count": 1,
        "tags": { "comment": "Add Tea", "created_by": "Pinhole 0.1.60" },
    });
    let all = serde_json::json!({ "changesets": [one] });
    let list = move || async move {
        if is_down.load(Ordering::Relaxed) {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        Ok(Json(all))
    };
    let routes = Router::new().route("/api/0.6/changesets.json", routing::get(list));
    runtime.spawn(async move { axum::serve(listener, routes).await.unwrap() });
    (site, runtime)
}

#[test]
fn edits_are_remembered_and_trouble_with_them_stops_nothing_else() {
    let folder = TempDir::new().unwrap();
    let is_down = Arc::new(AtomicBool::new(false));
    let (site, _fake) = fake_history(Arc::clone(&is_down));
    let server = folder.path().join("server");
    let start = |config: &Config| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        (address, serve_with(listener, &server, config))
    };
    // Makes the session.
    drop(serve(TcpListener::bind("127.0.0.1:0").unwrap(), &server));
    let (address, _server) = start(&Config {
        osm_url: Some(site),
        ..Config::default()
    });
    let storage = folder.path().join("phone");
    let ask = |phone: &Phone| {
        let wishes = Command::Edits(vec![Wish::Newest]);
        phone.commands.send(wishes).unwrap();
        let news = phone.until("edits", |news| matches!(news, News::Edits(..)));
        let is_remembered = |news: &News| matches!(news, News::RememberedEdits(_));
        (news.iter().any(is_remembered), news)
    };

    let phone = Phone::start(address, &storage);
    let (was_remembered, news) = ask(&phone);
    let Some(News::Edits(Wish::Newest, Answer::Edits(Ok(page)))) = news.last() else {
        panic!("{news:?}")
    };
    assert!(!was_remembered && page.edits[0].by_pinhole && page.next.is_none());

    // After a restart, the list is there at once.
    is_down.store(true, Ordering::Relaxed);
    let phone = Phone::start(address, &storage);
    let (was_remembered, news) = ask(&phone);
    let failed = Some(&News::Edits(
        Wish::Newest,
        Answer::Edits(Err("OpenStreetMap did not answer.".into())),
    ));
    assert!(was_remembered && news.last() == failed, "{news:?}");
    phone.commands.send(Command::Visible(true)).unwrap();
    let news = phone.until(
        "walks",
        |news| matches!(news, News::Server { account, .. } if account.is_some()),
    );
    let is_offline = |news: &News| matches!(news, News::Offline(Some(_)));
    assert!(!news.iter().any(is_offline), "our server works");
}

#[test]
fn a_session_for_development_needs_no_browser() {
    let folder = TempDir::new().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let _server = serve(listener, &folder.path().join("server"));
    let token = std::fs::read_to_string(folder.path().join("server/session")).unwrap();
    let storage = folder.path().join("phone");
    let phone = Phone::start_with(address, &storage, Credentials::memory());
    let open = |session: &str| {
        let link = format!("me.ascrazy.pinhole://signed-in?session={session}");
        phone.commands.send(Command::Return(link)).unwrap();
    };
    open("wrong");
    phone.until("refusal", |news| {
        matches!(news, News::SignedOut(Some(Trouble::Failed(_))))
    });
    open(&token);
    phone.until("access", |news| is_in(news, "Developer"));
}

/// A phone and a server with one walk of three photos, all of which wait for a check.
struct Checking {
    folder: TempDir,
    network: Arc<Network>,
    server: tokio::runtime::Runtime,
    address: SocketAddr,
    walk: WalkDetail,
    /// How many decisions were made.
    made: std::cell::Cell<u64>,
}

impl Checking {
    fn new() -> (Self, Phone) {
        let folder = TempDir::new().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let network = Arc::new(Network::default());
        let data = folder.path().join("server");
        let server = serve_all_over(listener, &data, Arc::clone(&network));
        let phone = Phone::start(address, &folder.path().join("phone"));
        let walk_id = new_id();
        let add = Command::Add {
            walk_id: walk_id.clone(),
            photos: photos(0..3),
        };
        phone.commands.send(add).unwrap();
        phone.commands.send(Command::Show(Some(walk_id))).unwrap();
        phone.until("full walk", walk_with(3));
        let this = Self {
            folder,
            network,
            server,
            address,
            walk: WalkDetail {
                walk: phone_with_walk(&phone).walk,
                tickets: Vec::new(),
            },
            made: std::cell::Cell::new(0),
        };
        // As if they had been read and found on the map.
        this.sql(
            "UPDATE tickets SET state = 'needs_review', place_answer = 'same',
                 place_answered_by = 'user', target_type = 'node', target_id = 1",
        );
        this.sql("INSERT INTO edits SELECT 'e' || id, id, NULL, 1, 'open', 1, 1 FROM tickets");
        let walk = phone_with_walk(&phone);
        (Self { walk, ..this }, phone)
    }

    fn storage(&self) -> std::path::PathBuf {
        self.folder.path().join("phone")
    }

    fn start(&self) -> Phone {
        Phone::start(self.address, &self.storage())
    }

    fn sql(&self, sql: &'static str) {
        self.server.block_on(async {
            let data = self.folder.path().join("server");
            let mut db = store::connect(&data).await.unwrap();
            sqlx::query(sql).execute(&mut db).await.unwrap();
        });
    }

    /// Someone else, who has a session too.
    fn add_tom(&self) {
        self.server.block_on(async {
            let data = self.folder.path().join("server");
            let mut db = store::connect(&data).await.unwrap();
            users::invite(&mut db, "Tom", 1).await.unwrap();
            assert!(users::use_invite(&mut db, 2, "Tom").await.unwrap());
            users::put(&mut db, "tom", 2, "Tom", 1).await.unwrap();
            let digest = Sha256::digest("toms");
            let hash: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
            let now = pinhole::app::now();
            users::add_session(&mut db, &hash, "tom", now)
                .await
                .unwrap();
        });
    }

    fn count(&self, sql: &'static str) -> i64 {
        self.server.block_on(async {
            let data = self.folder.path().join("server");
            let mut db = store::connect(&data).await.unwrap();
            sqlx::query_scalar(sql).fetch_one(&mut db).await.unwrap()
        })
    }

    /// As the app makes it: with what the screen shows, although earlier ones may change that.
    fn decide(&self, n: usize, act: Act, after: Option<&Decided>) -> Decided {
        self.made.set(self.made.get() + 1);
        let ticket = &self.walk.tickets[n];
        Decided {
            id: new_id(),
            osm_id: 1,
            order: self.made.get(),
            walk_id: self.walk.walk.id.clone(),
            ticket_id: ticket.id.clone(),
            revision: ticket.revision,
            after: after.map(|after| after.id.clone()),
            act,
        }
    }

    fn waiting(&self) -> Vec<Decided> {
        let decisions = Decisions::new(&self.storage().join("files"), 1);
        decisions.waiting().unwrap().0
    }

    fn wait_for(&self, what: &str, is_so: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !is_so() {
            assert!(Instant::now() < end, "no {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn toms_session() -> SignedIn {
    SignedIn {
        token: "toms".into(),
        osm_id: 2,
        name: "Tom".into(),
    }
}

fn unsent(news: &[News]) -> &[Decided] {
    let found = news.iter().find_map(|news| match news {
        News::Unsent(all) => Some(all),
        _ => None,
    });
    found.unwrap()
}

fn is_unsent(news: &News) -> bool {
    matches!(news, News::Unsent(_))
}

fn is_saved(news: &News) -> bool {
    matches!(news, News::Saved(_))
}

fn saved(news: &[News]) -> &Ticket {
    match news.last() {
        Some(News::Saved(ticket)) => ticket,
        _ => panic!("{news:?}"),
    }
}

/// Neither the ticket nor a message says that something went wrong.
fn all_well(news: &[News]) -> bool {
    let is_bad = |news: &News| matches!(news, News::NotSaved(_) | News::Notice(_));
    !news.iter().any(is_bad)
}

#[test]
fn decisions_survive_restarts_and_lost_answers() {
    let (checking, phone) = Checking::new();
    let ticket = checking.walk.tickets[0].clone();
    checking.network.is(Line::LosesAnswers);
    let first = checking.decide(0, Act::Skip, None);
    let second = checking.decide(0, Act::Reopen, Some(&first));
    let third = checking.decide(0, Act::Done, Some(&second));
    let removal = checking.decide(1, Act::Remove, None);
    let all = [first, second, third, removal];
    for decided in &all {
        phone.commands.send(Command::Act(decided.clone())).unwrap();
    }
    // The first one is carried out, and more than once it gets no answer.
    checking.wait_for("lost answers", || {
        checking.network.decisions.load(Ordering::SeqCst) >= 2
    });
    phone.stop();
    assert_eq!(checking.waiting(), all);

    checking.network.is(Line::Down);
    let phone = checking.start();
    assert_eq!(unsent(&phone.until("decisions", is_unsent)), all);
    phone.until("offline", |news| matches!(news, News::Offline(Some(_))));
    phone.stop();

    checking.network.is(Line::Good);
    let phone = checking.start();
    let news = phone.until("removal", |news| matches!(news, News::Removed(_)));
    assert!(all_well(&news), "{news:?}");
    let revisions: Vec<_> = news
        .iter()
        .filter_map(|news| match news {
            News::Saved(ticket) => Some(ticket.revision),
            _ => None,
        })
        .collect();
    let start = ticket.revision;
    assert_eq!(revisions, [start + 1, start + 2, start + 3]);
    let events = "SELECT count(*) FROM ticket_events WHERE kind IN ('skip', 'reopen', 'done')";
    assert_eq!(checking.count(events), 3);
    phone.stop();
    assert_eq!(checking.waiting(), []);

    // Offline, the phone shows what the server had confirmed.
    checking.network.is(Line::Down);
    let phone = checking.start();
    assert_eq!(unsent(&phone.until("decisions", is_unsent)), []);
    let show = Command::Show(Some(checking.walk.walk.id.clone()));
    phone.commands.send(show).unwrap();
    let news = phone.until("walk", |news| matches!(news, News::Remembered(_)));
    let Some(News::Remembered(detail)) = news.last() else {
        unreachable!()
    };
    assert_eq!(detail.tickets.len(), 2);
    assert_eq!(detail.tickets[0].state, TicketState::Ready);
}

#[test]
fn a_removal_whose_answer_got_lost_is_a_success() {
    let (checking, phone) = Checking::new();
    checking.network.is(Line::LosesAnswers);
    let removal = checking.decide(0, Act::Remove, None);
    phone.commands.send(Command::Act(removal)).unwrap();
    checking.wait_for("removal", || {
        checking.network.decisions.load(Ordering::SeqCst) >= 1
    });
    checking.network.is(Line::Good);
    let news = phone.until("removal", |news| matches!(news, News::Removed(_)));
    assert!(all_well(&news), "{news:?}");
}

#[test]
fn done_is_sent_after_a_restart_unless_it_was_taken_back() {
    let (checking, phone) = Checking::new();
    // These reach the server while "Publish" can still be taken back.
    let first = checking.decide(0, Act::Skip, None);
    let second = checking.decide(0, Act::Reopen, Some(&first));
    let kept = checking.decide(0, Act::Done, Some(&second));
    let undone = checking.decide(1, Act::Done, None);
    for command in [
        Command::Act(first),
        Command::Act(second),
        Command::Hold(kept.clone()),
        Command::Hold(undone.clone()),
    ] {
        phone.commands.send(command).unwrap();
    }
    for _ in 0..2 {
        phone.until("answer", is_saved);
    }
    checking.wait_for("saved decisions", || checking.waiting().len() == 2);
    let back = Command::TakeBack(undone.clone());
    phone.commands.send(back).unwrap();
    phone.until("undo", |news| *news == News::TakenBack(undone.id.clone()));
    // From this moment on, it is safe to close the app.
    assert_eq!(checking.waiting(), std::slice::from_ref(&kept));
    phone.stop();
    assert_eq!(checking.count("SELECT count(*) FROM approvals"), 0);

    let phone = checking.start();
    let news = phone.until("done", is_saved);
    assert_eq!(unsent(&news), [kept]);
    assert!(all_well(&news), "{news:?}");
    assert_eq!(saved(&news).state, TicketState::Ready);
    phone.until("walks", |news| {
        matches!(
            news,
            News::Server {
                account: Some(_),
                ..
            }
        )
    });
    assert_eq!(checking.count("SELECT count(*) FROM approvals"), 1);
}

#[test]
fn publishing_is_explained_only_once_on_a_phone() {
    let (checking, phone) = Checking::new();
    phone.commands.send(Command::KnowsPublishing).unwrap();
    phone.stop();
    let phone = checking.start();
    let news = phone.until("decisions", is_unsent);
    assert!(news.contains(&News::KnowsPublishing), "{news:?}");
}

#[test]
fn the_progress_is_offered_only_once_on_a_phone() {
    let (checking, phone) = Checking::new();
    phone.stop();
    let phone = checking.start();
    let news = phone.until("decisions", is_unsent);
    assert!(news.contains(&News::MayOffer), "{news:?}");
    phone.commands.send(Command::EndOffer).unwrap();
    phone.stop();
    let phone = checking.start();
    let news = phone.until("decisions", is_unsent);
    assert!(!news.contains(&News::MayOffer), "{news:?}");
}

#[test]
fn a_real_conflict_is_refused_with_all_that_builds_on_it() {
    let (checking, phone) = Checking::new();
    let ticket = &checking.walk.tickets[0];
    // Another phone was faster.
    checking.sql("UPDATE tickets SET revision = revision + 1");
    checking.network.is(Line::Down);
    let first = checking.decide(0, Act::Skip, None);
    let held = checking.decide(0, Act::Done, Some(&first));
    phone.commands.send(Command::Act(first)).unwrap();
    phone.commands.send(Command::Hold(held.clone())).unwrap();
    checking.wait_for("saved decisions", || checking.waiting().len() == 2);
    checking.network.is(Line::Good);
    let refused = |news: &News| *news == News::NotSaved(ticket.id.clone());
    let news = phone.until("refusal", refused);
    let is_notice = |news: &&News| matches!(news, News::Notice(_));
    assert_eq!(news.iter().filter(is_notice).count(), 1);
    // It would fit by now, but the mapper never saw this state.
    checking.sql("UPDATE tickets SET revision = revision - 1");
    phone.commands.send(Command::Release(held)).unwrap();
    let news = phone.until("refusal", refused);
    assert_eq!(news.iter().filter(is_notice).count(), 0, "said already");
    phone.stop();
    assert_eq!(checking.waiting(), []);
    assert_eq!(checking.count("SELECT count(*) FROM approvals"), 0);
}

#[test]
fn a_later_change_of_someone_else_is_not_overlooked_after_a_lost_answer() {
    let (checking, phone) = Checking::new();
    checking.network.is(Line::LosesAnswers);
    let first = checking.decide(0, Act::Skip, None);
    let second = checking.decide(0, Act::Reopen, Some(&first));
    phone.commands.send(Command::Act(first)).unwrap();
    phone.commands.send(Command::Act(second)).unwrap();
    checking.wait_for("lost answer", || {
        checking.network.decisions.load(Ordering::SeqCst) >= 1
    });
    checking.sql("UPDATE tickets SET revision = revision + 1");
    checking.network.is(Line::Good);
    let news = phone.until("refusal", |news| matches!(news, News::NotSaved(_)));
    assert_eq!(news.iter().filter(|news| is_saved(news)).count(), 1);
}

#[test]
fn an_older_server_still_takes_decisions() {
    let (checking, phone) = Checking::new();
    checking.network.is(Line::OldServer);
    let first = checking.decide(0, Act::Skip, None);
    let second = checking.decide(0, Act::Reopen, Some(&first));
    for decided in [first, second] {
        phone.commands.send(Command::Act(decided)).unwrap();
        assert!(all_well(&phone.until("answer", is_saved)));
    }
    assert_eq!(checking.count("SELECT count(*) FROM handled_commands"), 0);
}

#[test]
fn decisions_wait_for_their_owner_and_go_with_the_account() {
    let (checking, phone) = Checking::new();
    checking.add_tom();
    let out = |news: &News| matches!(news, News::SignedOut(_));

    // Signing out without a connection.
    checking.network.is(Line::Down);
    let skip = checking.decide(0, Act::Skip, None);
    phone.commands.send(Command::Act(skip.clone())).unwrap();
    phone.commands.send(Command::SignOut).unwrap();
    phone.until("nobody", out);
    phone.stop();
    checking.network.is(Line::Good);
    let toms = Credentials::memory();
    session::save(&toms, &toms_session()).unwrap();
    let phone = Phone::start_with(checking.address, &checking.storage(), toms);
    let here = |news: &News| {
        matches!(
            news,
            News::Server {
                account: Some(_),
                ..
            }
        )
    };
    assert_eq!(unsent(&phone.until("walks", here)), []);
    // Even if the app mixed them up, it is not sent for him.
    phone.commands.send(Command::Release(skip.clone())).unwrap();
    phone.commands.send(Command::Visible(true)).unwrap();
    phone.until("walks again", here);
    phone.stop();
    assert_eq!(checking.network.decisions.load(Ordering::SeqCst), 0);
    assert_eq!(checking.waiting(), std::slice::from_ref(&skip));

    // When a session has ended, it is the same.
    let phone = checking.start();
    let news = phone.until("answer", is_saved);
    assert_eq!(unsent(&news), [skip]);
    checking.sql("CREATE TABLE kept AS SELECT * FROM sessions");
    checking.sql("DELETE FROM sessions");
    let other = checking.decide(1, Act::Skip, None);
    phone.commands.send(Command::Act(other.clone())).unwrap();
    phone.until("nobody", out);
    phone.stop();
    assert_eq!(checking.waiting(), std::slice::from_ref(&other));
    checking.sql("INSERT INTO sessions SELECT * FROM kept");
    let phone = checking.start();
    assert_eq!(unsent(&phone.until("answer", is_saved)), [other]);

    // The account takes along what still waits, and what comes a moment too late.
    let folder = checking.storage().join("files/user-1/decisions");
    let held = checking.decide(2, Act::Done, None);
    phone.commands.send(Command::Hold(held)).unwrap();
    checking.wait_for("saved decision", || checking.waiting().len() == 1);
    phone.commands.send(Command::DeleteAccount).unwrap();
    phone.until("nobody", out);
    assert!(!folder.exists());
    let late = checking.decide(2, Act::Done, None);
    phone.commands.send(Command::Hold(late)).unwrap();
    phone.stop();
    assert!(!folder.exists());
}

/// Which large photos the phone has, when it is as many as this.
fn has_large(n: usize) -> impl Fn(&News) -> bool {
    move |news| matches!(news, News::Here(here) if here.sharp.len() == n)
}

fn is_offline(news: &News) -> bool {
    matches!(news, News::Offline(Some(_)))
}

fn answer(news: &News) -> bool {
    matches!(
        news,
        News::Server {
            account: Some(_),
            ..
        }
    )
}

impl Checking {
    /// Another phone, which has none of the photos, and never opens the walk while there is a
    /// connection. An older version of the app has uploaded them.
    fn other(&self) -> Phone {
        self.server.block_on(async {
            let mut db = store::connect(&self.folder.path().join("server"))
                .await
                .unwrap();
            for shade in 0..3 {
                let sql = "INSERT OR IGNORE INTO photo_blobs
                           SELECT id, ?1, ?2 FROM photos WHERE sha256 = ?3";
                sqlx::query(sql)
                    .bind(png(shade))
                    .bind(pinhole_ai::photo::thumbnail(&png(shade)).unwrap())
                    .bind(pinhole_ai::photo::hash(&png(shade)))
                    .execute(&mut db)
                    .await
                    .unwrap();
            }
        });
        self.sql("UPDATE tickets SET lat = 52.0, lon = 21.0, location_source = 'user'");
        self.network.asked.lock().unwrap().clear();
        Phone::start(self.address, &self.folder.path().join("other"))
    }

    /// Also waits for what it was fetching, so that nothing of it is counted later.
    fn stop(&self, phone: Phone) {
        phone.stop();
        std::thread::sleep(Duration::from_millis(300));
    }

    fn show(&self, phone: &Phone) {
        let walk = Some(self.walk.walk.id.clone());
        phone.commands.send(Command::Show(walk)).unwrap();
    }

    fn enlarge(&self, n: usize) -> Command {
        let photo = &self.walk.tickets[n].photos[0];
        Command::Enlarge {
            sha256: photo.sha256.clone(),
            photo_id: Some(photo.id.clone()),
        }
    }
}

#[test]
fn a_walk_that_was_never_opened_can_be_reviewed_without_a_connection() {
    let (checking, phone) = Checking::new();
    checking.stop(phone);
    // While photos are being read, the phone follows their walk.
    checking.sql("UPDATE jobs SET status = 'succeeded'");
    let phone = checking.other();
    phone.until("all photos", has_large(3));
    // Later answers of the server are no reason to fetch anything again.
    let before = checking.network.asked.lock().unwrap().clone();
    for _ in 0..3 {
        phone.commands.send(Command::Visible(true)).unwrap();
        phone.until("walks", answer);
        std::thread::sleep(Duration::from_millis(400));
    }
    assert_eq!(*checking.network.asked.lock().unwrap(), before);
    // The walk, and for each photo two sizes and what is around it.
    assert_eq!(before.len(), 1 + 3 * 3, "{before:?}");
    phone.stop();

    checking.network.is(Line::Down);
    let phone = checking.other();
    let news = phone.until("all photos", has_large(3));
    assert!(!news.iter().any(is_offline), "it says so at once");
    checking.show(&phone);
    let news = phone.until("walk", |news| matches!(news, News::Remembered(_)));
    let Some(News::Remembered(detail)) = news.last() else {
        unreachable!()
    };
    assert_eq!(detail.tickets.len(), 3);
    let ticket = detail.tickets[0].clone();
    let places = Command::Places {
        ticket_id: ticket.id.clone(),
        at: ticket.location,
    };
    phone.commands.send(places).unwrap();
    phone.until(
        "places",
        |news| matches!(news, News::Places(id, _) if *id == ticket.id),
    );
    phone.commands.send(checking.enlarge(2)).unwrap();
    phone.until("large photo", |news| matches!(news, News::Large(..)));
    phone.until("offline", is_offline);
}

#[test]
fn a_connection_that_is_lost_while_fetching_ahead_costs_nothing_twice() {
    let (checking, phone) = Checking::new();
    checking.stop(phone);
    *checking.network.last_large.lock().unwrap() = Some(1);
    let phone = checking.other();
    let news = phone.until("offline", is_offline);
    assert!(news.iter().any(has_large(1)) && !news.iter().any(has_large(2)));
    phone.stop();
    // What it has is there after a restart, and the rest comes later.
    let phone = checking.other();
    phone.until("the first photo", has_large(1));
    phone.until("offline", is_offline);
    checking.network.is(Line::Good);
    phone.until("all photos", has_large(3));
    assert_eq!(checking.network.large(), [1, 1]);
}

#[test]
fn what_the_mapper_waits_for_comes_first() {
    let (checking, phone) = Checking::new();
    checking.stop(phone);
    *checking.network.slowness.lock().unwrap() = Duration::from_secs(2);
    let phone = checking.other();
    checking.wait_for("places", || {
        let asked = checking.network.asked.lock().unwrap();
        asked.iter().any(|path| path.ends_with("/places"))
    });
    std::thread::sleep(Duration::from_millis(500));
    // A photo is on its way now, and nothing waits for it.
    let start = Instant::now();
    let skip = checking.decide(1, Act::Skip, None);
    phone.commands.send(Command::Act(skip)).unwrap();
    let news = phone.until("answer", is_saved);
    assert!(start.elapsed() < Duration::from_secs(1));
    assert!(!news.iter().any(has_large(1)));
    // It is not asked for twice when the mapper opens it meanwhile.
    phone.commands.send(checking.enlarge(0)).unwrap();
    phone.until("large photo", |news| matches!(news, News::Large(..)));
    assert_eq!(checking.network.large()[..], [1]);
}

#[test]
fn nobody_gets_what_was_fetched_for_someone_else() {
    let (checking, phone) = Checking::new();
    checking.stop(phone);
    let phone = checking.other();
    // In the middle of it.
    phone.until("the first photo", has_large(1));
    phone.commands.send(Command::SignOut).unwrap();
    phone.until("nobody", |news| matches!(news, News::SignedOut(_)));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(phone.news.try_iter().collect::<Vec<_>>(), []);
    phone.stop();

    checking.add_tom();
    let toms = Credentials::memory();
    session::save(&toms, &toms_session()).unwrap();
    let storage = checking.folder.path().join("other");
    let phone = Phone::start_with(checking.address, &storage, toms);
    let mut news = phone.until("walks", answer);
    checking.show(&phone);
    phone.commands.send(checking.enlarge(0)).unwrap();
    news.extend(phone.until("walks", answer));
    std::thread::sleep(Duration::from_millis(500));
    news.extend(phone.news.try_iter());
    let is_hers = |news: &News| match news {
        News::Server { walks, details, .. } => !walks.is_empty() || !details.is_empty(),
        News::Here(here) => !here.any.is_empty(),
        News::Remembered(_) | News::Fetched(_) | News::Large(..) | News::Thumbnail(..) => true,
        _ => false,
    };
    assert!(!news.iter().any(is_hers), "{news:?}");
}
