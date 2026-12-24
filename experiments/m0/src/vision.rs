//! One structured-output request per photo, through Cloudflare AI Gateway.

use std::{
    env, fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anthropic::{
    Client, ClientBuilder,
    types::messages::{
        Base64ImageSourceMediaType, ContentBlockParam, EffortLevel, ImageBlockParam,
        MessageCreateParams, MessageParam, OutputConfig,
    },
};
use anyhow::{Context, bail};
use serde_json::json;

use crate::{hours, images, observation::Observations};

const PROMPT: &str = include_str!("../prompt-v1.md");
/// Dollars per million tokens for Claude Haiku 5.5, plus Cloudflare's 5% fee on credits.
const PRICE_IN: f64 = 0.10 * 1.05;
const PRICE_OUT: f64 = 0.50 * 1.05;

pub struct Subject {
    pub name: Option<String>,
    pub category: Option<String>,
}

fn required(name: &str) -> anyhow::Result<String> {
    env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .with_context(|| format!("set {name}"))
}

/// Built without from_env, so an unrelated ANTHROPIC_* variable cannot redirect photos.
fn gateway(account: &str, gateway: &str, token: &str) -> ClientBuilder {
    Client::builder()
        .base_url(format!(
            "https://api.cloudflare.com/client/v4/accounts/{account}/ai"
        ))
        .auth_token(token)
        .default_header("cf-aig-gateway-id", gateway)
        .default_header("cf-aig-collect-log-payload", "false")
        .default_header("cf-aig-skip-cache", "true")
        .max_retries(0)
        .timeout(Duration::from_secs(180))
}

fn request(model: &str, jpeg: &[u8], subject: &Subject) -> MessageCreateParams {
    let content: Vec<ContentBlockParam> = vec![
        ImageBlockParam::from_bytes(jpeg, Base64ImageSourceMediaType::Jpeg).into(),
        ContentBlockParam::text(question(subject)),
    ];
    MessageCreateParams::new(model, [MessageParam::user(content)], 8000)
        .system(PROMPT)
        .output_config(OutputConfig::new().effort(EffortLevel::Medium))
}

fn question(subject: &Subject) -> String {
    match (&subject.name, &subject.category) {
        (None, None) => "Read the main business in this photo.".into(),
        (name, category) => format!(
            "Read this business: name {}, category {}.",
            json!(name),
            json!(category)
        ),
    }
}

pub async fn run(
    photos: &[PathBuf],
    out: &Path,
    subject: &Subject,
    model: &str,
    dry_run: bool,
) -> anyhow::Result<()> {
    fs::create_dir_all(out)?;
    let client = if dry_run {
        None
    } else {
        let account = required("CLOUDFLARE_ACCOUNT_ID")?;
        let id = required("CLOUDFLARE_GATEWAY_ID")?;
        Some(gateway(&account, &id, &required("CLOUDFLARE_AI_GATEWAY_TOKEN")?).build()?)
    };
    let (mut succeeded, mut cost) = (0, 0.0);
    for photo in photos {
        let stem = photo
            .file_stem()
            .context("photo has no file name")?
            .to_string_lossy();
        println!("\n## {}", photo.display());
        let sent = match fs::read(photo)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| images::for_model(&bytes))
        {
            Ok(sent) => sent,
            Err(error) => {
                println!("- skipped: {error}");
                continue;
            }
        };
        println!(
            "- sending {}x{}, {} KB, {} visual tokens",
            sent.width,
            sent.height,
            sent.jpeg.len() / 1000,
            images::visual_tokens(sent.width, sent.height)
        );
        let Some(client) = &client else {
            let path = out.join(format!("{stem}.sent.jpg"));
            fs::write(&path, &sent.jpeg)?;
            println!("- dry run: wrote {}", path.display());
            continue;
        };
        let params = request(model, &sent.jpeg, subject);
        let started = Instant::now();
        let response = client
            .messages()
            .parse::<Observations>(params)
            .with_response()
            .await;
        let elapsed = started.elapsed();
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                println!("- FAILED after {elapsed:.1?}: {error}");
                continue;
            }
        };
        let gateway: Vec<_> = response
            .headers()
            .iter()
            .filter(|(name, _)| name.as_str().starts_with("cf-aig"))
            .map(|(name, value)| format!("{name}: {}", String::from_utf8_lossy(value.as_bytes())))
            .collect();
        let reply = response.into_body();
        let usage = &reply.message.usage;
        let dollars =
            (usage.input_tokens as f64 * PRICE_IN + usage.output_tokens as f64 * PRICE_OUT) / 1e6;
        cost += dollars;
        println!(
            "- {elapsed:.1?}, {} in, {} out, about ${dollars:.5} at Haiku 5.5 prices, model {}",
            usage.input_tokens, usage.output_tokens, reply.message.model
        );
        println!("- gateway headers: {gateway:?}");
        fs::write(
            out.join(format!("{stem}.message.json")),
            serde_json::to_vec_pretty(&reply.message)?,
        )?;
        match &reply.parsed_output {
            Ok(observations) => {
                succeeded += 1;
                fs::write(
                    out.join(format!("{stem}.observations.json")),
                    serde_json::to_vec_pretty(observations)?,
                )?;
                summarize(observations);
            }
            Err(error) => println!("- NO OUTPUT: {error}"),
        }
    }
    if dry_run {
        return Ok(());
    }
    println!(
        "\nSucceeded: {succeeded}/{}. Total about ${cost:.4}.",
        photos.len()
    );
    if succeeded == 0 {
        bail!("no photo was read");
    }
    Ok(())
}

