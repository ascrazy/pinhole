//! Who answers questions about photos and places. Each provider has its own models, format, limits and
//! errors, and turns them into the same facts, chances and [`Trouble`]. See docs/reading.md.

use std::time::Duration;

use pinhole_ai::{
    Unusable, chatgpt, cloudflare,
    photo::ModelImage,
    read::{PROMPT_VERSION, SCHEMA_VERSION},
};
use pinhole_core::data::{Fact, Match, Nearby, NewFact};
use pinhole_core::record::Work;
use pinhole_protocol::Models;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{
    answers::Answers,
    chatgpt::ChatGpt,
    local::Local,
    server::{Refusal, Server},
};

/// Why there is no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// No connection to our server, or it has a problem. Nothing is wrong with the task.
    Offline(String),
    /// The photo is gone, or someone else uses the app now.
    Over,
    /// The rest of the mapper's budget is needed for what is asked right now.
    Busy,
    /// There is no budget left.
    UsedUp,
    /// The mapper's own AI cannot be used right now, whatever the task is. [`ChatGpt`] knows why.
    Waits,
    /// This phone cannot save what came of it.
    Unsaved(String),
    /// The provider has no money. That ends by itself, or once someone pays.
    Unpaid(Why),
    /// Another try can work: at least after this time, if the provider says so.
    Later(Why),
    /// The answer was of no use, which another try may fix.
    Once(Why),
    /// It would always end in the same way.
    Never(Why),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Why {
    /// See `app/core/src/words.rs`.
    pub code: String,
    pub detail: String,
    pub at_least: Option<Duration>,
}

impl Why {
    pub fn new(code: &str, detail: impl ToString) -> Self {
        Self {
            code: code.into(),
            detail: detail.to_string(),
            at_least: None,
        }
    }
}

impl From<Unusable> for Trouble {
    fn from(why: Unusable) -> Self {
        let again = why.again;
        let why = Why::new(why.code, why.detail);
        if again {
            Self::Once(why)
        } else {
            Self::Never(why)
        }
    }
}

/// What a photo shows, and which model says so.
#[derive(Debug, Clone, PartialEq)]
pub struct Read {
    pub model: String,
    pub facts: Vec<NewFact>,
}

/// Which question it is. The ID is saved before anybody is asked, and stays the same until there is a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asking {
    pub id: String,
    /// It may have been asked before, by an app that was stopped then.
    pub is_again: bool,
    /// How many photos were read and still need their place.
    pub waiting: usize,
}

pub trait Provider {
    fn read_photo(&self, asking: &Asking, picture: &ModelImage) -> Result<Read, Trouble>;

    /// Which of the places a sign with these facts belongs to. None if the sign says too little to ask.
    fn find_place(
        &self,
        asking: &Asking,
        facts: &[Fact],
        places: &[Nearby],
    ) -> Result<Option<Match>, Trouble>;
}

/// Our server, which passes questions to Cloudflare AI Gateway and charges the mapper's budget there.
/// Everyone with an account has it.
#[derive(Clone, Copy)]
pub struct Pinhole<'a> {
    pub server: &'a Server,
    pub models: &'a Models,
}

impl Pinhole<'_> {
    /// The answer belongs to the ID. So asking again after a lost connection costs nothing.
    fn answer(&self, asking: &Asking, kind: Work, question: &Value) -> Result<Value, Trouble> {
        let ask = || {
            crate::diagnostics::Attempt::request(crate::diagnostics::Stage::PinholeAi, || {
                self.server.ask(&asking.id, kind, asking.waiting, question)
            })
        };
        // A photo is large, so it is only sent again if that is necessary.
        let mut answer = if asking.is_again {
            match self.server.answer(&asking.id) {
                Err(refusal) if refusal.code == "no_answer" => ask(),
                answer => answer,
            }
        } else {
            ask()
        };
        loop {
            match answer {
                Ok(Some(answer)) => return Ok(answer),
                // It takes longer than one request may.
                Ok(None) => answer = self.server.answer(&asking.id),
                // The server was started again in between.
                Err(refusal) if refusal.code == "no_answer" => {
                    return Err(Trouble::Offline("the answer got lost".into()));
                }
                Err(refusal) => return Err(refusal.into()),
            }
        }
    }
}

impl Pinhole<'_> {
    /// An answer that was asked for before the mapper connected an AI of their own. It is paid already.
    fn known(&self, asking: &Asking) -> Result<Option<Value>, Trouble> {
        if !asking.is_again {
            return Ok(None);
        }
        loop {
            match self.server.answer(&asking.id) {
                Ok(Some(answer)) => return Ok(Some(answer)),
                Ok(None) => {}
                Err(refusal) => {
                    return match Trouble::from(refusal) {
                        trouble @ (Trouble::Offline(_) | Trouble::Over) => Err(trouble),
                        // There will be none.
                        _ => Ok(None),
                    };
                }
            }
        }
    }
}

