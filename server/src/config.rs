//! Settings from a TOML file. Secrets come from the environment, never from here.

use std::{
    fs, io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
};

use anyhow::Context;
use serde::Deserialize;

use crate::budget::Budget;

pub const DEFAULT_FILE: &str = "pinhole.toml";

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Holds the database. Created if missing.
    pub data_dir: PathBuf,
    /// The addresses to listen on.
    pub bind: Vec<SocketAddr>,
    /// Whether the internet can reach the service. Then `allowed_clients` and `allowed_hosts` do not
    /// matter, and only the tokens of phones protect it.
    pub public: bool,
    /// Stops the service after this many minutes without a request. For hosts that start it again for the
    /// next one.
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
    /// What each phone can spend on the AI, in dollars. It does not renew, and nothing is given back after a photo is
    /// deleted, or Pinhole AI turned off. `pinhole give` adds to it.
    pub ai_budget_per_device: f64,
    /// What all phones together can spend on a day in UTC, in dollars. Afterwards, photos wait for the next one.
    pub ai_budget_per_day: f64,
    /// The SHA-256 of the certificates with which our app is signed, in hexadecimal. Only that app can activate
    /// Pinhole AI, and only on phones that nobody has changed.
    pub app_signers: Vec<String>,
    /// Not used any more. The scripts that deploy this service still set it.
    pub public_url: Option<String>,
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
            moved: false,
            public_url: None,
            vision_model: "meta/muse-ember-1.1".into(),
            decision_model: "typesafe/jev-1.14.0".into(),
            overpass_url: "https://overpass-api.de/api/interpreter".into(),
            tiles_url: "https://tile.openstreetmap.org/{z}/{x}/{y}.png".into(),
            ai_budget_per_device: 0.0125,
            ai_budget_per_day: 1.0,
            app_signers: Vec::new(),
        }
    }
}

impl Config {
    pub fn budget(&self) -> anyhow::Result<Budget> {
        Budget::new(
            self.ai_budget_per_device,
            self.ai_budget_per_day,
            &self.vision_model,
            &self.decision_model,
        )
    }

    /// Whether it believes every phone, because an emulator has no secure hardware. A server that the internet can
    /// reach never does, and neither does one that knows our app.
    pub fn is_for_development(&self) -> bool {
        !self.public && self.app_signers.is_empty()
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
        assert_eq!(example.vision_model, defaults.vision_model);
        assert_eq!(example.decision_model, defaults.decision_model);
        assert_eq!(example.overpass_url, defaults.overpass_url);
        assert_eq!(example.tiles_url, defaults.tiles_url);
        let budgets = |config: &Config| {
            let budget = config.budget().unwrap();
            (budget.per_device, budget.per_day)
        };
        assert_eq!(budgets(&example), budgets(&defaults));
        assert!(example.app_signers.is_empty() && defaults.app_signers.is_empty());
        assert!(
            defaults
                .bind
                .iter()
                .all(|address| address.ip().is_loopback())
        );
    }

    #[test]
    fn a_server_that_anyone_can_reach_is_not_for_development() {
        for (public, signers, expected) in [
            (false, vec![], true),
            (true, vec![], false),
            (false, vec!["00".to_owned()], false),
            (true, vec!["00".to_owned()], false),
        ] {
            let config = Config {
                public,
                app_signers: signers,
                ..Config::default()
            };
            assert_eq!(config.is_for_development(), expected, "{config:?}");
        }
    }

    #[test]
    fn a_misspelled_setting_is_an_error() {
        assert!(toml::from_str::<Config>("bnd = ['127.0.0.1:1']").is_err());
    }
}
