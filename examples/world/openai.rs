//! Stands in for OpenAI, as a plan of ChatGPT sees it: gives access, and answers questions. It refuses what
//! OpenAI's documentation says is refused. The phone's tests use it as well.
#![allow(dead_code)] // Neither of them needs all of it.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use aws_lc_rs::{
    rand::SystemRandom,
    rsa::KeySize,
    signature::{KeyPair, RSA_PKCS1_SHA256, RsaKeyPair},
};
use axum::{
    Form, Json, Router,
    body::Bytes,
    extract::Query,
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use base64::{
    Engine,
    prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::time::sleep;
use uuid::Uuid;

/// How the plan is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mood {
    Well,
    /// Takes 20 seconds for a photo.
    Slow,
    /// Its limit is reached.
    Limit,
    /// The same, and it says when there is more: in two hours.
    LimitUntil,
    NotAllowed,
    /// It has none of the models.
    Unsupported,
    /// The mapper has disconnected the app in ChatGPT's settings.
    Ended,
    Down,
    /// The model does not want to read any photo.
    Refuses,
    /// The connection breaks in the middle of each answer.
    BreaksOff,
}

/// What the models say: about a JPEG, and about a sign with the places around it.
pub(crate) trait Models: Send + Sync + 'static {
    fn read(&self, jpeg: &[u8]) -> String;
    fn find(&self, state: &Value) -> Value;
}

pub(crate) struct OpenAi {
    inner: Mutex<Inner>,
    models: Box<dyn Models>,
    /// Signs who someone is.
    key: RsaKeyPair,
}

pub(crate) struct Inner {
    pub mood: Mood,
    /// How long an answer takes.
    pub slowness: Duration,
    /// What works right now.
    access: HashSet<String>,
    refresh: HashSet<String>,
    /// How often each model was asked and gave an answer that counts.
    pub asked: HashMap<String, usize>,
    pub renewed: usize,
    /// Codes that were given to browsers, with what they are for.
    codes: HashMap<String, HashMap<String, String>>,
    /// Whose accounts the browser is signed in to.
    pub subject: &'static str,
    /// Whether they let the app use their plan.
    pub allows_plan: bool,
    /// How many sign-ins an app ended.
    pub revoked: usize,
}

type Shared = Arc<OpenAi>;

fn problem(status: u16, code: &str) -> Response {
    let error = json!({ "error": { "code": code, "message": "About org-example", "param": null } });
    (StatusCode::from_u16(status).unwrap(), Json(error)).into_response()
}

fn secret() -> String {
    Uuid::new_v4().to_string()
}

impl OpenAi {
    pub(crate) fn new(models: impl Models) -> Shared {
        Arc::new(Self {
            inner: Mutex::new(Inner {
                mood: Mood::Well,
                slowness: Duration::ZERO,
                access: HashSet::new(),
                refresh: HashSet::new(),
                asked: HashMap::new(),
                renewed: 0,
                codes: HashMap::new(),
                subject: "someone",
                allows_plan: true,
                revoked: 0,
            }),
            models: Box::new(models),
            key: RsaKeyPair::generate(KeySize::Rsa2048).unwrap(),
        })
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap()
    }

    pub(crate) fn asked(&self, model: &str) -> usize {
        self.lock().asked.get(model).copied().unwrap_or(0)
    }

    /// A secret with which an app gets access.
    pub(crate) fn invite(&self) -> String {
        let secret = secret();
        self.lock().refresh.insert(secret.clone());
        secret
    }

    /// Access ends early, as if an hour had passed.
    pub(crate) fn end_access(&self) {
        self.lock().access.clear();
    }

    fn give_access(&self) -> Value {
        let (access, refresh) = (secret(), secret());
        let mut inner = self.lock();
        inner.access.insert(access.clone());
        inner.refresh.insert(refresh.clone());
        json!({ "access_token": access, "refresh_token": refresh, "token_type": "Bearer",
                "expires_in": 3600 })
    }

