use std::{collections::BTreeMap, fs, path::Path, time::Duration};

use anyhow::{Context, bail};
use serde::Deserialize;

const ENDPOINT: &str = "https://overpass-api.de/api/interpreter";
const KEYS: [&str; 7] = [
    "shop",
    "amenity",
    "office",
    "craft",
    "healthcare",
    "tourism",
    "leisure",
];
/// Hidden only when unnamed. From docs/backend-plan.md §7.
const FURNITURE: [&str; 15] = [
    "bench",
    "waste_basket",
    "recycling",
    "bicycle_parking",
    "parking",
    "parking_space",
    "parking_entrance",
    "vending_machine",
    "post_box",
    "telephone",
    "drinking_water",
    "toilets",
    "picnic_table",
    "information",
    "artwork",
];

#[derive(Deserialize)]
struct Places {
    place: Vec<Place>,
}

#[derive(Deserialize)]
struct Place {
    label: String,
    lat: f64,
    lon: f64,
    /// Business names that should be found, as written in OSM.
    #[serde(default)]
    expect: Vec<String>,
}

#[derive(Deserialize)]
struct Response {
    osm3s: Osm3s,
    elements: Vec<Element>,
    remark: Option<String>,
}

#[derive(Deserialize)]
struct Osm3s {
    timestamp_osm_base: String,
}

#[derive(Deserialize)]
struct Element {
    r#type: String,
    id: u64,
    lat: Option<f64>,
    lon: Option<f64>,
    center: Option<Point>,
    #[serde(default)]
    tags: BTreeMap<String, String>,
}

#[derive(Deserialize, Clone, Copy)]
struct Point {
    lat: f64,
    lon: f64,
}

struct Candidate {
    distance_m: f64,
    reference: String,
    name: Option<String>,
    category: String,
}

pub async fn run(places: &Path, all: bool) -> anyhow::Result<()> {
    let text =
        fs::read_to_string(places).with_context(|| format!("cannot read {}", places.display()))?;
    let places: Places = toml::from_str(&text)?;
    let http = reqwest::Client::builder()
        .user_agent(crate::USER_AGENT)
        .timeout(Duration::from_secs(40))
        .build()?;
    let (mut expected, mut at_50, mut at_200) = (0, 0, 0);
    for place in &places.place {
        println!("\n## {}", place.label);
        for radius in [50, 200] {
            let (as_of, candidates, hidden) = search(&http, place, radius).await?;
            println!(
                "\n{radius} m: {} candidates, {hidden} hidden, data from {as_of}",
                candidates.len()
            );
            for wanted in &place.expect {
                let hit = candidates.iter().position(|c| {
                    c.name
                        .as_deref()
                        .is_some_and(|n| n.to_lowercase().contains(&wanted.to_lowercase()))
                });
                match (hit, radius) {
                    (Some(_), 50) => at_50 += 1,
                    (Some(_), _) => at_200 += 1,
                    _ => {}
                }
                match hit {
                    Some(i) => println!(
                        "- found {wanted}: #{} at {:.0} m",
                        i + 1,
                        candidates[i].distance_m
                    ),
                    None => println!("- MISSING {wanted}"),
                }
            }
            if all {
                for (i, c) in candidates.iter().enumerate() {
                    let name = c.name.as_deref().unwrap_or("(unnamed)");
                    println!(
                        "  {:>3}. {:>4.0} m  {name}  [{}]  {}",
                        i + 1,
                        c.distance_m,
                        c.category,
                        c.reference
                    );
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        expected += place.expect.len();
    }
    println!(
        "\nExpected businesses found: {at_50}/{expected} at 50 m, {at_200}/{expected} at 200 m."
    );
    Ok(())
}

async fn search(
    http: &reqwest::Client,
    place: &Place,
    radius: u32,
) -> anyhow::Result<(String, Vec<Candidate>, usize)> {
    let query = format!(
        "[out:json][timeout:25][maxsize:33554432];\n\
         nwr(around:{radius},{:.6},{:.6})[~\"^({})$\"~\".\"];\n\
         out meta center;",
        place.lat,
        place.lon,
        KEYS.join("|")
    );
    let mut delay = Duration::from_secs(20);
    let response: Response = 'retry: {
        for _ in 0..4 {
            let reply = http.post(ENDPOINT).form(&[("data", &query)]).send().await?;
            let status = reply.status();
            if status.is_success() {
                break 'retry reply.json().await.context("unexpected Overpass response")?;
            }
            if status != 429 && !status.is_server_error() {
                bail!("Overpass returned {status}");
            }
            eprintln!(
                "Overpass returned {status}; retrying in {} s",
                delay.as_secs()
            );
            tokio::time::sleep(delay).await;
            delay *= 2;
        }
        bail!("Overpass stayed unavailable");
    };
    // A 200 can still carry a runtime error and a partial result.
    if let Some(remark) = response.remark {
        bail!("Overpass result is incomplete: {remark}");
    }
    let mut hidden = 0;
    let mut candidates = Vec::new();
    for element in response.elements {
        let Some((key, value)) = KEYS
            .iter()
            .find_map(|&key| element.tags.get(key).map(|value| (key, value)))
        else {
            continue;
        };
        let name = element.tags.get("name").cloned();
        if name.is_none() && FURNITURE.contains(&value.as_str()) {
            hidden += 1;
            continue;
        }
        let own = element
            .lat
            .zip(element.lon)
            .map(|(lat, lon)| Point { lat, lon });
        let Some(point) = own.or(element.center) else {
            continue;
        };
        candidates.push(Candidate {
            distance_m: distance(place.lat, place.lon, point.lat, point.lon),
            reference: format!("{}/{}", element.r#type, element.id),
            name,
            category: format!("{key}={value}"),
        });
    }
    candidates.sort_by(|a, b| {
        a.distance_m
            .total_cmp(&b.distance_m)
            .then_with(|| a.reference.cmp(&b.reference))
    });
    Ok((response.osm3s.timestamp_osm_base, candidates, hidden))
}

fn distance(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let (dp, dl) = (p2 - p1, (lon2 - lon1).to_radians());
    let a = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    2.0 * 6_371_008.8 * a.sqrt().asin()
}
