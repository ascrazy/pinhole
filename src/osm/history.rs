//! Who changed what on the map. All of it is public, so reading it needs no token.

use std::time::Duration;

use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use osm_companion_api::{ObjectId, ObjectType, Tags};
use serde::{Deserialize, de::DeserializeOwned};

use super::{Changed, Elements, Object, api, xml};
use crate::remote::{self, RemoteError};

/// How many changesets to ask for. OpenStreetMap gives at most 100 at once.
const PAGE: usize = 50;
/// How many old versions fit into one address.
const VERSIONS: usize = 300;

pub struct History {
    client: reqwest::Client,
    api: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Changeset {
    pub id: i64,
    /// Whose it is. The oldest ones can be nobody's.
    pub uid: Option<i64>,
    /// Such as `2026-12-24T18:58:03Z`.
    pub created_at: String,
    #[serde(default)]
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
        Ok(Self {
            client: remote::client(Duration::from_secs(30))?,
            api: api(site.trim_end_matches('/')),
        })
    }

    async fn json<T: DeserializeOwned>(&self, path: &str) -> Result<T, RemoteError> {
        let body = remote::bytes(self.client.get(format!("{}/{path}", self.api))).await?;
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
        let url = format!("{}/changeset/{id}/download", self.api);
        xml::changes(&remote::bytes(self.client.get(url)).await?)
    }

    /// Objects as they were in these versions. Those that OpenStreetMap hides are left out.
    pub async fn versions(&self, wanted: &[(ObjectId, i64)]) -> Result<Vec<Object>, RemoteError> {
        let (nodes, ways, relations) = tokio::try_join!(
            self.versions_of(ObjectType::Node, wanted),
            self.versions_of(ObjectType::Way, wanted),
            self.versions_of(ObjectType::Relation, wanted),
        )?;
        Ok([nodes, ways, relations].concat())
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
