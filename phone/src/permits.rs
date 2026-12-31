//! The mappers' permissions to edit in their name, which OpenStreetMap calls tokens. They stay on this phone, in
//! the system's safe place for secrets, one for each mapper. Nobody but OpenStreetMap ever gets one, and none is
//! in a log. See docs/publishing.md.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
    time::Duration,
};

use rune::credentials::{CredentialError, Credentials};

use crate::{
    osm::{Site, done},
    session::{self, Attempt},
};

const SERVICE: &str = "me.ascrazy.pinhole.openstreetmap";
/// Under this name, there are those that OpenStreetMap has yet to end.
const LEAVING: &str = "leaving";
/// How long to wait before asking again to end one. After that, the next start does it.
const PAUSES: [u64; 3] = [0, 2, 10];

pub struct Permits {
    credentials: Credentials,
    site: Site,
    files: PathBuf,
    turn: Mutex<()>,
    /// Those that OpenStreetMap has refused. Even if the phone could not delete one, it is not tried again.
    refused: Mutex<HashSet<String>>,
}

impl Permits {
    pub fn new(site: Site, credentials: Credentials, files: &Path) -> Self {
        Self {
            credentials,
            site,
            files: files.to_owned(),
            turn: Mutex::default(),
            refused: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The token of this mapper. None if they have to sign in, or if this phone cannot read it any more.
    pub fn of(&self, osm_id: i64) -> Option<String> {
        let refused = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        self.saved(osm_id).filter(|token| !refused.contains(token))
    }

    fn saved(&self, osm_id: i64) -> Option<String> {
        #[cfg(not(target_os = "android"))]
        if session::is_developer(osm_id)
            && let Ok(token) = std::env::var("PINHOLE_PERMIT")
        {
            return Some(token);
        }
        let account = session::folder(osm_id);
        let found = self.credentials.read_account(SERVICE, &account).ok()??;
        String::from_utf8(found.secret().to_vec()).ok()
    }

    pub fn save(&self, osm_id: i64, token: &str) -> Result<(), CredentialError> {
        let _turn = self.lock();
        // OpenStreetMap gives someone the same one again, so what was to end is wanted after all.
        let mut leaving = self.leaving();
        leaving.retain(|known| known != token);
        self.save_leaving(&leaving);
        let account = session::folder(osm_id);
        self.credentials
            .write_account(SERVICE, &account, token.as_bytes())
    }

    /// OpenStreetMap does not accept it any more. By now, there may be a newer one.
    pub fn is_over(&self, osm_id: i64, token: &str) {
        let _turn = self.lock();
        if self.saved(osm_id).as_deref() == Some(token) {
            self.delete(osm_id);
        }
        let mut refused = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        refused.insert(token.to_owned());
    }

    fn delete(&self, osm_id: i64) {
        #[expect(clippy::let_underscore_must_use, reason = "there may be none")]
        let _ = self
            .credentials
            .delete_account(SERVICE, &session::folder(osm_id));
    }

    fn leaving(&self) -> Vec<String> {
        let found = self.credentials.read_account(SERVICE, LEAVING);
        let found = found.ok().flatten();
        found
            .and_then(|found| serde_json::from_slice(found.secret()).ok())
            .unwrap_or_default()
    }

    /// Best effort. If it fails, the mapper can still end it on openstreetmap.org.
    fn save_leaving(&self, all: &[String]) {
        #[expect(clippy::let_underscore_must_use, reason = "see above")]
        let _ = if all.is_empty() {
            self.credentials.delete_account(SERVICE, LEAVING).map(drop)
        } else {
            let secret = serde_json::to_vec(all).unwrap_or_default();
            self.credentials.write_account(SERVICE, LEAVING, &secret)
        };
    }

    /// This phone does not edit for that mapper any more. Their token is ended at OpenStreetMap, now or once there
    /// is a connection.
    pub fn give_back(self: &Arc<Self>, osm_id: i64) {
        {
            let _turn = self.lock();
            if let Some(token) = self.of(osm_id) {
                let mut leaving = self.leaving();
                leaving.push(token);
                self.save_leaving(&leaving);
                self.delete(osm_id);
            }
        }
        self.end_all();
    }

    /// A token that only had to say who someone is has done that. It could not edit anything.
    pub fn leave(self: &Arc<Self>, token: String) {
        {
            let _turn = self.lock();
            let mut leaving = self.leaving();
            leaving.push(token);
            self.save_leaving(&leaving);
        }
        self.end_all();
    }

    /// Someone is about to sign in, for which there is an [`Attempt`] already. Returns once none is being ended any
    /// more, which could be the one that they get back.
    pub fn settle(&self) {
        drop(self.lock());
    }

    /// Ends what is left from before. Nobody waits for that. What does not work now is for the next time.
    pub fn end_all(self: &Arc<Self>) {
        let left = {
            let _turn = self.lock();
            self.leaving()
        };
        for token in left {
            let own = Arc::clone(self);
            thread::spawn(move || own.end(&token));
        }
    }

    fn end(&self, token: &str) {
        for pause in PAUSES {
            thread::sleep(Duration::from_secs(pause));
            let _turn = self.lock();
            // Someone who signs in right now can get the same one back, and needs it.
            if Attempt::is_running(&self.files) {
                return;
            }
            let mut leaving = self.leaving();
            if !leaving.iter().any(|known| known == token) {
                return;
            }
            let ended = done(self.site.login().revoke(token));
            // Without an answer, or if it has a problem, the next try may work.
            if ended.is_err_and(|error| error.status.is_none_or(|status| status >= 500)) {
                continue;
            }
            leaving.retain(|known| known != token);
            return self.save_leaving(&leaving);
        }
    }
}
