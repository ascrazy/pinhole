//! The phone app's own page: the newest APK, for a browser or for an updater like Obtainium.

use std::path::{Path, PathBuf};

use axum::{
    Router,
    extract::State,
    http::{HeaderMap, header},
    response::{Html, IntoResponse, Redirect},
    routing::get,
};
use tower_http::services::ServeDir;

use super::{Shared, error::Problem};

const NAME: &str = "osm-companion-";
const LOGO: &str = include_str!("../../favicon.svg");

/// Whether a path can only lead to the routes below.
pub fn is_part(path: &str) -> bool {
    path == "/app" || path.starts_with("/app/")
}

/// `/app/` is the page, and the files are next to it.
pub fn routes(folder: &Path) -> Router<Shared> {
    // Without the slash, the links on the page would lead nowhere.
    Router::new()
        .route("/app", get(|| async { Redirect::permanent("/app/") }))
        .route("/app/", get(page))
        .route("/app/logo.svg", get(logo))
        .nest_service("/app/files", ServeDir::new(folder))
}

async fn logo() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "image/svg+xml")], LOGO)
}

async fn page(State(context): State<Shared>, headers: HeaderMap) -> Result<Html<String>, Problem> {
    let folder = context.app_dir.clone().unwrap_or_default();
    let newest = tokio::task::spawn_blocking(move || newest(folder))
        .await
        .map_err(|error| Problem::internal(&error))?;
    let host = headers
        .get(header::HOST)
        .and_then(|host| host.to_str().ok())
        // It becomes part of the page.
        .filter(|host| {
            host.chars()
                .all(|c| c.is_ascii_alphanumeric() || ".:-".contains(c))
        })
        .unwrap_or_default();
    let content = match newest {
        // Only one link, so that an updater cannot choose an old version.
        Some((file, version)) => format!(
            "<p>Version {version}</p>\n<p><a href=\"/app/files/{file}\">Download</a></p>\n\
             <p><a href=\"obtainium://add/https://{}/app/\">Add to Obtainium</a></p>",
            host,
        ),
        None => "<p>No version has been published yet.</p>".into(),
    };
    Ok(Html(format!(
        "<!doctype html>\n<html lang=\"en\">\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width\">\n<title>Pinhole</title>\n\
         <link rel=\"icon\" type=\"image/svg+xml\" href=\"/app/logo.svg\">\n\
         <style>body {{ font: 18px system-ui; margin: 2rem }} a {{ line-height: 2.5 }}</style>\n\
         <img src=\"/app/logo.svg\" width=\"96\" height=\"96\" alt=\"\">\n<h1>Pinhole</h1>\n{content}\n</html>\n"
    )))
}

/// The file with the highest version, and that version.
fn newest(folder: PathBuf) -> Option<(String, String)> {
    let versions = std::fs::read_dir(folder).ok()?.filter_map(|entry| {
        let file = entry.ok()?.file_name().into_string().ok()?;
        let version = file.strip_prefix(NAME)?.strip_suffix(".apk")?.to_owned();
        let numbers = version
            .split('.')
            .map(str::parse)
            .collect::<Result<Vec<u32>, _>>();
        Some((numbers.ok()?, file, version))
    });
    versions.max().map(|(_, file, version)| (file, version))
}