fn summarize(seen: &Observations) {
    println!(
        "- legibility {:?}, subject visible {:?}",
        seen.legibility, seen.subject_visible
    );
    let show = |label: &str, value: &str, text: &str, ambiguous: bool| {
        let flag = if ambiguous { "  [ambiguous]" } else { "" };
        println!("- {label}: {value}  <- {text:?}{flag}");
    };
    for (label, item) in seen
        .sign_name
        .iter()
        .map(|o| ("name", o))
        .chain(seen.phones.iter().map(|o| ("phone", o)))
        .chain(seen.websites.iter().map(|o| ("website", o)))
    {
        show(label, &item.value, &item.supporting_text, item.ambiguous);
    }
    if let Some(hours) = &seen.hours {
        let value = match &hours.not_representable {
            Some(text) => format!("not representable: {text}"),
            None => hours::render(&hours.rules)
                .and_then(|value| hours::week(&value).map(|_| value))
                .unwrap_or_else(|error| format!("INVALID: {error}")),
        };
        show("hours", &value, &hours.supporting_text, hours.ambiguous);
    }
    for notice in &seen.notices {
        println!("- notice ({:?}): {}", notice.kind, notice.text);
    }
}

#[cfg(test)]
mod tests {
    use anthropic::{transport::mock::MockHttpClient, types::messages::Message};

    use super::*;

    #[tokio::test]
    async fn request_goes_to_our_gateway_and_carries_no_metadata() {
        let answer = json!({
            "legibility": "clear", "subject_visible": "yes", "sign_name": null, "phones": [],
            "websites": [], "notices": [],
            "hours": { "supporting_text": "ma - vr 9.00 - 17.30", "not_representable": null,
                "ambiguous": false, "ambiguity_reason": null,
                "rules": [{ "days": ["Mo", "Tu", "We", "Th", "Fr"], "closed": false,
                    "intervals": [{ "open": "09:00", "close": "17:30" }] }] }
        });
        let api = MockHttpClient::new();
        api.push_message(Message::mock(answer.to_string()));
        let client = gateway("acc", "gw", "secret")
            .http_client(api.clone())
            .build()
            .unwrap();
        let photo = images::for_model(include_bytes!("../fixtures/sign-rotated-gps.jpg")).unwrap();
        let subject = Subject {
            name: Some("Bakkerij Voorbeeld".into()),
            category: Some("shop=bakery".into()),
        };
        let reply = client
            .messages()
            .parse::<Observations>(request("anthropic/claude-haiku-5.5", &photo.jpeg, &subject))
            .await
            .unwrap();
        let hours = reply.parsed_output.unwrap().hours.unwrap();
        assert_eq!(hours::render(&hours.rules).unwrap(), "Mo-Fr 09:00-17:30");

        let sent = api.last_request();
        assert_eq!(
            sent.uri.to_string(),
            "https://api.cloudflare.com/client/v4/accounts/acc/ai/v1/messages"
        );
        let header = |name: &str| sent.header(name).unwrap().to_owned();
        assert_eq!(header("authorization"), "Bearer secret");
        assert_eq!(header("cf-aig-gateway-id"), "gw");
        assert_eq!(header("cf-aig-collect-log-payload"), "false");
        assert!(sent.header("x-api-key").is_none());

        let body = sent.json();
        assert_eq!(body["model"], "anthropic/claude-haiku-5.5");
        assert_eq!(body["output_config"]["format"]["type"], "json_schema");
        assert_eq!(body["output_config"]["effort"], "medium");
        assert!(!body.to_string().contains("sign-rotated-gps"));
    }
}
