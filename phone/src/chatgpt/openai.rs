//! Requests to OpenAI. See developers.openai.com/siwc/token-sharing-open-source.
//!
//! What goes wrong is told without OpenAI's own words, because those can say whose account it is, and our
//! server logs what the phone tells it.

use std::{
    io::{self, BufRead, BufReader, Read},
    time::Duration,
};

use serde::Deserialize;
use serde_json::Value;
use ureq::{
    Agent, Body, SendBody,
    http::{Response, StatusCode},
};

use crate::provider::{Trouble, Why};
use pinhole_core::identity::Keys;

const AUTH: &str = "https://auth.openai.com";
const API: &str = "https://api.openai.com/v1";
/// What access is for. The same for a stand-in.
pub(super) const RESOURCE: &str = API;

/// The access, and what is needed to renew it.
#[derive(Deserialize)]
pub(super) struct NewTokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// In seconds.
    #[serde(default = "an_hour")]
    pub expires_in: i64,
    /// Whose access it is. Only after signing in.
    #[serde(default)]
    pub id_token: String,
    /// What the mapper allowed.
    #[serde(default)]
    pub scope: String,
}

fn an_hour() -> i64 {
    3600
}

/// Why OpenAI did not do what it was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Failure {
    /// The request did not get there, so it cost nothing.
    Unreachable(String),
    /// OpenAI has a problem, or the connection broke while it was answering.
    Down(Why),
    /// The access is not valid any more.
    NoAccess,
    /// OpenAI does not know this registration of the app any more.
    NoClient,
    Limit(Option<Duration>),
    NotAllowed,
    Unsupported,
    /// The answer is of no use. Another one may be better.
    Unusable(Why),
    /// It would refuse this question every time.
    Refused(Why),
}

impl From<Failure> for Trouble {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Unreachable(detail) => Self::Offline(detail),
            Failure::Down(why) => Self::Later(why),
            Failure::Unusable(why) => Self::Once(why),
            Failure::Refused(why) => Self::Never(why),
            // About the plan, not about the task.
            Failure::NoAccess
            | Failure::NoClient
            | Failure::Limit(_)
            | Failure::NotAllowed
            | Failure::Unsupported => Self::Waits,
        }
    }
}

pub(super) struct OpenAi {
    agent: Agent,
    auth: String,
    api: String,
}

/// Notices whether all of a question was sent.
struct Sent<'a> {
    left: &'a [u8],
}

impl Read for Sent<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.left.read(buffer)
    }
}

impl OpenAi {
    pub(super) fn new(stand_in: Option<&str>) -> Self {
        let agent = Agent::config_builder()
            .http_status_as_error(false)
            .https_only(stand_in.is_none())
            // Nobody else should get a token.
            .max_redirects(0)
            .user_agent("pinhole")
            .timeout_connect(Some(Duration::from_secs(15)))
            // The longest answer in the trial took 24 seconds.
            .timeout_global(Some(Duration::from_secs(300)))
            .build()
            .into();
        Self {
            agent,
            auth: stand_in.unwrap_or(AUTH).to_owned(),
            api: stand_in.map_or_else(|| API.into(), |address| format!("{address}/v1")),
        }
    }

    /// Asks a model, and waits until its answer is complete.
    pub(super) fn respond(&self, access: &str, question: &[u8]) -> Result<String, Failure> {
        let mut body = Sent { left: question };
        let request = self
            .agent
            .post(format!("{}/responses", self.api))
            .header("authorization", format!("Bearer {access}"))
            .header("content-type", "application/json")
            .header("content-length", question.len().to_string())
            .header("accept", "text/event-stream");
        let response = request.send(SendBody::from_reader(&mut body));
        let mut response = response.map_err(|error| {
            if body.left.is_empty() {
                // The model may be at work already, so do not hurry to ask the same again.
                Failure::Down(Why::new(
                    "unavailable",
                    format!("no answer: {}", kind(&error)),
                ))
            } else {
                Failure::Unreachable(kind(&error))
            }
        })?;
        if response.status() != StatusCode::OK {
            return Err(refusal(&mut response));
        }
        answer(BufReader::new(response.body_mut().as_reader()))
    }

