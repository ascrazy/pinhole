//! The phone's worker against the real backend.
#![allow(clippy::unwrap_used)]

use std::{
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
    outbox::new_id,
    worker::{Command, News, Worker},
};
use osm_companion::{
    api::{self, Context},
    config::Config,
    store::Store,
};
use rune::FileHandle;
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
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = runtime.block_on(Store::open(folder)).unwrap();
    let router = api::router(Arc::new(Context::new(store, &Config::default())));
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
        let (commands, receiver) = channel();
        let (tell, news) = channel();
        let tell = Box::new(move |item| drop(tell.send(item)));
        let (files, cache) = (storage.join("files"), storage.join("cache"));
        let worker = Worker::new(&format!("http://{address}"), files, cache, tell);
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

fn walk_with(n: usize) -> impl Fn(&News) -> bool {
    move |news| matches!(news, News::Walk(walk) if walk.tickets.len() == n)
}

fn none_waiting(news: &News) -> bool {
    matches!(news, News::Waiting(waiting) if waiting.is_empty())
}

#[test]
fn picked_photos_reach_the_server_and_come_back_as_thumbnails() {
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
    let mut news = phone.until("full walk", walk_with(3));
    news.extend(phone.until("last thumbnail", |news| matches!(news, News::Thumbnail(..))));
    assert!(
        news.iter()
            .any(|n| matches!(n, News::Waiting(w) if w.get(&walk_id) == Some(&3)))
    );
    assert!(news.iter().any(none_waiting));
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
    let notices: Vec<_> = news
        .iter()
        .filter_map(|n| {
            if let News::Notice(text) = n {
                Some(text.as_str())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(notices.len(), 2, "{notices:?}");
    assert!(notices[0].contains("not accepted") && notices[1].contains("1 photo added before"));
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
    phone.until("empty outbox", none_waiting);
    phone.commands.send(Command::Show(Some(walk_id))).unwrap();
    phone.until("walk", walk_with(2));
    drop(phone);

    // The next start shows the last known walks at once.
    let phone = Phone::start(address, &storage);
    let first = phone.until("walks", |news| matches!(news, News::Walks(_)));
    assert!(matches!(&first[0], News::Walks(walks) if walks[0].photo_count == 2));
}
