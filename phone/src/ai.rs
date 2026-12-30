//! Which AIs a mapper uses, and in which order. The first one that is there does everything. It is a
//! choice for this phone, and each mapper has their own.

use std::{fs, path::Path};

use serde::{Deserialize, Serialize};

use crate::{cache, owner::GUEST, session};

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

/// What the mapper has chosen. A plan of ChatGPT is there or not, so only ours can be switched off. Without an
/// account, it is off until they want it.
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
    fn usual(osm_id: i64) -> Self {
        Self {
            is_pinhole_on: osm_id != GUEST,
            ..Self::default()
        }
    }

    /// Whether they have chosen anything yet.
    pub fn is_chosen(files: &Path, osm_id: i64) -> bool {
        Self::file(files, osm_id).exists()
    }

    fn file(files: &Path, osm_id: i64) -> std::path::PathBuf {
        files.join(session::folder(osm_id)).join("ai.json")
    }

    pub fn load(files: &Path, osm_id: i64) -> Self {
        let saved = fs::read(Self::file(files, osm_id)).ok();
        let choice = saved.and_then(|saved| serde_json::from_slice(&saved).ok());
        choice.unwrap_or_else(|| Self::usual(osm_id))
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
    /// something without knowing. Ours needs an account. None if there is no AI at all.
    pub fn used(self, is_signed_in: bool, has_plan: bool) -> Option<Ai> {
        let is_there = |ai: &Ai| match ai {
            Ai::Pinhole => self.is_pinhole_on && is_signed_in,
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
        let used = |choice: Choice, has_plan| choice.used(true, has_plan);
        assert_eq!(used(Choice::default(), true), Some(Ai::Pinhole));
        assert_eq!(used(choice(true, Ai::ChatGpt), true), Some(Ai::ChatGpt));
        assert_eq!(used(choice(true, Ai::ChatGpt), false), Some(Ai::Pinhole));
        assert_eq!(used(choice(false, Ai::Pinhole), true), Some(Ai::ChatGpt));
        assert_eq!(used(choice(false, Ai::Pinhole), false), None);
        // Ours needs an account.
        assert_eq!(Choice::default().used(false, true), Some(Ai::ChatGpt));
        assert_eq!(Choice::default().used(false, false), None);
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
        assert!(!Choice::load(folder.path(), GUEST).is_pinhole_on);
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
