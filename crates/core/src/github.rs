//! The bits of the GitHub API SaveSync needs: checking that the backup repo
//! exists, is private, and that the token can push to it.

use anyhow::{anyhow, bail, Result};
use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoInfo {
    pub full_name: String,
    pub private: bool,
    pub default_branch: String,
    pub can_push: bool,
    pub size_kb: u64,
}

/// Accepts `owner/name`, `https://github.com/owner/name(.git)` or
/// `git@github.com:owner/name.git` and returns `owner/name`.
pub fn parse_repo(input: &str) -> Result<String> {
    let s = input.trim().trim_end_matches('/');
    let s = s
        .strip_prefix("https://github.com/")
        .or_else(|| s.strip_prefix("http://github.com/"))
        .or_else(|| s.strip_prefix("git@github.com:"))
        .or_else(|| s.strip_prefix("github.com/"))
        .unwrap_or(s);
    let s = s.strip_suffix(".git").unwrap_or(s);
    let parts: Vec<&str> = s.split('/').collect();
    let ok = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    if parts.len() != 2 || !ok(parts[0]) || !ok(parts[1]) {
        bail!("use the form owner/repository, for example me/game-saves");
    }
    Ok(format!("{}/{}", parts[0], parts[1]))
}

#[derive(Deserialize)]
struct ApiRepo {
    full_name: String,
    private: bool,
    default_branch: Option<String>,
    #[serde(default)]
    size: u64,
    permissions: Option<ApiPerms>,
}

#[derive(Deserialize)]
struct ApiPerms {
    #[serde(default)]
    push: bool,
}

fn agent() -> ureq::Agent {
    // ring keeps the build free of cmake/NASM on Windows. Post-quantum key
    // exchange isn't needed for one API call that checks a repository.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(20)))
        .user_agent(concat!("savesync/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

/// Looks the repo up with the token.
pub fn repo_info(repo: &str, token: &str) -> Result<RepoInfo> {
    let url = format!("https://api.github.com/repos/{repo}");
    let res = agent()
        .get(&url)
        .header("Authorization", &format!("Bearer {}", token.trim()))
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call();
    let mut res = match res {
        Ok(r) => r,
        Err(ureq::Error::StatusCode(401)) => bail!("GitHub rejected the token (it may have expired or been revoked)"),
        Err(ureq::Error::StatusCode(403)) => bail!("GitHub refused the request; the token may lack access to {repo}"),
        Err(ureq::Error::StatusCode(404)) => bail!("{}", not_found_message(repo, token)),
        Err(e) => return Err(anyhow!("couldn't reach GitHub: {e}")),
    };
    let r: ApiRepo = res
        .body_mut()
        .read_json()
        .map_err(|e| anyhow!("unexpected reply from GitHub: {e}"))?;
    Ok(RepoInfo {
        full_name: r.full_name,
        private: r.private,
        default_branch: r.default_branch.unwrap_or_else(|| "main".into()),
        can_push: r.permissions.map(|p| p.push).unwrap_or(false),
        size_kb: r.size,
    })
}

/// GitHub answers 404 both for a missing repo and for one the token can't
/// see, so ask who the token belongs to and word the hint from that.
fn not_found_message(repo: &str, token: &str) -> String {
    let owner = repo.split('/').next().unwrap_or_default();
    let fix = format!(
        "Edit the token on GitHub (Settings → Developer settings → Fine-grained tokens): \
         under Repository access choose \"Only select repositories\" and pick {repo}, \
         with Contents: Read and write."
    );
    match token_login(token) {
        Some(login) if !login.eq_ignore_ascii_case(owner) => format!(
            "{repo} wasn't found. The token belongs to {login}, not {owner}: make the token with \
             Resource owner set to {owner}, or check the repository name."
        ),
        Some(_) => format!(
            "The token works, but it can't see {repo}. If the repository exists, the token wasn't given \
             access to it. {fix} If it doesn't exist yet, create it on GitHub first (private)."
        ),
        None => format!("{repo} wasn't found, or the token isn't allowed to see it. {fix}"),
    }
}

/// The login of the token's owner, if GitHub accepts the token.
fn token_login(token: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct User {
        login: String,
    }
    let mut res = agent()
        .get("https://api.github.com/user")
        .header("Authorization", &format!("Bearer {}", token.trim()))
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
        .ok()?;
    res.body_mut().read_json::<User>().ok().map(|u| u.login)
}

/// Checks the repo is private and pushable. Returns its details if so.
pub fn verify_backup_repo(repo: &str, token: &str) -> Result<RepoInfo> {
    let info = repo_info(repo, token)?;
    if !info.private {
        bail!(
            "{} is public. Save files can contain personal data, so SaveSync only backs up to private repositories. \
             Make it private in the repository's Settings, then try again.",
            info.full_name
        );
    }
    if !info.can_push {
        bail!(
            "the token can read {} but can't push to it. Give the token \"Contents: Read and write\" access.",
            info.full_name
        );
    }
    Ok(info)
}

/// Where to make a fine-grained token limited to one repository.
pub const TOKEN_HELP_URL: &str = "https://github.com/settings/personal-access-tokens/new";
pub const NEW_REPO_URL: &str = "https://github.com/new";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_forms() {
        assert_eq!(parse_repo("me/saves").unwrap(), "me/saves");
        assert_eq!(parse_repo("https://github.com/me/saves.git").unwrap(), "me/saves");
        assert_eq!(parse_repo("git@github.com:me/game-saves.git").unwrap(), "me/game-saves");
        assert_eq!(parse_repo(" https://github.com/me/saves/ ").unwrap(), "me/saves");
        assert!(parse_repo("saves").is_err());
        assert!(parse_repo("a/b/c").is_err());
    }
}
