//! Storing the GitHub token. It goes into the OS keychain (Windows Credential
//! Manager, or the Secret Service on Linux: GNOME Keyring or KWallet).
//! If no keychain is running, it falls back to a file that only this user can
//! read, in the local settings folder (never the shared folder or the repo).

use crate::config::LocalSettings;
use anyhow::{Context, Result};
use std::fs;
use std::path::PathBuf;

const SERVICE: &str = "savesync-github";
const ACCOUNT: &str = "token";
/// Overrides the stored token, for scripts and CI.
pub const TOKEN_ENV: &str = "SAVESYNC_GITHUB_TOKEN";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenStore {
    Keychain,
    File(PathBuf),
    Env,
}

impl TokenStore {
    pub fn describe(&self) -> String {
        match self {
            TokenStore::Keychain => "the system keychain".into(),
            TokenStore::File(p) => format!("{} (no keychain was available)", p.display()),
            TokenStore::Env => format!("the {TOKEN_ENV} environment variable"),
        }
    }
}

fn token_file() -> PathBuf {
    LocalSettings::dir().join("github-token")
}

fn entry() -> keyring::Result<keyring::Entry> {
    keyring::Entry::new(SERVICE, ACCOUNT)
}

pub fn save_token(token: &str) -> Result<TokenStore> {
    let token = token.trim();
    let keychain_ok = entry()
        .and_then(|e| {
            e.set_password(token)?;
            e.get_password()
        })
        .map(|read_back| read_back == token)
        .unwrap_or(false);
    if keychain_ok {
        let _ = fs::remove_file(token_file());
        return Ok(TokenStore::Keychain);
    }
    let path = token_file();
    crate::config::write_atomic(&path, token.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
            .with_context(|| format!("restricting {}", path.display()))?;
    }
    Ok(TokenStore::File(path))
}

/// The saved token and where it came from, if there is one.
pub fn load_token() -> Option<(String, TokenStore)> {
    if let Ok(t) = std::env::var(TOKEN_ENV) {
        if !t.trim().is_empty() {
            return Some((t.trim().to_string(), TokenStore::Env));
        }
    }
    if let Ok(t) = entry().and_then(|e| e.get_password()) {
        return Some((t, TokenStore::Keychain));
    }
    let path = token_file();
    fs::read_to_string(&path)
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .map(|t| (t, TokenStore::File(path)))
}

pub fn delete_token() -> Result<()> {
    if let Ok(e) = entry() {
        let _ = e.delete_credential();
    }
    let path = token_file();
    if path.exists() {
        fs::remove_file(&path).with_context(|| format!("deleting {}", path.display()))?;
    }
    Ok(())
}
