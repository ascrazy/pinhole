//! Whether a request really comes from our app, on a phone whose Android nobody has changed.
//!
//! The phone's secure hardware makes a key, and signs what it knows about it: which app asked for it, whether
//! the phone is locked, and our challenge. The certificates lead to one of Google's public keys. See
//! docs/activation.md, and developer.android.com/privacy-and-security/security-key-attestation.

use std::{
    collections::HashSet,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::Context;
use aws_lc_rs::{hmac, rand};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use x509_parser::{pem::Pem, prelude::*};

use crate::remote;

/// Google's public keys, from android.googleapis.com/attestation/root on 2026-12-31. Without the one for
/// ML-DSA, which only signs keys that we do not ask for.
const ROOTS: &[u8] = include_bytes!("attestation/roots.pem");
/// Which keys must not be trusted any more, for example because someone has taken them out of a phone.
const REVOKED: &str = "https://android.googleapis.com/attestation/status";
/// As its headers say.
const REVOKED_FOR: Duration = Duration::from_secs(24 * 60 * 60);

pub const APP: &str = "me.ascrazy.pinhole";
/// What the secure hardware says about a key.
const DESCRIPTION: &str = "1.3.6.1.4.1.11129.2.1.17";
/// Only in certificates that phones get from Google again and again. Those are not valid for long.
const PROVISIONED: &str = "1.3.6.1.4.1.11129.2.1.30";
const LONGEST_CHAIN: usize = 10;

/// Why a proof does not count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Flaw {
    #[error("the certificates cannot be read")]
    Unreadable,
    #[error("the certificates do not lead to Google, or are not valid any more")]
    Untrusted,
    #[error("one of the keys was revoked")]
    Revoked,
    #[error("the key is not in secure hardware")]
    Software,
    #[error("the phone is unlocked, or its system was changed")]
    Changed,
    #[error("another app asked for it")]
    OtherApp,
    #[error("it is for another request")]
    OtherRequest,
}

/// What a proof has to say.
pub struct Expected<'a> {
    pub app: &'a str,
    /// The SHA-256 of the certificates that our app may be signed with, in hexadecimal.
    pub signers: &'a [String],
    pub challenge: &'a [u8],
    /// In seconds since 1970.
    pub now: i64,
    /// The serial numbers of keys that do not count, in hexadecimal.
    pub revoked: &'a HashSet<String>,
}

/// Checks a proof: the certificates from the new key to the root.
pub fn verify(chain: &[Vec<u8>], expected: &Expected<'_>) -> Result<(), Flaw> {
    if !(2..=LONGEST_CHAIN).contains(&chain.len()) {
        return Err(Flaw::Unreadable);
    }
    let chain: Vec<_> = chain
        .iter()
        .map(|der| match X509Certificate::from_der(der) {
            Ok(([], certificate)) => Ok(certificate),
            _ => Err(Flaw::Unreadable),
        })
        .collect::<Result<_, _>>()?;
    is_trusted(&chain, expected.now)?;
    let is_revoked = |certificate: &X509Certificate<'_>| {
        expected
            .revoked
            .contains(&certificate.tbs_certificate.serial.to_str_radix(16))
    };
    if chain[1..].iter().any(is_revoked) {
        return Err(Flaw::Revoked);
    }
    // Whoever has a real key can sign more certificates with it, and write anything into those. So only the
    // first one may say something, and what is above it may not have said anything.
    let says = |certificate: &X509Certificate<'_>| extension(certificate, DESCRIPTION).is_some();
    if chain[1..].iter().any(says) {
        return Err(Flaw::Untrusted);
    }
    let description = extension(&chain[0], DESCRIPTION).ok_or(Flaw::Software)?;
    Description::read(description)
        .ok_or(Flaw::Unreadable)?
        .check(expected)
}

fn extension<'a>(certificate: &'a X509Certificate<'_>, id: &str) -> Option<&'a [u8]> {
    let mut all = certificate.extensions().iter();
    let found = all.find(|extension| extension.oid.to_id_string() == id)?;
    Some(found.value)
}

