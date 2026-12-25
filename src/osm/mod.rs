//! OpenStreetMap's editing API, version 0.6: <https://wiki.openstreetmap.org/wiki/API_v0.6>

pub mod login;
mod xml;

use std::{collections::BTreeMap, fs, path::Path, time::Duration};

use osm_companion_api::{ObjectId, ObjectType, Tags};
use serde::Deserialize;

use crate::{
    places::{Element, Point},
    remote::{self, RemoteError},
};
pub use xml::{Uploaded, change_document};

/// The site on which people edit, and whose accounts count.
const LIVE: &str = "https://www.openstreetmap.org";
/// In the data folder. Backups do not contain it.
pub const TOKEN_FILE: &str = "osm-token";

#[derive(Clone)]
pub struct Osm {
    client: reqwest::Client,
    api: String,
    token: String,
}

/// A complete object. Whoever changes it must send all of it back.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Object {
    #[serde(rename = "type")]
    pub kind: ObjectType,
    pub id: i64,
    pub version: i64,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    #[serde(default)]
    pub tags: Tags,
    /// Of a way.
    #[serde(default)]
    pub nodes: Vec<i64>,
    /// Of a relation.
    #[serde(default)]
    pub members: Vec<Member>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Member {
    #[serde(rename = "type")]
    pub kind: ObjectType,
    #[serde(rename = "ref")]
    pub id: i64,
    pub role: String,
}

#[derive(Deserialize)]
struct Elements {
    elements: Vec<Object>,
}

impl Object {
    /// A new point, with a placeholder instead of an ID.
    pub fn new_node(placeholder: i64, (lat, lon): Point, tags: Tags) -> Self {
        Self {
            kind: ObjectType::Node,
            id: placeholder,
            version: 0,
            lat: Some(lat),
            lon: Some(lon),
            tags,
            nodes: Vec::new(),
            members: Vec::new(),
        }
    }

    pub fn name(&self) -> ObjectId {
        ObjectId {
            kind: self.kind,
            id: self.id,
        }
    }

    /// The object as places are stored. Ways and relations have no position of their own.
    pub fn element(&self, position: Point) -> Element {
        let (lat, lon) = self.lat.zip(self.lon).unwrap_or(position);
        Element {
            object: self.name(),
            version: self.version,
            lat,
            lon,
            tags: self.tags.clone(),
        }
    }
}

/// The page about a changeset, for people.
pub fn changeset_page(site: &str, id: i64) -> String {
    format!("{}/changeset/{id}", site.trim_end_matches('/'))
}

/// Where the API of a site is.
fn api(site: &str) -> String {
    let host = if site == LIVE {
        "https://api.openstreetmap.org"
    } else {
        site
    };
    format!("{host}/api/0.6")
}

impl Osm {
    /// None until the mapper has connected their account.
    pub fn open(site: Option<&str>, data_dir: &Path) -> anyhow::Result<Option<Self>> {
        let Some(site) = site else { return Ok(None) };
        let Ok(token) = fs::read_to_string(data_dir.join(TOKEN_FILE)) else {
            return Ok(None);
        };
        Self::new(site, &token).map(Some)
    }

    /// Whether the mapper has connected their account.
    pub fn is_connected(site: Option<&str>, data_dir: &Path) -> bool {
        site.is_some() && data_dir.join(TOKEN_FILE).exists()
    }

    pub fn new(site: &str, token: &str) -> anyhow::Result<Self> {
        let site = site.trim_end_matches('/');
        Ok(Self {
            client: remote::client(Duration::from_secs(60))?,
            api: api(site),
            token: token.trim().to_owned(),
        })
    }

    /// The object as it is now, or None if it was deleted.
    pub async fn read(&self, object: ObjectId) -> Result<Option<Object>, RemoteError> {
        let request = self.client.get(format!("{}/{object}.json", self.api));
        let body = match remote::bytes(request).await {
            Err(error) if matches!(error.status, Some(404 | 410)) => return Ok(None),
            body => body?,
        };
        let mut answer: Elements = serde_json::from_slice(&body)
            .map_err(|error| RemoteError::unavailable(format!("unusable object: {error}")))?;
        match (answer.elements.pop(), answer.elements.is_empty()) {
            (Some(found), true) if found.name() == object => Ok(Some(found)),
            _ => Err(RemoteError::unavailable(
                "not the object that was asked for",
            )),
        }
    }

    pub async fn create_changeset(
        &self,
        tags: &BTreeMap<&str, String>,
    ) -> Result<i64, RemoteError> {
        let request = self
            .client
            .put(format!("{}/changeset/create", self.api))
            .bearer_auth(&self.token)
            .header("content-type", "text/xml")
            .body(xml::changeset(tags));
        let body = remote::bytes(request).await?;
        std::str::from_utf8(&body)
            .ok()
            .and_then(|id| id.trim().parse().ok())
            .ok_or_else(|| RemoteError::unavailable("no changeset number"))
    }

    /// Applies all changes, or none.
    pub async fn upload(
        &self,
        changeset: i64,
        document: String,
    ) -> Result<Vec<Uploaded>, RemoteError> {
        let request = self
            .client
            .post(format!("{}/changeset/{changeset}/upload", self.api))
            .bearer_auth(&self.token)
            .header("content-type", "text/xml")
            .body(document);
        xml::uploaded(&remote::bytes(request).await?)
    }

    /// Nothing can be added to it afterwards, not even by a request that is still on its way.
    pub async fn close(&self, changeset: i64) -> Result<(), RemoteError> {
        let request = self
            .client
            .put(format!("{}/changeset/{changeset}/close", self.api))
            .bearer_auth(&self.token);
        match remote::bytes(request).await {
            // It was closed before.
            Err(error) if error.status == Some(409) => Ok(()),
            answer => answer.map(drop),
        }
    }

    /// Everything that a changeset changed.
    pub async fn contents(&self, changeset: i64) -> Result<Vec<Object>, RemoteError> {
        let url = format!("{}/changeset/{changeset}/download", self.api);
        xml::contents(&remote::bytes(self.client.get(url)).await?)
    }
}
