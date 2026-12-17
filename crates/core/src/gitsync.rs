//! Off-machine backup: the shared saves folder is a git repository that is
//! pushed to a private GitHub repository.
//!
//! A sync commits local changes, fetches, brings in changes from GitHub
//! (fast-forward or merge), and pushes. When the same game changed on both
//! sides, the sync stops and reports a conflict for each such game; run it
//! again with a [`Resolution`] for each one. The copy that loses is saved to
//! `.backups` first.
//!
//! `sync_config.json` is not synced: it holds this computer's link paths, which
//! mean nothing on another computer.

use crate::config::{Os, BACKUP_DIR, CONFIG_FILENAME};
use crate::fsutil;
use anyhow::{anyhow, bail, Context, Result};
use git2::build::CheckoutBuilder;
use git2::{
    Commit, Cred, ErrorClass, ErrorCode, FetchOptions, IndexAddOption, IndexEntry, IndexTime, ObjectType, Oid,
    PushOptions, RemoteCallbacks, Repository, RepositoryInitOptions, Signature, StatusOptions, Tree,
    TreeWalkMode, TreeWalkResult,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Once;

/// GitHub refuses files over 100 MB.
pub const MAX_FILE_BYTES: u64 = 100 * 1024 * 1024;
/// GitHub warns about files over 50 MB.
pub const WARN_FILE_BYTES: u64 = 50 * 1024 * 1024;

const GITIGNORE_LINES: [&str; 4] = [".backups/", CONFIG_FILENAME, ".savesync-*", "*.tmp"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    KeepLocal,
    KeepRemote,
}

#[derive(Debug, Clone)]
pub struct SyncRequest {
    pub root: PathBuf,
    pub remote_url: String,
    pub branch: String,
    pub token: Option<String>,
    /// Choices for games reported as conflicts by an earlier run.
    pub resolutions: BTreeMap<String, Resolution>,
    /// `owner/name` of the GitHub repository. When set, the sync checks
    /// with GitHub that it is still private before uploading anything.
    pub github_repo: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameConflict {
    pub game: String,
    pub files: Vec<String>,
    /// Newest file time in the local copy (Unix seconds).
    pub local_time: Option<i64>,
    /// Time of the latest GitHub commit (Unix seconds).
    pub remote_time: i64,
    pub remote_summary: String,
}

#[derive(Debug, Clone, Default)]
pub struct SyncReport {
    /// Message of the commit made from local changes, if any.
    pub committed: Option<String>,
    /// Games that changed because of what came from GitHub.
    pub pulled_games: Vec<String>,
    pub merged: bool,
    pub pushed: bool,
    /// Games changed on both sides. When this isn't empty nothing was merged
    /// or pushed; run again with resolutions.
    pub conflicts: Vec<GameConflict>,
    pub backups: Vec<PathBuf>,
    pub warnings: Vec<String>,
}

impl SyncReport {
    pub fn needs_resolution(&self) -> bool {
        !self.conflicts.is_empty()
    }

    pub fn summary(&self) -> String {
        if self.needs_resolution() {
            let names: Vec<_> = self.conflicts.iter().map(|c| c.game.as_str()).collect();
            return format!("Changed here and on GitHub: {}. Choose which copy to keep.", names.join(", "));
        }
        let mut parts = Vec::new();
        if self.committed.is_some() {
            parts.push("saved local changes".to_string());
        }
        if !self.pulled_games.is_empty() {
            parts.push(format!("got updates for {}", self.pulled_games.join(", ")));
        }
        if self.pushed {
            parts.push("uploaded to GitHub".to_string());
        }
        if parts.is_empty() {
            "Everything is up to date.".to_string()
        } else {
            let mut s = parts.join(", ");
            s[..1].make_ascii_uppercase();
            s + "."
        }
    }
}

fn prepare_libgit2() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // The shared drive is often owned by another user id (NTFS mounted
        // from Linux, or created by the other OS), which libgit2 would reject.
        unsafe {
            let _ = git2::opts::set_verify_owner_validation(false);
        }
    });
}

/// Is `root` already set up for GitHub sync?
pub fn is_repo(root: &Path) -> bool {
    root.join(".git").exists()
}

/// Opens the repo at `root`, or creates it.
pub fn open_or_init(root: &Path, branch: &str) -> Result<Repository> {
    prepare_libgit2();
    let repo = if is_repo(root) {
        Repository::open(root).with_context(|| format!("opening the git repository in {}", root.display()))?
    } else {
        let mut opts = RepositoryInitOptions::new();
        opts.initial_head(branch);
        Repository::init_opts(root, &opts)
            .with_context(|| format!("creating a git repository in {}", root.display()))?
    };
    {
        let mut cfg = repo.config()?;
        // NTFS seen from Linux marks every file executable; don't record that.
        cfg.set_bool("core.filemode", false)?;
        cfg.set_bool("core.autocrlf", false)?;
        // A link stored in the backup becomes a small text file, never a real
        // link a game could write through to somewhere outside its saves.
        cfg.set_bool("core.symlinks", false)?;
    }
    ensure_gitignore(root)?;
    Ok(repo)
}

