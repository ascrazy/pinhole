//! The form that questions must have before we pay for them.
//!
//! Only what is in here is allowed, and everything else is refused at every level: a second photo, a link,
//! another message or tools. What goes on to the gateway is written anew from what was understood, so a
//! model never sees anything that was not checked, not even if it reads odd JSON differently.
//!
//! Phones stay installed for long, so the forms must also fit what earlier versions of the app send. New
//! fields must be on the server before a phone sends them. Phones sort the fields by name, and so do these
//! structs: then a question goes on byte by byte as it came.

use std::{collections::BTreeSet, fmt, marker::PhantomData};

use base64::{Engine, prelude::BASE64_STANDARD};
use pinhole_protocol::{MAX_OUTPUT_TOKENS, MAX_PHOTO_EDGE, MAX_QUESTION_BYTES, Models, is_claude};
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{Error, MapAccess, Visitor},
};
use zune_core::{bytestream::ZCursor, options::DecoderOptions};
use zune_jpeg::JpegDecoder;

use crate::budget::Use;

/// The longest question about a place. 120 places and all kinds of businesses have about 40 KB.
const MAX_PLACES: usize = 256 * 1024;
/// The longest question about a photo, without the photo.
const MAX_WORDS: usize = 32 * 1024;

const FORM: &str = "not a question for this model";

pub(crate) fn longest(kind: Use) -> usize {
    match kind {
        Use::ReadPhoto => MAX_QUESTION_BYTES,
        Use::FindPlace => MAX_PLACES,
    }
}

/// What to send to the gateway for a question of a phone. If we don't want to pay for it, says why.
pub(crate) fn checked(
    models: &Models,
    kind: Use,
    question: &[u8],
) -> Result<Vec<u8>, &'static str> {
    if question.len() > longest(kind) {
        return Err("the question is too long");
    }
    match kind {
        Use::FindPlace => {
            let asked: Jev = parsed(question)?;
            offered(&models.finds, &asked.model)?;
            written(&asked, question.len())
        }
        Use::ReadPhoto if is_claude(&models.reads) => {
            let asked: Claude = parsed(question)?;
            offered(&models.reads, &asked.model)?;
            let (FromUser { content, .. },) = &asked.messages;
            about_photo(&asked, asked.max_tokens, content.0.source.data, question)
        }
        Use::ReadPhoto => {
            let asked: OpenAi = parsed(question)?;
            offered(&models.reads, &asked.model)?;
            let (_, FromUser { content, .. }) = &asked.messages;
            let photo = content.0.image_url.url;
            let photo = photo.strip_prefix("data:image/jpeg;base64,");
            let photo = photo.ok_or("the photo is not in the question")?;
            about_photo(&asked, asked.max_completion_tokens, photo, question)
        }
    }
}

fn parsed<'a, T: Deserialize<'a>>(question: &'a [u8]) -> Result<T, &'static str> {
    // The error could quote the question, so nobody gets to see it.
    serde_json::from_slice(question).map_err(|_| FORM)
}

fn offered(wanted: &str, model: &str) -> Result<(), &'static str> {
    if wanted == model {
        Ok(())
    } else {
        Err("this model is not offered")
    }
}

/// With all the memory at once, because growing would copy the photo several times.
fn written(asked: &impl Serialize, length: usize) -> Result<Vec<u8>, &'static str> {
    let mut question = Vec::with_capacity(length);
    serde_json::to_writer(&mut question, asked).map_err(|_| FORM)?;
    Ok(question)
}

fn about_photo(
    asked: &impl Serialize,
    longest_answer: u32,
    photo: &str,
    question: &[u8],
) -> Result<Vec<u8>, &'static str> {
    if longest_answer > MAX_OUTPUT_TOKENS {
        return Err("the answer could be too long");
    }
    // The photo is counted as it was sent, so there is no need to decode one with too many words.
    if question.len() - photo.len() > MAX_WORDS {
        return Err("the question has too many words");
    }
    if !is_photo(photo) {
        return Err("the photo is not one that the app makes");
    }
    written(asked, question.len())
}

