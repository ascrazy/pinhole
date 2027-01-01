//! Whether there is a newer version of the app. It is offered rarely, because there can be several a day, and only
//! when the mapper comes to the app, so it never gets in the way of what they do. The settings always say it.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    thread,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use ureq::Agent;

use crate::{
    cache,
    local::now_ms,
    server::{VERSION, download_page},
    worker::{News, Tell},
};

const HOUR: i64 = 60 * 60 * 1000;
/// How long a version is good enough, and how long the app is quiet after an answer.
const PATIENCE: i64 = 7 * 24 * HOUR;
/// How often to look for a newer one, at most.
const PAUSE: i64 = 6 * HOUR;
/// Whoever was away for less only chose photos or signed in, and goes on with that.
const AWAY: i64 = HOUR / 2;

/// For trying things out: an app that is not for a real server then offers this version at every start.
const PRETENDED: Option<&str> = option_env!("PINHOLE_NEWEST");

/// What the page with the app says about it.
#[derive(Deserialize)]
struct Latest {
    version: String,
}

/// What this phone remembers, all times in milliseconds.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Known {
    installed: String,
    /// When this version was here for the first time, or when the mapper answered the offer.
    quiet_since: i64,
    newest: Option<String>,
    looked_at: i64,
}

impl Known {
    /// Notices an update, and a clock that was wrong.
    fn settle(&mut self, installed: &str, now: i64) {
        if self.installed != installed || self.quiet_since > now {
            installed.clone_into(&mut self.installed);
            self.quiet_since = now;
        }
        self.looked_at = if self.looked_at > now {
            0
        } else {
            self.looked_at
        };
    }

    fn newer(&self) -> Option<&str> {
        let newest = self.newest.as_deref()?;
        (numbers(newest)? > numbers(&self.installed)?).then_some(newest)
    }

    fn is_due(&self, now: i64) -> bool {
        now - self.quiet_since >= PATIENCE
    }
}

/// `0.2.169` in a form that can be compared. An app from a branch has the number of the release that it started from,
/// with more behind it.
fn numbers(version: &str) -> Option<Vec<u32>> {
    let release = version.split('-').next()?;
    release.split('.').map(|part| part.parse().ok()).collect()
}

/// Asks which version can be downloaded at this page.
fn latest(page: &str) -> Option<String> {
    let agent: Agent = Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .into();
    let answer = agent.get(format!("{page}latest.json")).call().ok()?;
    let latest: Latest = serde_json::from_reader(answer.into_body().into_reader()).ok()?;
    numbers(&latest.version).map(|_| latest.version)
}

struct Inner {
    file: PathBuf,
    page: String,
    known: Mutex<Known>,
    tell: Tell,
}

impl Inner {
    /// Changes what is known, saves it, and tells if there is a newer version.
    fn change(&self, offers: bool, change: impl FnOnce(&mut Known)) {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut known);
        cache::write_json(&self.file, &*known);
        if let Some(version) = known.newer() {
            (self.tell)(News::Newer {
                version: version.to_owned(),
                is_offered: offers && known.is_due(now_ms()),
            });
        }
    }
}

/// Looks for newer versions while the app is used. Does nothing in an app that was never released.
pub struct Updates {
    inner: Option<Arc<Inner>>,
    left_at: Option<i64>,
}

impl Updates {
    pub fn start(files: &Path, tell: &Tell) -> Self {
        if let (None, Some(version)) = (VERSION, PRETENDED) {
            tell(News::Newer {
                version: version.to_owned(),
                is_offered: true,
            });
        }
        Self::of(VERSION, &download_page(), files, tell)
    }

    fn of(installed: Option<&str>, page: &str, files: &Path, tell: &Tell) -> Self {
        let inner = installed.map(|installed| {
            let file = files.join("update.json");
            let known = fs::read(&file).ok();
            let known = known.and_then(|known| serde_json::from_slice(&known).ok());
            let mut known: Known = known.unwrap_or_default();
            known.settle(installed, now_ms());
            Arc::new(Inner {
                file,
                page: page.to_owned(),
                known: Mutex::new(known),
                tell: Arc::clone(tell),
            })
        });
        let updates = Self {
            inner,
            left_at: None,
        };
        updates.look();
        updates
    }

    /// Whether the app is on the screen.
    pub fn visible(&mut self, is_visible: bool) {
        if !is_visible {
            self.left_at = Some(now_ms());
        } else if let Some(left_at) = self.left_at.take()
            && now_ms() - left_at >= AWAY
        {
            self.look();
        }
    }

    /// The mapper has answered the offer, whatever they said.
    pub fn answered(&self) {
        if let Some(inner) = &self.inner {
            inner.change(false, |known| known.quiet_since = now_ms());
        }
    }

