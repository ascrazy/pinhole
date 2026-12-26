//! Who changed what on the map. All of it is public, so reading it needs no token.

use std::time::Duration;

use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use osm_companion_api::{ObjectId, ObjectType, Tags};
use serde::{Deserialize, de::DeserializeOwned};
use tokio::sync::Semaphore;

use super::{Changed, Elements, Object, api, xml};
use crate::{
    places::Point,
    remote::{self, RemoteError},
};

/// How many changesets to ask for. OpenStreetMap gives at most 100 at once.
const PAGE: usize = 50;
/// About a metre, in degrees.
const METRE: f64 = 0.000_01;
/// How many old versions fit into one address.
const VERSIONS: usize = 300;

pub struct History {
    client: reqwest::Client,
    api: String,
    /// One request at a time, whoever asks. OpenStreetMap allows two, and the other one is for
    /// sending places, which has a history of its own.
    turn: Semaphore,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Changeset {
    pub id: i64,
    /// Whose it is. The oldest ones can be nobody's.
    pub uid: Option<i64>,
    /// Such as `2026-12-24T18:58:03Z`.
    pub created_at: String,
    /// Whether more can be added to it.
    pub open: bool,
    pub changes_count: u32,
    pub min_lat: Option<f64>,
    pub min_lon: Option<f64>,
    pub max_lat: Option<f64>,
    pub max_lon: Option<f64>,
    #[serde(default)]
    pub tags: Tags,
}

/// Some of someone's changesets, newest first.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub changesets: Vec<Changeset>,
    /// Where the next page starts. None if this is the last one.
    pub next: Option<String>,
}

#[derive(Deserialize)]
struct Many {
    changesets: Vec<Changeset>,
}

#[derive(Deserialize)]
struct One {
    changeset: Changeset,
}

fn seconds(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Secs, true)
}

impl History {
    pub fn new(site: &str) -> reqwest::Result<Self> {
        let client = remote::osm_client(Duration::from_secs(30))?;
        Ok(Self::with(client, api(site.trim_end_matches('/'))))
    }

    pub(super) fn with(client: reqwest::Client, api: String) -> Self {
        Self {
            client,
            turn: Semaphore::new(1),
            api,
        }
    }

    async fn get(&self, path: &str) -> Result<Vec<u8>, RemoteError> {
        let _turn = self.turn.acquire().await;
        remote::bytes(self.client.get(format!("{}/{path}", self.api))).await
    }

    async fn json<T: DeserializeOwned>(&self, path: &str) -> Result<T, RemoteError> {
        let body = self.get(path).await?;
        serde_json::from_slice(&body)
            .map_err(|error| RemoteError::unavailable(format!("unusable answer: {error}")))
    }

    /// The newest changesets of an account, or the newest ones from before a time.
    pub async fn page(
        &self,
        user: i64,
        before: Option<DateTime<Utc>>,
    ) -> Result<Page, RemoteError> {
        let before = before.map(seconds);
        // The end only counts together with a start, and nothing is older than this one.
        let time = before.as_ref().map_or_else(String::new, |before| {
            format!("&from=2005-01-01T00:00:00Z&to={before}")
        });
        let path = format!("changesets.json?user={user}&limit={PAGE}{time}");
        let Many { changesets } = self.json(&path).await?;
        let last = changesets.last().filter(|_| changesets.len() >= PAGE);
        let next = last.and_then(|last| {
            // Others can be from the same second, so the next page starts with that second again.
            let time: DateTime<Utc> = last.created_at.parse().ok()?;
            Some(seconds(time + TimeDelta::seconds(1)))
        });
        Ok(Page {
            next: next.filter(|next| before.as_ref() != Some(next)),
            changesets,
        })
    }

    /// Someone's changesets to which more can be added.
    pub async fn open(&self, user: i64) -> Result<Vec<Changeset>, RemoteError> {
        let path = format!("changesets.json?user={user}&open=true");
        Ok(self.json::<Many>(&path).await?.changesets)
    }

    /// Someone's newest changesets that changed something at this point, or on all sides of it.
    pub async fn at(&self, user: i64, (lat, lon): Point) -> Result<Vec<Changeset>, RemoteError> {
        let path = format!(
            "changesets.json?user={user}&bbox={:.7},{:.7},{:.7},{:.7}",
            lon - METRE,
            lat - METRE,
            lon + METRE,
            lat + METRE
        );
        Ok(self.json::<Many>(&path).await?.changesets)
    }

    /// None if there is no such changeset.
    pub async fn changeset(&self, id: i64) -> Result<Option<Changeset>, RemoteError> {
        match self.json(&format!("changeset/{id}.json")).await {
            Ok(One { changeset }) => Ok(Some(changeset)),
            Err(error) if error.status == Some(404) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Everything in a changeset, as it was afterwards.
    pub async fn changes(&self, id: i64) -> Result<Vec<Changed>, RemoteError> {
        xml::changes(&self.get(&format!("changeset/{id}/download")).await?)
    }

    /// Objects as they were in these versions. Those that OpenStreetMap hides are left out.
    pub async fn versions(&self, wanted: &[(ObjectId, i64)]) -> Result<Vec<Object>, RemoteError> {
        let mut found = Vec::new();
        for kind in [ObjectType::Node, ObjectType::Way, ObjectType::Relation] {
            found.extend(self.versions_of(kind, wanted).await?);
        }
        Ok(found)
    }

    async fn versions_of(
        &self,
        kind: ObjectType,
        wanted: &[(ObjectId, i64)],
    ) -> Result<Vec<Object>, RemoteError> {
        let names: Vec<_> = wanted
            .iter()
            .filter(|(object, _)| object.kind == kind)
            .map(|(object, version)| format!("{}v{version}", object.id))
            .collect();
        let mut found = Vec::new();
        for names in names.chunks(VERSIONS) {
            let (kind, names) = (kind.as_str(), names.join(","));
            let path = format!("{kind}s.json?{kind}s={names}");
            match self.json::<Elements>(&path).await {
                Ok(some) => found.extend(some.elements),
                // One that does not exist spoils the whole answer.
                Err(error) if error.status == Some(404) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(found)
    }
}