fn ensure_gitignore(root: &Path) -> Result<()> {
    let path = root.join(".gitignore");
    let existing = fs::read_to_string(&path).unwrap_or_default();
    let have: BTreeSet<&str> = existing.lines().map(str::trim).collect();
    let missing: Vec<&str> = GITIGNORE_LINES.iter().copied().filter(|l| !have.contains(l)).collect();
    if missing.is_empty() {
        return Ok(());
    }
    let mut text = existing.clone();
    if text.is_empty() {
        text.push_str("# Managed by SaveSync\n");
    } else if !text.ends_with('\n') {
        text.push('\n');
    }
    for l in missing {
        text.push_str(l);
        text.push('\n');
    }
    fs::write(&path, text).context("writing .gitignore")?;
    Ok(())
}

/// Refuses to sync when git settings send `origin` somewhere other than
/// `url`. A `url.<x>.insteadOf` rule in the shared folder's `.git/config`
/// (which anything that can write to the shared drive can add) would
/// otherwise redirect the sync, and the token with it, to another server.
fn check_not_redirected(repo: &Repository, root: &Path, url: &str) -> Result<()> {
    let local = repo.config()?.open_level(git2::ConfigLevel::Local)?;
    let mut rules = Vec::new();
    {
        let mut entries = local.entries(Some(r"^(url\..*\.(push)?insteadof|remote\.origin\.pushurl)$"))?;
        while let Some(e) = entries.next() {
            let e = e?;
            rules.push(format!("{} = {}", e.name().unwrap_or("?"), e.value().unwrap_or("?")));
        }
    }
    if !rules.is_empty() {
        bail!(
            "the git settings in {} redirect the backup ({}). SaveSync won't sync, so your token can't be sent \
             elsewhere. Remove those lines from that file if you didn't add them, then sync again.",
            root.join(".git/config").display(),
            rules.join("; ")
        );
    }
    let effective = repo.find_remote("origin")?.url().ok().map(str::to_string);
    if effective.as_deref() != Some(url) {
        bail!(
            "your git settings send {url} to {}. SaveSync won't sync there; remove the url.*.insteadOf rule \
             from your git config, then sync again.",
            effective.as_deref().unwrap_or("an unknown address")
        );
    }
    Ok(())
}

fn set_remote(repo: &Repository, url: &str) -> Result<()> {
    match repo.find_remote("origin") {
        Ok(r) if r.url().ok() == Some(url) => {}
        Ok(_) => repo.remote_set_url("origin", url)?,
        Err(_) => {
            repo.remote("origin", url)?;
        }
    }
    Ok(())
}

/// The token is only ever sent to GitHub over HTTPS.
fn token_allowed(url: &str) -> bool {
    const GITHUB: &str = "https://github.com/";
    url.get(..GITHUB.len()).is_some_and(|p| p.eq_ignore_ascii_case(GITHUB))
}

fn callbacks(token: Option<&str>) -> RemoteCallbacks<'_> {
    let mut cb = RemoteCallbacks::new();
    let mut tries = 0;
    cb.credentials(move |url, _user, _allowed| {
        if !token_allowed(url) {
            return Err(git2::Error::from_str(&format!(
                "SaveSync only sends your GitHub token to https://github.com, and this sync was going to {url}"
            )));
        }
        tries += 1;
        if tries > 2 {
            return Err(git2::Error::from_str("GitHub didn't accept the token"));
        }
        match token {
            Some(t) => Cred::userpass_plaintext("x-access-token", t),
            None => Err(git2::Error::from_str("no GitHub token is saved")),
        }
    });
    cb
}

fn friendly(e: git2::Error, doing: &str) -> anyhow::Error {
    let hint = match (e.class(), e.code()) {
        (ErrorClass::Http, _) | (_, ErrorCode::Auth) => {
            " Check that the token is still valid and has \"Contents: Read and write\" access to the repository."
        }
        (ErrorClass::Net, _) | (ErrorClass::Ssl, _) => " Check your internet connection.",
        (_, ErrorCode::Locked) => " Another git program is using the folder, or a sync crashed; delete .git/index.lock if no sync is running.",
        _ => "",
    };
    anyhow!("{doing} failed: {}.{hint}", e.message())
}