fn is_trusted(chain: &[X509Certificate<'_>], now: i64) -> Result<(), Flaw> {
    for (certificate, issuer) in chain.iter().zip(&chain[1..]) {
        let fits = certificate.issuer().as_raw() == issuer.subject().as_raw();
        let is_signed = certificate.verify_signature(Some(issuer.public_key()));
        if !fits || is_signed.is_err() {
            return Err(Flaw::Untrusted);
        }
    }
    let root = chain.last().ok_or(Flaw::Unreadable)?;
    let is_google = Pem::iter_from_buffer(ROOTS).flatten().any(|pem| {
        pem.parse_x509()
            .is_ok_and(|known| known.public_key().raw == root.public_key().raw)
    });
    if !is_google {
        return Err(Flaw::Untrusted);
    }
    // Keys from the factory are in the phone for good. Google says to go on trusting them after their
    // certificates are over, as long as they are not revoked.
    let is_short_lived = chain
        .iter()
        .any(|certificate| extension(certificate, PROVISIONED).is_some());
    let time = ASN1Time::from_timestamp(now).map_err(|_| Flaw::Untrusted)?;
    let is_over = |certificate: &X509Certificate<'_>| !certificate.validity().is_valid_at(time);
    if is_short_lived && chain[1..].iter().any(is_over) {
        return Err(Flaw::Untrusted);
    }
    Ok(())
}

/// The parts of a key's description that matter here.
struct Description<'a> {
    /// 1 or more if it comes from secure hardware.
    level: &'a [u8],
    challenge: &'a [u8],
    /// The first is what Android says, and the second what the hardware says.
    by_android: &'a [u8],
    by_hardware: &'a [u8],
}

const APPS: u32 = 709;
const ROOT_OF_TRUST: u32 = 704;

impl<'a> Description<'a> {
    fn read(der: &'a [u8]) -> Option<Self> {
        let (_, inside, _) = next(der)?;
        let parts = all(inside)?;
        let part = |n: usize| parts.get(n).map(|(_, content)| *content);
        Some(Self {
            level: part(1)?,
            challenge: part(4)?,
            by_android: part(6)?,
            by_hardware: part(7)?,
        })
    }

    fn check(&self, expected: &Expected<'_>) -> Result<(), Flaw> {
        if !matches!(self.level, [1 | 2]) {
            return Err(Flaw::Software);
        }
        // Only the hardware's word counts for this.
        let trust = entry(self.by_hardware, ROOT_OF_TRUST).ok_or(Flaw::Changed)?;
        let trust = all(trust).ok_or(Flaw::Unreadable)?;
        let is_locked = trust.get(1).is_some_and(|(_, locked)| *locked == [0xff]);
        // 0: Android is as its maker has signed it. 1 is a system with a key of the phone's owner.
        let is_original = trust.get(2).is_some_and(|(_, state)| *state == [0]);
        if !is_locked || !is_original {
            return Err(Flaw::Changed);
        }
        if !self.is_from(expected).unwrap_or(false) {
            return Err(Flaw::OtherApp);
        }
        if self.challenge != expected.challenge {
            return Err(Flaw::OtherRequest);
        }
        Ok(())
    }

    /// An unchanged Android tells the truth about which app it is.
    fn is_from(&self, expected: &Expected<'_>) -> Option<bool> {
        let (_, inside, _) = next(entry(self.by_android, APPS)?)?;
        let [(_, apps), (_, signers)] = all(inside)?[..] else {
            return None;
        };
        let (apps, signers) = (all(apps)?, all(signers)?);
        let [(_, app)] = apps[..] else {
            return Some(false);
        };
        let (_, name, _) = next(app)?;
        let is_known = |(_, digest): &(u32, &[u8])| {
            let digest = hexadecimal(digest);
            expected
                .signers
                .iter()
                .any(|known| known.eq_ignore_ascii_case(&digest))
        };
        Some(name == expected.app.as_bytes() && !signers.is_empty() && signers.iter().all(is_known))
    }
}

/// An entry of a list, by its number.
fn entry(list: &[u8], wanted: u32) -> Option<&[u8]> {
    let entries = all(list)?;
    let (_, inside) = entries.into_iter().find(|(tag, _)| *tag == wanted)?;
    let (_, content, _) = next(inside)?;
    Some(content)
}

type Element<'a> = (u32, &'a [u8]);

