//! Gives the permissions back that mappers had given the server, before their phones published themselves. Each is
//! ended at OpenStreetMap first, and only then deleted here. Phones have others, which this does not touch.
//!
//! Someone's permission stays as long as the server still has to send something of theirs. See docs/publishing.md.

use std::{sync::Arc, time::Duration};

use crate::{
    accounts::Accounts,
    store::{Store, users},
};

/// How long to wait if some are left.
const PAUSE: Duration = Duration::from_secs(10 * 60);

/// Runs until none is left.
pub async fn run(store: Arc<Store>, accounts: Arc<Accounts>) {
    loop {
        match once(&store, &accounts).await {
            Ok(0) => return,
            Ok(left) => tracing::info!(
                left,
                "permissions that are still needed, or could not be ended"
            ),
            Err(error) => tracing::error!(%error, "cannot give permissions back"),
        }
        tokio::time::sleep(PAUSE).await;
    }
}

/// Gives back what can be given back now. Returns how many are left.
pub async fn once(store: &Store, accounts: &Accounts) -> sqlx::Result<i64> {
    let idle = users::with_idle_token(&mut *store.read().await?).await?;
    for user_id in idle {
        accounts.give_back(&user_id).await?;
    }
    users::count_tokens(&mut *store.read().await?).await
}