fn signature() -> Result<Signature<'static>> {
    Ok(Signature::now(&format!("SaveSync ({})", Os::current().label()), "savesync@localhost")?)
}

/// The branch the repository in `root` is on (even before its first
/// commit), or None if there is no repository there yet.
pub fn current_branch(root: &Path) -> Option<String> {
    if !is_repo(root) {
        return None;
    }
    prepare_libgit2();
    let repo = Repository::open(root).ok()?;
    let head = repo.find_reference("HEAD").ok()?;
    let target = head.symbolic_target().ok().flatten()?;
    target.strip_prefix("refs/heads/").map(str::to_string)
}

fn head_commit(repo: &Repository) -> Option<Commit<'_>> {
    repo.head().ok()?.peel_to_commit().ok()
}

fn top_component(path: &str) -> String {
    path.split('/').next().unwrap_or(path).to_string()
}

/// Files too big for GitHub, and files big enough to warn about.
fn large_files(root: &Path) -> (Vec<(PathBuf, u64)>, Vec<(PathBuf, u64)>) {
    let (mut big, mut warn) = (Vec::new(), Vec::new());
    fn walk(dir: &Path, root: &Path, big: &mut Vec<(PathBuf, u64)>, warn: &mut Vec<(PathBuf, u64)>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if dir == root {
                let n = e.file_name();
                if n == ".git" || n == BACKUP_DIR {
                    continue;
                }
            }
            let Ok(m) = fs::symlink_metadata(&p) else { continue };
            if m.is_dir() {
                walk(&p, root, big, warn);
            } else if m.len() > MAX_FILE_BYTES {
                big.push((p, m.len()));
            } else if m.len() > WARN_FILE_BYTES {
                warn.push((p, m.len()));
            }
        }
    }
    walk(root, root, &mut big, &mut warn);
    (big, warn)
}

fn commit_local(repo: &Repository) -> Result<Option<String>> {
    let mut so = StatusOptions::new();
    so.include_untracked(true).recurse_untracked_dirs(true).exclude_submodules(true);
    let statuses = repo.statuses(Some(&mut so))?;
    if statuses.is_empty() {
        return Ok(None);
    }
    let mut games: BTreeSet<String> = BTreeSet::new();
    for s in statuses.iter() {
        if let Ok(p) = s.path() {
            games.insert(top_component(p));
        }
    }
    drop(statuses);

    let mut index = repo.index()?;
    index.add_all(["*"], IndexAddOption::DEFAULT, None)?;
    index.update_all(["*"], None)?;
    index.write()?;
    let tree_id = index.write_tree()?;
    let parent = head_commit(repo);
    if parent.as_ref().map(|p| p.tree_id()) == Some(tree_id) {
        return Ok(None);
    }
    let tree = repo.find_tree(tree_id)?;
    let games: Vec<String> = games.into_iter().collect();
    let what = if games.len() > 4 {
        format!("{} games", games.len())
    } else {
        games.join(", ")
    };
    let msg = format!(
        "{what} updated on {} at {}",
        Os::current().label(),
        chrono::Local::now().format("%Y-%m-%d %H:%M")
    );
    let sig = signature()?;
    let parents: Vec<&Commit> = parent.iter().collect();
    repo.commit(Some("HEAD"), &sig, &sig, &msg, &tree, &parents)?;
    Ok(Some(msg))
}

fn changed_games(repo: &Repository, old: Option<&Tree>, new: &Tree) -> Result<Vec<String>> {
    let diff = repo.diff_tree_to_tree(old, Some(new), None)?;
    let mut set = BTreeSet::new();
    for d in diff.deltas() {
        for f in [d.old_file().path(), d.new_file().path()].into_iter().flatten() {
            let s = f.to_string_lossy();
            if s != ".gitignore" {
                set.insert(top_component(&s));
            }
        }
    }
    Ok(set.into_iter().collect())
}

fn top_level_dirs(tree: &Tree) -> BTreeSet<String> {
    tree.iter()
        .filter(|e| e.kind() == Some(ObjectType::Tree))
        .filter_map(|e| e.name().ok().map(str::to_string))
        .collect()
}

/// Updates the working folder to `new`, backing up any game folder that
/// would disappear completely.
fn checkout(repo: &Repository, root: &Path, old: Option<&Tree>, new: &Tree, report: &mut SyncReport) -> Result<()> {
    if let Some(old) = old {
        let keep = top_level_dirs(new);
        for game in top_level_dirs(old).difference(&keep) {
            let dir = root.join(game);
            if fsutil::dir_has_entries(&dir) {
                report.backups.push(fsutil::backup_dir(root, game, &dir, "removed-on-github")?);
            }
        }
    }
    let mut cb = CheckoutBuilder::new();
    cb.force();
    repo.checkout_tree(new.as_object(), Some(&mut cb)).map_err(|e| friendly(e, "Updating the save files"))?;
    Ok(())
}

