//! Encrypts the mappers' OpenStreetMap tokens in the database.
//!
//! The key is a file next to the database that backups do not contain. Without it, everyone just
//! has to sign in again.

use std::{
    fs,
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

use anyhow::{Context, anyhow};
use chacha20poly1305::{
    Key, XChaCha20Poly1305, XNonce,
    aead::{Aead, Generate, KeyInit, Payload},
};

const KEY_FILE: &str = "token-key";
const NONCE: usize = 24;

pub struct Vault(XChaCha20Poly1305);

impl Vault {
    /// Reads the key, or makes one the first time.
    pub fn open(dir: &Path) -> anyhow::Result<Self> {
        let path = dir.join(KEY_FILE);
        let key = match fs::read(&path) {
            Ok(key) => key,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let key = Key::generate();
                write_private(&path, &key)?;
                key.to_vec()
            }
            Err(error) => {
                return Err(error).with_context(|| format!("cannot read {}", path.display()));
            }
        };
        let cipher = XChaCha20Poly1305::new_from_slice(&key)
            .map_err(|_| anyhow!("{} is not a key", path.display()))?;
        Ok(Self(cipher))
    }

    /// `owner` has to be the same when it is opened, so that tokens cannot be swapped.
    pub fn seal(&self, owner: &str, secret: &str) -> anyhow::Result<Vec<u8>> {
        let nonce = XNonce::generate();
        let payload = Payload {
            msg: secret.as_bytes(),
            aad: owner.as_bytes(),
        };
        let sealed = self.0.encrypt(&nonce, payload);
        let sealed = sealed.map_err(|_| anyhow!("cannot encrypt a token"))?;
        Ok([nonce.as_slice(), &sealed].concat())
    }

    /// None if it was sealed with another key or for someone else.
    pub fn unseal(&self, owner: &str, sealed: &[u8]) -> Option<String> {
        let (nonce, msg) = sealed.split_at_checked(NONCE)?;
        let aad = owner.as_bytes();
        let nonce = XNonce::try_from(nonce).ok()?;
        let secret = self.0.decrypt(&nonce, Payload { msg, aad }).ok()?;
        String::from_utf8(secret).ok()
    }
}

/// Writes a complete file that only the current user can read, or none.
fn write_private(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let partial = path.with_extension("partial");
    #[expect(
        clippy::let_underscore_must_use,
        reason = "usually there is none, and otherwise opening it fails"
    )]
    let _ = fs::remove_file(&partial);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&partial)
        .with_context(|| format!("cannot write {}", partial.display()))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(partial, path)?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn only_the_right_key_and_owner_open_a_token() {
        let folder = tempfile::tempdir().unwrap();
        let sealed = Vault::open(folder.path())
            .unwrap()
            .seal("anna", "t0ken")
            .unwrap();
        assert!(!sealed.windows(5).any(|part| part == b"t0ken"));
        // After a restart, too.
        let vault = Vault::open(folder.path()).unwrap();
        assert_eq!(vault.unseal("anna", &sealed).as_deref(), Some("t0ken"));
        assert_eq!(vault.unseal("tom", &sealed), None);
        assert_eq!(vault.unseal("anna", b"short"), None);
        let other = tempfile::tempdir().unwrap();
        let other = Vault::open(other.path()).unwrap();
        assert_eq!(other.unseal("anna", &sealed), None);
        let mode = fs::metadata(folder.path().join(KEY_FILE)).unwrap();
        assert_eq!(mode.permissions().mode() & 0o777, 0o600);
    }
}
