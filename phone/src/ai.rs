//! Which AI comes first, if both are connected. That one does everything. It is a choice for this phone.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{cache, library};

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

/// What the mapper has chosen. Whether an AI is there at all only depends on what is connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub first: Ai,
}

impl Default for Choice {
    fn default() -> Self {
        Self { first: Ai::Pinhole }
    }
}

impl Choice {
    pub(crate) fn file(library: &Path) -> PathBuf {
        library.join("ai.json")
    }

    pub fn load(files: &Path) -> Self {
        let saved = fs::read(Self::file(&library::folder(files))).ok();
        let choice = saved.and_then(|saved| serde_json::from_slice(&saved).ok());
        choice.unwrap_or_default()
    }

    pub fn save(self, files: &Path) {
        cache::write_json(&Self::file(&library::folder(files)), &self);
    }

    /// Whether an older app has switched ours off, for which it had a switch. Saving a choice forgets that.
    pub(crate) fn was_off(library: &Path) -> bool {
        #[derive(Deserialize)]
        struct Old {
            is_pinhole_on: bool,
        }
        let saved = fs::read(Self::file(library)).ok();
        let old = saved.and_then(|saved| serde_json::from_slice::<Old>(&saved).ok());
        old.is_some_and(|old| !old.is_pinhole_on)
    }

    pub fn order(self) -> [Ai; 2] {
        match self.first {
            Ai::Pinhole => [Ai::Pinhole, Ai::ChatGpt],
            Ai::ChatGpt => [Ai::ChatGpt, Ai::Pinhole],
        }
    }

    /// The one that does everything now. It stays the one if it cannot go on, so that nobody pays for
    /// something without knowing. None if there is no AI at all.
    pub fn used(self, has_pinhole: bool, has_plan: bool) -> Option<Ai> {
        let is_there = |ai: &Ai| match ai {
            Ai::Pinhole => has_pinhole,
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
        let [ours, theirs] = [Ai::Pinhole, Ai::ChatGpt].map(|first| Choice { first });
        assert_eq!(ours.used(true, true), Some(Ai::Pinhole));
        assert_eq!(theirs.used(true, true), Some(Ai::ChatGpt));
        assert_eq!(theirs.used(true, false), Some(Ai::Pinhole));
        assert_eq!(ours.used(false, true), Some(Ai::ChatGpt));
        assert_eq!(ours.used(false, false), None);
    }

    #[test]
    fn a_choice_stays_and_an_older_one_is_understood() {
        let files = tempfile::tempdir().unwrap();
        let library = library::folder(files.path());
        assert_eq!(Choice::load(files.path()), Choice::default());
        assert!(!Choice::was_off(&library));
        let old = r#"{"is_pinhole_on":false,"first":"chat_gpt"}"#;
        fs::create_dir_all(&library).unwrap();
        fs::write(Choice::file(&library), old).unwrap();
        assert!(Choice::was_off(&library));
        let choice = Choice::load(files.path());
        assert_eq!(choice, Choice { first: Ai::ChatGpt });
        choice.save(files.path());
        assert!(!Choice::was_off(&library));
        assert_eq!(Choice::load(files.path()), choice);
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
