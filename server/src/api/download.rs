//! The phone app's own page: the newest APK, for a browser or for an updater like Obtainium.

use std::path::{Path, PathBuf};

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
    routing::get,
};
use serde_json::json;
use tower_http::services::ServeDir;

use super::{Shared, error::Problem};

const NAME: &str = "pinhole-";
/// `{{android}}` stands for what [`page`] knows about the newest version.
const PAGE: &str = include_str!("../../../site/app.html");
/// What replaces it, if there is a version. deploy/build-site.sh uses it too.
const ANDROID: &str = include_str!("../../../site/android.html");
const LOGO: &str = include_str!("../../../favicon.svg");

/// `/app/` is the page, and the files are next to it.
pub(crate) fn routes(folder: &Path) -> Router<Shared> {
    // Without the slash, the links on the page would lead nowhere.
    Router::new()
        .route("/app", get(|| async { Redirect::permanent("/app/") }))
        .route("/app/", get(page))
        .route("/app/latest.json", get(latest))
        .route("/app/logo.svg", get(logo))
        .nest_service("/app/files", ServeDir::new(folder))
}

pub(crate) async fn logo() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "image/svg+xml")], LOGO)
}

async fn offered(context: &Shared) -> Result<Option<String>, Problem> {
    let folder = context.app_dir.clone().unwrap_or_default();
    tokio::task::spawn_blocking(move || newest(folder))
        .await
        .map_err(|error| Problem::internal(&error))
}

/// The app asks for it, to offer an update.
async fn latest(State(context): State<Shared>) -> Result<Response, Problem> {
    Ok(match offered(&context).await? {
        Some(version) => Json(json!({ "version": version })).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    })
}

async fn page(State(context): State<Shared>, headers: HeaderMap) -> Result<Html<String>, Problem> {
    let newest = offered(&context).await?;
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
        // Only one link to a file, so that an updater cannot choose an old version.
        Some(version) => ANDROID
            .trim_end()
            .replace("{{version}}", &version)
            .replace("{{host}}", host),
        None => "<p>No version has been published yet.</p>".into(),
    };
    Ok(Html(PAGE.replace("{{android}}", &content)))
}

/// The highest version that there is a file of. An app from a branch has the number of the
/// release that it started from, so it counts as newer than that one, and the last one built wins.
fn newest(folder: PathBuf) -> Option<String> {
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
        Some(((numbers, branch.is_some(), built), version))
    });
    versions.max().map(|(_, version)| version)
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
        let offered = || newest(dir.path().to_owned());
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