    /// Exchanges the secret for new access, and for the next secret.
    pub(super) fn renew(&self, client_id: &str, refresh: &str) -> Result<NewTokens, Failure> {
        self.tokens(&[
            ("grant_type", "refresh_token"),
            ("client_id", client_id),
            ("refresh_token", refresh),
            ("resource", RESOURCE),
        ])
    }

    /// Exchanges what the browser brought back.
    pub(super) fn exchange(
        &self,
        client_id: &str,
        code: &str,
        verifier: &str,
        redirect: &str,
    ) -> Result<NewTokens, Failure> {
        self.tokens(&[
            ("grant_type", "authorization_code"),
            ("client_id", client_id),
            ("code", code),
            ("code_verifier", verifier),
            ("redirect_uri", redirect),
            ("resource", RESOURCE),
        ])
    }

    /// The keys with which OpenAI signs whose access it is.
    pub(super) fn keys(&self) -> Result<Keys, Failure> {
        let url = format!("{}/.well-known/jwks.json", self.auth);
        let response = self.agent.get(url).call();
        let mut response = response.map_err(|error| Failure::Unreachable(kind(&error)))?;
        let body = response.body_mut().read_to_vec();
        let body = body.map_err(|error| Failure::Unreachable(kind(&error)))?;
        serde_json::from_slice(&body)
            .map_err(|_| Failure::Down(Why::new("unavailable", "unexpected keys")))
    }

    /// Ends the sign-in. False if OpenAI has not confirmed that.
    pub(super) fn revoke(&self, client_id: &str, refresh: &str) -> bool {
        let form = [
            ("token", refresh),
            ("token_type_hint", "refresh_token"),
            ("client_id", client_id),
        ];
        let url = format!("{}/api/accounts/oauth/revoke", self.auth);
        let response = self
            .agent
            .post(url)
            .config()
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .send_form(form);
        response.is_ok_and(|response| response.status() == StatusCode::OK)
    }

    pub(super) fn auth(&self) -> &str {
        &self.auth
    }

    fn tokens(&self, form: &[(&str, &str)]) -> Result<NewTokens, Failure> {
        let url = format!("{}/api/accounts/oauth/token", self.auth);
        let response = self
            .agent
            .post(url)
            .config()
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .send_form(form.iter().copied());
        let mut response = response.map_err(|error| Failure::Unreachable(kind(&error)))?;
        let status = response.status();
        let body = response.body_mut().read_to_vec();
        let body = body.map_err(|error| Failure::Unreachable(kind(&error)))?;
        if status == StatusCode::OK {
            return serde_json::from_slice(&body)
                .map_err(|_| Failure::Down(Why::new("unavailable", "unexpected tokens")));
        }
        let body: Value = serde_json::from_slice(&body).unwrap_or_default();
        // A word in OAuth, but OpenAI also uses objects.
        let error = &body["error"];
        let code = error["code"].as_str().or_else(|| error.as_str());
        match (status.as_u16(), code.unwrap_or_default()) {
            (_, "invalid_client" | "unauthorized_client") => Err(Failure::NoClient),
            (
                _,
                "invalid_grant"
                | "invalid_refresh_token"
                | "token_expired"
                | "refresh_token_expired"
                | "refresh_token_invalidated"
                | "refresh_token_reused",
            )
            | (400 | 401, _) => Err(Failure::NoAccess),
            (_, code) => Err(Failure::Down(down(status.as_u16(), code, None))),
        }
    }
}

