use std::{env, net::SocketAddr, path::PathBuf, process::ExitCode, sync::Arc, time::Duration};

use anyhow::Context as _;
use clap::{Parser, Subcommand};
use osm_companion::{
    activity::{self, Works},
    api, app,
    config::Config,
    finder::Finder,
    gateway::Gateway,
    osm::login::Login,
    places::{matcher::Matcher, overpass::Overpass},
    queue::{self, Queue, Work},
    reader::Reader,
    review,
    send::{self, Courier},
    shrink,
    store::{Store, backup, database_path, jobs},
    vision::Vision,
};
use tokio::{
    net::TcpListener,
    signal::unix::SignalKind,
    sync::{Notify, watch},
    task::JoinSet,
};

/// How long requests may take to finish after a stop signal.
const SHUTDOWN: Duration = Duration::from_secs(20);

#[derive(Parser)]
#[command(
    version,
    about = "Turns photos of business signs into reviewed OpenStreetMap edits"
)]
struct Cli {
    /// Settings file. By default, osm-companion.toml if it exists.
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
    /// Connect your OpenStreetMap account, so that checked places can be sent.
    Login {
        /// The client ID of the application that you registered on the site, under "My settings",
        /// "OAuth 2 applications".
        client_id: String,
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
        Command::Login { client_id } => {
            let site = config
                .osm_url
                .as_deref()
                .context("set osm_url in the settings file first")?;
            let login = Login::new(site, &client_id);
            println!(
                "Open this page, allow access, and paste the code here:\n\n{}\n",
                login.page()
            );
            let mut code = String::new();
            std::io::stdin().read_line(&mut code)?;
            let name = login.finish(&code, &config.data_dir).await?;
            println!("Connected as {name}. Everything that is done is sent from now on.");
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

async fn serve(config: &Config) -> anyhow::Result<()> {
    let store = Arc::new(Store::open(&config.data_dir).await?);
    let refreshed = review::refresh(&store, app::now()).await?;
    if refreshed > 0 {
        tracing::info!(refreshed, "suggestions of older rules were made again");
    }
    let token = env::var(api::TOKEN).ok();
    let context = api::Context::new(Arc::clone(&store), config, token.as_deref())?;
    let context = Arc::new(context);
    let gateway = Gateway::from_env()?;
    let works = Works {
        reads: gateway.is_some(),
        site: config.osm_url.clone(),
    };
    let mut work = start_work(&store, &context, config, gateway).await?;
    if !config.public && config.allowed_clients.is_empty() {
        tracing::warn!("no other device can connect until allowed_clients lists it");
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
        tracing::info!(interrupted, "work that was cut off starts over");
    }
    let mut tasks = JoinSet::new();
    if let Some(site) = &config.osm_url {
        let courier = Courier {
            store: Arc::clone(store),
            site: site.clone(),
            wake: Arc::clone(&context.send),
            look: send::LOOK,
            pause: send::PAUSE,
        };
        tasks.spawn(courier.run());
    }
    if !config.keep_originals {
        tasks.spawn(shrink::run(Arc::clone(store)));
    }
    match gateway {
        Some(gateway) => {
            let reader = Reader {
                store: Arc::clone(store),
                vision: Vision::new(gateway.clone(), &config.vision_model),
                max_per_day: config.max_readings_per_day,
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