fn blobs_under(repo: &Repository, tree: &Tree, game: &str) -> Result<Vec<(String, Oid, i32)>> {
    let mut out = Vec::new();
    let Ok(entry) = tree.get_path(Path::new(game)) else { return Ok(out) };
    match entry.kind() {
        Some(ObjectType::Tree) => {
            let sub = repo.find_tree(entry.id())?;
            sub.walk(TreeWalkMode::PreOrder, |dir, e| {
                if e.kind() == Some(ObjectType::Blob) {
                    if let Ok(name) = e.name() {
                        out.push((format!("{game}/{dir}{name}"), e.id(), e.filemode()));
                    }
                }
                TreeWalkResult::Ok
            })?;
        }
        Some(ObjectType::Blob) => out.push((game.to_string(), entry.id(), entry.filemode())),
        _ => {}
    }
    Ok(out)
}

/// Writes the files of `game` as they are in `tree` into `dest`.
fn export_game(repo: &Repository, tree: &Tree, game: &str, dest: &Path) -> Result<bool> {
    let blobs = blobs_under(repo, tree, game)?;
    for (path, id, _) in &blobs {
        let rel = path.strip_prefix(&format!("{game}/")).unwrap_or(path);
        let out = dest.join(rel);
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&out, repo.find_blob(*id)?.content()).with_context(|| format!("writing {}", out.display()))?;
    }
    Ok(!blobs.is_empty())
}

/// Replaces every index entry of `game` with its files from `tree`.
fn take_game_from(repo: &Repository, index: &mut git2::Index, game: &str, paths: &[String], tree: &Tree) -> Result<()> {
    for p in paths {
        let _ = index.conflict_remove(Path::new(p));
        let _ = index.remove_path(Path::new(p));
    }
    for stage in 0..=3 {
        let _ = index.remove_dir(Path::new(game), stage);
    }
    let _ = index.remove_path(Path::new(game));
    for (path, id, mode) in blobs_under(repo, tree, game)? {
        let bytes = path.into_bytes();
        let entry = IndexEntry {
            ctime: IndexTime::new(0, 0),
            mtime: IndexTime::new(0, 0),
            dev: 0,
            ino: 0,
            mode: mode as u32,
            uid: 0,
            gid: 0,
            file_size: 0,
            id,
            flags: bytes.len().min(0xfff) as u16,
            flags_extended: 0,
            path: bytes,
        };
        index.add(&entry)?;
    }
    Ok(())
}

/// Merges `remote` into `local`. Returns false (with `report.conflicts`
/// filled in) if some game changed on both sides and has no resolution.
fn merge(
    repo: &Repository,
    root: &Path,
    local: &Commit,
    remote: &Commit,
    resolutions: &BTreeMap<String, Resolution>,
    report: &mut SyncReport,
) -> Result<bool> {
    let base_tree = match repo.merge_base(local.id(), remote.id()) {
        Ok(b) => repo.find_commit(b)?.tree()?,
        Err(_) => repo.find_tree(repo.treebuilder(None)?.write()?)?,
    };
    let (lt, rt) = (local.tree()?, remote.tree()?);
    let mut index = repo.merge_trees(&base_tree, &lt, &rt, None)?;

    let mut by_game: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if index.has_conflicts() {
        for c in index.conflicts()? {
            let c = c?;
            let entry = c.our.as_ref().or(c.their.as_ref()).or(c.ancestor.as_ref());
            if let Some(e) = entry {
                let p = String::from_utf8_lossy(&e.path).to_string();
                by_game.entry(top_component(&p)).or_default().push(p);
            }
        }
    }

    let unresolved: Vec<GameConflict> = by_game
        .iter()
        .filter(|(g, _)| !resolutions.contains_key(*g))
        .map(|(g, files)| GameConflict {
            game: g.clone(),
            files: files.clone(),
            local_time: fsutil::dir_stats(&root.join(g))
                .ok()
                .and_then(|s| s.newest)
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64),
            remote_time: remote.time().seconds(),
            remote_summary: remote.summary().ok().flatten().unwrap_or("").to_string(),
        })
        .collect();
    if !unresolved.is_empty() {
        report.conflicts = unresolved;
        return Ok(false);
    }

    let mut kept_local = Vec::new();
    let mut kept_remote = Vec::new();
    for (game, paths) in &by_game {
        match resolutions[game] {
            Resolution::KeepLocal => {
                let dest = fsutil::backup_path(root, game, "github");
                if export_game(repo, &rt, game, &dest)? {
                    report.backups.push(dest);
                }
                take_game_from(repo, &mut index, game, paths, &lt)?;
                kept_local.push(game.clone());
            }
            Resolution::KeepRemote => {
                let dir = root.join(game);
                if fsutil::dir_has_entries(&dir) {
                    report.backups.push(fsutil::backup_dir(root, game, &dir, "local")?);
                }
                take_game_from(repo, &mut index, game, paths, &rt)?;
                kept_remote.push(game.clone());
            }
        }
    }
    if index.has_conflicts() {
        bail!("some files still conflict after applying your choices; nothing was changed");
    }

    let tree = repo.find_tree(index.write_tree_to(repo)?)?;
    report.pulled_games = changed_games(repo, Some(&lt), &tree)?;
    checkout(repo, root, Some(&lt), &tree, report)?;

    let mut msg = "Merge saves from GitHub".to_string();
    if !kept_local.is_empty() {
        msg += &format!("; kept this computer's {}", kept_local.join(", "));
    }
    if !kept_remote.is_empty() {
        msg += &format!("; kept GitHub's {}", kept_remote.join(", "));
    }
    let sig = signature()?;
    repo.commit(Some("HEAD"), &sig, &sig, &msg, &tree, &[local, remote])?;
    // Make the index match the new commit.
    let mut idx = repo.index()?;
    idx.read_tree(&tree)?;
    idx.write()?;
    report.merged = true;
    Ok(true)
}

