//! Requests to the models behind Cloudflare AI Gateway, and their answers.

use std::collections::BTreeMap;

use base64::{Engine, prelude::BASE64_STANDARD};
use pinhole_api::{Fact, Match, Nearby, NewFact, kinds::KINDS};
use serde_json::{Map, Value, json};

use crate::{
    Unusable,
    find::{self, KIND, NO_PLACE, PLACE, RELATION, RELATIONS},
    read::{self, PROMPT, QUESTION},
};

/// The longest answer about a photo. It includes what the model thinks before.
pub const MAX_OUTPUT_TOKENS: u32 = 8000;
/// The longest request that the backend passes on. Photos are made small enough for it.
pub const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;
const NONE: &str = "none";
const OTHER: &str = "other";

/// What a request is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    ReadPhoto,
    FindPlace,
}

/// Claude models take Anthropic's format, and all others OpenAI's.
pub fn is_claude(model: &str) -> bool {
    model.starts_with("anthropic/")
}

/// Where the gateway takes such a request, after the address of the account.
pub fn path(kind: Use, model: &str) -> &'static str {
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

pub fn tokens(kind: Use, model: &str, answer: &Value) -> Tokens {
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

/// The question about a photo, which must be a JPEG.
pub fn read_photo(model: &str, jpeg: &[u8]) -> Value {
    let image = BASE64_STANDARD.encode(jpeg);
    if is_claude(model) {
        return json!({
            "model": model,
            "max_tokens": MAX_OUTPUT_TOKENS,
            "system": PROMPT,
            "output_config": {
                "effort": "medium",
                "format": { "type": "json_schema", "schema": read::schema() },
            },
            "messages": [{ "role": "user", "content": [
                { "type": "image", "source":
                    { "type": "base64", "media_type": "image/jpeg", "data": image } },
                { "type": "text", "text": QUESTION },
            ] }],
        });
    }
    json!({
        "model": model,
        "max_completion_tokens": MAX_OUTPUT_TOKENS,
        "reasoning_effort": "medium",
        "response_format": { "type": "json_schema", "json_schema":
            { "name": "facts", "strict": true, "schema": read::schema() } },
        "messages": [
            { "role": "system", "content": PROMPT },
            { "role": "user", "content": [
                { "type": "image_url", "image_url":
                    { "url": format!("data:image/jpeg;base64,{image}"), "detail": "high" } },
                { "type": "text", "text": QUESTION },
            ] },
        ],
    })
}

/// What the answer says about the photo.
pub fn photo_read(model: &str, answer: &Value) -> Result<Vec<NewFact>, Unusable> {
    let (text, stopped) = if is_claude(model) {
        let parts = answer["content"].as_array().into_iter().flatten();
        let text = parts.filter_map(|part| part["text"].as_str()).collect();
        (text, &answer["stop_reason"])
    } else {
        let choice = &answer["choices"][0];
        let text = choice["message"]["content"].as_str().unwrap_or_default();
        (text.to_owned(), &choice["finish_reason"])
    };
    match stopped.as_str() {
        Some("length" | "max_tokens") => Err(Unusable {
            code: "too_long",
            again: true,
            detail: "the answer was cut off".into(),
        }),
        Some("refusal" | "content_filter") => Err(Unusable {
            code: "refused",
            again: false,
            detail: "the model refused the photo".into(),
        }),
        _ => read::facts(&text)
            .map_err(|error| Unusable::bad_answer(format!("unusable answer: {error}"))),
    }
}

/// Of equal length, so that they sort by distance like the places.
fn id(n: usize) -> String {
    format!("p{n:03}")
}

fn choice<'a>(instructions: &str, options: impl IntoIterator<Item = (&'a str, &'a str)>) -> Value {
    let criteria: Map<_, _> = options
        .into_iter()
        .map(|(value, text)| (value.to_owned(), text.into()))
        .collect();
    json!({ "type": "choice", "instructions": instructions, "criteria": criteria })
}

/// The question which of these places a sign belongs to. There may be none. None if the sign says too
/// little to ask.
pub fn find_place(model: &str, facts: &[Fact], places: &[Nearby]) -> Option<Value> {
    let sign = find::sign(facts);
    if sign.is_empty() {
        return None;
    }
    let ids: Vec<_> = (1..=places.len()).map(id).collect();
    let line = |place: &Nearby| find::describe(&place.tags, place.distance_m);
    let listed: Map<_, _> = ids
        .iter()
        .zip(places)
        .map(|(id, place)| (id.clone(), line(place).into()))
        .collect();
    let names = places
        .iter()
        .map(|place| place.tags.get("name").map_or("(no name)", String::as_str));
    let options = ids.iter().map(String::as_str).zip(names);
    let kinds = KINDS.iter().map(|(tag, meaning)| {
        let value = tag.split_once('=').map_or(*tag, |(_, value)| value);
        (*tag, if meaning.is_empty() { value } else { meaning })
    });
    let mut questions = json!({
        "kind": choice(KIND, kinds.chain([(OTHER, "None of these kinds fits.")])),
    });
    if !places.is_empty() {
        questions["place"] = choice(PLACE, options.chain([(NONE, NO_PLACE)]));
        questions["relation"] = choice(RELATION, RELATIONS);
    }
    Some(json!({ "model": model, "input": {
        "state": { "sign": sign, "places": listed }, "questions": questions,
    }}))
}

/// The answer comes wrapped once or twice.
fn unwrapped(mut answer: &Value) -> &Value {
    while answer["result"].is_object() {
        answer = &answer["result"];
    }
    answer
}

/// What the answer says about the places, which must be those of the question.
pub fn place_found(model: &str, answer: &Value, places: &[Nearby]) -> Result<Match, Unusable> {
    let answers = &unwrapped(answer)["answers"];
    let chances: BTreeMap<String, f64> = if places.is_empty() {
        BTreeMap::from([(NONE.to_owned(), 1.0)])
    } else {
        serde_json::from_value(answers["place"]["probabilities"].clone())
            .map_err(|error| Unusable::bad_answer(format!("no chances: {error}")))?
    };
    let mut found = Vec::new();
    for (n, place) in places.iter().enumerate() {
        let chance = chances.get(&id(n + 1)).copied().unwrap_or(0.0);
        found.push((place.object, chance.clamp(0.0, 1.0)));
    }
    // Stable, so equal chances stay sorted by distance.
    found.sort_by(|a, b| b.1.total_cmp(&a.1));
    let kind = answers["kind"]["choice"].as_str().unwrap_or(OTHER);
    Ok(Match {
        model: model.to_owned(),
        places: found,
        none_chance: chances.get(NONE).copied().unwrap_or(0.0).clamp(0.0, 1.0),
        renamed: answers["relation"]["choice"] == "renamed",
        kind: KINDS
            .iter()
            .any(|(known, _)| *known == kind)
            .then(|| kind.to_owned()),
    })
}
