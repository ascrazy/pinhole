//! What we have to know about the formats of Cloudflare AI Gateway to pass questions on and to charge for
//! them. The app writes the questions and understands the answers.

use pinhole_protocol::is_claude;
use serde_json::Value;

/// What a request is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    ReadPhoto,
    FindPlace,
}

/// Where the gateway takes such a request, after the address of the account.
pub(crate) fn path(kind: Use, model: &str) -> &'static str {
    match kind {
        Use::ReadPhoto if is_claude(model) => "v1/messages",
        Use::ReadPhoto => "v1/chat/completions",
        Use::FindPlace => "run",
    }
}

/// How long the question and the answer were, if the answer says so.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tokens {
    pub input: Option<i64>,
    pub output: Option<i64>,
}

pub(crate) fn tokens(kind: Use, model: &str, answer: &Value) -> Tokens {
    let (usage, [input, output]) = match kind {
        Use::ReadPhoto if !is_claude(model) => {
            (&answer["usage"], ["prompt_tokens", "completion_tokens"])
        }
        Use::ReadPhoto => (&answer["usage"], ["input_tokens", "output_tokens"]),
        Use::FindPlace => (
            &unwrapped(answer)["usage"],
            ["input_tokens", "output_tokens"],
        ),
    };
    Tokens {
        input: usage[input].as_i64(),
        output: usage[output].as_i64(),
    }
}

/// The answer comes wrapped once or twice.
fn unwrapped(mut answer: &Value) -> &Value {
    while answer["result"].is_object() {
        answer = &answer["result"];
    }
    answer
}