impl Provider for Pinhole<'_> {
    fn read_photo(&self, asking: &Asking, picture: &ModelImage) -> Result<Read, Trouble> {
        let model = &self.models.reads;
        let answer = self.answer(
            asking,
            Work::Read,
            &cloudflare::read_photo(model, &picture.jpeg),
        )?;
        Ok(Read {
            model: model.clone(),
            facts: cloudflare::photo_read(model, &answer)?,
        })
    }

    fn find_place(
        &self,
        asking: &Asking,
        facts: &[Fact],
        places: &[Nearby],
    ) -> Result<Option<Match>, Trouble> {
        let model = &self.models.finds;
        let Some(question) = cloudflare::find_place(model, facts, places) else {
            return Ok(None);
        };
        let answer = self.answer(asking, Work::Find, &question)?;
        Ok(Some(cloudflare::place_found(model, &answer, places)?))
    }
}

/// The mapper's own ChatGPT plan. It is asked from this phone, and costs nobody else anything.
pub struct OwnPlan<'a> {
    pub chatgpt: &'a ChatGpt,
    pub answers: &'a Answers,
    pub local: &'a Local,
    /// None if our server does not know the mapper. Then nothing was paid there either.
    pub pinhole: Option<Pinhole<'a>>,
}

impl OwnPlan<'_> {
    /// An answer of our AI from before, and the models behind it.
    fn paid(&self, asking: &Asking) -> Result<Option<(&Models, Value)>, Trouble> {
        let Some(pinhole) = &self.pinhole else {
            return Ok(None);
        };
        Ok(pinhole
            .known(asking)?
            .map(|answer| (pinhole.models, answer)))
    }

    /// Every answer is saved before anything else happens with it, and asked for only once. `about` stands
    /// for the question.
    fn answer(&self, asking: &Asking, question: &Value, about: &str) -> Result<String, Trouble> {
        if let Some(saved) = self.answers.get(&asking.id, about) {
            return Ok(saved);
        }
        let answer =
            crate::diagnostics::Attempt::request(crate::diagnostics::Stage::ChatGpt, || {
                self.chatgpt.ask(question)
            })?;
        // The photo may have been deleted while it was read, with everything about it.
        if !self.local.is_closed() {
            self.answers.save(&asking.id, about, &answer);
        }
        Ok(answer)
    }

    /// The next try needs another answer.
    fn check<T>(&self, asking: &Asking, result: Result<T, Unusable>) -> Result<T, Trouble> {
        if result.is_err() {
            self.answers.forget(&asking.id);
        }
        Ok(result?)
    }
}

impl Provider for OwnPlan<'_> {
    fn read_photo(&self, asking: &Asking, picture: &ModelImage) -> Result<Read, Trouble> {
        if let Some((models, paid)) = self.paid(asking)? {
            let model = &models.reads;
            return Ok(Read {
                model: model.clone(),
                facts: cloudflare::photo_read(model, &paid)?,
            });
        }
        // Without the photo, which belongs to the task.
        let about = format!("{} {PROMPT_VERSION} {SCHEMA_VERSION}", chatgpt::READS);
        let answer = self.answer(asking, &chatgpt::read_photo(&picture.jpeg), &about)?;
        Ok(Read {
            model: chatgpt::READS.into(),
            facts: self.check(asking, chatgpt::photo_read(&answer))?,
        })
    }

    fn find_place(
        &self,
        asking: &Asking,
        facts: &[Fact],
        places: &[Nearby],
    ) -> Result<Option<Match>, Trouble> {
        if let Some((models, paid)) = self.paid(asking)? {
            let found = cloudflare::place_found(&models.finds, &paid, places)?;
            return Ok(Some(found));
        }
        let Some(question) = chatgpt::find_place(facts, places) else {
            return Ok(None);
        };
        // The answer only has the number of a place, so the places must be the same.
        let about = Sha256::digest(question.to_string());
        let about: String = about.iter().map(|byte| format!("{byte:02x}")).collect();
        let answer = self.answer(asking, &question, &about)?;
        self.check(asking, chatgpt::place_found(&answer, places))
            .map(Some)
    }
}

impl From<Refusal> for Trouble {
    fn from(refusal: Refusal) -> Self {
        let Refusal {
            status,
            code,
            detail,
            wait,
        } = refusal;
        let why = Why {
            code: code.clone(),
            detail,
            at_least: wait,
        };
        match (status, code.as_str()) {
            (_, "budget_busy") => Self::Busy,
            (_, "budget_used_up") => Self::UsedUp,
            (_, "ai_limit") => Self::Unpaid(why),
            // A service behind our server.
            (424, _) => Self::Later(why),
            // Our server itself, or something between it and this phone. Signing out and updates are
            // noticed elsewhere.
            (0 | 401 | 408 | 426 | 429 | 500.., _) => Self::Offline(why.detail),
            _ => Self::Never(why),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_wrong_with_a_task_counts_against_it() {
        let trouble = |status, code: &str| {
            Trouble::from(Refusal {
                status,
                code: code.into(),
                detail: "d".into(),
                wait: Some(Duration::from_secs(7)),
            })
        };
        assert_eq!(trouble(402, "budget_used_up"), Trouble::UsedUp);
        assert_eq!(trouble(409, "budget_busy"), Trouble::Busy);
        // A proxy's own page has no code.
        for status in [0, 401, 502, 503, 524] {
            assert_eq!(trouble(status, ""), Trouble::Offline("d".into()));
        }
        assert!(matches!(trouble(424, "ai_limit"), Trouble::Unpaid(_)));
        let later = trouble(424, "unavailable");
        assert!(matches!(later, Trouble::Later(why) if why.at_least.is_some()));
        assert!(matches!(trouble(422, "rejected"), Trouble::Never(_)));
    }
}
