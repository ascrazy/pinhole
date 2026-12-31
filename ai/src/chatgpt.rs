//! Questions to the models on someone's own ChatGPT plan, in the format of OpenAI's Responses API, and
//! their answers. An answer is only the text in it, because it comes in pieces.
//!
//! A plan takes less than an API key does: always `store: false` and `stream: true`, no system message, and
//! no limit for the length of an answer.

use base64::{Engine, prelude::BASE64_STANDARD};
use pinhole_core::data::{Fact, Match, Nearby, NewFact};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    Unusable,
    find::{self, KIND, NO_PLACE, NONE, PLACE, RELATION, RELATIONS, id},
    read::{self, PROMPT, QUESTION},
};

/// Reads photos.
pub const READS: &str = "gpt-6.2-sol";
/// Finds places. It costs a twentieth of the other one, but misreads phone numbers on photos.
pub const FINDS: &str = "gpt-6-luna";

const SURE: &str = "How likely it is, from 0 to 100, that exactly this place is the business on the sign, or that \
                    none is.";

fn question(model: &str, instructions: &str, content: &Value, name: &str, schema: &Value) -> Value {
    json!({
        "model": model,
        "instructions": instructions,
        "input": [{ "role": "user", "content": content }],
        "reasoning": { "effort": "low" },
        "text": { "format":
            { "type": "json_schema", "name": name, "strict": true, "schema": schema } },
        "store": false,
        "stream": true,
    })
}

/// The question about a photo, which must be a JPEG.
pub fn read_photo(jpeg: &[u8]) -> Value {
    let image = format!("data:image/jpeg;base64,{}", BASE64_STANDARD.encode(jpeg));
    let content = json!([
        { "type": "input_image", "detail": "high", "image_url": image },
        { "type": "input_text", "text": QUESTION },
    ]);
    question(READS, PROMPT, &content, "facts", &read::schema())
}

/// What the answer says about the photo.
pub fn photo_read(answer: &str) -> Result<Vec<NewFact>, Unusable> {
    read::facts(answer).map_err(|error| Unusable::bad_answer(format!("unusable answer: {error}")))
}

fn listed<'a>(options: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let lines = options
        .into_iter()
        .map(|(value, meaning)| format!("\n- {value}: {meaning}"));
    lines.collect()
}

/// The question which of these places a sign belongs to. There may be none. None if the sign says too
/// little to ask.
pub fn find_place(facts: &[Fact], places: &[Nearby]) -> Option<Value> {
    let sign = find::sign(facts);
    if sign.is_empty() {
        return None;
    }
    let one_of = |values: Vec<String>| json!({ "type": "string", "enum": values });
    let kinds = find::kinds().map(|(tag, _)| tag.to_owned()).collect();
    let mut words = vec![format!("kind: {KIND}{}", listed(find::kinds()))];
    let mut fields = json!({ "kind": one_of(kinds) });
    if !places.is_empty() {
        let ids = (1..=places.len()).map(id).chain([NONE.to_owned()]);
        let relations = RELATIONS.iter().map(|(value, _)| (*value).to_owned());
        fields["place"] = one_of(ids.collect());
        fields["relation"] = one_of(relations.collect());
        // The model answers in the order of the alphabet, and has to choose before it can be sure.
        fields["sure"] = json!({ "type": "integer" });
        words.extend([
            format!("place: {PLACE}{}", listed([(NONE, NO_PLACE)])),
            format!("relation: {RELATION}{}", listed(RELATIONS)),
            format!("sure: {SURE}"),
        ]);
    }
    let names: Vec<_> = fields
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, _)| name)
        .collect();
    let schema = json!({ "type": "object", "required": names, "properties": fields,
                         "additionalProperties": false });
    let state = json!({ "sign": sign, "places": find::listed(places) }).to_string();
    let content = json!([{ "type": "input_text", "text": state }]);
    Some(question(
        FINDS,
        &words.join("\n\n"),
        &content,
        "place",
        &schema,
    ))
}

#[derive(Deserialize)]
struct Found {
    kind: String,
    place: Option<String>,
    relation: Option<String>,
    sure: Option<f64>,
}

