//! The token that lets this phone use its server. The mapper pastes it once, and it stays in the
//! system's safe place for secrets. It is not in the app, which everyone may download.

use rune::credentials::{CredentialError, Credentials};

const SERVICE: &str = "app.osmcompanion.token";
const ACCOUNT: &str = "server";
/// The server accepts no shorter ones.
const SHORTEST: usize = 32;

/// What keeps the app from using the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lock {
    /// It needs a token, or another one. Says what was wrong with the last one, if anything.
    Token(Option<String>),
    /// The server only works with newer versions of the app.
    Update,
}

/// Finds the token in what was copied.
pub fn find_token(copied: &str) -> Option<String> {
    let token = copied.trim();
    let is_token = token.len() >= SHORTEST && token.bytes().all(|byte| byte.is_ascii_graphic());
    is_token.then(|| token.to_owned())
}

pub fn load(credentials: &Credentials) -> Result<Option<String>, CredentialError> {
    let found = credentials.read(SERVICE)?;
    Ok(found.and_then(|found| String::from_utf8(found.secret().to_vec()).ok()))
}

pub fn save(credentials: &Credentials, token: &str) -> Result<(), CredentialError> {
    credentials.write(SERVICE, ACCOUNT, token.as_bytes())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_told_from_other_text() {
        let token = "0123456789abcdef0123456789abcdef";
        assert_eq!(find_token(&format!(" {token}\n")).as_deref(), Some(token));
        for other in ["", "milk", &format!("{token} {token}"), &token[1..]] {
            assert_eq!(find_token(other), None, "{other}");
        }
    }

    #[test]
    fn a_token_is_kept() {
        let credentials = Credentials::memory();
        assert_eq!(load(&credentials).unwrap(), None);
        save(&credentials, "first").unwrap();
        save(&credentials, "second").unwrap();
        assert_eq!(load(&credentials).unwrap().as_deref(), Some("second"));
    }
}