/// Runs one full sync. See the module docs.
pub fn sync(req: &SyncRequest) -> Result<SyncReport> {
    let root = req.root.as_path();
    if !root.is_dir() {
        bail!("the shared folder {} isn't there", root.display());
    }
    let mut report = SyncReport::default();
    let (big, warn) = large_files(root);
    if !big.is_empty() {
        let list: Vec<String> = big
            .iter()
            .map(|(p, n)| format!("{} ({})", p.display(), fsutil::human_bytes(*n)))
            .collect();
        bail!(
            "GitHub can't store files over 100 MB: {}. Add them to .gitignore in the shared folder, then sync again.",
            list.join(", ")
        );
    }
    for (p, n) in warn {
        report
            .warnings
            .push(format!("{} is {}; GitHub works best with files under 50 MB", p.display(), fsutil::human_bytes(n)));
    }

    let repo = open_or_init(root, &req.branch)?;
    set_remote(&repo, &req.remote_url)?;
    check_not_redirected(&repo, root, &req.remote_url)?;
    let local_ref = format!("refs/heads/{}", req.branch);
    let remote_ref = format!("refs/remotes/origin/{}", req.branch);
    if repo.head_detached().unwrap_or(false) {
        bail!("the repository in the shared folder is not on a branch; fix it with git or remove its .git folder");
    }
    match repo.head() {
        Ok(h) if h.name().ok() != Some(local_ref.as_str()) => {
            bail!("the repository is on {} but SaveSync syncs {}", h.shorthand().unwrap_or("?"), req.branch)
        }
        Err(_) => repo.set_head(&local_ref)?,
        _ => {}
    }

    report.committed = commit_local(&repo)?;

    let token = req.token.as_deref();
    {
        let mut remote = repo.find_remote("origin")?;
        let mut fo = FetchOptions::new();
        fo.remote_callbacks(callbacks(token));
        remote
            .fetch(&[format!("+{local_ref}:{remote_ref}")], Some(&mut fo), None)
            .map_err(|e| friendly(e, "Downloading from GitHub"))?;
    }

    let local = head_commit(&repo);
    let remote = repo
        .find_reference(&remote_ref)
        .ok()
        .and_then(|r| r.peel_to_commit().ok());

    match (&local, &remote) {
        (None, None) => return Ok(report),
        (None, Some(r)) => {
            let rt = r.tree()?;
            report.pulled_games = changed_games(&repo, None, &rt)?;
            checkout(&repo, root, None, &rt, &mut report)?;
            repo.reference(&local_ref, r.id(), true, "savesync: first download")?;
        }
        (Some(l), Some(r)) if l.id() != r.id() => {
            if repo.graph_descendant_of(l.id(), r.id())? {
                // Only local changes: just push.
            } else if repo.graph_descendant_of(r.id(), l.id())? {
                let (lt, rt) = (l.tree()?, r.tree()?);
                report.pulled_games = changed_games(&repo, Some(&lt), &rt)?;
                checkout(&repo, root, Some(&lt), &rt, &mut report)?;
                repo.reference(&local_ref, r.id(), true, "savesync: fast-forward")?;
            } else if !merge(&repo, root, l, r, &req.resolutions, &mut report)? {
                return Ok(report);
            }
        }
        _ => {}
    }

    let head = head_commit(&repo);
    let need_push = match (&head, &remote) {
        (Some(h), Some(r)) => h.id() != r.id(),
        (Some(_), None) => true,
        _ => false,
    };
    if need_push {
        if let Some(gh_repo) = &req.github_repo {
            let token = token.ok_or_else(|| anyhow!("no GitHub token is saved"))?;
            crate::github::verify_backup_repo(gh_repo, token).context("Nothing was uploaded")?;
        }
        let head_id = head.as_ref().map(|h| h.id()).unwrap();
        let mut rejected: Option<String> = None;
        {
            let mut cb = callbacks(token);
            cb.push_update_reference(|_name, status| {
                if let Some(msg) = status {
                    rejected = Some(msg.to_string());
                }
                Ok(())
            });
            let mut po = PushOptions::new();
            po.remote_callbacks(cb);
            let mut origin = repo.find_remote("origin")?;
            origin
                .push(&[format!("{local_ref}:{local_ref}")], Some(&mut po))
                .map_err(|e| friendly(e, "Uploading to GitHub"))?;
        }
        if let Some(msg) = rejected {
            bail!("GitHub refused the upload ({msg}). Someone may have synced at the same moment; sync again.");
        }
        repo.reference(&remote_ref, head_id, true, "savesync: pushed")?;
        report.pushed = true;
    }
    Ok(report)
}

