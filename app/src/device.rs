//! Turns Pinhole AI on for this phone. Its secure hardware confirms that this is our app on an unchanged Android,
//! and which phone it is. Nobody has to say who they are. See docs/activation.md.

use std::{fs, path::Path, thread, time::Duration};

use pinhole_protocol::{Activate, Activated};

use crate::server::{Refusal, Server};

/// Why it was not turned on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// The server only accepts phones that nobody has changed, and this is not one.
    NotAccepted,
    /// The phone could not confirm anything. That may work later.
    NoProof,
    /// The server did not answer, or cannot do it now.
    Unreachable,
    TooOld,
}

/// What this phone says about itself.
struct Proof {
    android_id: String,
    certificates: Vec<String>,
}

impl Proof {
    #[cfg(any(target_os = "android", test))]
    fn read(answer: &str) -> Option<Self> {
        let mut lines = answer.lines().map(str::to_owned);
        Some(Self {
            android_id: lines.next().filter(|id| !id.is_empty())?,
            certificates: lines.collect(),
        })
    }
}

const PAUSE: Duration = Duration::from_secs(1);

/// Asks the server for a challenge, and answers it. Takes some seconds.
pub fn activate(address: &str, files: &Path) -> Result<Activated, Trouble> {
    let server = Server::for_activating(address);
    let once = || -> Result<Activated, Refusal> {
        let challenge = server.challenge()?.challenge;
        let proof = prove(files, &challenge).ok_or_else(|| Refusal::here(NO_PROOF))?;
        server.activate(&Activate {
            challenge,
            android_id: proof.android_id,
            certificates: proof.certificates,
        })
    };
    let mut result = once();
    // A server that nobody has used for a while needs a moment to wake up. And if it was started again in between,
    // it does not know its own challenge any more.
    let may_help =
        |refusal: &Refusal| refusal.code != NO_PROOF && matches!(refusal.status, 0 | 409);
    if result.as_ref().is_err_and(may_help) {
        thread::sleep(PAUSE);
        result = once();
    }
    result.map_err(|refusal| match (refusal.status, refusal.code.as_str()) {
        (_, NO_PROOF) => Trouble::NoProof,
        (_, "phone_not_accepted") => Trouble::NotAccepted,
        (426, _) => Trouble::TooOld,
        _ => Trouble::Unreachable,
    })
}

const NO_PROOF: &str = "no_proof";

/// A computer has no such hardware, and only a server for development accepts that.
#[cfg(not(target_os = "android"))]
fn prove(files: &Path, _challenge: &str) -> Option<Proof> {
    let file = files.join("this-computer");
    let known = fs::read_to_string(&file).ok();
    let android_id = known.or_else(|| {
        let new = uuid::Uuid::new_v4().simple().to_string();
        fs::create_dir_all(files).ok()?;
        fs::write(&file, &new).ok()?;
        Some(new)
    })?;
    Some(Proof {
        android_id,
        certificates: Vec::new(),
    })
}

#[cfg(target_os = "android")]
fn prove(files: &Path, challenge: &str) -> Option<Proof> {
    let folder = files.join("device");
    let answer = folder.join("answer");
    fs::create_dir_all(&folder).ok()?;
    // One from before is for another question.
    if answer.exists() {
        fs::remove_file(&answer).ok()?;
    }
    fs::write(folder.join("question"), challenge).ok()?;
    kotlin::ask();
    let proof = Proof::read(&fs::read_to_string(&answer).ok()?);
    #[expect(clippy::let_underscore_must_use, reason = "it is of no more use")]
    let _ = fs::remove_dir_all(folder);
    proof
}

/// `Device.kt` waits for questions, and only its thread may talk to Android.
#[cfg(target_os = "android")]
#[allow(unsafe_code)] // The names have to be visible to Android.
mod kotlin {
    use std::{
        ffi::c_void,
        sync::{Condvar, Mutex, PoisonError},
        time::Duration,
    };

    /// Some phones first have to get a new key from Google.
    const LONGEST: Duration = Duration::from_secs(60);

    static IS_ASKED: Mutex<bool> = Mutex::new(false);
    static CHANGED: Condvar = Condvar::new();

    /// Returns once there is an answer, or none will come.
    pub(super) fn ask() {
        let mut is_asked = IS_ASKED.lock().unwrap_or_else(PoisonError::into_inner);
        *is_asked = true;
        CHANGED.notify_all();
        drop(CHANGED.wait_timeout_while(is_asked, LONGEST, |is_asked| *is_asked));
    }

    #[unsafe(no_mangle)]
    extern "system" fn Java_me_ascrazy_pinhole_Device_waitForQuestion(
        _env: *mut c_void,
        _this: *mut c_void,
    ) {
        let is_asked = IS_ASKED.lock().unwrap_or_else(PoisonError::into_inner);
        drop(CHANGED.wait_while(is_asked, |is_asked| !*is_asked));
    }

    #[unsafe(no_mangle)]
    extern "system" fn Java_me_ascrazy_pinhole_Device_answered(
        _env: *mut c_void,
        _this: *mut c_void,
    ) {
        *IS_ASKED.lock().unwrap_or_else(PoisonError::into_inner) = false;
        CHANGED.notify_all();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_of_android_is_understood() {
        let proof = Proof::read("0123abcd\nMII=\nMIJ=").unwrap();
        assert_eq!(proof.android_id, "0123abcd");
        assert_eq!(proof.certificates, ["MII=", "MIJ="]);
        assert!(Proof::read("").is_none() && Proof::read("\nMII=").is_none());
    }
}
