//! The phone's worker against the real backend.
#![allow(clippy::unwrap_used)]

use std::{
    collections::HashSet,
    io::Cursor,
    net::{SocketAddr, TcpListener},
    path::Path,
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant},
};

use companion::{
    access::Lock,
    outbox::new_id,
    server::{Act, Backend, Error, Server},
    worker::{Command, News, Status, Worker},
};
use osm_companion::{
    api::{self, Context},
    config::Config,
    store::Store,
};
use rune::{FileHandle, credentials::Credentials};
use tempfile::TempDir;

fn png(shade: u8) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    image::RgbImage::from_pixel(8, 6, image::Rgb([shade, 0, 0]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

fn photos(shades: impl IntoIterator<Item = u8>) -> Vec<FileHandle> {
    let photo = |shade| FileHandle::from_bytes("photo.png", png(shade));
    shades.into_iter().map(photo).collect()
}

/// Serves until the runtime is dropped.
fn serve(listener: TcpListener, folder: &Path) -> tokio::runtime::Runtime {
    serve_with(listener, folder, &Config::default(), None)
}

fn serve_with(
    listener: TcpListener,
    folder: &Path,
    config: &Config,
    token: Option<&str>,
) -> tokio::runtime::Runtime {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = runtime.block_on(Store::open(folder)).unwrap();
    let router = api::router(Arc::new(
        Context::new(Arc::new(store), config, token).unwrap(),
    ));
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
}

impl Phone {
    fn start(address: SocketAddr, storage: &Path) -> Self {
        Self::start_with(address, storage, Credentials::memory())
    }

    fn start_with(address: SocketAddr, storage: &Path, credentials: Credentials) -> Self {
        let (commands, receiver) = channel();
        let (tell, news) = channel();
        let tell = Arc::new(move |item| drop(tell.send(item)));
        let backend = Backend {
            address: format!("http://{address}"),
            token: None,
        };
        let (files, cache) = (storage.join("files"), storage.join("cache"));
        let worker = Worker::new(backend, credentials, files, cache, tell);
        std::thread::spawn(move || worker.run(&receiver));
        Self { commands, news }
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

/// The server has all photos of a walk, and the phone knows it.
fn walk_with(n: usize) -> impl Fn(&News) -> bool {
    move |news| matches!(news, News::Server { details, local, .. } if local.is_empty() && details.iter().any(|d| d.tickets.len() == n))
}

/// Asks for the walk on the screen again.
fn phone_with_walk(phone: &Phone) -> osm_companion_api::WalkDetail {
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
    // From then on, none of the three is ever missing.
    let counts = known(&news[added..]);
    assert!(counts.iter().all(|n| *n == 3), "{counts:?}");
    // Nobody has to wait for the last one to see the first.
    let part = |n: &News| matches!(n, News::Server { details, local, .. } if !local.is_empty() && details.iter().any(|d| !d.tickets.is_empty()));
    assert!(news.iter().any(part));
    let sending = |n: &&News| matches!(n, News::Local { photos, .. } if photos.iter().any(|p| p.status == Status::Sending));
    assert!(news.iter().filter(sending).count() >= 3);
    assert!(
        news.iter()
            .all(|n| !matches!(n, News::Offline(Some(_)) | News::Notice(_)))
    );

    // Picking one of them again is harmless, and a broken photo does not block the others.
    let mut again = photos([1]);
    again.push(FileHandle::from_bytes("broken.jpg", b"broken".to_vec()));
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
    assert!(notices[0].contains("not accepted") && notices[1].contains("1 photo added before"));

    // A removed one is gone. Asking twice, as after a lost answer, is harmless.
    let Some(News::Server { details, .. }) = news.last() else {
        panic!("{news:?}")
    };
    let ticket = details[0].tickets[0].clone();
    for _ in 0..2 {
        let (ticket_id, revision) = (ticket.id.clone(), ticket.revision);
        phone
            .commands
            .send(Command::Act {
                ticket_id,
                revision,
                act: Act::Remove,
            })
            .unwrap();
        phone.until(
            "removal",
            |n| matches!(n, News::Removed(id) if *id == ticket.id),
        );
    }
    phone.until("three photos", walk_with(3));
}

#[test]
fn thumbnails_come_from_the_phone_or_from_the_server() {
    let folder = TempDir::new().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let _server = serve(listener, &folder.path().join("server"));
    let walk_id = new_id();
    let thumbnails = |phone: &Phone| {
        let mut hashes = Vec::new();
        while hashes.len() < 3 {
            let mut news = phone.until("thumbnail", |n| matches!(n, News::Thumbnail(..)));
            if let Some(News::Thumbnail(hash, bytes)) = news.pop() {
                assert!(image::load_from_memory(&bytes).is_ok());
                hashes.push(hash);
            }
        }
        hashes.sort();
        hashes
    };
    let phone = Phone::start(address, &folder.path().join("phone"));
    phone
        .commands
        .send(Command::Add {
            walk_id: walk_id.clone(),
            photos: photos(0..3),
        })
        .unwrap();
    let made = thumbnails(&phone);
    phone
        .commands
        .send(Command::Show(Some(walk_id.clone())))
        .unwrap();
    phone.until("full walk", walk_with(3));
    // Another phone, or this one after a new install, knows the same photos by the same hash.
    let other = Phone::start(address, &folder.path().join("other"));
    other.commands.send(Command::Show(Some(walk_id))).unwrap();
    assert_eq!(thumbnails(&other), made);

    // A large copy comes from the server, and the next time from the phone.
    let photo = {
        let news = phone_with_walk(&other);
        news.tickets[0].photos[0].clone()
    };
    let enlarge = || Command::Enlarge {
        sha256: photo.sha256.clone(),
        photo_id: photo.id.clone(),
    };
    for _ in 0..2 {
        other.commands.send(enlarge()).unwrap();
        let mut news = other.until("large photo", |n| matches!(n, News::Large(..)));
        let Some(News::Large(hash, bytes)) = news.pop() else {
            unreachable!()
        };
        assert_eq!(hash, photo.sha256);
        assert!(image::load_from_memory(&bytes).is_ok());
    }
    // Nothing has failed, so there is nothing to try again.
    other.commands.send(Command::Retry("nope".into())).unwrap();
    other.until("notice", |n| matches!(n, News::Notice(_)));
}

#[test]
fn photos_picked_offline_are_uploaded_after_the_app_was_closed() {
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

    // Without a connection, it still has the small photos.
    let nowhere = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let phone = Phone::start(nowhere, &storage);
    phone.until("thumbnail", |news| matches!(news, News::Thumbnail(..)));
}

#[test]
fn a_public_server_wants_the_token() {
    let folder = TempDir::new().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let (token, config) = (
        "0123456789abcdef0123456789abcdef",
        Config {
            public: true,
            ..Config::default()
        },
    );
    let _server = serve_with(listener, folder.path(), &config, Some(token));
    let server = |token: Option<&str>| {
        Server::new(&Backend {
            address: address.clone(),
            token: token.map(Into::into),
        })
    };
    for wrong in [None, Some("something else")] {
        assert!(matches!(server(wrong).walks(), Err(Error::WrongToken)));
    }
    let server = server(Some(token));
    assert!(server.walks().unwrap().walks.is_empty());
    let id = new_id();
    assert_eq!(server.create_walk(&id).unwrap().walk.id, id);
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
    let _old = serve_with(listener, &folder.path().join("old"), &config, None);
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
    let _new = serve(listener, &folder.path().join("new"));
    let phone = Phone::start(new, &storage);
    phone.commands.send(Command::Show(Some(walk_id))).unwrap();
    phone.until("both photos", walk_with(2));
}

#[test]
fn the_token_is_asked_for_once_and_photos_wait_for_it() {
    let folder = TempDir::new().unwrap();
    let storage = folder.path().join("phone");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let token = "0123456789abcdef0123456789abcdef";
    let config = Config {
        public: true,
        ..Config::default()
    };
    let _server = serve_with(
        listener,
        &folder.path().join("server"),
        &config,
        Some(token),
    );
    let credentials = Credentials::memory();
    let phone = Phone::start_with(address, &storage, credentials.clone());
    let asks = |news: &News| matches!(news, News::Locked(Some(Lock::Token(None))));
    phone.until("the question", asks);

    let walk_id = new_id();
    let add = Command::Add {
        walk_id: walk_id.clone(),
        photos: photos(0..2),
    };
    phone.commands.send(add).unwrap();
    phone.commands.send(Command::Show(Some(walk_id))).unwrap();
    let wrong = Command::Token(token.replace('0', "x"));
    phone.commands.send(wrong).unwrap();
    let refused = |news: &News| matches!(news, News::Locked(Some(Lock::Token(Some(_)))));
    let news = phone.until("the refusal", refused);
    let sent = |news: &News| {
        matches!(news, News::Local { photos, .. }
            if photos.iter().any(|photo| photo.status != Status::Waiting))
    };
    assert!(!news.iter().any(sent), "nothing is tried without a token");

    phone.commands.send(Command::Token(token.into())).unwrap();
    phone.until("access", |news| *news == News::Locked(None));
    phone.until("both photos", walk_with(2));
    drop(phone);

    let phone = Phone::start_with(address, &storage, credentials);
    phone.commands.send(Command::Visible(true)).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let news: Vec<_> = phone.news.try_iter().collect();
    assert!(news.iter().any(|news| matches!(news, News::Server { .. })));
    assert!(!news.iter().any(|news| matches!(news, News::Locked(_))));
}
