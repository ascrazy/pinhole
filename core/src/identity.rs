//! Who someone is, as another service says it in a signed ID token of OpenID Connect: OpenAI about a ChatGPT plan,
//! and OpenStreetMap about a mapper.

use aws_lc_rs::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde::{Deserialize, de::DeserializeOwned};

/// For clocks that differ a little, in seconds.
const TOLERANCE: i64 = 60;

/// The public keys that a service signs with.
#[derive(Deserialize)]
pub struct Keys {
    keys: Vec<Key>,
}

#[derive(Deserialize)]
struct Key {
    kid: Option<String>,
    kty: String,
    n: Option<String>,
    e: Option<String>,
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    kid: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Several(Vec<String>),
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    aud: Audience,
    exp: i64,
    nonce: Option<String>,
    sub: String,
    email: Option<String>,
    preferred_username: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Identity {
    /// It never changes, in contrast to the address and the name.
    pub subject: String,
    pub email: Option<String>,
    pub name: Option<String>,
}

/// What an ID token has to be for.
pub struct Expected<'a> {
    pub issuer: &'a str,
    pub client_id: &'a str,
    pub nonce: &'a str,
    /// In seconds since 1970.
    pub now: i64,
}

fn part<T: DeserializeOwned>(text: &str) -> Option<T> {
    serde_json::from_slice(&BASE64_URL_SAFE_NO_PAD.decode(text).ok()?).ok()
}

/// None if the token is not from this service, or not for this sign-in.
pub fn verify(token: &str, keys: &Keys, expected: &Expected<'_>) -> Option<Identity> {
    let (signed, signature) = token.rsplit_once('.')?;
    let (header, claims) = signed.split_once('.')?;
    let Header { alg, kid } = part(header)?;
    let mut keys = keys.keys.iter();
    let key = keys.find(|key| key.kty == "RSA" && key.kid == kid)?;
    let number = |text: &Option<String>| BASE64_URL_SAFE_NO_PAD.decode(text.as_ref()?).ok();
    let key = RsaPublicKeyComponents {
        n: number(&key.n)?,
        e: number(&key.e)?,
    };
    let signature = BASE64_URL_SAFE_NO_PAD.decode(signature).ok()?;
    let is_genuine = alg == "RS256"
        && key
            .verify(&RSA_PKCS1_2048_8192_SHA256, signed.as_bytes(), &signature)
            .is_ok();
    let claims: Claims = part(claims)?;
    let is_for_us = match &claims.aud {
        Audience::One(client) => client == expected.client_id,
        Audience::Several(all) => all.iter().any(|client| client == expected.client_id),
    };
    let is_valid = is_genuine
        && is_for_us
        && claims.iss == expected.issuer
        && claims.nonce.as_deref() == Some(expected.nonce)
        && claims.exp > expected.now - TOLERANCE;
    is_valid.then_some(Identity {
        email: claims.email,
        name: claims.preferred_username,
        subject: claims.sub,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use aws_lc_rs::{
        rand::SystemRandom,
        rsa::KeySize,
        signature::{KeyPair, RSA_PKCS1_SHA256, RsaKeyPair},
    };
    use serde_json::{Value, json};

    use super::*;

    fn sign(key: &RsaKeyPair, header: &Value, claims: &Value) -> String {
        let part = |value: &Value| BASE64_URL_SAFE_NO_PAD.encode(value.to_string());
        let signed = format!("{}.{}", part(header), part(claims));
        let mut signature = vec![0; key.public_modulus_len()];
        key.sign(
            &RSA_PKCS1_SHA256,
            &SystemRandom::new(),
            signed.as_bytes(),
            &mut signature,
        )
        .unwrap();
        format!("{signed}.{}", BASE64_URL_SAFE_NO_PAD.encode(signature))
    }

    #[test]
    fn only_a_genuine_token_for_this_sign_in_counts() {
        let key = RsaKeyPair::generate(KeySize::Rsa2048).unwrap();
        // Two whole numbers after each other, of which the first always has 2048 bits here.
        let public = key.public_key().as_ref();
        let (n, e) = (&public[9..265], &public[267..]);
        let number = |bytes: &[u8]| BASE64_URL_SAFE_NO_PAD.encode(bytes);
        let keys =
            json!({ "keys": [{ "kty": "RSA", "kid": "k", "n": number(n), "e": number(e) }] });
        let keys: Keys = serde_json::from_value(keys).unwrap();
        let header = json!({ "alg": "RS256", "kid": "k" });
        let good = json!({ "iss": "https://auth.example", "aud": ["c"], "exp": 1000, "nonce": "n",
                           "sub": "s", "email": "a@b.example" });
        let check = |token: &str| {
            let expected = Expected {
                issuer: "https://auth.example",
                client_id: "c",
                nonce: "n",
                now: 900,
            };
            verify(token, &keys, &expected)
        };
        let token = sign(&key, &header, &good);
        let identity = check(&token).unwrap();
        assert_eq!(
            (identity.subject.as_str(), identity.email.as_deref()),
            ("s", Some("a@b.example"))
        );
        for (field, value) in [
            ("iss", json!("https://evil.example")),
            ("aud", json!("another")),
            ("exp", json!(100)),
            ("nonce", json!("old")),
        ] {
            let mut bad = good.clone();
            bad[field] = value;
            assert_eq!(check(&sign(&key, &header, &bad)), None, "{field}");
        }
        let other = RsaKeyPair::generate(KeySize::Rsa2048).unwrap();
        assert_eq!(check(&sign(&other, &header, &good)), None);
        assert_eq!(
            check(&sign(&key, &json!({ "alg": "none", "kid": "k" }), &good)),
            None
        );
        assert_eq!(check("a.b.c"), None);
        assert_eq!(check(""), None);
    }
}
