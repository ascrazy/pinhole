//! OpenStreetMap, as this server asks it. What it asks is in `pinhole_core`, for phones as well.

use std::time::Duration;

pub use pinhole_core::osm::{
    Changed, Member, Object, Osm, Uploaded, change_document, history, login, page,
};
use pinhole_core::remote::{Method, RemoteError, Request, Web};

use crate::remote;

/// In the data folder, from before there were accounts.
pub const TOKEN_FILE: &str = "osm-token";

#[derive(Clone)]
pub struct Client(reqwest::Client);

impl Client {
    pub fn new() -> reqwest::Result<Self> {
        Ok(Self(remote::osm_client(Duration::from_secs(60))?))
    }
}

impl Web for Client {
    async fn send(&self, request: Request) -> Result<Vec<u8>, RemoteError> {
        let Self(client) = self;
        let mut sent = match request.method {
            Method::Get => client.get(request.url),
            Method::Post => client.post(request.url),
            Method::Put => client.put(request.url),
        };
        if let Some(token) = request.token {
            sent = sent.bearer_auth(token);
        }
        if let Some((kind, body)) = request.body {
            sent = sent.header("content-type", kind).body(body);
        }
        remote::bytes(sent).await
    }
}
