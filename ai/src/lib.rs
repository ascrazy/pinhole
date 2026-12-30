//! What the AI is asked, and what its answers mean. The backend and the phone app share it, so there is
//! no server, no database and no Android in here, and nothing that sends a request.
//!
//! [`photo`], [`read`] and [`find`] are the same for every model. [`cloudflare`] has the formats of the
//! models behind Cloudflare AI Gateway, and [`chatgpt`] those of the models on someone's own ChatGPT plan.

pub mod chatgpt;
pub mod cloudflare;
pub mod find;
pub mod photo;
pub mod read;

/// Why a complete answer is of no use.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{detail}")]
pub struct Unusable {
    /// Stored, and explained to the mapper by the backend.
    pub code: &'static str,
    /// Whether the same question may get a better answer.
    pub again: bool,
    /// For the log. Never contains the answer.
    pub detail: String,
}

impl Unusable {
    fn bad_answer(detail: impl ToString) -> Self {
        Self {
            code: "bad_answer",
            again: true,
            detail: detail.to_string(),
        }
    }
}
