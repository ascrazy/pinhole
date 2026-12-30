//! Which AIs a mapper uses, and in which order. The first one that is there does everything. It is a
//! choice for this phone, and each mapper has their own.

use std::{fs, path::Path};

use serde::{Deserialize, Serialize};

use crate::{cache, session};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ai {
    /// Ours, with the mapper's budget.
    Pinhole,
    /// Their own plan.
    ChatGpt,
}

impl Ai {
    /// Whose model it is. Those behind Cloudflare AI Gateway all have a provider and a slash in front.
    pub fn of_model(model: &str) -> Self {
        if model.starts_with("gpt-") {
            Self::ChatGpt
        } else {
            Self::Pinhole
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Pinhole => "Pinhole AI",
            Self::ChatGpt => "ChatGPT",
        }
    }
}

/// What the mapper has chosen. A plan of ChatGPT is there or not, so only ours can be switched off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub is_pinhole_on: bool,
    pub first: Ai,
}

impl Default for Choice {
    fn default() -> Self {
        Self {
            is_pinhole_on: true,
            first: Ai::Pinhole,
        }
    }
}

impl Choice {
    fn file(files: &Path, osm_id: i64) -> std::path::PathBuf {
        files.join(session::folder(osm_id)).join("ai.json")
    }

    pub fn load(files: &Path, osm_id: i64) -> Self {
        let saved = fs::read(Self::file(files, osm_id)).ok();
        let choice = saved.and_then(|saved| serde_json::from_slice(&saved).ok());
        choice.unwrap_or_default()
    }

    pub fn save(self, files: &Path, osm_id: i64) {
        cache::write_json(&Self::file(files, osm_id), &self);
    }

    pub fn order(self) -> [Ai; 2] {
        match self.first {
            Ai::Pinhole => [Ai::Pinhole, Ai::ChatGpt],
            Ai::ChatGpt => [Ai::ChatGpt, Ai::Pinhole],
        }
    }

    /// The one that does everything now. It stays the one if it cannot go on, so that nobody pays for
    /// something without knowing. None if there is no AI at all.
    pub fn used(self, has_plan: bool) -> Option<Ai> {
        let is_there = |ai: &Ai| match ai {
            Ai::Pinhole => self.is_pinhole_on,
            Ai::ChatGpt => has_plan,
        };
        self.order().into_iter().find(is_there)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_first_one_that_is_there_is_used() {
        let choice = |is_pinhole_on, first| Choice {
            is_pinhole_on,
            first,
        };
        assert_eq!(Choice::default().used(true), Some(Ai::Pinhole));
        assert_eq!(choice(true, Ai::ChatGpt).used(true), Some(Ai::ChatGpt));
        assert_eq!(choice(true, Ai::ChatGpt).used(false), Some(Ai::Pinhole));
        assert_eq!(choice(false, Ai::Pinhole).used(true), Some(Ai::ChatGpt));
        assert_eq!(choice(false, Ai::Pinhole).used(false), None);
    }

    #[test]
    fn each_mapper_has_a_choice_of_their_own() {
        let folder = tempfile::tempdir().unwrap();
        let mine = Choice {
            is_pinhole_on: false,
            first: Ai::ChatGpt,
        };
        mine.save(folder.path(), 1);
        assert_eq!(Choice::load(folder.path(), 1), mine);
        assert_eq!(Choice::load(folder.path(), 2), Choice::default());
    }

    #[test]
    fn a_model_tells_whose_it_is() {
        use pinhole_ai::chatgpt::{FINDS, READS};
        assert_eq!(Ai::of_model(READS), Ai::ChatGpt);
        assert_eq!(Ai::of_model(FINDS), Ai::ChatGpt);
        for ours in ["meta/muse-ember-1.1", "openai/gpt-6-luna"] {
            assert_eq!(Ai::of_model(ours), Ai::Pinhole);
        }
    }
}
