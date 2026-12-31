//! The questions of this app, as examples for the server on Cloudflare Workers, which is not in Rust: it must pass each
//! of them on. After a change here, write them anew with `UPDATE=1 cargo test --package pinhole-ai --test questions`.
#![allow(clippy::unwrap_used)]

use std::{env, fs, io::Cursor};

use image::{ImageFormat, RgbImage};
use pinhole_ai::cloudflare;
use pinhole_core::data::{Fact, Nearby, ObjectId, ObjectType, Owner};
use serde_json::{Value, json};

const FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../worker/test/data/questions.json"
);

fn read(model: &str) -> Value {
    let mut photo = Cursor::new(Vec::new());
    let picture = RgbImage::new(40, 30);
    picture.write_to(&mut photo, ImageFormat::Jpeg).unwrap();
    cloudflare::read_photo(model, &photo.into_inner())
}

fn find(places: i64) -> Value {
    let facts = ["name", "category", "hours", "phone", "website"].map(|kind| Fact {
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
    });
    let places: Vec<_> = (1..=places)
        .map(|id| Nearby {
            object: ObjectId {
                kind: ObjectType::Node,
                id,
            },
            tags: [("name".into(), "Café".into())].into(),
            distance_m: 5.0,
        })
        .collect();
    cloudflare::find_place("typesafe/jev-1.14.0", &facts, &places).unwrap()
}

#[test]
fn the_server_has_our_newest_questions() {
    let questions = json!({
        "openai": read("meta/muse-ember-1.1"),
        "claude": read("anthropic/claude-haiku-5.5"),
        "nowhere": find(0),
        "two_places": find(2),
        "many_places": find(120),
    });
    if env::var_os("UPDATE").is_some() {
        fs::write(FILE, format!("{questions:#}\n")).unwrap();
    }
    // Not as text, because the formatter of the Worker may lay it out in another way.
    let examples: Value = serde_json::from_str(&fs::read_to_string(FILE).unwrap()).unwrap();
    assert!(
        examples == questions,
        "the examples are old: run this with UPDATE=1"
    );
}