/// All elements after each other.
fn all(mut der: &[u8]) -> Option<Vec<Element<'_>>> {
    let mut found = Vec::new();
    while !der.is_empty() {
        let (tag, content, rest) = next(der)?;
        found.push((tag, content));
        der = rest;
    }
    Some(found)
}

/// The number of the first element's tag, its content, and what comes after it.
fn next(der: &[u8]) -> Option<(u32, &[u8], &[u8])> {
    let (first, mut rest) = der.split_first()?;
    let mut take = || {
        let (byte, after) = rest.split_first()?;
        rest = after;
        Some(*byte)
    };
    let mut tag = u32::from(first & 0x1f);
    if tag == 0x1f {
        tag = 0;
        loop {
            let byte = take()?;
            tag = tag.checked_mul(128)? | u32::from(byte & 0x7f);
            if byte & 0x80 == 0 {
                break;
            }
        }
    }
    let length = match take()? {
        short @ 0..=0x7f => usize::from(short),
        long @ 0x81..=0x84 => {
            let mut length = 0;
            for _ in 0..long & 0x7f {
                length = length << 8 | usize::from(take()?);
            }
            length
        }
        _ => return None,
    };
    let (content, rest) = rest.split_at_checked(length)?;
    Some((tag, content, rest))
}

pub fn hexadecimal(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What the hardware signs: our challenge, and which phone it is. So nobody can swap that afterwards.
/// `Device.kt` does the same.
pub fn bound(challenge: &str, android_id: &str) -> Vec<u8> {
    Sha256::digest(format!("{challenge}\n{android_id}")).to_vec()
}

/// Challenges that need no memory, because they carry their time and our signature. The key is new at each
/// start, and a phone whose challenge is over gets another one.
pub struct Challenges(hmac::Key);

/// How long a challenge is good for. Some phones first have to get a new key from Google.
const CHALLENGE: i64 = 5 * 60 * 1000;
const TIME: usize = 8;
const SIGNED: usize = TIME + 16;

impl Challenges {
    pub fn new() -> anyhow::Result<Self> {
        let key = hmac::Key::generate(hmac::HMAC_SHA256, &rand::SystemRandom::new());
        Ok(Self(key.ok().context("no random numbers")?))
    }

    pub fn issue(&self, now: i64) -> anyhow::Result<String> {
        let mut challenge = now.to_be_bytes().to_vec();
        let mut random = [0; SIGNED - TIME];
        rand::fill(&mut random).ok().context("no random numbers")?;
        challenge.extend(random);
        let signature = hmac::sign(&self.0, &challenge);
        challenge.extend(signature.as_ref());
        Ok(BASE64_URL_SAFE_NO_PAD.encode(challenge))
    }

    pub fn is_valid(&self, challenge: &str, now: i64) -> bool {
        let Ok(challenge) = BASE64_URL_SAFE_NO_PAD.decode(challenge) else {
            return false;
        };
        let Some((signed, signature)) = challenge.split_at_checked(SIGNED) else {
            return false;
        };
        let Some(at) = signed.first_chunk().map(|at| i64::from_be_bytes(*at)) else {
            return false;
        };
        hmac::verify(&self.0, signed, signature).is_ok()
            && (0..CHALLENGE).contains(&now.saturating_sub(at))
    }
}

#[derive(Deserialize)]
struct Status {
    entries: std::collections::HashMap<String, serde::de::IgnoredAny>,
}

/// Google's list of keys that do not count any more.
pub struct Revoked {
    http: reqwest::Client,
    known: Mutex<Option<(Instant, Arc<HashSet<String>>)>>,
}

impl Revoked {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self {
            http: remote::client(Duration::from_secs(15))?,
            known: Mutex::default(),
        })
    }

    /// Without the list, nobody can be let in.
    pub async fn list(&self) -> anyhow::Result<Arc<HashSet<String>>> {
        // Whoever comes at the same time waits for the same answer.
        let mut known = self.known.lock().await;
        if let Some((read_at, list)) = &*known
            && read_at.elapsed() < REVOKED_FOR
        {
            return Ok(Arc::clone(list));
        }
        let answer = remote::bytes(self.http.get(REVOKED)).await;
        let answer = answer.map_err(|error| anyhow::anyhow!(error.detail))?;
        let status: Status = serde_json::from_slice(&answer)?;
        let list: HashSet<_> = status
            .entries
            .into_keys()
            .map(|serial| serial.to_lowercase())
            .collect();
        let list = Arc::new(list);
        *known = Some((Instant::now(), Arc::clone(&list)));
        Ok(list)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use base64::prelude::BASE64_STANDARD;

    use super::*;

    // Real ones, from github.com/android/keyattestation (Apache 2.0).
    const FACTORY: &[u8] = include_bytes!("../tests/data/attestation/factory.pem");
    const REMOTE: &[u8] = include_bytes!("../tests/data/attestation/remote.pem");
    const NEW_ROOT: &[u8] = include_bytes!("../tests/data/attestation/new_root.pem");
    const UNLOCKED: &[u8] = include_bytes!("../tests/data/attestation/unlocked.pem");
    const STORE: &str = "com.android.vending";
    const GOOGLE: &str = "com.google.android.attestation";
    /// 1 October 2025, and 1 March 2026.
    const OCTOBER: i64 = 1_759_276_800;
    const MARCH: i64 = 1_772_323_200;

    fn chain(pem: &[u8]) -> Vec<Vec<u8>> {
        let all = Pem::iter_from_buffer(pem);
        all.map(|pem| pem.unwrap().contents).collect()
    }

    fn check(
        chain: &[Vec<u8>],
        app: &str,
        signer: &str,
        challenge: &str,
        now: i64,
    ) -> Result<(), Flaw> {
        let decode = |text: &str| BASE64_STANDARD.decode(text).unwrap();
        verify(
            chain,
            &Expected {
                app,
                signers: &["00".into(), hexadecimal(&decode(signer))],
                challenge: &decode(challenge),
                now,
                revoked: &HashSet::new(),
            },
        )
    }

    const STORE_SIGNER: &str = "8P1sW0EPJcslw7UzRsiXL64w+O50Ed+RBICtay1g24M=";
    const SIGNER: &str = "EDk47kU35Z6O55L2VFBPuDRvxrNG0LvEQV/DOfz8jsE=";
    const FACTORY_SAYS: &str = "Pq/k1d0AkN5aQrQytCSBr1zimWNlayWExZpJLeFtAMk=";
    const REMOTE_SAYS: &str = "ZDY4OGQ3NjMtNjExOC00Y2E2LTk0YjItZTZjZDllZDdlNGU0";
    const NEW_ROOT_SAYS: &str = "NjQxN2Y5MmMtZGFlZi00Y2MxLTg4MjgtNWJiMzkzMzhmZmQ1";

    #[test]
    fn real_phones_are_recognised() {
        let factory = chain(FACTORY);
        // Its certificates are over by then, but the key is as good as before.
        for now in [OCTOBER, 1_800_000_000] {
            let result = check(&factory, STORE, STORE_SIGNER, FACTORY_SAYS, now);
            assert_eq!(result, Ok(()));
        }
        let remote = chain(REMOTE);
        assert_eq!(check(&remote, GOOGLE, SIGNER, REMOTE_SAYS, OCTOBER), Ok(()));
        // The certificates of newer phones are not valid for long.
        let later = check(&remote, GOOGLE, SIGNER, REMOTE_SAYS, MARCH);
        assert_eq!(later, Err(Flaw::Untrusted));
        let newest = check(&chain(NEW_ROOT), GOOGLE, SIGNER, NEW_ROOT_SAYS, MARCH);
        assert_eq!(newest, Ok(()));
    }

    #[test]
    fn what_does_not_fit_is_refused() {
        let good = chain(FACTORY);
        let refused =
            |app, signer, challenge| check(&good, app, signer, challenge, OCTOBER).unwrap_err();
        assert_eq!(refused(APP, STORE_SIGNER, FACTORY_SAYS), Flaw::OtherApp);
        // The same name, but somebody else has built it.
        assert_eq!(refused(STORE, SIGNER, FACTORY_SAYS), Flaw::OtherApp);
        assert_eq!(
            refused(STORE, STORE_SIGNER, REMOTE_SAYS),
            Flaw::OtherRequest
        );

        let unlocked = check(&chain(UNLOCKED), GOOGLE, SIGNER, "", 1_727_389_885);
        assert_eq!(unlocked, Err(Flaw::Changed));

        let good_with =
            |chain: &[Vec<u8>]| check(chain, STORE, STORE_SIGNER, FACTORY_SAYS, OCTOBER);
        // Any other byte in what the hardware says breaks its signature.
        let mut forged = good.clone();
        let at = forged[0]
            .windows(6)
            .position(|part| part == b"vendin")
            .unwrap();
        forged[0][at] = b'w';
        assert_eq!(good_with(&forged), Err(Flaw::Untrusted));
        // It ends before Google's root, or with somebody else's.
        assert_eq!(good_with(&good[..3]), Err(Flaw::Untrusted));
        let mixed = [&good[..3], &chain(NEW_ROOT)[4..]].concat();
        assert_eq!(good_with(&mixed), Err(Flaw::Untrusted));
        assert_eq!(good_with(&[]), Err(Flaw::Unreadable));
        assert_eq!(good_with(&[vec![1], vec![2]]), Err(Flaw::Unreadable));
        // A certificate that says nothing about a key.
        assert_eq!(good_with(&good[1..]), Err(Flaw::Software));
    }

    /// Our own app on an emulator, whose certificates do not lead to Google. What they say is as on a phone.
    #[test]
    fn our_app_asks_as_expected() {
        let asked = include_str!("../tests/data/attestation/emulator.json");
        let asked: pinhole_protocol::Activate = serde_json::from_str(asked).unwrap();
        let chain = asked.certificates.iter();
        let chain: Vec<_> = chain
            .map(|text| BASE64_STANDARD.decode(text).unwrap())
            .collect();
        let signers =
            ["3621db7c7cfe0437d8f4ea4f823ff3786eb12671bbea4a466b32e075853b8972".to_owned()];
        let revoked = HashSet::new();
        let expected = |challenge| Expected {
            app: APP,
            signers: &signers,
            challenge,
            now: MARCH,
            revoked: &revoked,
        };
        let challenge = bound(&asked.challenge, &asked.android_id);
        assert_eq!(verify(&chain, &expected(&challenge)), Err(Flaw::Untrusted));
        let (_, first) = X509Certificate::from_der(&chain[0]).unwrap();
        let says = Description::read(extension(&first, DESCRIPTION).unwrap()).unwrap();
        assert_eq!(says.is_from(&expected(&challenge)), Some(true));
        assert_eq!(says.challenge, challenge);
        assert_ne!(says.challenge, bound(&asked.challenge, "another phone"));
    }

    #[test]
    fn revoked_keys_do_not_count() {
        let good = chain(FACTORY);
        let decode = |text: &str| BASE64_STANDARD.decode(text).unwrap();
        // As in Google's list: without zeros in front.
        let revoked = HashSet::from(["3882667606589968575".to_owned()]);
        let result = verify(
            &good,
            &Expected {
                app: STORE,
                signers: &[hexadecimal(&decode(STORE_SIGNER))],
                challenge: &decode(FACTORY_SAYS),
                now: OCTOBER,
                revoked: &revoked,
            },
        );
        assert_eq!(result, Err(Flaw::Revoked));
    }

    #[test]
    fn challenges_are_ours_and_soon_over() {
        let ours = Challenges::new().unwrap();
        let challenge = ours.issue(1_000_000).unwrap();
        assert!(ours.is_valid(&challenge, 1_000_000));
        assert!(ours.is_valid(&challenge, 1_000_000 + CHALLENGE - 1));
        assert!(!ours.is_valid(&challenge, 1_000_000 + CHALLENGE));
        assert!(!ours.is_valid(&challenge, 999_999));
        assert!(!Challenges::new().unwrap().is_valid(&challenge, 1_000_000));
        for other in ["", "x", "AAAA", &challenge[1..], &challenge[..40]] {
            assert!(!ours.is_valid(other, 1_000_000), "{other}");
        }
        assert_ne!(challenge, ours.issue(1_000_000).unwrap());
        assert_ne!(bound(&challenge, "a"), bound(&challenge, "b"));
    }
}
