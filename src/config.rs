//! Settings from a TOML file. Secrets come from the environment, never from here.

use std::{
    fs, io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
};

use anyhow::Context;
use serde::Deserialize;

use crate::store::usage::Limits;

pub const DEFAULT_FILE: &str = "pinhole.toml";

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Holds the database. Created if missing.
    pub data_dir: PathBuf,
    /// The addresses to listen on.
    pub bind: Vec<SocketAddr>,
    /// Whether the internet can reach the service. Then `allowed_clients` and `allowed_hosts` do not
    /// matter, and only signing in protects it.
    pub public: bool,
    /// Stops the service after this many minutes without a request, once no work is left. For
    /// hosts that start it again for the next request.
    pub stop_when_unused_for_minutes: Option<u32>,
    /// Addresses of the devices that may connect, besides this machine.
    pub allowed_clients: Vec<IpAddr>,
    /// Host names clients may use, besides localhost. Without port.
    pub allowed_hosts: Vec<String>,
    /// Reads the photos, through Cloudflare AI Gateway.
    pub vision_model: String,
    /// Recognises a photo's place among those nearby, through the same gateway.
    pub decision_model: String,
    /// The Overpass server that knows what is around a photo.
    pub overpass_url: String,
    /// Draws the map, with `{z}`, `{x}` and `{y}` in place of the numbers.
    pub tiles_url: String,
    /// Reads at most this many photos in 24 hours, for everyone together. Each request to the AI
    /// counts, also a repeated one, and also after the photo or the account is deleted.
    pub max_readings_per_day: u32,
    /// Like `max_readings_per_day`, for the photos of one OpenStreetMap account. The rest wait.
    pub max_readings_per_user: u32,
    /// The OpenStreetMap site to which checked places can be sent. Without it, nothing is sent.
    pub osm_url: Option<String>,
    /// The application registered on that site, with which people sign in.
    pub osm_client_id: Option<String>,
    /// Where browsers reach this service, such as `https://my-server.example.ts.net`.
    pub public_url: Option<String>,
    /// Whether the original of a photo stays after its places are on the map. Otherwise, a smaller
    /// copy replaces it.
    pub keep_originals: bool,
    /// Holds versions of the phone app, which are then offered under `/app/`.
    pub app_dir: Option<PathBuf>,
    /// Whether the service runs somewhere else now, and this one only offers the phone app. Apps
    /// that do not know it yet are told to try again later, so they keep their photos.
    pub moved: bool,
    /// Web origins that may call the API, for example `https://example.org`.
    pub allowed_origins: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            data_dir: "data".into(),
            bind: vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8700)],
            public: false,
            stop_when_unused_for_minutes: None,
            allowed_clients: Vec::new(),
            allowed_hosts: Vec::new(),
            allowed_origins: Vec::new(),
            app_dir: None,
            keep_originals: true,
            moved: false,
            osm_url: None,
            osm_client_id: None,
            public_url: None,
            vision_model: "meta/muse-ember-1.1".into(),
            decision_model: "typesafe/jev-1.14.0".into(),
            overpass_url: "https://overpass-api.de/api/interpreter".into(),
            tiles_url: "https://tile.openstreetmap.org/{z}/{x}/{y}.png".into(),
            max_readings_per_day: 300,
            max_readings_per_user: 100,
        }
    }
}

impl Config {
    pub fn readings(&self) -> Limits {
        Limits {
            everyone: self.max_readings_per_day,
            per_user: self.max_readings_per_user,
        }
    }

    /// Reads the given file. Without one, reads the default file if it exists.
    pub fn load(path: Option<&Path>) -> anyhow::Result<Self> {
        let file = path.unwrap_or(Path::new(DEFAULT_FILE));
        let text = match fs::read_to_string(file) {
            Ok(text) => text,
            Err(error) if path.is_none() && error.kind() == io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => {
                return Err(error).with_context(|| format!("cannot read {}", file.display()));
            }
        };
        toml::from_str(&text).with_context(|| format!("invalid settings in {}", file.display()))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_example_file_matches_the_defaults() {
        let example: Config = toml::from_str(include_str!("../pinhole.example.toml")).unwrap();
        let defaults = Config::default();
        assert_eq!(example.data_dir, defaults.data_dir);
        assert_eq!(example.bind, defaults.bind);
        assert_eq!(example.public, defaults.public);
        assert_eq!(example.keep_originals, defaults.keep_originals);
        assert_eq!(example.vision_model, defaults.vision_model);
        assert_eq!(example.decision_model, defaults.decision_model);
        assert_eq!(example.overpass_url, defaults.overpass_url);
        assert_eq!(example.tiles_url, defaults.tiles_url);
        assert_eq!(example.max_readings_per_day, defaults.max_readings_per_day);
        assert_eq!(
            example.max_readings_per_user,
            defaults.max_readings_per_user
        );
        assert!(
            defaults
                .bind
                .iter()
                .all(|address| address.ip().is_loopback())
        );
    }

    #[test]
    fn a_misspelled_setting_is_an_error() {
        assert!(toml::from_str::<Config>("bnd = ['127.0.0.1:1']").is_err());
    }
}
