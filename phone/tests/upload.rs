//! The phone's worker against the real backend.
#![allow(clippy::unwrap_used)]

use std::{
    collections::{BTreeSet, HashSet},
    io::Cursor,
    net::{SocketAddr, TcpListener},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant},
};

use companion::{
    edits::{Answer, Wish},
    outbox::new_id,
    server::Act,
    session::{self, Trouble},
    worker::{Command, Home, News, Status, Worker},
};
use osm_companion::{
    api::{self, Context},
    config::Config,
    store::{self, Store, users},
};
use osm_companion_api::{GENERATION, SignedIn};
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
    let server = serve_with(listener, folder, &Config::default());
    // Everyone in these tests has the same session.
    server.block_on(async {
        let mut db = store::connect(folder).await.unwrap();
        let count = "SELECT count(*) FROM sessions";
        let known: i64 = sqlx::query_scalar(count).fetch_one(&mut db).await.unwrap();
        if known == 0 {
            let token = osm_companion::accounts::dev_session(
                &mut db,
                &osm_companion::vault::Vault::open(folder).unwrap(),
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
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = runtime.block_on(Store::open(folder)).unwrap();
    let router = api::router(Arc::new(Context::new(Arc::new(store), config).unwrap()));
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
        let home = Home {
            address: format!("http://{address}"),
            files: storage.join("files"),
            cache: storage.join("cache"),
            credentials,
            tell,
        };
        std::thread::spawn(move || Worker::run(home, &receiver));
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
        // One can come twice: if its upload was faster than making it here, the server is asked too.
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
        let Some(News::Large(hash, path, bytes)) = news.pop() else {
            unreachable!()
        };
        assert_eq!(hash, photo.sha256);
        assert!(image::load_from_memory(&bytes).is_ok());
        assert_eq!(std::fs::read(path).unwrap(), bytes);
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
    let old = companion::outbox::Outbox::new(storage.join("files/outbox"));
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
    let link = "app.osmcompanion://signed-in?code=x".to_owned();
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
    phone.until("Anna", |news| *news == News::SignedIn("Anna".into()));
    phone.commands.send(Command::Show(Some(walk_id))).unwrap();
    let news = phone.until("the old photo", walk_with(1));
    let Some(News::Server { account, .. }) = news.last() else {
        unreachable!()
    };
    assert!(account.as_ref().unwrap().can_send);
    drop(phone);

    // After a restart, she is still signed in.
    let phone = Phone::start_with(address, &storage, credentials.clone());
    phone.until("Anna", |news| *news == News::SignedIn("Anna".into()));
    phone.commands.send(Command::SignOut).unwrap();
    phone.until("nobody", out);
    assert!(session::load(&credentials).unwrap().is_none());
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
    use axum::{
        Router,
        http::{HeaderMap, StatusCode},
    };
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
    let waiting = companion::outbox::Outbox::new(storage.join("files/user-1/outbox"));
    assert_eq!(waiting.waiting().unwrap().len(), 2);
}

/// Has one edit of the made-up mapper, until it is down.
fn fake_history(is_down: Arc<AtomicBool>) -> (String, tokio::runtime::Runtime) {
    use axum::{Json, Router, http::StatusCode, routing};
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
        let link = format!("app.osmcompanion://signed-in?session={session}");
        phone.commands.send(Command::Return(link)).unwrap();
    };
    open("wrong");
    phone.until("refusal", |news| {
        matches!(news, News::SignedOut(Some(Trouble::Failed(_))))
    });
    open(&token);
    phone.until("access", |news| *news == News::SignedIn("Developer".into()));
}