/// Reads only the header. Decoding the picture would need far more memory, and what a model takes for a
/// photo depends on its size and not on what it shows.
fn is_photo(base64: &str) -> bool {
    let jpeg = BASE64_STANDARD.decode(base64);
    jpeg.is_ok_and(|jpeg| longest_edge(&jpeg).is_some_and(|edge| edge <= MAX_PHOTO_EDGE as usize))
}

/// None if it is not a JPEG.
fn longest_edge(photo: &[u8]) -> Option<usize> {
    if !photo.starts_with(&[0xff, 0xd8, 0xff]) {
        return None;
    }
    let options = DecoderOptions::default()
        .set_strict_mode(false)
        .set_max_width(usize::MAX)
        .set_max_height(usize::MAX);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(photo), options);
    decoder.decode_headers().ok()?;
    let (width, height) = decoder.dimensions()?;
    (width > 0 && height > 0).then(|| width.max(height))
}

/// Texts that always are the same.
macro_rules! words {
    ($($name:ident: $($variant:ident = $text:literal),+;)+) => {$(
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
        enum $name { $(#[serde(rename = $text)] $variant),+ }
    )+};
}

words! {
    SystemRole: System = "system";
    UserRole: User = "user";
    TextType: Text = "text";
    ImageUrlType: ImageUrl = "image_url";
    ImageType: Image = "image";
    SourceType: Base64 = "base64";
    MediaType: Jpeg = "image/jpeg";
    Detail: High = "high";
    SchemaType: JsonSchema = "json_schema";
    ChoiceType: Choice = "choice";
    // Before PR #126, phones sent "medium" to every model.
    Effort: Minimal = "minimal", Low = "low", Medium = "medium", High = "high";
    SignField: Name = "name", Category = "category", Hours = "hours", Phone = "phone", Website = "website";
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct OpenAi<'a> {
    max_completion_tokens: u32,
    #[serde(borrow)]
    messages: (FromSystem, FromUser<ImageUrlPart<'a>>),
    model: String,
    reasoning_effort: Effort,
    response_format: ResponseFormat,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct FromSystem {
    content: String,
    role: SystemRole,
}

/// Exactly one photo, and one text after it.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct FromUser<Image> {
    content: (Image, TextPart),
    role: UserRole,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TextPart {
    text: String,
    #[serde(rename = "type")]
    kind: TextType,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ImageUrlPart<'a> {
    #[serde(borrow)]
    image_url: ImageUrl<'a>,
    #[serde(rename = "type")]
    kind: ImageUrlType,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ImageUrl<'a> {
    detail: Detail,
    /// Not copied. That also refuses every text with escapes, which base64 never needs.
    url: &'a str,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ResponseFormat {
    json_schema: NamedSchema,
    #[serde(rename = "type")]
    kind: SchemaType,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct NamedSchema {
    name: String,
    schema: Schema,
    strict: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Claude<'a> {
    max_tokens: u32,
    #[serde(borrow)]
    messages: (FromUser<ImagePart<'a>>,),
    model: String,
    output_config: OutputConfig,
    system: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ImagePart<'a> {
    #[serde(borrow)]
    source: Source<'a>,
    #[serde(rename = "type")]
    kind: ImageType,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Source<'a> {
    /// Not copied, as in [`ImageUrl`].
    data: &'a str,
    media_type: MediaType,
    #[serde(rename = "type")]
    kind: SourceType,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct OutputConfig {
    effort: Effort,
    format: OutputFormat,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct OutputFormat {
    schema: Schema,
    #[serde(rename = "type")]
    kind: SchemaType,
}

/// The parts of JSON Schema that describe our answers. Links to other schemas are not among them.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Schema {
    #[serde(skip_serializing_if = "Option::is_none")]
    additional_properties: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    any_of: Option<Vec<Schema>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(rename = "enum", skip_serializing_if = "Option::is_none")]
    one_of: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    items: Option<Box<Schema>>,
    /// Models answer in this order.
    #[serde(skip_serializing_if = "Option::is_none")]
    properties: Option<InOrder<String, Schema>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    required: Option<Vec<String>>,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Jev {
    input: Input,
    model: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Input {
    questions: Questions,
    state: State,
}

/// Without places, there only is the question about the kind of business.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Questions {
    kind: Choice,
    #[serde(skip_serializing_if = "Option::is_none")]
    place: Option<Choice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    relation: Option<Choice>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    criteria: InOrder<String, String>,
    instructions: String,
    #[serde(rename = "type")]
    kind: ChoiceType,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct State {
    places: InOrder<String, String>,
    sign: InOrder<SignField, String>,
}

/// An object whose fields keep their order, and of which there may be only one with each name.
struct InOrder<K, V>(Vec<(K, V)>);

impl<K: Serialize, V: Serialize> Serialize for InOrder<K, V> {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.collect_map(self.0.iter().map(|(key, value)| (key, value)))
    }
}

impl<'de, K, V> Deserialize<'de> for InOrder<K, V>
where
    K: Deserialize<'de> + Ord + Clone,
    V: Deserialize<'de>,
{
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Fields<K, V>(PhantomData<(K, V)>);

        impl<'de, K, V> Visitor<'de> for Fields<K, V>
        where
            K: Deserialize<'de> + Ord + Clone,
            V: Deserialize<'de>,
        {
            type Value = InOrder<K, V>;

            fn expecting(&self, to: &mut fmt::Formatter) -> fmt::Result {
                to.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let (mut names, mut fields) = (BTreeSet::new(), Vec::new());
                while let Some((name, value)) = map.next_entry::<K, V>()? {
                    if !names.insert(name.clone()) {
                        return Err(A::Error::custom("a field appears twice"));
                    }
                    fields.push((name, value));
                }
                Ok(InOrder(fields))
            }
        }

        from.deserialize_map(Fields(PhantomData))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::io::Cursor;

    use image::{ImageFormat, RgbImage};
    use pinhole_ai::cloudflare;
    use pinhole_core::data::{Fact, Nearby, ObjectId, ObjectType, Owner};
    use serde_json::{Value, json};

    use super::*;

    const OPENAI: &str = "meta/muse-ember-1.1";
    const CLAUDE: &str = "anthropic/claude-haiku-5.5";
    const JEV: &str = "typesafe/jev-1.14.0";
    const LINK: &str = "https://example.org/a.jpg";

    fn check(reads: &str, kind: Use, question: &str) -> Result<String, &'static str> {
        let models = Models {
            reads: reads.into(),
            finds: JEV.into(),
        };
        let sent = checked(&models, kind, question.as_bytes())?;
        Ok(String::from_utf8(sent).unwrap())
    }

    fn picture(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
        let mut file = Cursor::new(Vec::new());
        let picture = RgbImage::new(width, height);
        picture.write_to(&mut file, format).unwrap();
        file.into_inner()
    }

    fn photo() -> Vec<u8> {
        picture(40, 30, ImageFormat::Jpeg)
    }

    /// Where the parts of a question about a photo are, in both formats.
    struct Places {
        model: &'static str,
        /// The text that holds the photo, and what is before the base64 in it.
        photo: &'static str,
        prefix: &'static str,
        user: &'static str,
        limit: &'static str,
        effort: &'static str,
        schema: &'static str,
        /// Every object besides the schema.
        objects: &'static [&'static str],
    }

    const BOTH: [Places; 2] = [
        Places {
            model: OPENAI,
            photo: "/messages/1/content/0/image_url/url",
            prefix: "data:image/jpeg;base64,",
            user: "/messages/1",
            limit: "/max_completion_tokens",
            effort: "/reasoning_effort",
            schema: "/response_format/json_schema/schema",
            objects: &[
                "",
                "/messages/0",
                "/messages/1",
                "/messages/1/content/0",
                "/messages/1/content/0/image_url",
                "/messages/1/content/1",
                "/response_format",
                "/response_format/json_schema",
            ],
        },
        Places {
            model: CLAUDE,
            photo: "/messages/0/content/0/source/data",
            prefix: "",
            user: "/messages/0",
            limit: "/max_tokens",
            effort: "/output_config/effort",
            schema: "/output_config/format/schema",
            objects: &[
                "",
                "/messages/0",
                "/messages/0/content/0",
                "/messages/0/content/0/source",
                "/messages/0/content/1",
                "/output_config",
                "/output_config/format",
            ],
        },
    ];

    impl Places {
        fn question(&self) -> Value {
            cloudflare::read_photo(self.model, &photo())
        }

        fn check(&self, question: &str) -> Result<String, &'static str> {
            check(self.model, Use::ReadPhoto, question)
        }

        /// Whether it is accepted after a change of the part at `path`.
        fn with(&self, path: &str, change: impl FnOnce(&mut Value)) -> bool {
            let mut question = self.question();
            change(at(&mut question, path));
            self.check(&question.to_string()).is_ok()
        }

        fn with_photo(&self, photo: impl Into<String>) -> bool {
            let photo = photo.into();
            self.with(self.photo, |old| *old = photo.into())
        }
    }

    fn at<'a>(question: &'a mut Value, path: &str) -> &'a mut Value {
        question.pointer_mut(path).unwrap()
    }

    fn insert(at: &mut Value, name: &str, value: Value) {
        at.as_object_mut().unwrap().insert(name.into(), value);
    }

    /// All ways to write one field of an object twice, once for each field at every level.
    fn with_twins(value: &Value) -> Vec<String> {
        match value {
            Value::Object(fields) => {
                let written: Vec<_> = fields.iter().map(|(k, v)| format!("{k:?}:{v}")).collect();
                let mut all = Vec::new();
                for (n, (name, value)) in fields.iter().enumerate() {
                    all.push(format!("{{{},{}}}", written.join(","), written[n]));
                    for inner in with_twins(value) {
                        let mut parts = written.clone();
                        parts[n] = format!("{name:?}:{inner}");
                        all.push(format!("{{{}}}", parts.join(",")));
                    }
                }
                all
            }
            Value::Array(items) => {
                let written: Vec<_> = items.iter().map(Value::to_string).collect();
                let mut all = Vec::new();
                for (n, item) in items.iter().enumerate() {
                    for inner in with_twins(item) {
                        let mut parts = written.clone();
                        parts[n] = inner;
                        all.push(format!("[{}]", parts.join(",")));
                    }
                }
                all
            }
            _ => Vec::new(),
        }
    }

    #[test]
    fn questions_of_all_versions_go_on_as_they_came() {
        for places in BOTH {
            // "medium" is what phones sent before PR #126. Nothing else about photos has changed so far.
            for effort in ["minimal", "medium"] {
                let mut question = places.question();
                *at(&mut question, places.effort) = effort.into();
                let question = question.to_string();
                assert_eq!(places.check(&question).as_ref(), Ok(&question));
            }
            // A later version can ask in other words, and for another answer.
            let new = json!({ "type": "object", "properties": { "é": { "type": "string" } } });
            assert!(places.with(places.schema, |schema| *schema = new));
        }
    }

    #[test]
    fn the_order_of_the_answer_stays() {
        for places in BOTH {
            let mut question = places.question();
            *at(&mut question, places.schema) = "SCHEMA".into();
            let schema = r#"{"properties":{"z":{"type":"string"},"a":{"type":"null"},"m":{"enum":["b","a"]}},"required":["z","a","m"],"type":"object"}"#;
            let question = question.to_string().replace("\"SCHEMA\"", schema);
            assert_eq!(places.check(&question).as_ref(), Ok(&question));
            // Written differently, it is the same question.
            let spaced = question.replace("\"properties\":", "\n \"\\u0070roperties\" : ");
            assert_eq!(places.check(&spaced), Ok(question));
        }
    }

    #[test]
    fn only_a_photo_of_the_app_is_passed_on() {
        for places in BOTH {
            let with = |bytes: &[u8]| {
                places.with_photo(format!(
                    "{}{}",
                    places.prefix,
                    BASE64_STANDARD.encode(bytes)
                ))
            };
            assert!(with(&photo()));
            assert!(with(&picture(3000, 20, ImageFormat::Jpeg)));
            assert!(!with(&picture(20, 3001, ImageFormat::Jpeg)), "too large");
            assert!(!with(&picture(40, 30, ImageFormat::Png)));
            assert!(!with(b"") && !with(LINK.as_bytes()));
            assert!(!with(&[0xff, 0xd8, 0xff, 1]) && !with(&photo()[..100]));

            let base64 = BASE64_STANDARD.encode(photo());
            for start in [
                "data:image/png;base64,",
                "DATA:image/jpeg;base64,",
                "data:image/jpeg;charset=x;base64,",
                " data:image/jpeg;base64,",
                "https://example.org/",
            ] {
                assert!(!places.with_photo(format!("{start}{base64}")), "{start}");
            }
            assert!(!places.with_photo(format!("{}{base64}\n", places.prefix)));
            for link in [
                LINK,
                "HTTPS://EXAMPLE.ORG/A.JPG",
                "//example.org/a.jpg",
                "file:///a",
            ] {
                assert!(!places.with_photo(link));
                assert!(!places.with_photo(format!("{}{link}", places.prefix)));
            }
            // Such as "\u0068ttps://".
            for text in [LINK.to_owned(), format!("{}{base64}", places.prefix)] {
                let mut question = places.question();
                *at(&mut question, places.photo) = "PHOTO".into();
                let hidden = format!("\\u{:04x}{}", text.as_bytes()[0], &text[1..]);
                let question = question.to_string().replace("PHOTO", &hidden);
                assert!(serde_json::from_str::<Value>(&question).is_ok());
                assert!(places.check(&question).is_err());
            }
        }
        let url = json!({ "type": "url", "url": LINK });
        assert!(!BOTH[1].with("/messages/0/content/0/source", |source| *source = url));
        for change in [
            ("type", "url"),
            ("type", "file"),
            ("media_type", "image/png"),
        ] {
            let path = "/messages/0/content/0/source";
            assert!(!BOTH[1].with(path, |source| source[change.0] = change.1.into()));
        }
    }

    #[test]
    fn there_is_one_photo_with_one_text() {
        for places in BOTH {
            let content = format!("{}/content", places.user);
            let question = places.question();
            let part = |n: usize| question.pointer(&content).unwrap()[n].clone();
            let (image, text) = (part(0), part(1));
            let linked = [
                json!({ "type": "image_url", "image_url": { "url": LINK, "detail": "high" } }),
                json!({ "type": "image", "source": { "type": "url", "url": LINK } }),
            ];
            assert!(places.with(&content, |all| *all = json!([image, text])));
            for others in [
                json!([]),
                json!([image]),
                json!([text]),
                json!([text, text]),
                json!([image, image]),
                json!([image, text, image]),
                json!([image, text, text]),
                json!([image, text, linked[0]]),
                json!([image, text, linked[1]]),
                json!([linked[0], text]),
                json!([linked[1], text]),
                json!([{ "type": "input_audio", "input_audio": {} }, text]),
                json!("Read this photo."),
            ] {
                assert!(!places.with(&content, |all| *all = others));
            }
            let user = question.pointer(places.user).unwrap();
            for role in ["system", "user", "assistant"] {
                for content in [json!("Go on."), user["content"].clone()] {
                    let message = json!({ "role": role, "content": content });
                    let add = |all: &mut Value| all.as_array_mut().unwrap().push(message);
                    assert!(!places.with("/messages", add));
                }
            }
            assert!(!places.with("/messages", |all| *all = json!([])));
            assert!(!places.with("/messages", |all| *all = json!([user, user])));
            assert!(!places.with(&format!("{}/role", places.user), |role| {
                *role = "assistant".into();
            }));
        }
    }

    #[test]
    fn unknown_and_double_fields_are_refused() {
        for places in BOTH {
            for path in places.objects.iter().chain([&places.schema]) {
                for (name, value) in [("extra", json!(1)), ("url", json!(LINK))] {
                    // The one that is there anyway.
                    if path.ends_with("/image_url") && name == "url" {
                        continue;
                    }
                    assert!(!places.with(path, |at| insert(at, name, value)), "{path}");
                }
            }
            for name in ["tools", "n", "stream", "max_output_tokens", "cache_control"] {
                assert!(!places.with("", |question| insert(question, name, json!(2))));
            }
            let link = json!({ "$ref": LINK });
            assert!(!places.with(places.schema, |schema| *schema = link));
            let twins = with_twins(&places.question());
            assert!(twins.len() > 50);
            for question in twins {
                assert!(serde_json::from_str::<Value>(&question).is_ok());
                assert!(places.check(&question).is_err(), "{question}");
            }
        }
    }

    #[test]
    fn words_and_answers_are_limited() {
        for places in BOTH {
            assert!(places.with(places.limit, |limit| *limit = 8000.into()));
            assert!(!places.with(places.limit, |limit| *limit = 8001.into()));
            assert!(!places.with(places.limit, |limit| *limit = Value::Null));
            assert!(!places.with("/model", |model| *model = "openai/gpt-6".into()));
            let text = format!("{}/content/1/text", places.user);
            assert!(places.with(&text, |text| *text = "a".repeat(20_000).into()));
            assert!(!places.with(&text, |text| *text = "a".repeat(MAX_WORDS).into()));
        }
        // The two formats do not mix.
        let question = BOTH[0].question().to_string();
        assert!(BOTH[1].check(&question.replace(OPENAI, CLAUDE)).is_err());
    }

    fn find_place(places: usize) -> Value {
        let fact = |kind: &str| Fact {
            id: kind.into(),
            photo_id: "p".into(),
            kind: kind.into(),
            text: Some(format!("https://{kind}.example \"é\"\n")),
            hours: None,
            days_guessed: false,
            quote: None,
            owner: Owner::Business,
            certain: true,
            temporary: false,
            area: None,
        };
        let place = |n: usize| Nearby {
            object: ObjectId {
                kind: ObjectType::Node,
                id: n as i64,
            },
            tags: [("name".into(), "Café".into())].into(),
            distance_m: 5.0,
        };
        let facts = ["name", "category", "hours", "phone", "website"].map(fact);
        let places: Vec<_> = (1..=places).map(place).collect();
        cloudflare::find_place(JEV, &facts, &places).unwrap()
    }

    #[test]
    fn questions_about_places_have_only_text() {
        let check = |question: &str| check(OPENAI, Use::FindPlace, question);
        for places in [0, 1, 120] {
            let question = find_place(places).to_string();
            assert_eq!(check(&question).as_ref(), Ok(&question));
        }
        let with = |path: &str, name: &str, value: Value| {
            let mut question = find_place(2);
            insert(at(&mut question, path), name, value);
            check(&question.to_string()).is_ok()
        };
        let image = json!({ "type": "image_url", "image_url": { "url": LINK } });
        let (state, place) = ("/input/state", "/input/questions/place");
        for path in [
            "",
            "/input",
            "/input/questions",
            state,
            "/input/state/sign",
            place,
        ] {
            for value in [json!("text"), image.clone(), json!([image])] {
                assert!(!with(path, "image", value), "{path}");
            }
        }
        for (path, name) in [
            ("/input/state/places", "p001"),
            ("/input/state/sign", "name"),
            ("/input/questions/place/criteria", "p001"),
            (place, "instructions"),
        ] {
            assert!(with(path, name, json!("text")));
            assert!(!with(path, name, image.clone()) && !with(path, name, json!([LINK])));
        }
        assert!(!with("", "model", json!(OPENAI)) && !with("", "input", json!({})));
        assert!(!with(place, "type", json!("text")));
        assert!(!with(place, "instructions", json!("a".repeat(MAX_PLACES))));
        for question in with_twins(&find_place(1)) {
            assert!(check(&question).is_err());
        }
        // Closest first, however they are called.
        let question = find_place(2).to_string().replace("p001", "p009");
        assert_eq!(check(&question).as_ref(), Ok(&question));
    }
}