/// What the answer says about the places, which must be those of the question.
///
/// The model only names one place and says how sure it is, and it can be very sure of a wrong one. So
/// nothing should depend on that number. The other places have no chance, and stay sorted by distance.
pub fn place_found(answer: &str, places: &[Nearby]) -> Result<Match, Unusable> {
    let found: Found = serde_json::from_str(answer)
        .map_err(|error| Unusable::bad_answer(format!("unusable answer: {error}")))?;
    let chosen = match found.place.as_deref() {
        None if places.is_empty() => None,
        Some(NONE) => None,
        Some(chosen) if (1..=places.len()).any(|n| id(n) == chosen) => Some(chosen),
        _ => return Err(Unusable::bad_answer("not one of the places")),
    };
    let sure = (found.sure.unwrap_or(100.0) / 100.0).clamp(0.0, 1.0);
    let chance = |n: usize| if chosen == Some(&id(n)) { sure } else { 0.0 };
    let mut all: Vec<_> = (1..)
        .map(chance)
        .zip(places)
        .map(|(c, place)| (place.object, c))
        .collect();
    // Also at the top if the model is not sure at all.
    if let Some(at) = (1..=places.len()).position(|n| chosen == Some(&id(n))) {
        all[..=at].rotate_right(1);
    }
    Ok(Match {
        model: FINDS.to_owned(),
        places: all,
        none_chance: if chosen.is_none() { sure } else { 0.0 },
        renamed: found.relation.as_deref() == Some("renamed"),
        kind: find::known_kind(&found.kind),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use pinhole_core::data::{Owner, Tags};

    use super::*;

    fn name(text: &str) -> Fact {
        Fact {
            id: "f".into(),
            photo_id: "p".into(),
            kind: "name".into(),
            text: Some(text.into()),
            hours: None,
            days_guessed: false,
            quote: None,
            owner: Owner::Business,
            certain: true,
            temporary: false,
            area: None,
        }
    }

    fn nearby(count: i64) -> Vec<Nearby> {
        let place = |id| Nearby {
            object: format!("node/{id}").parse().unwrap(),
            tags: Tags::from([
                ("shop".into(), "bakery".into()),
                ("name".into(), "Bakkerij".into()),
            ]),
            distance_m: id as f64,
        };
        (1..=count).map(place).collect()
    }

    /// From developers.openai.com/siwc/token-sharing-open-source/preview-limitations.
    const REFUSED: [&str; 14] = [
        "background",
        "conversation",
        "max_output_tokens",
        "max_tool_calls",
        "metadata",
        "moderation",
        "previous_response_id",
        "prompt",
        "safety_identifier",
        "temperature",
        "top_logprobs",
        "top_p",
        "truncation",
        "user",
    ];

    #[test]
    fn questions_have_only_what_a_plan_takes() {
        let place = find_place(&[name("Bakkerij")], &nearby(3)).unwrap();
        for question in [read_photo(&[0xff, 0xd8]), place] {
            assert_eq!(
                (&question["store"], &question["stream"]),
                (&json!(false), &json!(true))
            );
            assert_eq!(question["text"]["format"]["strict"], true);
            assert!(REFUSED.iter().all(|field| question.get(field).is_none()));
            assert_eq!(question["input"][0]["role"], "user");
        }
    }

    /// Every object in a strict schema names all of its fields, and allows no others.
    #[test]
    fn the_schema_of_a_place_is_strict() {
        let schema = |places: &[Nearby]| {
            find_place(&[name("Bakkerij")], places).unwrap()["text"]["format"]["schema"].clone()
        };
        let some = schema(&nearby(2));
        assert_eq!(
            some["required"],
            json!(["kind", "place", "relation", "sure"])
        );
        assert_eq!(
            some["properties"]["place"]["enum"],
            json!(["p001", "p002", "none"])
        );
        assert_eq!(some["additionalProperties"], false);
        assert_eq!(schema(&[])["required"], json!(["kind"]));
        assert_eq!(find_place(&[], &nearby(2)), None);
    }

    #[test]
    fn the_chosen_place_comes_first() {
        let answer = |place: &str, sure: i64| {
            json!({ "kind": "shop=bakery", "place": place, "relation": "same", "sure": sure })
                .to_string()
        };
        let found = place_found(&answer("p003", 99), &nearby(3)).unwrap();
        let ids: Vec<_> = found
            .places
            .iter()
            .map(|(place, chance)| (place.id, *chance))
            .collect();
        assert_eq!(ids, [(3, 0.99), (1, 0.0), (2, 0.0)]);
        assert_eq!((found.none_chance, found.model.as_str()), (0.0, FINDS));
        assert_eq!(found.kind.as_deref(), Some("shop=bakery"));
        let unsure = place_found(&answer("p002", 0), &nearby(3)).unwrap();
        assert_eq!(unsure.places[0].0.id, 2);
        let none = place_found(&answer("none", 400), &nearby(3)).unwrap();
        assert_eq!((none.none_chance, none.places[0].1), (1.0, 0.0));
        // Places that were not in the question.
        assert!(place_found(&answer("p004", 90), &nearby(3)).is_err());
        assert!(place_found("{}", &nearby(3)).is_err());
        let alone = place_found(r#"{"kind":"other"}"#, &[]).unwrap();
        assert_eq!((alone.kind, alone.none_chance), (None, 1.0));
    }
}
