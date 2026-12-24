//! Milestone 0 experiments. Throwaway code: it answers questions from
//! docs/backend-plan.md §13 and is not the start of the service.

mod hours;
mod images;
mod nearby;
mod observation;
mod photos;
mod vision;

use std::path::PathBuf;

use clap::{Parser, Subcommand};

pub const USER_AGENT: &str = concat!(
    "osm-companion-m0/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/ascrazy/osm-companion)"
);

#[derive(Parser)]
#[command(about = "Checks the assumptions in the backend plan")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Report format, size, GPS and time metadata for a folder of photos.
    Photos {
        dir: PathBuf,
        /// Print coordinates instead of only saying whether they exist.
        #[arg(long)]
        show_gps: bool,
    },
    /// Run the planned Overpass query at places you know.
    Nearby {
        /// TOML file; see places.example.toml.
        places: PathBuf,
        /// Print every candidate, not only the expected ones.
        #[arg(long)]
        all: bool,
    },
    /// Test the opening-hours library and our renderer on real values.
    Hours {
        /// Text file with one value per line.
        #[arg(default_value = "fixtures/opening_hours.txt")]
        file: PathBuf,
        /// Print every value that fails or is not a plain weekly schedule.
        #[arg(long)]
        verbose: bool,
        /// Write each value's week and our rendering as JSON, for compare_hours.js.
        #[arg(long)]
        export: Option<PathBuf>,
    },
    /// Send photos to the vision model through Cloudflare AI Gateway.
    Vision {
        /// Photo files.
        #[arg(required = true)]
        photos: Vec<PathBuf>,
        /// Folder for full results. Keep it outside the repository.
        #[arg(long)]
        out: PathBuf,
        /// Name of the business to read, as mapped in OSM.
        #[arg(long)]
        name: Option<String>,
        /// Its category, for example shop=bakery.
        #[arg(long)]
        category: Option<String>,
        #[arg(long, default_value = "anthropic/claude-haiku-5.5")]
        model: String,
        /// Prepare the images and write them to the output folder, but send nothing.
        #[arg(long)]
        dry_run: bool,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Photos { dir, show_gps } => photos::run(&dir, show_gps),
        Command::Nearby { places, all } => nearby::run(&places, all).await,
        Command::Hours {
            file,
            verbose,
            export,
        } => hours::run(&file, verbose, export.as_deref()),
        Command::Vision {
            photos,
            out,
            name,
            category,
            model,
            dry_run,
        } => {
            let subject = vision::Subject { name, category };
            vision::run(&photos, &out, &subject, &model, dry_run).await
        }
    }
}
