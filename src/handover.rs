//! How edits get on that phones handed over, before they sent them themselves. The server still finishes those,
//! and accepts no new ones. See docs/publishing.md.

use pinhole_core::edit::Fate;

use crate::{
    app::{Error, Result},
    osm,
    store::{Store, Tx, sending},
};

/// How an edit gets on. Its ID is random, and only the phone knows it that made it, so that is all it takes to ask.
pub async fn fate(store: &Store, id: &str, site: Option<&str>) -> Result<Fate> {
    let mut tx = store.read().await?;
    let fate = fate_in(&mut tx, id, site).await?;
    fate.ok_or(Error::NoHandover)
}

pub async fn fate_in(tx: &mut Tx, id: &str, site: Option<&str>) -> Result<Option<Fate>> {
    let progress = sending::progress(tx, id).await?;
    Ok(progress.map(|progress| {
        if progress.is_sent {
            Fate::Sent {
                object: progress.object,
                url: progress
                    .object
                    .zip(site)
                    .map(|(object, site)| osm::page(site, object)),
                now: progress.now,
                changeset: progress.changeset,
            }
        } else if progress.is_withdrawn {
            Fate::Back {
                why: progress.problem.unwrap_or_else(|| "changed".into()),
                now: progress.now,
            }
        } else {
            Fate::Waiting {
                problem: progress.problem,
            }
        }
    }))
}