    fn tokens(&self, form: &HashMap<String, String>) -> Response {
        let get = |name: &str| form.get(name).map(String::as_str).unwrap_or_default();
        if get("resource") != "https://api.openai.com/v1" || get("client_id").is_empty() {
            return problem(400, "invalid_request");
        }
        if self.lock().mood == Mood::Down {
            return problem(503, "");
        }
        let is_known = {
            let mut inner = self.lock();
            // Each one works once.
            inner.mood != Mood::Ended && inner.refresh.remove(get("refresh_token"))
        };
        if get("grant_type") == "authorization_code" {
            return self.exchange(form);
        }
        if get("grant_type") != "refresh_token" || !is_known {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "invalid_grant" })),
            )
                .into_response();
        }
        self.lock().renewed += 1;
        Json(self.give_access()).into_response()
    }

    /// The page that asks for permission. With `allow=yes`, nobody has to tap.
    fn authorize(&self, ask: &HashMap<String, String>, address: &str) -> Response {
        let get = |name: &str| ask.get(name).map(String::as_str).unwrap_or_default();
        let redirect = get("redirect_uri");
        let is_right = redirect.starts_with("http://127.0.0.1:")
            && redirect.ends_with("/auth/callback")
            && get("ext_agent_host_id").starts_with("urn:uuid:")
            && get("code_challenge_method") == "S256"
            && get("scope").contains("offline_access")
            && !get("nonce").is_empty();
        if !is_right {
            return (StatusCode::BAD_REQUEST, "This is not a sign-in").into_response();
        }
        let state = get("state");
        let no = format!("{redirect}?error=access_denied&state={state}");
        if get("allow") == "no" {
            return Redirect::to(&no).into_response();
        }
        let mut ask = ask.clone();
        let is_new = get("client_id") == "dynamic_agent_client";
        if is_new {
            ask.insert("client_id".into(), format!("oaiapp_{}", secret()));
        }
        let code = secret();
        let mut yes = format!("{redirect}?code={code}&state={state}");
        if is_new {
            yes += &format!("&client_id={}", ask["client_id"]);
        }
        ask.insert("issuer".into(), address.into());
        let is_quick = get("allow") == "yes";
        self.lock().codes.insert(code, ask);
        if is_quick {
            return Redirect::to(&yes).into_response();
        }
        Html(format!(
            "<!doctype html><meta name=viewport content='width=device-width'><title>Stand-in</title>\
             <h1>Not OpenAI</h1><p>Let Pinhole use your ChatGPT plan?</p>\
             <p><a style='font-size:2rem' href='{yes}'>Continue</a></p>\
             <p><a style='font-size:2rem' href='{no}'>Cancel</a></p>"
        ))
        .into_response()
    }

    fn exchange(&self, form: &HashMap<String, String>) -> Response {
        let code = form.get("code").cloned().unwrap_or_default();
        let ask = self.lock().codes.remove(&code);
        let challenge = |verifier: &String| BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(verifier));
        let fits = |ask: &HashMap<String, String>| {
            form.get("code_verifier").map(challenge).as_ref() == ask.get("code_challenge")
                && form.get("redirect_uri") == ask.get("redirect_uri")
                && form.get("client_id") == ask.get("client_id")
        };
        let Some(ask) = ask.filter(fits) else {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "invalid_grant" })),
            )
                .into_response();
        };
        let (subject, allows_plan) = {
            let inner = self.lock();
            (inner.subject, inner.allows_plan)
        };
        let scopes = ask["scope"].split(' ');
        let scopes = scopes.filter(|scope| allows_plan || !scope.starts_with("chatgpt."));
        let mut tokens = self.give_access();
        tokens["scope"] = json!(scopes.collect::<Vec<_>>().join(" "));
        tokens["id_token"] = json!(self.sign(&json!({
            "iss": ask["issuer"], "aud": [ask["client_id"]], "exp": 9_999_999_999_i64,
            "nonce": ask["nonce"], "sub": subject, "email": format!("{subject}@example.org"),
        })));
        Json(tokens).into_response()
    }

    fn sign(&self, claims: &Value) -> String {
        let part = |value: &Value| BASE64_URL_SAFE_NO_PAD.encode(value.to_string());
        let signed = format!(
            "{}.{}",
            part(&json!({ "alg": "RS256", "kid": "k" })),
            part(claims)
        );
        let mut signature = vec![0; self.key.public_modulus_len()];
        let random = SystemRandom::new();
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &random,
                signed.as_bytes(),
                &mut signature,
            )
            .unwrap();
        format!("{signed}.{}", BASE64_URL_SAFE_NO_PAD.encode(signature))
    }

    fn keys(&self) -> Value {
        // Two whole numbers after each other, of which the first always has 2048 bits here.
        let public = self.key.public_key().as_ref();
        let (n, e) = (&public[9..265], &public[267..]);
        let number = |bytes: &[u8]| BASE64_URL_SAFE_NO_PAD.encode(bytes);
        json!({ "keys": [{ "kty": "RSA", "alg": "RS256", "kid": "k", "n": number(n),
                           "e": number(e) }] })
    }

    fn revoke(&self, form: &HashMap<String, String>) -> StatusCode {
        let mut inner = self.lock();
        if inner.mood == Mood::Down {
            return StatusCode::SERVICE_UNAVAILABLE;
        }
        if inner
            .refresh
            .remove(form.get("token").map(String::as_str).unwrap_or_default())
        {
            inner.revoked += 1;
        }
        StatusCode::OK
    }

    async fn respond(&self, headers: HeaderMap, body: Bytes) -> Response {
        let bearer = headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok());
        let access = bearer.and_then(|value| value.strip_prefix("Bearer "));
        let (mood, slowness, is_known) = {
            let inner = self.lock();
            let is_known = access.is_some_and(|access| inner.access.contains(access));
            (inner.mood, inner.slowness, is_known)
        };
        if !is_known || mood == Mood::Ended {
            return problem(401, "invalid_token");
        }
        let body: Value = serde_json::from_slice(&body).unwrap();
        if let Err(field) = check(&body) {
            println!("ChatGPT does not take {field}");
            return problem(400, "subscription_sharing_unsupported_capability");
        }
        let limit = "subscription_sharing_usage_limit_exceeded";
        match mood {
            Mood::Limit => return problem(429, limit),
            Mood::LimitUntil => {
                return ([(header::RETRY_AFTER, "7200")], problem(429, limit)).into_response();
            }
            Mood::NotAllowed => return problem(403, "subscription_sharing_user_not_eligible"),
            Mood::Unsupported => return problem(404, "model_not_found"),
            Mood::Down => return problem(503, "subscription_sharing_usage_unavailable"),
            _ => {}
        }
        let content = &body["input"][0]["content"];
        let image = content[0]["image_url"].as_str();
        let model = body["model"].as_str().unwrap().to_owned();
        println!(
            "ChatGPT, {model}: {}",
            if image.is_some() {
                "read a photo"
            } else {
                "found a place"
            }
        );
        *self.lock().asked.entry(model).or_default() += 1;
        let answer = if let Some(image) = image {
            sleep(if mood == Mood::Slow {
                Duration::from_secs(20)
            } else {
                slowness
            })
            .await;
            let jpeg = image.strip_prefix("data:image/jpeg;base64,").unwrap();
            self.models.read(&BASE64_STANDARD.decode(jpeg).unwrap())
        } else {
            let state = serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap();
            self.models.find(&state).to_string()
        };
        let mut events = vec![json!({ "type": "response.created" })];
        if mood == Mood::Refuses {
            events.push(json!({ "type": "response.refusal.delta", "delta": "I can't help." }));
        } else {
            let middle = answer
                .char_indices()
                .nth(answer.chars().count() / 2)
                .unwrap()
                .0;
            let (start, end) = answer.split_at(middle);
            let piece = |text| json!({ "type": "response.output_text.delta", "delta": text });
            events.extend([piece(start), piece(end)]);
        }
        if mood == Mood::BreaksOff {
            events.pop();
        } else {
            let usage = json!({ "input_tokens": 4000, "output_tokens": 500 });
            events.push(json!({ "type": "response.completed", "response": { "usage": usage } }));
        }
        let line = |event: &Value| {
            format!(
                "event: {}\ndata: {event}\n\n",
                event["type"].as_str().unwrap()
            )
        };
        let events: String = events.iter().map(line).collect();
        ([(header::CONTENT_TYPE, "text/event-stream")], events).into_response()
    }
}

