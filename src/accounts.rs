//! Signing in with OpenStreetMap, by invitation.
//!
//! 1. The app makes a secret and opens our start page with its hash, the challenge.
//! 2. We send the browser to OpenStreetMap, which sends it back with a code.
//! 3. We exchange that for a token, which never leaves the server, and send the browser to the app
//!    with a code of our own.
//! 4. The app exchanges our code and its secret for a session. Another app that catches the way
//!    back has no use for the code alone.

use std::{fs, io, sync::Arc, time::Duration};

use anyhow::Context;
use sha2::{Digest, Sha256};
use sqlx::SqliteConnection;
use uuid::Uuid;

use crate::{
    app::{self, millis, new_id},
    config::Config,
    osm::{
        Client, TOKEN_FILE,
        login::{Login, Mapper, challenge},
    },
    store::{Store, Tx, users},
    vault::Vault,
};

const MINUTE: Duration = Duration::from_secs(60);
/// How long someone can stay on OpenStreetMap's page, for example to create an account there.
const LOGIN: Duration = Duration::from_secs(60 * 60);
/// How long the way back to the app can take.
const CODE: Duration = Duration::from_secs(5 * 60);
/// A phone that is not used for this long has to sign in again.
const SESSION: Duration = Duration::from_secs(180 * 24 * 60 * 60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// More sign-ins at once are no people. The oldest are dropped, so that a flood of them neither fills
/// the disk nor keeps out someone who starts now.
const MOST_LOGINS: u32 = 10_000;

pub struct Accounts {
    store: Arc<Store>,
    vault: Vault,
    login: Option<Login<Client>>,
}

/// Why nobody was signed in.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("signing in is not set up on this server")]
    NotSetUp,
    #[error("this sign-in is not valid any more")]
    Expired,
    #[error("access was not allowed")]
    Denied,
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
        let login = match (&config.osm_url, &config.osm_client_id, &config.public_url) {
            (Some(site), Some(client_id), Some(url)) => {
                let redirect = format!("{}/auth/callback", url.trim_end_matches('/'));
                Some(Login::new(
                    site,
                    client_id.trim(),
                    &redirect,
                    Client::new()?,
                ))
            }
            _ => None,
        };
        Ok(Self {
            vault: Vault::open(store.dir())?,
            store,
            login,
        })
    }

    pub fn is_set_up(&self) -> bool {
        self.login.is_some()
    }

    fn login(&self) -> Result<&Login<Client>, Error> {
        self.login.as_ref().ok_or(Error::NotSetUp)
    }

    /// Where to send the browser of someone who wants to sign in.
    pub async fn start(&self, app_challenge: &str, now: i64) -> Result<String, Error> {
        let login = self.login()?;
        let (state, verifier) = (secret(), secret());
        let mut tx = self.store.write().await?;
        users::tidy(&mut tx, now, now - millis(SESSION), MOST_LOGINS).await?;
        let expires_at = now + millis(LOGIN);
        users::add_login(&mut tx, &hash(&state), app_challenge, &verifier, expires_at).await?;
        tx.commit().await?;
        Ok(login.page(&state, &verifier, &state))
    }

    /// Takes in someone who comes back from OpenStreetMap, and returns the code for the app.
    /// Without a code from there, they refused.
    pub async fn arrive(&self, state: &str, code: Option<&str>, now: i64) -> Result<String, Error> {
        let login = self.login()?;
        let mut tx = self.store.write().await?;
        let known = users::take_login(&mut tx, &hash(state), now).await?;
        tx.commit().await?;
        let (app_challenge, verifier) = known.ok_or(Error::Expired)?;
        let code = code.ok_or(Error::Denied)?;
        let remote = |error: crate::remote::RemoteError| Error::Remote(error.detail);
        let token = login.tokens(code, &verifier).await.map_err(remote)?.access;
        let mapper = login.owner(&token).await.map_err(remote)?;

        let mut tx = self.store.write().await?;
        if !users::use_invite(&mut tx, mapper.id, &mapper.name).await? {
            drop(tx);
            // A permission to edit that nobody needs.
            if let Err(error) = login.revoke(&token).await {
                tracing::warn!(detail = error.detail, "could not give back a token");
            }
            return Err(Error::NotInvited(mapper.name));
        }
        let user_id = self.put(&mut tx, &mapper, &token, now).await?;
        let code = secret();
        let expires_at = now + millis(CODE);
        users::add_code(&mut tx, &hash(&code), &app_challenge, &user_id, expires_at).await?;
        tx.commit().await?;
        Ok(code)
    }

    /// Creates or updates an account, and returns its ID.
    async fn put(
        &self,
        tx: &mut Tx,
        mapper: &Mapper,
        token: &str,
        now: i64,
    ) -> anyhow::Result<String> {
        let id = users::put(tx, &new_id(), mapper.id, &mapper.name, now).await?;
        users::set_token(tx, &id, &self.vault.seal(&id, token)?).await?;
        Ok(id)
    }

    /// Gives the app its session.
    pub async fn finish(&self, code: &str, verifier: &str, now: i64) -> Result<SignedIn, Error> {
        let mut tx = self.store.write().await?;
        let known = users::take_code(&mut tx, &hash(code), now).await?;
        let known = known.filter(|(expected, _)| *expected == challenge(verifier));
        let user = match &known {
            Some((_, user_id)) => users::get(&mut tx, user_id).await?,
            None => None,
        };
        let Some(user) = user else {
            // A code that was tried with a wrong secret is gone, too.
            tx.commit().await?;
            return Err(Error::Expired);
        };
        let token = secret();
        users::add_session(&mut tx, &hash(&token), &user.id, now).await?;
        tx.commit().await?;
        Ok(SignedIn {
            token,
            osm_id: user.osm_id,
            name: user.name,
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

    /// Signs out one phone. The others need the OpenStreetMap token, so it stays.
    pub async fn sign_out(&self, token: &str) -> sqlx::Result<()> {
        let mut tx = self.store.write().await?;
        users::end_session(&mut tx, &hash(token)).await?;
        tx.commit().await
    }

    /// Deletes everything about someone, and gives their OpenStreetMap token back. Two things stay:
    /// the invitation, and for 24 hours how many photos were read for that OpenStreetMap account.
    pub async fn delete(&self, user_id: &str) -> app::Result<()> {
        let token = self.token(user_id).await?;
        app::delete_account(&self.store, user_id).await?;
        if let (Some(login), Some((token, _))) = (&self.login, token)
            && let Err(error) = login.revoke(&token).await
        {
            tracing::warn!(detail = error.detail, "could not give back a token");
        }
        Ok(())
    }

    /// Someone's OpenStreetMap token, and how it is stored. None if they have to sign in again.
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

    /// Remembers that a token does not work.
    pub async fn refused(&self, user_id: &str, sealed: &[u8]) -> sqlx::Result<()> {
        let mut tx = self.store.write().await?;
        users::drop_token(&mut tx, user_id, sealed).await?;
        tx.commit().await
    }

    /// Before there were accounts, one mapper's token was in a file, and all walks were theirs.
    /// They get an account with those walks, and an invitation. Without the file, nothing happens.
    pub async fn adopt(&self, site: &str, now: i64) -> anyhow::Result<Option<(String, u64)>> {
        let path = self.store.dir().join(TOKEN_FILE);
        let token = match fs::read_to_string(&path) {
            Ok(token) => token,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(error).with_context(|| format!("cannot read {}", path.display()));
            }
        };
        let token = token.trim();
        let mapper = Login::new(site, "", "", Client::new()?)
            .owner(token)
            .await
            .map_err(|error| anyhow::anyhow!("whose token is it? {}", error.detail))?;
        let mut tx = self.store.write().await?;
        users::invite(&mut tx, &mapper.name, now).await?;
        users::use_invite(&mut tx, mapper.id, &mapper.name).await?;
        let id = self.put(&mut tx, &mapper, token, now).await?;
        let walks = users::claim_walks(&mut tx, &id).await?;
        tx.commit().await?;
        // Only now is it safe in the database.
        fs::remove_file(&path)?;
        Ok(Some((mapper.name, walks)))
    }

    /// Tries [`Self::adopt`] until it is clear whose walks they are.
    pub async fn adopt_soon(self: Arc<Self>, site: String, then: Arc<tokio::sync::Notify>) {
        loop {
            match self.adopt(&site, app::now()).await {
                Ok(None) => return,
                Ok(Some((name, walks))) => {
                    tracing::info!(name, walks, "the existing walks have an owner now");
                    then.notify_one();
                    return;
                }
                Err(error) => {
                    tracing::error!(
                        error = format!("{error:#}"),
                        "the existing walks wait for their owner"
                    );
                }
            }
            tokio::time::sleep(MINUTE).await;
        }
    }
}
