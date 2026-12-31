//! Which phones may use Pinhole AI: those with our app, on an Android that nobody has changed. Each has a budget
//! once, and nobody has to say who they are. See docs/activation.md.

use std::sync::Arc;

use base64::{Engine, prelude::BASE64_STANDARD};
use pinhole_protocol::Activate;
use sha2::{Digest, Sha256};
use sqlx::SqliteConnection;
use uuid::Uuid;

use crate::{
    app,
    attestation::{self, APP, Challenges, Expected, Flaw, Revoked, bound, hexadecimal},
    config::Config,
    store::{
        Store,
        devices::{self, Device},
    },
};

/// Android's number has 16 digits. This leaves some room.
const LONGEST_ID: usize = 64;

/// Why Pinhole AI was not turned on.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("this server does not know our app")]
    NotSetUp,
    #[error("that took too long; ask for another challenge")]
    Late,
    #[error("this is not how a phone asks")]
    Malformed,
    #[error("this phone cannot be accepted: {0}")]
    Flawed(#[from] Flaw),
    #[error("Google's list of revoked keys cannot be reached")]
    Unreachable,
    #[error("internal error")]
    Internal(#[from] anyhow::Error),
}

impl From<sqlx::Error> for Error {
    fn from(error: sqlx::Error) -> Self {
        Self::Internal(error.into())
    }
}

pub struct Activation {
    store: Arc<Store>,
    challenges: Challenges,
    revoked: Revoked,
    signers: Vec<String>,
    /// An emulator has no secure hardware, so a server for development believes everyone.
    believes_everyone: bool,
}

impl Activation {
    pub fn new(store: Arc<Store>, config: &Config) -> anyhow::Result<Self> {
        Ok(Self {
            store,
            challenges: Challenges::new()?,
            revoked: Revoked::new()?,
            signers: config.app_signers.clone(),
            believes_everyone: config.is_for_development(),
        })
    }

    pub fn challenge(&self, now: i64) -> anyhow::Result<String> {
        self.challenges.issue(now)
    }

    /// Turns Pinhole AI on for a phone, and returns the token for it, which is not stored anywhere else.
    pub async fn activate(&self, asked: &Activate, now: i64) -> Result<String, Error> {
        if self.signers.is_empty() && !self.believes_everyone {
            return Err(Error::NotSetUp);
        }
        if asked.android_id.is_empty() || asked.android_id.len() > LONGEST_ID {
            return Err(Error::Malformed);
        }
        if !self.challenges.is_valid(&asked.challenge, now) {
            return Err(Error::Late);
        }
        if !self.believes_everyone {
            self.check(asked, now).await?;
        }
        let token = secret();
        let mut tx = self.store.write().await?;
        let phone = phone_hash(&asked.android_id);
        devices::activate(&mut tx, &phone, &hash(&token), now).await?;
        tx.commit().await?;
        Ok(token)
    }

    async fn check(&self, asked: &Activate, now: i64) -> Result<(), Error> {
        let chain = asked.certificates.iter();
        let chain: Result<Vec<_>, _> = chain.map(|text| BASE64_STANDARD.decode(text)).collect();
        let chain = chain.map_err(|_| Error::Malformed)?;
        let revoked = self.revoked.list().await.map_err(|error| {
            tracing::warn!(%error, "cannot get the list of revoked keys");
            Error::Unreachable
        })?;
        let expected = Expected {
            app: APP,
            signers: &self.signers,
            challenge: &bound(&asked.challenge, &asked.android_id),
            now: now / 1000,
            revoked: &revoked,
        };
        attestation::verify(&chain, &expected).map_err(|flaw| {
            // Nothing that says which phone it was.
            tracing::info!(%flaw, "a phone was not accepted");
            flaw.into()
        })
    }

    /// The phone with this token, if Pinhole AI is on there.
    pub async fn device(&self, token: &str) -> sqlx::Result<Option<Device>> {
        devices::of_token(&mut *self.store.read().await?, &hash(token)).await
    }
}

/// How a phone is known here. The number itself is not kept.
fn phone_hash(android_id: &str) -> String {
    hash(&format!("pinhole:{android_id}"))
}

fn hash(text: &str) -> String {
    hexadecimal(&Sha256::digest(text))
}

/// 244 random bits.
fn secret() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// A token for a made-up phone, for development.
pub async fn dev_token(db: &mut SqliteConnection) -> sqlx::Result<String> {
    let token = secret();
    devices::activate(db, &phone_hash("developer"), &hash(&token), app::now()).await?;
    Ok(token)
}
