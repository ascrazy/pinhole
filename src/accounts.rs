//! Who may use Pinhole AI, by invitation. See docs/publishing.md.
//!
//! Someone signs in with OpenStreetMap on their phone, which gets a permission to edit in their name and keeps it.
//! With that comes a note, signed by OpenStreetMap, that says who they are. The phone shows us only the note, and
//! gets a session. The note is valid for two minutes, and contains the hash of a secret that the phone sends along,
//! so nobody else can use it.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::Context;
use pinhole_core::identity::{self, Expected, Keys};
use sha2::{Digest, Sha256};
use sqlx::SqliteConnection;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::{
    app::{self, millis, new_id},
    config::Config,
    osm::{
        Client,
        login::{Login, challenge},
    },
    remote,
    store::{Store, users},
    vault::Vault,
};

/// A phone that is not used for this long has to sign in again.
const SESSION: Duration = Duration::from_secs(180 * 24 * 60 * 60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// How long OpenStreetMap's public keys count, and how soon to ask for them again if a note does not fit.
const KEYS: Duration = Duration::from_secs(60 * 60);
const NEW_KEYS: Duration = Duration::from_secs(60);

pub struct Accounts {
    store: Arc<Store>,
    vault: Vault,
    issuer: Option<Issuer>,
}

/// OpenStreetMap, as the one who says who someone is.
struct Issuer {
    site: String,
    client_id: String,
    http: reqwest::Client,
    keys: Mutex<Option<(Instant, Arc<Keys>)>>,
}

/// Why nobody was signed in.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("signing in is not set up on this server")]
    NotSetUp,
    /// It is too old, for another app, or not from OpenStreetMap.
    #[error("this sign-in is not valid any more")]
    Expired,
    #[error("{0} is not invited")]
    NotInvited(String),
    #[error("OpenStreetMap did not answer as expected: {0}")]
    Remote(String),
    #[error("internal error")]
    Internal(#[from] anyhow::Error),
}

impl From<sqlx::Error> for Error {
    fn from(error: sqlx::Error) -> Self {
        Self::Internal(error.into())
    }
}

/// A new session. The token is not stored anywhere else.
pub struct SignedIn {
    pub token: String,
    pub osm_id: i64,
    pub name: String,
}

impl Issuer {
    /// Only to give back a token from before.
    fn login(&self) -> anyhow::Result<Login<Client>> {
        let client = Client::new()?;
        Ok(Login::new(&self.site, &self.client_id, "", client))
    }

    /// The public keys, if they are not older than this.
    async fn keys(&self, longest: Duration) -> Result<Arc<Keys>, Error> {
        // Whoever comes at the same time waits for the same answer.
        let mut known = self.keys.lock().await;
        if let Some((read_at, keys)) = &*known
            && read_at.elapsed() < longest
        {
            return Ok(Arc::clone(keys));
        }
        let request = self
            .http
            .get(format!("{}/oauth2/discovery/keys", self.site));
        let answer = remote::bytes(request).await;
        let answer = answer.map_err(|error| Error::Remote(error.detail))?;
        let keys = serde_json::from_slice(&answer);
        let keys: Keys = keys.map_err(|error| Error::Remote(error.to_string()))?;
        let keys = Arc::new(keys);
        *known = Some((Instant::now(), Arc::clone(&keys)));
        Ok(keys)
    }

    /// Whom a note is about: their number and their name.
    async fn read(&self, id_token: &str, secret: &str, now: i64) -> Result<(i64, String), Error> {
        let nonce = challenge(secret);
        let expected = Expected {
            issuer: &self.site,
            client_id: &self.client_id,
            nonce: &nonce,
            now: now / 1000,
        };
        let mut found = identity::verify(id_token, &*self.keys(KEYS).await?, &expected);
        if found.is_none() {
            // It may have new ones.
            found = identity::verify(id_token, &*self.keys(NEW_KEYS).await?, &expected);
        }
        let identity = found.ok_or(Error::Expired)?;
        let osm_id = identity.subject.parse().ok();
        osm_id
            .zip(identity.name)
            .ok_or_else(|| Error::Remote("the note does not say who it is about".into()))
    }
}

fn hash(secret: &str) -> String {
    let digest = Sha256::digest(secret);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 244 random bits.
fn secret() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// Whether a server is only for development: not public, and without a site or with a stand-in for it
/// on this computer.
pub fn is_for_development(config: &Config) -> bool {
    let is_local = |site: &String| {
        let host = site.strip_prefix("http://").unwrap_or_default();
        let host = host.split(['/', ':']).next().unwrap_or_default();
        matches!(host, "127.0.0.1" | "localhost")
    };
    !config.public && config.osm_url.as_ref().is_none_or(is_local)
}

/// A session without signing in, for development. Without a name, it belongs to a made-up mapper, who
/// gets the walks without an owner. The token for OpenStreetMap is a made-up one: `fake`.
pub async fn dev_session(
    db: &mut SqliteConnection,
    vault: &Vault,
    name: Option<&str>,
) -> anyhow::Result<String> {
    let (token, now) = (secret(), app::now());
    let id = match name {
        Some(name) => {
            let id = users::by_name(db, name).await?;
            id.with_context(|| format!("{name} has never signed in here"))?
        }
        None => {
            users::invite(db, "Developer", now).await?;
            users::use_invite(db, 1, "Developer").await?;
            let id = users::put(db, &new_id(), 1, "Developer", now).await?;
            users::claim_walks(db, &id).await?;
            id
        }
    };
    users::set_token(db, &id, &vault.seal(&id, "fake")?).await?;
    users::add_session(db, &hash(&token), &id, now).await?;
    Ok(token)
}

impl Accounts {
    pub fn new(store: Arc<Store>, config: &Config) -> anyhow::Result<Self> {
        let issuer = match (&config.osm_url, &config.osm_client_id) {
            (Some(site), Some(client_id)) => Some(Issuer {
                site: site.trim_end_matches('/').to_owned(),
                client_id: client_id.trim().to_owned(),
                http: remote::osm_client(Duration::from_secs(30))?,
                keys: Mutex::default(),
            }),
            _ => None,
        };
        Ok(Self {
            vault: Vault::open(store.dir())?,
            store,
            issuer,
        })
    }

    pub fn is_set_up(&self) -> bool {
        self.issuer.is_some()
    }

    /// Lets someone in with a note that OpenStreetMap has signed, if they are invited.
    pub async fn introduce(
        &self,
        id_token: &str,
        secret: &str,
        now: i64,
    ) -> Result<SignedIn, Error> {
        let issuer = self.issuer.as_ref().ok_or(Error::NotSetUp)?;
        let (osm_id, name) = issuer.read(id_token, secret, now).await?;
        let mut tx = self.store.write().await?;
        if !users::use_invite(&mut tx, osm_id, &name).await? {
            return Err(Error::NotInvited(name));
        }
        users::tidy(&mut tx, now - millis(SESSION)).await?;
        let user_id = users::put(&mut tx, &new_id(), osm_id, &name, now).await?;
        let token = self::secret();
        users::add_session(&mut tx, &hash(&token), &user_id, now).await?;
        tx.commit().await?;
        Ok(SignedIn {
            token,
            osm_id,
            name,
        })
    }

    /// The user of a session, or None if it is over or they are not invited any more.
    pub async fn user(&self, token: &str, now: i64) -> sqlx::Result<Option<String>> {
        let token = hash(token);
        let found = {
            let mut tx = self.store.read().await?;
            users::of_session(&mut tx, &token, now - millis(SESSION)).await?
        };
        let Some((user_id, used_at)) = found else {
            return Ok(None);
        };
        if used_at < now - millis(DAY) {
            let mut tx = self.store.write().await?;
            users::touch_session(&mut tx, &token, now).await?;
            tx.commit().await?;
        }
        Ok(Some(user_id))
    }

    /// Signs out one phone.
    pub async fn sign_out(&self, token: &str) -> sqlx::Result<()> {
        let mut tx = self.store.write().await?;
        users::end_session(&mut tx, &hash(token)).await?;
        tx.commit().await
    }

    /// Deletes everything about someone, and gives back their OpenStreetMap token, if there still is one. Two things stay:
    /// the invitation, and for 24 hours how many photos were read for that OpenStreetMap account.
    pub async fn delete(&self, user_id: &str) -> app::Result<()> {
        let token = self.token(user_id).await?;
        app::delete_account(&self.store, user_id).await?;
        if let (Some(issuer), Some((token, _))) = (&self.issuer, token)
            && let Ok(login) = issuer.login()
            && let Err(error) = login.revoke(&token).await
        {
            tracing::warn!(detail = error.detail, "could not give back a token");
        }
        Ok(())
    }

    /// Someone's OpenStreetMap token from before phones published themselves, and how it is stored. None if there is
    /// none that works.
    pub async fn token(&self, user_id: &str) -> sqlx::Result<Option<(String, Vec<u8>)>> {
        let sealed = {
            let mut tx = self.store.read().await?;
            users::token(&mut tx, user_id).await?
        };
        let Some(sealed) = sealed else {
            return Ok(None);
        };
        match self.vault.unseal(user_id, &sealed) {
            Some(token) => Ok(Some((token, sealed))),
            None => {
                // The key is another one, for example after a backup was restored.
                self.refused(user_id, &sealed).await?;
                Ok(None)
            }
        }
    }

    /// Ends someone's token at OpenStreetMap, and then deletes it. Without an answer from there, it stays for the
    /// next try.
    pub async fn give_back(&self, user_id: &str) -> sqlx::Result<()> {
        let Some((token, sealed)) = self.token(user_id).await? else {
            return Ok(());
        };
        let login = self.issuer.as_ref().and_then(|issuer| issuer.login().ok());
        let Some(login) = login else {
            return Ok(());
        };
        match login.revoke(&token).await {
            Err(error) if error.status.is_none_or(|status| status >= 500) => {
                tracing::warn!(detail = error.detail, "could not give back a token");
                Ok(())
            }
            // If it is refused, there is nothing left to end.
            _ => self.refused(user_id, &sealed).await,
        }
    }

    /// Remembers that a token does not work.
    pub async fn refused(&self, user_id: &str, sealed: &[u8]) -> sqlx::Result<()> {
        let mut tx = self.store.write().await?;
        users::drop_token(&mut tx, user_id, sealed).await?;
        tx.commit().await
    }
}