#[derive(Debug, Clone)]
pub struct HistoryEntry {
    pub id: String,
    pub short_id: String,
    pub time: i64,
    pub message: String,
}

/// Commits that changed `game`, newest first.
pub fn game_history(root: &Path, game: &str, limit: usize) -> Result<Vec<HistoryEntry>> {
    if !is_repo(root) {
        return Ok(Vec::new());
    }
    prepare_libgit2();
    let repo = Repository::open(root)?;
    if repo.head().is_err() {
        return Ok(Vec::new());
    }
    let mut walk = repo.revwalk()?;
    walk.push_head()?;
    walk.set_sorting(git2::Sort::TIME)?;
    let mut out = Vec::new();
    for oid in walk {
        let c = repo.find_commit(oid?)?;
        let here = c.tree()?.get_path(Path::new(game)).ok().map(|e| e.id());
        let before = c
            .parent(0)
            .ok()
            .and_then(|p| p.tree().ok())
            .and_then(|t| t.get_path(Path::new(game)).ok().map(|e| e.id()));
        if here.is_some() && here != before {
            let id = c.id().to_string();
            out.push(HistoryEntry {
                short_id: id[..8].to_string(),
                id,
                time: c.time().seconds(),
                message: c.summary().ok().flatten().unwrap_or("").to_string(),
            });
            if out.len() >= limit {
                break;
            }
        }
    }
    Ok(out)
}

/// Puts a game's saves back as they were in `commit`. The current saves are
/// backed up first. The next sync records the restore as a new change.
pub fn restore_game(root: &Path, game: &str, commit: &str) -> Result<Option<PathBuf>> {
    prepare_libgit2();
    let repo = Repository::open(root)?;
    let c = repo.find_commit(Oid::from_str(commit).context("not a commit id")?)?;
    let tree = c.tree()?;
    if blobs_under(&repo, &tree, game)?.is_empty() {
        bail!("{game} has no files in that version");
    }
    let dir = root.join(game);
    let backup = if fsutil::dir_has_entries(&dir) {
        Some(fsutil::backup_dir(root, game, &dir, "before-restore")?)
    } else {
        None
    };
    fs::create_dir_all(&dir)?;
    fsutil::clear_dir(&dir)?;
    export_game(&repo, &tree, game, &dir)?;
    Ok(backup)
}

#[derive(Debug, Clone, Default)]
pub struct RepoStatus {
    pub is_repo: bool,
    pub last_commit: Option<(String, i64)>,
    /// Files changed since the last sync.
    pub local_changes: usize,
    /// Commits not uploaded yet.
    pub ahead: usize,
}

