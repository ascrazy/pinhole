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

const NAME: &str = "pinhole-";
const LOGO: &str = include_str!("../../favicon.svg");

/// `/app/` is the page, and the files are next to it.
pub(crate) fn routes(folder: &Path) -> Router<Shared> {
    // Without the slash, the links on the page would lead nowhere.
    Router::new()
        .route("/app", get(|| async { Redirect::permanent("/app/") }))
        .route("/app/", get(page))
        .route("/app/logo.svg", get(logo))
        .nest_service("/app/files", ServeDir::new(folder))
}

pub(crate) async fn logo() -> impl IntoResponse {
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

/// The file with the highest version, and that version. An app from a branch has the number of the
/// release that it started from, so it counts as newer than that one, and the last one built wins.
fn newest(folder: PathBuf) -> Option<(String, String)> {
    let versions = std::fs::read_dir(folder).ok()?.filter_map(|entry| {
        let entry = entry.ok()?;
        let file = entry.file_name().into_string().ok()?;
        let version = file.strip_prefix(NAME)?.strip_suffix(".apk")?.to_owned();
        let (release, branch) = match version.split_once("-dev.") {
            Some((release, commit)) => (release, Some(commit)),
            None => (version.as_str(), None),
        };
        // It becomes part of the page.
        if branch.is_some_and(|commit| !commit.chars().all(|c| c.is_ascii_hexdigit())) {
            return None;
        }
        let numbers = release
            .split('.')
            .map(str::parse)
            .collect::<Result<Vec<u32>, _>>()
            .ok()?;
        let built = entry.metadata().ok()?.modified().ok()?;
        Some(((numbers, branch.is_some(), built), file, version))
    });
    versions.max().map(|(_, file, version)| (file, version))
}

#[cfg(test)]
mod tests {
    use std::{
        fs::File,
        time::{Duration, SystemTime},
    };

    use super::*;

    #[test]
    fn offers_the_newest_app_also_from_a_branch() {
        let dir = tempfile::tempdir().expect("a folder");
        let offered = || newest(dir.path().to_owned()).map(|(_, version)| version);
        // The time only matters between apps from branches.
        for (version, built, expected) in [
            ("0.1.10", 5, "0.1.10"),
            ("0.1.9-dev.ffffffff", 6, "0.1.10"),
            ("0.1.10-dev.bbbbbbbb", 3, "0.1.10-dev.bbbbbbbb"),
            ("0.1.10-dev.aaaaaaaa", 4, "0.1.10-dev.aaaaaaaa"),
            ("0.1.11", 1, "0.1.11"),
            ("0.1.12-unsigned", 7, "0.1.11"),
            ("0.1.12-dev.<b>", 7, "0.1.11"),
        ] {
            let file =
                File::create(dir.path().join(format!("{NAME}{version}.apk"))).expect("a file");
            file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(built))
                .expect("a time");
            assert_eq!(offered().as_deref(), Some(expected), "after {version}");
        }
    }
}