/// Which error it was. Its own words can contain an address with a secret.
fn kind(error: &ureq::Error) -> String {
    match error {
        ureq::Error::Io(error) => format!("{:?}", error.kind()),
        ureq::Error::Timeout(at) => format!("timeout: {at}"),
        ureq::Error::HostNotFound => "host not found".into(),
        ureq::Error::ConnectionFailed => "connection failed".into(),
        ureq::Error::Rustls(_) | ureq::Error::Tls(_) => "no safe connection".into(),
        _ => "other".into(),
    }
}

/// A code of OpenAI, as far as it is one.
fn plain(code: &str) -> String {
    let is_plain = |c: &char| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_';
    code.chars().filter(is_plain).take(60).collect()
}

fn down(status: u16, code: &str, at_least: Option<Duration>) -> Why {
    let code_for_mapper = if status == 429 {
        "limit"
    } else {
        "unavailable"
    };
    Why {
        at_least,
        ..Why::new(code_for_mapper, format!("OpenAI: {status} {}", plain(code)))
    }
}

fn refusal(response: &mut Response<Body>) -> Failure {
    let status = response.status().as_u16();
    let wait = response.headers().get("retry-after");
    let wait = wait.and_then(|wait| wait.to_str().ok()?.trim().parse().ok());
    let body = response.body_mut().read_to_vec().unwrap_or_default();
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    why(status, &body["error"], wait.map(Duration::from_secs))
}

/// What an error of OpenAI means. The status is 0 if it came in the middle of an answer.
fn why(status: u16, error: &Value, wait: Option<Duration>) -> Failure {
    let code = error["code"].as_str().unwrap_or_default();
    let is_about_image = || {
        code.contains("image")
            || error["param"]
                .as_str()
                .is_some_and(|param| param.contains("image"))
    };
    let refused = |code_for_mapper| {
        Failure::Refused(Why::new(
            code_for_mapper,
            format!("OpenAI: {status} {}", plain(code)),
        ))
    };
    match (status, code) {
        (_, "subscription_sharing_usage_limit_exceeded") => Failure::Limit(wait),
        (_, "subscription_sharing_usage_unavailable" | "subscription_sharing_user_unavailable") => {
            Failure::Down(down(status, code, wait))
        }
        (_, "subscription_sharing_unsupported_capability" | "model_not_found") => {
            Failure::Unsupported
        }
        (_, "subscription_sharing_invalid_user") | (401, _) => Failure::NoAccess,
        (403, _) | (_, "subscription_sharing_user_not_eligible") => Failure::NotAllowed,
        (_, "content_policy_violation" | "content_filter") => refused("refused"),
        (400 | 413 | 415 | 422, _) if is_about_image() => refused("photo_damaged"),
        (0 | 408 | 429 | 500.., _) => Failure::Down(down(status, code, wait)),
        _ => refused("not_understood"),
    }
}

