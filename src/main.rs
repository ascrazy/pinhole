use std::{net::SocketAddr, path::PathBuf, process::ExitCode, sync::Arc, time::Duration};

use anyhow::Context as _;
use clap::{Parser, Subcommand};
use pinhole::{
    accounts,
    activity::{self, Works},
    api, app,
    config::Config,
    finder::Finder,
    gateway::Gateway,
    places::{matcher::Matcher, overpass::Overpass},
    queue::{self, Queue, Work},
    reader::Reader,
    review,
    send::{self, Courier},
    shrink,
    store::{self, Store, backup, database_path, jobs, usage, users},
    vault::Vault,
    vision::Vision,
};
use sqlx::SqliteConnection;
use tokio::{
    net::TcpListener,
    signal::unix::SignalKind,
    sync::{Notify, watch},
    task::JoinSet,
};

/// How long requests may take to finish after a stop signal.
const SHUTDOWN: Duration = Duration::from_secs(20);
/// How often to delete the record of old AI requests.
const FORGET: Duration = Duration::from_secs(60 * 60);

#[derive(Parser)]
#[command(
    version = pinhole::VERSION,
    about = "Turns photos of business signs into reviewed OpenStreetMap edits"
)]
struct Cli {
    /// Settings file. By default, pinhole.toml if it exists.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the service.
    Serve,
    /// Write a verified copy of the database. Safe while the service runs.
    Backup {
        /// Where to put the copy. It holds private photos and locations.
        dir: PathBuf,
        /// Afterwards, keep only this many of the newest backups in that folder.
        #[arg(long)]
        keep: Option<usize>,
    },
    /// Let someone sign in with their OpenStreetMap account. Safe while the service runs.
    Invite {
        /// The name on their OpenStreetMap profile.
        name: String,
    },
    /// Take an invitation back. It signs them out, but keeps their walks and photos.
    Uninvite { name: String },
    /// List who is invited.
    Invites,
    /// Print a session for the app, without signing in. Only for development: the server must not be
    /// public, and `osm_url` must be missing or on this computer.
    DevSession {
        /// Someone who has an account in this database, such as in a copy of the real one. By
        /// default, a made-up mapper.
        name: Option<String>,
    },
    /// Look for damage in the database, or in a backup.
    Check {
        /// A backup file. By default, the service's own database.
        file: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<ExitCode> {
    tracing_subscriber::fmt().with_target(false).init();
    let cli = Cli::parse();
    let config = Config::load(cli.config.as_deref())?;
    match cli.command {
        Command::Serve => serve(&config).await?,
        Command::Backup { dir, keep } => {
            let copy = backup::run(&config.data_dir, &dir, keep).await?;
            println!("{}", copy.display());
        }
        Command::Invite { name } => {
            let mut db = database(&config).await?;
            let name = name.trim();
            if users::invite(&mut db, name, app::now()).await? {
                println!("{name} can sign in now.");
            } else {
                println!("{name} was invited before.");
            }
        }
        Command::Uninvite { name } => {
            let mut db = database(&config).await?;
            if !users::uninvite(&mut db, name.trim()).await? {
                eprintln!("{name} is not invited");
                return Ok(ExitCode::FAILURE);
            }
            println!("{name} cannot sign in any more.");
        }
        Command::Invites => {
            let mut db = database(&config).await?;
            for (name, has_signed_in) in users::invites(&mut db).await? {
                let note = if has_signed_in {
                    ""
                } else {
                    " (not signed in yet)"
                };
                println!("{name}{note}");
            }
        }
        Command::DevSession { name } => {
            anyhow::ensure!(
                accounts::is_for_development(&config),
                "this server has real accounts"
            );
            let mut db = database(&config).await?;
            let vault = Vault::open(&config.data_dir)?;
            let session = accounts::dev_session(&mut db, &vault, name.as_deref()).await?;
            println!("{session}");
        }
        Command::Check { file } => {
            let path = file.unwrap_or_else(|| database_path(&config.data_dir));
            let problems = backup::check(&path)
                .await
                .with_context(|| format!("cannot check {}", path.display()))?;
            if !problems.is_empty() {
                for problem in problems {
                    eprintln!("{problem}");
                }
                return Ok(ExitCode::FAILURE);
            }
            println!("{} is healthy", path.display());
        }
    }
    Ok(ExitCode::SUCCESS)
}

async fn database(config: &Config) -> anyhow::Result<SqliteConnection> {
    store::connect(&config.data_dir)
        .await
        .context("cannot open the database; start the service once first")
}

async fn serve(config: &Config) -> anyhow::Result<()> {
    let store = Arc::new(Store::open(&config.data_dir).await?);
    let refreshed = review::refresh(&store, app::now()).await?;
    if refreshed > 0 {
        tracing::info!(refreshed, "suggestions of older rules were made again");
    }
    let context = Arc::new(api::Context::new(Arc::clone(&store), config)?);
    let gateway = Gateway::from_env()?;
    let works = Works {
        reads: gateway.is_some(),
        sends: config.osm_url.is_some(),
    };
    let mut work = start_work(&store, &context, config, gateway).await?;
    if !config.public && config.allowed_clients.is_empty() {
        tracing::warn!("no other device can connect until allowed_clients lists it");
    }
    if !config.moved && !context.accounts.is_set_up() {
        tracing::warn!("nobody can sign in: set osm_url, osm_client_id and public_url");
    }
    if !config.moved && pinhole::remote::contact().is_none() {
        tracing::warn!(
            "OpenStreetMap's services cannot reach whoever runs this: set {}",
            pinhole::remote::CONTACT
        );
    }
    let (stop, stopped) = watch::channel(false);
    let mut servers = JoinSet::new();
    for address in &config.bind {
        let listener = TcpListener::bind(address)
            .await
            .with_context(|| format!("cannot listen on {address}"))?;
        tracing::info!(address = %listener.local_addr()?, "listening");
        let service =
            api::router(Arc::clone(&context)).into_make_service_with_connect_info::<SocketAddr>();
        let mut stopped = stopped.clone();
        let signal = async move {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "fails only if the sender is gone, which also means to stop"
            )]
            let _ = stopped.wait_for(|stopped| *stopped).await;
        };
        servers.spawn(
            axum::serve(listener, service)
                .with_graceful_shutdown(signal)
                .into_future(),
        );
    }
    let unused = async {
        match config.stop_when_unused_for_minutes {
            Some(minutes) => {
                let after = Duration::from_secs(60 * u64::from(minutes));
                activity::unused(&context.activity, &store, &works, after).await;
            }
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        () = stop_signal() => tracing::info!("stopping"),
        () = unused => tracing::info!("stopping until the next request"),
    }
    stop.send_replace(true);
    if tokio::time::timeout(SHUTDOWN, async {
        while servers.join_next().await.is_some() {}
    })
    .await
    .is_err()
    {
        tracing::warn!("some requests did not finish in time");
        servers.shutdown().await;
    }
    // What is cut off now starts over after the next start.
    work.shutdown().await;
    let mut tx = store.write().await?;
    jobs::interrupt(&mut tx, app::now()).await?;
    tx.commit().await?;
    drop(context);
    if let Some(store) = Arc::into_inner(store) {
        store.close().await;
    }
    Ok(())
}

async fn start_work(
    store: &Arc<Store>,
    context: &api::Context,
    config: &Config,
    gateway: Option<Gateway>,
) -> anyhow::Result<JoinSet<()>> {
    let mut tx = store.write().await?;
    let interrupted = jobs::recover(&mut tx, app::now()).await?;
    tx.commit().await?;
    if interrupted > 0 {
        tracing::warn!(interrupted, "a crash cut work off");
    }
    let mut tasks = JoinSet::new();
    tasks.spawn(forget_uses(Arc::clone(store)));
    if let Some(site) = &config.osm_url {
        let courier = Courier {
            store: Arc::clone(store),
            accounts: Arc::clone(&context.accounts),
            site: site.clone(),
            wake: Arc::clone(&context.send),
            pause: send::PAUSE,
        };
        tasks.spawn(courier.run());
        let accounts = Arc::clone(&context.accounts);
        tasks.spawn(accounts.adopt_soon(site.clone(), Arc::clone(&context.send)));
    }
    if !config.keep_originals {
        tasks.spawn(shrink::run(Arc::clone(store)));
    }
    match gateway {
        Some(gateway) => {
            let reader = Reader {
                store: Arc::clone(store),
                vision: Vision::new(gateway.clone(), &config.vision_model),
                limits: config.readings(),
            };
            let finder = Finder {
                store: Arc::clone(store),
                overpass: Overpass::new(&config.overpass_url)?,
                matcher: Matcher::new(gateway, &config.decision_model),
            };
            tasks.spawn(queue(store, &context.wake, reader).run());
            tasks.spawn(queue(store, &context.wake, finder).run());
        }
        None => tracing::warn!("photos will not be worked on: the Cloudflare settings are missing"),
    }
    Ok(tasks)
}

/// Deletes the record of AI requests that no limit counts any more, also if there are no new ones.
async fn forget_uses(store: Arc<Store>) {
    let forget = async || {
        let mut tx = store.write().await?;
        usage::forget_old(&mut tx, app::now()).await?;
        tx.commit().await
    };
    loop {
        if let Err(error) = forget().await {
            tracing::error!(%error, "cannot delete old AI requests");
        }
        tokio::time::sleep(FORGET).await;
    }
}

fn queue<W: Work>(store: &Arc<Store>, wake: &Arc<Notify>, work: W) -> Queue<W> {
    Queue {
        store: Arc::clone(store),
        work,
        wake: Arc::clone(wake),
        pauses: queue::pauses(),
    }
}

async fn stop_signal() {
    let terminate = async {
        match tokio::signal::unix::signal(SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => {
                tracing::error!(%error, "cannot listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        () = terminate => {}
    }
}
