use std::{net::SocketAddr, path::PathBuf, process::ExitCode, sync::Arc, time::Duration};

use anyhow::Context as _;
use clap::{Parser, Subcommand};
use pinhole::{
    accounts, activity, api, app, budget,
    config::Config,
    forget,
    gateway::Gateway,
    give_back,
    send::{self, Courier},
    store::{
        self, Store, backup, budgets, database_path, photos,
        users::{self, Forgotten},
    },
    vault::Vault,
};
use sqlx::{Connection as _, SqliteConnection};
use tokio::{net::TcpListener, signal::unix::SignalKind, sync::watch, task::JoinSet};

/// How long requests may take to finish after a stop signal.
const SHUTDOWN: Duration = Duration::from_secs(20);
/// How often to look for lost AI requests, and how old they are by then. No request takes that long.
const LOST: Duration = Duration::from_secs(60 * 60);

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
    /// Delete everything about someone, also their invitation and their AI budget. Invited again, they start
    /// like someone new. What is on their phone and on the map stays. Safe while the service runs.
    Forget {
        /// The name on their OpenStreetMap profile.
        name: String,
    },
    /// List who is invited, and what is left of their AI budget.
    Invites,
    /// Give someone more to spend on the AI, on top of what is left. Safe while the service runs,
    /// which then goes on with their photos.
    Give {
        /// The name on their OpenStreetMap profile. They must have signed in once.
        name: String,
        /// Such as 0.50. The answer says about how many photos that is.
        dollars: f64,
    },
    /// Count the pictures that older versions of the app uploaded. Changes nothing, and is safe while the
    /// service runs.
    Pictures,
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
        Command::Forget { name } => {
            let mut db = database(&config).await?;
            let name = name.trim();
            let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
            let Some(osm_id) = users::osm_id_of(&mut tx, name).await? else {
                eprintln!("{name} has not signed in yet; uninvite takes an invitation back");
                return Ok(ExitCode::FAILURE);
            };
            if users::forget(&mut tx, osm_id).await? == Forgotten::NotYet {
                eprintln!(
                    "Something of {name} is still being sent, or their permission has to be ended first. The \
                     service does both by itself while it runs, so try it again later."
                );
                return Ok(ExitCode::FAILURE);
            }
            tx.commit().await?;
            println!(
                "Everything about {name} is deleted. They need a new invitation for Pinhole AI."
            );
        }
        Command::Invites => {
            let mut db = database(&config).await?;
            let budget = config.budget()?;
            for (name, osm_id) in users::invites(&mut db).await? {
                let note = match osm_id {
                    Some(id) => {
                        let left = budgets::balance(&mut db, id, &budget, 0).await?;
                        format!("about {} photos left", left.photos_left(&budget))
                    }
                    None => "not signed in yet".into(),
                };
                println!("{name} ({note})");
            }
        }
        Command::Give { name, dollars } => {
            let amount = budget::from_dollars(dollars)?;
            let budget = config.budget()?;
            let mut db = database(&config).await?;
            let Some(osm_id) = users::osm_id_of(&mut db, name.trim()).await? else {
                eprintln!("{name} has not signed in yet");
                return Ok(ExitCode::FAILURE);
            };
            budgets::give(&mut db, osm_id, amount).await?;
            let left = budgets::balance(&mut db, osm_id, &budget, 0).await?;
            println!(
                "{name} can read about {} more photos now.",
                left.photos_left(&budget)
            );
        }
        Command::Pictures => {
            let found = photos::pictures(&mut database(&config).await?).await?;
            println!(
                "{} pictures of {} mappers, with {} MB. {} are not read yet, and {} still have to be checked.",
                found.photos,
                found.mappers,
                found.bytes / 1_000_000,
                found.unread,
                found.to_check
            );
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
    let gateway = Gateway::from_env()?;
    let context = api::Context::with_gateway(Arc::clone(&store), config, gateway)?;
    let context = Arc::new(context);
    if !context.relay.is_on() {
        tracing::warn!("photos cannot be read: the Cloudflare settings are missing");
    }
    let mut work = start_work(&store, &context, config).await?;
    if !config.public && config.allowed_clients.is_empty() {
        tracing::warn!("no other device can connect until allowed_clients lists it");
    }
    if !config.moved && !context.accounts.is_set_up() {
        tracing::warn!("nobody can use the AI: set osm_url and osm_client_id");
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
    let sends = config.osm_url.is_some();
    let unused = async {
        match config.stop_when_unused_for_minutes {
            Some(minutes) => {
                let after = Duration::from_secs(60 * u64::from(minutes));
                activity::unused(&context.activity, &store, sends, after).await;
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
        // Answers that are paid for are kept, also if their phones are gone.
        context.relay.finish().await;
    })
    .await
    .is_err()
    {
        tracing::warn!("some requests did not finish in time");
        servers.shutdown().await;
    }
    work.shutdown().await;
    charge(&store, i64::MAX).await?;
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
) -> anyhow::Result<JoinSet<()>> {
    // What a crash cut off.
    charge(store, i64::MAX).await?;
    let mut tasks = JoinSet::new();
    tasks.spawn(charge_lost(Arc::clone(store)));
    if let Some(site) = &config.osm_url {
        let courier = Courier {
            store: Arc::clone(store),
            accounts: Arc::clone(&context.accounts),
            site: site.clone(),
            wake: Arc::clone(&context.send),
            pause: send::PAUSE,
        };
        tasks.spawn(courier.run());
    }
    let accounts = Arc::clone(&context.accounts);
    tasks.spawn(give_back::run(Arc::clone(store), accounts));
    tasks.spawn(forget::run(Arc::clone(store)));
    Ok(tasks)
}

/// Charges AI requests from before this time whose answers nobody will get.
async fn charge(store: &Store, before: i64) -> sqlx::Result<()> {
    let mut tx = store.write().await?;
    budgets::charge_lost(&mut tx, before).await?;
    tx.commit().await
}

/// Does so for those whose end could not be written down, for example because the disk was full.
async fn charge_lost(store: Arc<Store>) {
    loop {
        if let Err(error) = charge(&store, app::now() - app::millis(LOST)).await {
            tracing::error!(%error, "cannot charge lost AI requests");
        }
        tokio::time::sleep(LOST).await;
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
