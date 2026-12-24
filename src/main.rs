use std::{net::SocketAddr, path::PathBuf, process::ExitCode, sync::Arc, time::Duration};

use anyhow::Context as _;
use clap::{Parser, Subcommand};
use osm_companion::{
    api,
    config::Config,
    store::{Store, backup, database_path},
};
use tokio::{net::TcpListener, signal::unix::SignalKind, sync::Notify};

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
    let store = Store::open(&config.data_dir).await?;
    let context = Arc::new(api::Context::new(store, config));
    let listener = TcpListener::bind(config.bind)
        .await
        .with_context(|| format!("cannot listen on {}", config.bind))?;
    if !config.bind.ip().is_loopback() && config.allowed_clients.is_empty() {
        tracing::warn!("no other device can connect until allowed_clients lists it");
    }
    tracing::info!(address = %listener.local_addr()?, "listening");

    let stopping = Arc::new(Notify::new());
    let signal = {
        let stopping = Arc::clone(&stopping);
        async move {
            stop_signal().await;
            tracing::info!("stopping");
            stopping.notify_one();
        }
    };
    let server = axum::serve(
        listener,
        api::router(Arc::clone(&context)).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(signal)
    .into_future();
    tokio::select! {
        result = server => result?,
        () = async { stopping.notified().await; tokio::time::sleep(SHUTDOWN).await } => {
            tracing::warn!("some requests did not finish in time");
        }
    }
    if let Some(context) = Arc::into_inner(context) {
        context.store.close().await;
    }
    Ok(())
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
