use std::{net::SocketAddr, path::PathBuf, process::ExitCode, sync::Arc, time::Duration};

use anyhow::Context as _;
use clap::{Parser, Subcommand};
use pinhole::{
    accounts, activation, activity, api, app, budget,
    config::Config,
    forget,
    gateway::Gateway,
    give_back,
    send::{self, Courier},
    store::{
        self, Store, backup, budgets, database_path,
        devices::{self, Device},
        photos,
        users::{self, Forgotten},
    },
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
    /// List the phones that have used Pinhole AI, the newest first, and what is left of their budgets.
    Phones,
    /// Give a phone more to spend on the AI, on top of what is left. Safe while the service runs, which then
    /// goes on with its photos.
    Give {
        /// The code in the settings of the app, such as 1A2B-3C4D.
        code: String,
        /// Such as 0.50. The answer says about how many photos that is.
        dollars: f64,
    },
    /// Delete everything about a phone. It can turn Pinhole AI on again, with a new budget. What is on the phone
    /// stays. Safe while the service runs.
    ForgetPhone {
        /// The code in the settings of the app.
        code: String,
    },
    /// Delete everything about a mapper who had an account, from before phones kept their photos. What is on their
    /// phone and on the map stays. Safe while the service runs.
    Forget {
        /// The name on their OpenStreetMap profile.
        name: String,
    },
    /// Count the pictures that older versions of the app uploaded. Changes nothing, and is safe while the
    /// service runs.
    Pictures,
    /// Print a token for a made-up phone. Only for development: the server must not be public, and `osm_url` must be
    /// missing or on this computer.
    DevToken,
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
        Command::Phones => {
            let mut db = database(&config).await?;
            let budget = config.budget()?;
            for phone in devices::all(&mut db).await? {
                let left = budgets::balance(&mut db, phone.id, &budget, 0).await?;
                let left = left.photos_left(&budget);
                let off = if phone.is_active { "" } else { ", turned off" };
                println!("{} (about {left} photos left{off})", phone.code());
            }
        }
        Command::Give { code, dollars } => {
            let amount = budget::from_dollars(dollars)?;
            let budget = config.budget()?;
            let mut db = database(&config).await?;
            let phone = phone(&mut db, &code).await?;
            budgets::give(&mut db, phone.id, amount).await?;
            let left = budgets::balance(&mut db, phone.id, &budget, 0).await?;
            let left = left.photos_left(&budget);
            println!("{} can read about {left} more photos now.", phone.code());
        }
        Command::ForgetPhone { code } => {
            let mut db = database(&config).await?;
            let phone = phone(&mut db, &code).await?;
            devices::forget(&mut db, phone.id).await?;
            println!("Everything about {} is deleted.", phone.code());
        }
        Command::Forget { name } => {
            let mut db = database(&config).await?;
            let name = name.trim();
            let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
            let Some(osm_id) = users::osm_id_of(&mut tx, name).await? else {
                eprintln!("{name} has no account here");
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
            println!("Everything about {name} is deleted.");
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
        Command::DevToken => {
            anyhow::ensure!(
                accounts::is_for_development(&config),
                "this server is not for development"
            );
            println!(
                "{}",
                activation::dev_token(&mut database(&config).await?).await?
            );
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

async fn phone(db: &mut SqliteConnection, code: &str) -> anyhow::Result<Device> {
    let found = devices::by_code(db, code).await?;
    found.with_context(|| format!("no phone, or more than one, has the code {code}"))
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