    /// Offers what is known already. What this finds now is for the next time: an offer that comes while the mapper
    /// has begun to do something would be in the way.
    fn look(&self) {
        let Some(inner) = &self.inner else { return };
        let mut is_time = false;
        inner.change(true, |known| {
            is_time = now_ms() - known.looked_at >= PAUSE;
        });
        if !is_time {
            return;
        }
        let inner = Arc::clone(inner);
        thread::spawn(move || {
            // Without a connection, it is tried again the next time.
            if let Some(newest) = latest(&inner.page) {
                inner.change(false, |known| {
                    known.newest = Some(newest);
                    known.looked_at = now_ms();
                });
            }
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::mpsc::{Receiver, channel},
    };

    use super::*;

    const LONG: Duration = Duration::from_secs(10);

    /// A page with the app that answers this once.
    fn page(answer: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let answer = format!(
            "HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{answer}",
            answer.len()
        );
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 2000];
            let length = stream.read(&mut request).unwrap();
            assert!(request[..length].starts_with(b"GET /app/latest.json "));
            stream.write_all(answer.as_bytes()).unwrap();
        });
        format!("http://{address}/app/")
    }

    fn listener() -> (Tell, Receiver<News>) {
        let (tell, heard) = channel();
        (Arc::new(move |news| tell.send(news).unwrap()), heard)
    }

    fn newer(version: &str, is_offered: bool) -> News {
        News::Newer {
            version: version.into(),
            is_offered,
        }
    }

    /// As if this was saved some days ago.
    fn saved(files: &Path, installed: &str, newest: &str, days: i64) {
        let then = now_ms() - days * 24 * HOUR;
        let known = Known {
            installed: installed.into(),
            quiet_since: then,
            newest: Some(newest.into()),
            looked_at: now_ms(),
        };
        cache::write_json(&files.join("update.json"), &known);
    }

    #[test]
    fn versions_are_compared_by_their_numbers() {
        let is_newer = |newest: &str, installed: &str| {
            let known = Known {
                installed: installed.into(),
                newest: Some(newest.into()),
                ..Known::default()
            };
            known.newer().is_some()
        };
        assert!(is_newer("0.2.1000", "0.2.999") && is_newer("0.3.1", "0.2.169"));
        assert!(!is_newer("0.2.169", "0.2.169") && !is_newer("0.2.168", "0.2.169"));
        // From a branch.
        assert!(is_newer("0.2.170", "0.2.169-dev.1a2b3c4d"));
        assert!(!is_newer("0.2.169", "0.2.169-dev.1a2b3c4d"));
        assert!(!is_newer("<b>", "0.2.169") && !is_newer("", "0.2.169"));
    }

    #[test]
    fn a_new_version_is_found_but_not_offered_at_once() {
        let files = tempfile::tempdir().unwrap();
        let (tell, heard) = listener();
        saved(files.path(), "0.2.1", "0.2.1", 30);
        let file = files.path().join("update.json");
        let mut known: Known = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        known.looked_at = 0;
        cache::write_json(&file, &known);
        let start = |page: &str| Updates::of(Some("0.2.1"), page, files.path(), &tell);
        start(&page(r#"{"version":"0.2.2","more":1}"#));
        assert_eq!(heard.recv_timeout(LONG), Ok(newer("0.2.2", false)));
        // The next start knows it, and asks nobody.
        let updates = start("http://127.0.0.1:1/app/");
        assert_eq!(heard.try_recv(), Ok(newer("0.2.2", true)));
        updates.answered();
        assert_eq!(heard.try_recv(), Ok(newer("0.2.2", false)));
        start("http://127.0.0.1:1/app/");
        assert_eq!(heard.try_recv(), Ok(newer("0.2.2", false)));
    }

    #[test]
    fn a_version_is_good_enough_for_a_week() {
        for (days, is_offered) in [(6, false), (8, true)] {
            let files = tempfile::tempdir().unwrap();
            let (tell, heard) = listener();
            saved(files.path(), "0.2.1", "0.2.9", days);
            let start = |installed| Updates::of(Some(installed), "", files.path(), &tell);
            start("0.2.1");
            assert_eq!(heard.try_recv(), Ok(newer("0.2.9", is_offered)), "{days}");
            // After an update, a new week begins, also if there is a newer one already.
            start("0.2.5");
            assert_eq!(heard.try_recv(), Ok(newer("0.2.9", false)));
            start("0.2.9");
            assert!(heard.try_recv().is_err());
        }
    }

    #[test]
    fn only_whoever_was_away_gets_an_offer() {
        let files = tempfile::tempdir().unwrap();
        let (tell, heard) = listener();
        saved(files.path(), "0.2.1", "0.2.9", 8);
        let mut updates = Updates::of(Some("0.2.1"), "", files.path(), &tell);
        assert!(heard.try_recv().is_ok());
        updates.visible(true);
        updates.visible(false);
        updates.visible(true);
        assert!(heard.try_recv().is_err());
        updates.left_at = Some(now_ms() - AWAY);
        updates.visible(true);
        assert_eq!(heard.try_recv(), Ok(newer("0.2.9", true)));
    }

    #[test]
    fn a_clock_that_was_wrong_does_not_silence_it_for_good() {
        let mut known = Known {
            installed: "0.2.1".into(),
            quiet_since: 9 * PATIENCE,
            looked_at: 9 * PATIENCE,
            newest: None,
        };
        known.settle("0.2.1", 1000);
        assert_eq!((known.quiet_since, known.looked_at), (1000, 0));
    }

    #[test]
    fn what_is_no_version_is_ignored() {
        for answer in ["<html>", "{}", r#"{"version":"<b>"}"#] {
            assert_eq!(latest(&page(answer)), None, "{answer}");
        }
    }
}
