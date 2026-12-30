//! OpenStreetMap's editing API, version 0.6: <https://wiki.openstreetmap.org/wiki/API_v0.6>

pub mod history;
pub mod login;
mod xml;

use std::collections::BTreeMap;

use pinhole_api::{ObjectId, ObjectType, Tags};
use serde::Deserialize;

use crate::{
    places::{Element, Point},
    remote::{Method, RemoteError, Request, Web},
};
use history::History;
pub use xml::{Changed, Uploaded, change_document};

/// The site on which people edit, and whose accounts count.
pub const LIVE: &str = "https://www.openstreetmap.org";
const XML: &str = "text/xml";

pub struct Osm<W> {
    web: W,
    api: String,
    token: String,
    /// What was sent before.
    pub history: History<W>,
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

/// The page that shows an object on the map.
pub fn page(site: &str, object: ObjectId) -> String {
    format!("{}/{object}", site.trim_end_matches('/'))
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

impl<W: Web> Osm<W> {
    /// Edits in the name of whoever this token belongs to.
    pub fn new(site: &str, token: &str, web: W) -> Self {
        let api = api(site.trim_end_matches('/'));
        Self {
            history: History::with(web.clone(), api.clone()),
            web,
            api,
            token: token.trim().to_owned(),
        }
    }

    async fn change(
        &self,
        method: Method,
        path: &str,
        body: Option<String>,
    ) -> Result<Vec<u8>, RemoteError> {
        let request = Request {
            method,
            url: format!("{}/changeset/{path}", self.api),
            token: Some(self.token.clone()),
            body: body.map(|body| (XML, body)),
        };
        self.web.send(request).await
    }

    /// The object as it is now, or None if it was deleted.
    pub async fn read(&self, object: ObjectId) -> Result<Option<Object>, RemoteError> {
        let request = Request::get(format!("{}/{object}.json", self.api));
        let body = match self.web.send(request).await {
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
        let body = self.change(Method::Put, "create", Some(xml::changeset(tags)));
        std::str::from_utf8(&body.await?)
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
        let path = format!("{changeset}/upload");
        xml::uploaded(&self.change(Method::Post, &path, Some(document)).await?)
    }

    /// Nothing can be added to it afterwards, not even by a request that is still on its way.
    pub async fn close(&self, changeset: i64) -> Result<(), RemoteError> {
        let path = format!("{changeset}/close");
        match self.change(Method::Put, &path, None).await {
            // It was closed before.
            Err(error) if error.status == Some(409) => Ok(()),
            answer => answer.map(drop),
        }
    }
}