/// Says what a plan does not take. From developers.openai.com/siwc/token-sharing-open-source.
fn check(body: &Value) -> Result<(), String> {
    let known = [
        "model",
        "instructions",
        "input",
        "reasoning",
        "text",
        "store",
        "stream",
    ];
    let unknown = body
        .as_object()
        .unwrap()
        .keys()
        .find(|key| !known.contains(&key.as_str()));
    if let Some(key) = unknown {
        return Err(key.clone());
    }
    if body["store"] != false || body["stream"] != true {
        return Err("store or stream".into());
    }
    if body["input"][0]["role"] != "user" {
        return Err("a system message".into());
    }
    let format = &body["text"]["format"];
    if format["strict"] != true {
        return Err("a loose format".into());
    }
    is_strict(&format["schema"])
        .then_some(())
        .ok_or_else(|| "this schema".into())
}

/// Whether every object in a schema names all of its fields, and takes no others.
fn is_strict(schema: &Value) -> bool {
    match schema {
        Value::Array(all) => all.iter().all(is_strict),
        Value::Object(fields) => {
            let is_complete = schema["type"] != "object" || {
                let names: Vec<_> = schema["properties"].as_object().unwrap().keys().collect();
                schema["additionalProperties"] == false && schema["required"] == json!(names)
            };
            is_complete && fields.values().all(is_strict)
        }
        _ => true,
    }
}

pub(crate) fn routes<S: Clone + Send + Sync + 'static>(openai: &Shared) -> Router<S> {
    let [tokens, responses, authorize, keys, revoke] = [(); 5].map(|()| Arc::clone(openai));
    Router::new()
        .route(
            "/api/accounts/authorize",
            get(
                async move |Query(ask): Query<HashMap<String, String>>, headers: HeaderMap| {
                    let host = headers[header::HOST].to_str().unwrap();
                    authorize.authorize(&ask, &format!("http://{host}/openai"))
                },
            ),
        )
        .route(
            "/.well-known/jwks.json",
            get(async move || Json(keys.keys())),
        )
        .route(
            "/api/accounts/oauth/revoke",
            post(async move |Form(form): Form<HashMap<String, String>>| revoke.revoke(&form)),
        )
        .route(
            "/api/accounts/oauth/token",
            post(async move |Form(form): Form<HashMap<String, String>>| tokens.tokens(&form)),
        )
        .route(
            "/v1/responses",
            post(async move |headers: HeaderMap, body: Bytes| {
                responses.respond(headers, body).await
            }),
        )
}