pub fn status(root: &Path, branch: &str) -> Result<RepoStatus> {
    if !is_repo(root) {
        return Ok(RepoStatus::default());
    }
    prepare_libgit2();
    let repo = Repository::open(root)?;
    let mut st = RepoStatus {
        is_repo: true,
        ..Default::default()
    };
    let mut so = StatusOptions::new();
    so.include_untracked(true).recurse_untracked_dirs(true);
    st.local_changes = repo.statuses(Some(&mut so))?.len();
    if let Some(h) = head_commit(&repo) {
        st.last_commit = Some((h.summary().ok().flatten().unwrap_or("").to_string(), h.time().seconds()));
        st.ahead = match repo.find_reference(&format!("refs/remotes/origin/{branch}")).and_then(|r| r.peel_to_commit()) {
            Ok(r) => repo.graph_ahead_behind(h.id(), r.id())?.0,
            Err(_) => 1,
        };
    }
    Ok(st)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct World {
        _d: tempfile::TempDir,
        remote: PathBuf,
        a: PathBuf,
        b: PathBuf,
    }

    #[test]
    fn settings_follow_the_repos_branch() {
        let d = tempfile::tempdir().unwrap();
        let mut opts = RepositoryInitOptions::new();
        opts.initial_head("master");
        Repository::init_opts(d.path(), &opts).unwrap();
        assert_eq!(current_branch(d.path()).as_deref(), Some("master"));

        let mut s = crate::config::LocalSettings {
            shared_root: Some(d.path().to_path_buf()),
            github: Some(crate::config::GithubSettings::new("me/saves")),
            ..Default::default()
        };
        assert!(s.adopt_repo_branch());
        assert_eq!(s.github.as_ref().unwrap().branch, "master");
        assert!(!s.adopt_repo_branch());
    }

    fn world() -> World {
        let d = tempfile::tempdir().unwrap();
        let remote = d.path().join("remote.git");
        Repository::init_bare(&remote).unwrap();
        let a = d.path().join("a");
        let b = d.path().join("b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        World { _d: d, remote, a, b }
    }

    fn req(root: &Path, remote: &Path) -> SyncRequest {
        SyncRequest {
            root: root.to_path_buf(),
            remote_url: remote.display().to_string(),
            branch: "main".into(),
            token: None,
            resolutions: BTreeMap::new(),
            github_repo: None,
        }
    }

    #[test]
    fn token_only_goes_to_github() {
        assert!(token_allowed("https://github.com/me/saves.git"));
        assert!(token_allowed("HTTPS://GitHub.com/me/saves.git"));
        assert!(!token_allowed("http://github.com/me/saves.git"));
        assert!(!token_allowed("https://github.com.evil.example/me/saves.git"));
        assert!(!token_allowed("https://evil.example/https://github.com/"));
        assert!(!token_allowed("https://git"));
    }

    #[test]
    fn refuses_a_redirected_remote() {
        let w = world();
        write(&w.a, "Game/save.sav", "1");
        sync(&req(&w.a, &w.remote)).unwrap();
        // Something with access to the shared drive adds a rewrite rule.
        let repo = Repository::open(&w.a).unwrap();
        repo.config()
            .unwrap()
            .set_str("url./nowhere/.insteadOf", &w.remote.display().to_string())
            .unwrap();
        write(&w.a, "Game/save.sav", "2");
        let err = format!("{:#}", sync(&req(&w.a, &w.remote)).unwrap_err());
        assert!(err.contains("redirect"), "{err}");
        assert!(err.contains("insteadof"), "{err}");
    }

    #[test]
    fn links_from_the_backup_become_plain_files() {
        let w = world();
        // A backup whose Game folder holds a link pointing outside it.
        let remote = Repository::open_bare(&w.remote).unwrap();
        let target = remote.blob(b"/etc").unwrap();
        let mut game = remote.treebuilder(None).unwrap();
        game.insert("escape", target, 0o120000).unwrap();
        let game = game.write().unwrap();
        let mut top = remote.treebuilder(None).unwrap();
        top.insert("Game", game, 0o040000).unwrap();
        let tree = remote.find_tree(top.write().unwrap()).unwrap();
        let sig = Signature::now("t", "t@t").unwrap();
        remote.commit(Some("refs/heads/main"), &sig, &sig, "evil", &tree, &[]).unwrap();

        sync(&req(&w.b, &w.remote)).unwrap();
        let meta = fs::symlink_metadata(w.b.join("Game/escape")).unwrap();
        assert!(meta.file_type().is_file(), "a link was created");
        assert_eq!(read(&w.b, "Game/escape"), "/etc");
    }

    fn write(root: &Path, rel: &str, data: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, data).unwrap();
    }

    fn read(root: &Path, rel: &str) -> String {
        fs::read_to_string(root.join(rel)).unwrap()
    }

    #[test]
    fn push_pull_and_fast_forward() {
        let w = world();
        write(&w.a, "Balatro/save.jkr", "v1");
        write(&w.a, CONFIG_FILENAME, "{}");
        let r = sync(&req(&w.a, &w.remote)).unwrap();
        assert!(r.committed.is_some() && r.pushed);

        // A second computer downloads it.
        let r = sync(&req(&w.b, &w.remote)).unwrap();
        assert_eq!(r.pulled_games, ["Balatro"]);
        assert_eq!(read(&w.b, "Balatro/save.jkr"), "v1");
        assert!(!w.b.join(CONFIG_FILENAME).exists(), "config must not be synced");

        // Change on B, fast-forward on A.
        write(&w.b, "Balatro/save.jkr", "v2");
        assert!(sync(&req(&w.b, &w.remote)).unwrap().pushed);
        let r = sync(&req(&w.a, &w.remote)).unwrap();
        assert_eq!(r.pulled_games, ["Balatro"]);
        assert!(!r.pushed);
        assert_eq!(read(&w.a, "Balatro/save.jkr"), "v2");

        let r = sync(&req(&w.a, &w.remote)).unwrap();
        assert_eq!(r.summary(), "Everything is up to date.");
    }

    #[test]
    fn different_games_merge_cleanly() {
        let w = world();
        write(&w.a, "Balatro/save.jkr", "v1");
        sync(&req(&w.a, &w.remote)).unwrap();
        sync(&req(&w.b, &w.remote)).unwrap();

        write(&w.a, "Balatro/save.jkr", "a2");
        sync(&req(&w.a, &w.remote)).unwrap();
        write(&w.b, "Hades/Profile1.sav", "h1");
        let r = sync(&req(&w.b, &w.remote)).unwrap();
        assert!(r.merged && r.pushed && r.conflicts.is_empty());
        assert_eq!(read(&w.b, "Balatro/save.jkr"), "a2");
        assert_eq!(read(&w.b, "Hades/Profile1.sav"), "h1");
    }

    #[test]
    fn conflicts_need_a_choice_and_keep_a_backup() {
        let w = world();
        write(&w.a, "Balatro/save.jkr", "v1");
        sync(&req(&w.a, &w.remote)).unwrap();
        sync(&req(&w.b, &w.remote)).unwrap();

        write(&w.a, "Balatro/save.jkr", "from-a");
        write(&w.a, "Balatro/extra-a", "only on a");
        sync(&req(&w.a, &w.remote)).unwrap();
        write(&w.b, "Balatro/save.jkr", "from-b");

        let r = sync(&req(&w.b, &w.remote)).unwrap();
        assert!(r.needs_resolution());
        assert_eq!(r.conflicts[0].game, "Balatro");
        assert!(!r.pushed);
        assert_eq!(read(&w.b, "Balatro/save.jkr"), "from-b", "nothing changes until a choice is made");

        let mut rq = req(&w.b, &w.remote);
        rq.resolutions.insert("Balatro".into(), Resolution::KeepLocal);
        let r = sync(&rq).unwrap();
        assert!(r.merged && r.pushed);
        assert_eq!(read(&w.b, "Balatro/save.jkr"), "from-b");
        assert!(!w.b.join("Balatro/extra-a").exists(), "keep local takes the whole folder");
        assert_eq!(read(&r.backups[0], "save.jkr"), "from-a");

        // A gets B's choice.
        sync(&req(&w.a, &w.remote)).unwrap();
        assert_eq!(read(&w.a, "Balatro/save.jkr"), "from-b");
    }

    #[test]
    fn keep_remote_backs_up_local() {
        let w = world();
        write(&w.a, "G/s", "v1");
        sync(&req(&w.a, &w.remote)).unwrap();
        sync(&req(&w.b, &w.remote)).unwrap();
        write(&w.a, "G/s", "a");
        sync(&req(&w.a, &w.remote)).unwrap();
        write(&w.b, "G/s", "b");
        let mut rq = req(&w.b, &w.remote);
        rq.resolutions.insert("G".into(), Resolution::KeepRemote);
        let r = sync(&rq).unwrap();
        assert_eq!(read(&w.b, "G/s"), "a");
        assert_eq!(read(&r.backups[0], "s"), "b");
    }

    #[test]
    fn history_and_restore() {
        let w = world();
        write(&w.a, "G/s", "one");
        sync(&req(&w.a, &w.remote)).unwrap();
        write(&w.a, "G/s", "two");
        sync(&req(&w.a, &w.remote)).unwrap();
        let h = game_history(&w.a, "G", 10).unwrap();
        assert_eq!(h.len(), 2);
        let backup = restore_game(&w.a, "G", &h[1].id).unwrap().unwrap();
        assert_eq!(read(&w.a, "G/s"), "one");
        assert_eq!(read(&backup, "s"), "two");
        let st = status(&w.a, "main").unwrap();
        assert!(st.local_changes > 0);
    }

    #[test]
    fn refuses_huge_files() {
        let w = world();
        let f = fs::File::create(w.a.join("big.bin")).unwrap();
        f.set_len(MAX_FILE_BYTES + 1).unwrap();
        assert!(sync(&req(&w.a, &w.remote)).is_err());
    }
}