/// Puts the text of an answer together, which comes in pieces.
fn answer(stream: impl BufRead) -> Result<String, Failure> {
    let mut text = String::new();
    let mut is_refusal = false;
    for line in stream.lines() {
        let Ok(line) = line else { break };
        let Some(event) = line.strip_prefix("data:") else {
            continue;
        };
        let Ok(event) = serde_json::from_str::<Value>(event) else {
            continue;
        };
        let response = &event["response"];
        match event["type"].as_str().unwrap_or_default() {
            "response.output_text.delta" => text += event["delta"].as_str().unwrap_or_default(),
            "response.refusal.delta" | "response.refusal.done" => is_refusal = true,
            "response.completed" if is_refusal => {
                return Err(Failure::Refused(Why::new("refused", "the model refused")));
            }
            "response.completed" if text.is_empty() => {
                return Err(Failure::Unusable(Why::new("bad_answer", "an empty answer")));
            }
            "response.completed" => return Ok(text),
            "response.incomplete" => {
                let reason = response["incomplete_details"]["reason"].as_str();
                return Err(match reason {
                    Some("content_filter") => {
                        Failure::Refused(Why::new("refused", "the answer was filtered"))
                    }
                    _ => Failure::Unusable(Why::new("too_long", "the answer was cut off")),
                });
            }
            "response.failed" => return Err(why(0, &response["error"], None)),
            "error" => {
                // The error itself, or an object with it.
                let error = Some(&event["error"]).filter(|error| error.is_object());
                return Err(why(0, error.unwrap_or(&event), None));
            }
            _ => {}
        }
    }
    Err(Failure::Down(Why::new(
        "unavailable",
        "the answer broke off",
    )))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;

    use super::*;

    fn stream(events: &[Value]) -> Result<String, Failure> {
        let lines: Vec<_> = events
            .iter()
            .map(|event| {
                format!(
                    "event: {}\ndata: {event}\n\n",
                    event["type"].as_str().unwrap()
                )
            })
            .collect();
        answer(lines.concat().as_bytes())
    }

    #[test]
    fn an_answer_counts_only_once_it_is_complete() {
        let piece = |text: &str| json!({ "type": "response.output_text.delta", "delta": text });
        let end = json!({ "type": "response.completed", "response": {} });
        let start = json!({ "type": "response.created", "response": {} });
        let whole = stream(&[start, piece("{\"a\""), piece(":1}"), end.clone()]);
        assert_eq!(whole, Ok("{\"a\":1}".into()));
        assert!(matches!(stream(&[piece("{}")]), Err(Failure::Down(_))));
        assert!(matches!(
            stream(std::slice::from_ref(&end)),
            Err(Failure::Unusable(_))
        ));
        let refusal = json!({ "type": "response.refusal.delta", "delta": "I can't" });
        let refused = stream(&[refusal, end]);
        assert!(matches!(refused, Err(Failure::Refused(why)) if why.code == "refused"));
        let cut = |reason: &str| {
            let details = json!({ "incomplete_details": { "reason": reason } });
            stream(&[
                piece("{"),
                json!({ "type": "response.incomplete", "response": details }),
            ])
        };
        assert!(matches!(
            cut("max_output_tokens"),
            Err(Failure::Unusable(_))
        ));
        assert!(matches!(cut("content_filter"), Err(Failure::Refused(_))));
        let limit = json!({ "error": { "code": "subscription_sharing_usage_limit_exceeded" } });
        let failed = json!({ "type": "response.failed", "response": limit });
        assert_eq!(stream(&[piece("{"), failed]), Err(Failure::Limit(None)));
    }

    #[test]
    fn what_is_wrong_with_the_plan_is_told_apart_from_the_photo() {
        let told = |status, code: &str| why(status, &json!({ "code": code, "param": null }), None);
        let limit = "subscription_sharing_usage_limit_exceeded";
        assert_eq!(told(429, limit), Failure::Limit(None));
        // Too many requests at once are not the plan's limit.
        assert!(
            matches!(told(429, "rate_limit_exceeded"), Failure::Down(why) if why.code == "limit")
        );
        assert_eq!(
            told(403, "subscription_sharing_user_not_eligible"),
            Failure::NotAllowed
        );
        assert_eq!(told(401, ""), Failure::NoAccess);
        assert_eq!(told(404, "model_not_found"), Failure::Unsupported);
        for status in [0, 500, 503] {
            assert!(matches!(told(status, ""), Failure::Down(why) if why.code == "unavailable"));
        }
        let damaged = told(400, "invalid_image_format");
        assert!(matches!(damaged, Failure::Refused(why) if why.code == "photo_damaged"));
        assert!(matches!(told(400, "x"), Failure::Refused(_)));
    }

    #[test]
    fn nothing_about_the_account_is_told() {
        let error = json!({ "code": "Someone@example.org x", "message": "org-123 is not allowed" });
        let Failure::Down(why) = why(500, &error, None) else {
            panic!()
        };
        assert_eq!(why.detail, "OpenAI: 500 omeoneexampleorgx");
    }
}
