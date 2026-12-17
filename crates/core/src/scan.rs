//! Looking through folders for a game's saves, for one game or for every
//! game that isn't linked yet.
//!
//! A folder counts as a find when its name looks like the game's, when it
//! holds save-like files (`*.sav`, `save1.dat`, `slot0`, ...), or when it is
//! a `Saves`-style folder with files in it. Finds are ranked by those signals
//! and by size, since caches and installs are big and saves are small.
//!
//! Everything here only reads. Links and junctions are never followed, so a
//! scan can't loop or wander into the shared folder, and every scan stops at
//! a depth, file and time limit, or when it is cancelled.

use crate::config::{Os, SharedConfig};
use crate::detect::{self, HeroicGame, SteamGame};
use crate::fsutil::{self, DirStats};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// When a scan gives up.
#[derive(Debug, Clone)]
pub struct ScanLimits {
    /// Folder levels below where the scan starts.
    pub max_depth: usize,
    /// Files and folders looked at, in all.
    pub max_entries: usize,
    pub time: Duration,
    /// Set it to true from another thread to stop the scan.
    pub cancel: Option<Arc<AtomicBool>>,
}

impl Default for ScanLimits {
    fn default() -> Self {
        Self {
            max_depth: 7,
            max_entries: 400_000,
            time: Duration::from_secs(30),
            cancel: None,
        }
    }
}

impl ScanLimits {
    fn cancelled(&self) -> bool {
        self.cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed))
    }
}

/// A folder that probably holds saves.
#[derive(Debug, Clone, PartialEq)]
pub struct ScanHit {
    pub path: PathBuf,
    /// Relative to where the scan started, with `/`, for example
    /// `AppData/LocalLow/Studio/Game`. For a folder outside it (a moved
    /// Documents folder on Windows), the full path.
    pub relative: String,
    pub score: i32,
    /// Why it was picked, for people: "named like the game", "4 save files".
    pub reasons: Vec<String>,
    pub stats: DirStats,
    /// The folder, or one it is inside, is named like the game.
    pub name_match: bool,
}

impl ScanHit {
    /// A game name for a find made without one: the last folder in the path
    /// that isn't a generic one such as `Saves` or `AppData`.
    pub fn suggested_name(&self) -> String {
        self.relative
            .split(['/', '\\'])
            .rev()
            .find(|c| {
                let l = c.to_lowercase();
                !c.is_empty() && !SAVE_DIR_NAMES.contains(&l.as_str()) && !GENERIC_DIRS.contains(&l.as_str())
            })
            .map(detect::clean_name)
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScanResult {
    /// Best first.
    pub hits: Vec<ScanHit>,
    /// False if a limit or Cancel stopped the scan before it looked everywhere.
    pub complete: bool,
    pub cancelled: bool,
}

/// Where a game found by [`scan_all`] is installed from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GameSource {
    Steam { appid: String },
    Heroic { app_name: String },
    /// A native game, whose saves are given as a full path.
    Folder,
}

/// A game that isn't linked on this OS yet, with the folders that may hold
/// its saves (empty if none were found).
#[derive(Debug, Clone, PartialEq)]
pub struct UnlinkedGame {
    /// The name in the shared config if the game is already there (linked on
    /// the other OS), so both sides use the same shared folder.
    pub name: String,
    /// The store's title, if it differs from `name`.
    pub title: String,
    pub in_config: bool,
    pub source: GameSource,
    /// The folder `hits` are relative to: the prefix's user folder, or the
    /// home folder for native games.
    pub user_dir: PathBuf,
    pub hits: Vec<ScanHit>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AllScan {
    pub games: Vec<UnlinkedGame>,
    /// Save-like folders no known game claims (Windows only), best first.
    pub unclaimed: Vec<ScanHit>,
    pub complete: bool,
    pub cancelled: bool,
}

/// Folder names that usually hold saves.
const SAVE_DIR_NAMES: [&str; 16] = [
    "save", "saves", "savegame", "savegames", "save games", "savedata", "save data", "saved", "savedgames",
    "saved games", "profiles", "profile", "slots", "storage", "remote", "userdata",
];

/// Folders that only hold other folders; never a game name.
const GENERIC_DIRS: [&str; 10] = [
    "appdata", "roaming", "local", "locallow", "documents", "my games", "users", "steamuser", "default", "data",
];

/// Folders never worth looking inside.
const SKIP_DIRS: [&str; 44] = [
    "microsoft", "temp", "tmp", "packages", "wine", "openwith", "crashdumps", "crashreports", "crashes", "crash reports",
    "d3dscache", "nvidia", "nvidia corporation", "amd", "intel", "comms", "virtualstore", "connecteddevicesplatform",
    "cache", "caches", "shadercache", "shader cache", "gpucache", "code cache", "cefcache", "webcache", "htmlcache",
    "logs", "node_modules", ".git", "programs", "my music", "my pictures", "my videos", "unity", "google", "mozilla",
    "discord", "spotify", "packagecache", "squirreltemp", "electron", "jetbrains", "pip",
];

/// Where saves live inside a user folder.
const USER_ROOTS: [&str; 3] = ["AppData", "Documents", "Saved Games"];

const STRONG_EXT: [&str; 9] = ["sav", "save", "sv", "savx", "sl2", "ess", "es3", "rpgsave", "dsav"];
const WEAK_EXT: [&str; 5] = ["dat", "bin", "json", "data", "xml"];

fn normalize(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

/// Is a folder called `dir` (normalized) named after the game?
fn name_matches(dir: &str, game: &str) -> bool {
    if game.len() < 3 || dir.len() < 3 {
        return false;
    }
    dir == game || dir.contains(game) || (dir.len() >= 5 && dir.len() * 2 >= game.len() && game.contains(dir))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FileKind {
    Strong,
    Weak,
    Other,
}

fn classify(name: &str) -> FileKind {
    let lower = name.to_lowercase();
    if matches!(lower.as_str(), "desktop.ini" | "thumbs.db") {
        return FileKind::Other;
    }
    let (stem, ext) = match lower.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, e),
        _ => (lower.as_str(), ""),
    };
    if STRONG_EXT.contains(&ext)
        || stem.contains("save")
        || stem.starts_with("slot")
        || stem.contains("progress")
        || stem.starts_with("persistent")
    {
        FileKind::Strong
    } else if WEAK_EXT.contains(&ext) {
        FileKind::Weak
    } else {
        FileKind::Other
    }
}

/// What a folder holds: totals for its whole tree, and save signals for the
/// folder itself plus any `Saves`-style folders inside it.
#[derive(Default, Clone, Copy)]
struct Agg {
    files: u64,
    bytes: u64,
    newest: Option<SystemTime>,
    own_strong: u32,
    own_weak: u32,
    own_files: u32,
    tree_strong: u32,
}

impl Agg {
    fn add_tree(&mut self, o: &Agg) {
        self.files += o.files;
        self.bytes += o.bytes;
        self.newest = self.newest.max(o.newest);
        self.tree_strong += o.tree_strong;
    }
}

struct Walker<'a> {
    game: String,
    limits: &'a ScanLimits,
    deadline: Instant,
    entries: usize,
    stopped: bool,
    /// Folders at this depth or above are where the scan starts, never finds.
    root_depth: usize,
    hits: Vec<ScanHit>,
}

impl Walker<'_> {
    /// Checks the clock and Cancel; cheap enough for every folder, and every
    /// 256 entries inside a big one.
    fn check_time(&mut self) -> bool {
        if !self.stopped && (Instant::now() >= self.deadline || self.limits.cancelled()) {
            self.stopped = true;
        }
        self.stopped
    }

    fn out_of_budget(&mut self) -> bool {
        if !self.stopped && self.entries >= self.limits.max_entries {
            self.stopped = true;
        }
        self.stopped || (self.entries % 256 == 0 && self.check_time())
    }

    fn visit(&mut self, dir: &Path, label: &str, depth: usize, inside_game: bool) -> Agg {
        let mut agg = Agg::default();
        if self.check_time() {
            return agg;
        }
        let Ok(rd) = fs::read_dir(dir) else { return agg };
        let name = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let self_match = !self.game.is_empty() && name_matches(&normalize(&name), &self.game);
        let save_named = SAVE_DIR_NAMES.contains(&name.to_lowercase().as_str());

        for e in rd.flatten() {
            self.entries += 1;
            if self.out_of_budget() {
                break;
            }
            let Ok(ft) = e.file_type() else { continue };
            let child_name = e.file_name().to_string_lossy().to_string();
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                let path = e.path();
                if depth >= self.limits.max_depth
                    || SKIP_DIRS.contains(&child_name.to_lowercase().as_str())
                    || fsutil::is_link(&path)
                {
                    continue;
                }
                let child_label = format!("{label}/{child_name}");
                let child = self.visit(&path, &child_label, depth + 1, inside_game || self_match);
                agg.add_tree(&child);
                if SAVE_DIR_NAMES.contains(&child_name.to_lowercase().as_str()) {
                    agg.own_strong += child.own_strong;
                    agg.own_weak += child.own_weak;
                    agg.own_files += child.own_files;
                }
            } else if ft.is_file() {
                let Ok(meta) = e.metadata() else { continue };
                agg.files += 1;
                agg.own_files += 1;
                agg.bytes += meta.len();
                agg.newest = agg.newest.max(meta.modified().ok());
                match classify(&child_name) {
                    FileKind::Strong => {
                        agg.own_strong += 1;
                        agg.tree_strong += 1;
                    }
                    FileKind::Weak => agg.own_weak += 1,
                    FileKind::Other => {}
                }
            }
        }

        if depth > self.root_depth && agg.files > 0 {
            self.consider(dir, label, &agg, self_match, inside_game, save_named);
        }
        agg
    }

    fn consider(&mut self, dir: &Path, label: &str, a: &Agg, self_match: bool, inside_game: bool, save_named: bool) {
        // The gate: what makes a folder a find at all.
        let strong = if self_match { a.tree_strong } else { a.own_strong };
        if !(self_match || strong > 0 || (save_named && a.own_files > 0)) {
            return;
        }
        let mut score = 0;
        let mut reasons = Vec::new();
        if self_match {
            score += 60;
            reasons.push("named like the game".to_string());
        } else if inside_game {
            score += 15;
            reasons.push("inside the game's folder".to_string());
        }
        if save_named {
            score += 25;
            reasons.push("a save folder".to_string());
        }
        if strong > 0 {
            score += 30 + strong.min(10) as i32;
            reasons.push(format!("{strong} save file{}", if strong == 1 { "" } else { "s" }));
        } else if a.own_weak > 0 {
            score += 5 + a.own_weak.min(5) as i32;
        }
        let recent = a
            .newest
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|age| age < Duration::from_secs(60 * 24 * 3600));
        if recent {
            score += 5;
            reasons.push("changed recently".to_string());
        }
        if a.bytes > 1 << 30 {
            score -= 60;
            reasons.push("very large".to_string());
        } else if a.bytes > 200 << 20 {
            score -= 25;
            reasons.push("large".to_string());
        }
        if a.files > 3000 {
            score -= 25;
            reasons.push("many files".to_string());
        }
        self.hits.push(ScanHit {
            path: dir.to_path_buf(),
            relative: label.trim_start_matches('/').to_string(),
            score,
            reasons,
            stats: DirStats {
                files: a.files,
                bytes: a.bytes,
                newest: a.newest,
            },
            name_match: self_match || inside_game,
        });
    }
}

/// Sorts finds best first and drops a find inside another one that is at
/// least as good. Without a game name, keeps only the outermost find, since
/// that is the folder named after the game.
fn rank(mut hits: Vec<ScanHit>, keep_inner: bool) -> Vec<ScanHit> {
    hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.relative.cmp(&b.relative)));
    let snapshot = hits.clone();
    hits.retain(|h| {
        !snapshot.iter().any(|o| {
            o.path != h.path && h.path.starts_with(&o.path) && (!keep_inner || o.score >= h.score)
        })
    });
    hits
}

const MAX_HITS: usize = 12;

fn run(roots: &[(PathBuf, String)], game: &str, limits: &ScanLimits, deadline: Instant) -> ScanResult {
    let mut w = Walker {
        game: normalize(game),
        limits,
        deadline,
        entries: 0,
        stopped: false,
        root_depth: 0,
        hits: Vec::new(),
    };
    for (root, label) in roots {
        if w.stopped {
            break;
        }
        // A labelled root (AppData, Documents) is one level below the user
        // folder: it counts toward the depth but is never a find itself.
        let depth = usize::from(!label.is_empty());
        w.root_depth = depth;
        w.visit(root, label, depth, false);
    }
    let mut hits = rank(w.hits, !w.game.is_empty());
    hits.truncate(MAX_HITS);
    ScanResult {
        hits,
        complete: !w.stopped,
        cancelled: limits.cancelled(),
    }
}

/// Scans any folder. Finds are relative to it.
pub fn scan_folder(dir: &Path, game: &str, limits: &ScanLimits) -> ScanResult {
    let deadline = Instant::now() + limits.time;
    run(&[(dir.to_path_buf(), String::new())], game, limits, deadline)
}

/// Scans the places saves live in a user folder (`AppData`, `Documents`,
/// `Saved Games`); on Windows also a Documents folder moved elsewhere, such
/// as into OneDrive. Finds are relative to `user_dir`.
pub fn scan_user_dir(user_dir: &Path, game: &str, limits: &ScanLimits) -> ScanResult {
    scan_user_dir_until(user_dir, game, limits, Instant::now() + limits.time)
}

fn scan_user_dir_until(user_dir: &Path, game: &str, limits: &ScanLimits, deadline: Instant) -> ScanResult {
    let mut roots: Vec<(PathBuf, String)> = USER_ROOTS
        .iter()
        .map(|r| (user_dir.join(r), format!("/{r}")))
        .filter(|(p, _)| p.is_dir())
        .collect();
    if cfg!(windows) && Some(user_dir.to_path_buf()) == platform_user_dir() {
        if let Some(docs) = dirs::document_dir().filter(|d| !d.starts_with(user_dir.join("Documents")) && d.is_dir()) {
            let label = docs.display().to_string();
            roots.push((docs, label));
        }
    }
    if roots.is_empty() {
        return run(&[(user_dir.to_path_buf(), String::new())], game, limits, deadline);
    }
    run(&roots, game, limits, deadline)
}

fn platform_user_dir() -> Option<PathBuf> {
    crate::platform::user_dir()
}

/// The name a store title has in the shared config, if a game there has
/// the same name once spaces, case and symbols are ignored.
pub fn config_name_for(config: &SharedConfig, title: &str) -> Option<String> {
    let n = normalize(&detect::clean_name(title));
    config.games.keys().find(|k| normalize(k) == n).cloned()
}

struct Target {
    name: String,
    title: String,
    in_config: bool,
    source: GameSource,
    user_dir: PathBuf,
}

/// Finds saves for every game that isn't linked on this OS.
///
/// On Linux these are the detected Steam and Heroic games with a prefix,
/// each scanned in its own prefix. On Windows the home folder is scanned
/// once: finds named like a game in the shared config that isn't linked
/// here yet go to that game, and the rest are listed as `unclaimed`.
pub fn scan_all(config: &SharedConfig, steam: &[SteamGame], heroic: &[HeroicGame], limits: &ScanLimits) -> AllScan {
    let deadline = Instant::now() + limits.time;
    let here = Os::current();
    let linked_here = |name: &str, check: &dyn Fn(&crate::config::SideEntry) -> bool| {
        config.games.iter().any(|(k, g)| {
            g.side(here).is_some_and(|s| s.linked && (check(s) || normalize(k) == normalize(&detect::clean_name(name))))
        })
    };

    let mut targets = Vec::new();
    for g in steam.iter().filter(|g| g.prefix_exists) {
        if linked_here(&g.name, &|s| s.steam_appid.as_deref() == Some(g.appid.as_str())) {
            continue;
        }
        targets.push(target_for(config, &g.name, GameSource::Steam { appid: g.appid.clone() }, &g.prefix));
    }
    for g in heroic.iter().filter(|g| g.prefix_exists) {
        if linked_here(&g.title, &|s| s.heroic_app.as_deref() == Some(g.app_name.as_str())) {
            continue;
        }
        targets.push(target_for(config, &g.title, GameSource::Heroic { app_name: g.app_name.clone() }, &g.prefix));
    }

    // One scan per game, a few at a time, sharing one deadline.
    let queue = Mutex::new(targets.into_iter().enumerate().collect::<Vec<_>>());
    let done = Mutex::new(Vec::new());
    let incomplete = AtomicBool::new(false);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| loop {
                let Some((i, t)) = queue.lock().unwrap().pop() else { break };
                let r = scan_user_dir_until(&t.user_dir, &t.name, limits, deadline);
                if !r.complete {
                    incomplete.store(true, Ordering::Relaxed);
                }
                done.lock().unwrap().push((i, t, r.hits));
            });
        }
    });
    let mut done = done.into_inner().unwrap();
    done.sort_by_key(|(i, _, _)| *i);
    let mut games: Vec<UnlinkedGame> = done
        .into_iter()
        .map(|(_, t, hits)| UnlinkedGame {
            name: t.name,
            title: t.title,
            in_config: t.in_config,
            source: t.source,
            user_dir: t.user_dir,
            hits,
        })
        .collect();
    // A game installed twice (Steam and Heroic) would link to one shared
    // folder: keep the copy whose best find scores highest.
    games.sort_by_key(|g| (normalize(&g.name), -g.hits.first().map_or(i32::MIN + 1, |h| h.score)));
    games.dedup_by(|later, kept| normalize(&later.name) == normalize(&kept.name));

    let mut unclaimed = Vec::new();
    let mut complete = !incomplete.load(Ordering::Relaxed);
    if here == Os::Windows {
        if let Some(home) = platform_user_dir() {
            let r = scan_user_dir_until(&home, "", limits, deadline);
            complete &= r.complete;
            let mut rest = r.hits;
            for (name, entry) in &config.games {
                if entry.is_linked(here) {
                    continue;
                }
                let n = normalize(name);
                let (mine, others): (Vec<_>, Vec<_>) = rest
                    .into_iter()
                    .partition(|h| h.relative.split(['/', '\\']).any(|c| name_matches(&normalize(c), &n)));
                rest = others;
                games.push(UnlinkedGame {
                    name: name.clone(),
                    title: name.clone(),
                    in_config: true,
                    source: GameSource::Folder,
                    user_dir: home.clone(),
                    hits: mine,
                });
            }
            unclaimed = rest;
        }
    }
    games.sort_by_key(|g| (g.hits.is_empty(), g.name.to_lowercase()));
    AllScan {
        games,
        unclaimed,
        complete,
        cancelled: limits.cancelled(),
    }
}

fn target_for(config: &SharedConfig, title: &str, source: GameSource, prefix: &Path) -> Target {
    let user = detect::prefix_users(prefix).into_iter().next().unwrap_or_else(|| "steamuser".into());
    let existing = config_name_for(config, title);
    Target {
        in_config: existing.is_some(),
        name: existing.unwrap_or_else(|| detect::clean_name(title)),
        title: title.to_string(),
        source,
        user_dir: detect::prefix_user_dir(prefix, &user),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{GameEntry, SideEntry};

    fn touch(p: &Path, bytes: usize) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, vec![0u8; bytes]).unwrap();
    }

    #[test]
    fn classifies_files() {
        assert!(classify("GameData.sav") == FileKind::Strong);
        assert!(classify("save1.dat") == FileKind::Strong);
        assert!(classify("slot0") == FileKind::Strong);
        assert!(classify("profile.json") == FileKind::Weak);
        assert!(classify("settings.ini") == FileKind::Other);
        assert!(classify("desktop.ini") == FileKind::Other);
    }

    #[test]
    fn finds_a_game_deep_under_a_studio_folder() {
        let d = tempfile::tempdir().unwrap();
        let u = d.path();
        touch(&u.join("AppData/LocalLow/Mega Crit/Slay Spire/saves/IRONCLAD.autosave"), 100);
        touch(&u.join("AppData/LocalLow/Mega Crit/Slay Spire/prefs.json"), 10);
        touch(&u.join("AppData/Roaming/OtherGame/save.dat"), 10);
        touch(&u.join("AppData/Local/Temp/save.sav"), 10);
        touch(&u.join("AppData/Roaming/Microsoft/Windows/thing.sav"), 10);

        let r = scan_user_dir(u, "Slay the Spire", &ScanLimits::default());
        assert!(r.complete);
        // "slaythespire" vs folder "slayspire" don't match by name, but the
        // save files do; the game folder is listed, not its saves subfolder.
        assert!(r.hits.iter().any(|h| h.relative.starts_with("AppData/LocalLow/Mega Crit/Slay Spire")));
        assert!(r.hits.iter().all(|h| !h.relative.contains("Temp") && !h.relative.contains("Microsoft")));

        let r = scan_user_dir(u, "Slay Spire", &ScanLimits::default());
        assert_eq!(r.hits[0].relative, "AppData/LocalLow/Mega Crit/Slay Spire");
        assert!(r.hits[0].name_match);
        assert!(r.hits[0].reasons.iter().any(|x| x == "named like the game"));
        // The saves folder inside it scores lower, so it is folded into it.
        assert!(!r.hits.iter().any(|h| h.relative.ends_with("/saves")));
        assert_eq!(r.hits[0].stats.files, 2);
    }

    #[test]
    fn prefers_small_folders_and_skips_empty_ones() {
        let d = tempfile::tempdir().unwrap();
        let u = d.path();
        touch(&u.join("Documents/My Games/Hades/Profile1.sav"), 10);
        fs::create_dir_all(u.join("AppData/Roaming/Hades")).unwrap();
        let r = scan_user_dir(u, "Hades", &ScanLimits::default());
        assert_eq!(r.hits.len(), 1);
        assert_eq!(r.hits[0].relative, "Documents/My Games/Hades");
    }

    #[test]
    fn without_a_name_lists_outermost_save_folders() {
        let d = tempfile::tempdir().unwrap();
        let u = d.path();
        touch(&u.join("AppData/LocalLow/Studio/Cool Game/Saves/slot1.dat"), 10);
        touch(&u.join("AppData/Roaming/Notes App/config.json"), 10);
        let r = scan_user_dir(u, "", &ScanLimits::default());
        let rel: Vec<_> = r.hits.iter().map(|h| h.relative.as_str()).collect();
        assert_eq!(rel, ["AppData/LocalLow/Studio/Cool Game"]);
        assert_eq!(r.hits[0].suggested_name(), "Cool Game");
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_links() {
        let d = tempfile::tempdir().unwrap();
        let u = d.path().join("user");
        touch(&d.path().join("elsewhere/Game/save.sav"), 10);
        fs::create_dir_all(u.join("AppData/Roaming")).unwrap();
        std::os::unix::fs::symlink(d.path().join("elsewhere"), u.join("AppData/Roaming/link")).unwrap();
        // A loop back up the tree.
        std::os::unix::fs::symlink(&u, u.join("AppData/Roaming/loop")).unwrap();
        let r = scan_user_dir(&u, "Game", &ScanLimits::default());
        assert!(r.hits.is_empty());
        assert!(r.complete);
    }

    #[test]
    fn stops_at_the_limits() {
        let d = tempfile::tempdir().unwrap();
        let u = d.path();
        touch(&u.join("a/b/c/d/Game/save.sav"), 10);
        let shallow = ScanLimits {
            max_depth: 2,
            ..Default::default()
        };
        assert!(scan_folder(u, "Game", &shallow).hits.is_empty());
        assert_eq!(scan_folder(u, "Game", &ScanLimits::default()).hits[0].relative, "a/b/c/d/Game");

        let tiny = ScanLimits {
            max_entries: 2,
            ..Default::default()
        };
        assert!(!scan_folder(u, "Game", &tiny).complete);

        let cancel = Arc::new(AtomicBool::new(true));
        let cancelled = ScanLimits {
            cancel: Some(cancel),
            ..Default::default()
        };
        let r = scan_folder(u, "Game", &cancelled);
        assert!(r.cancelled);
    }

    #[test]
    fn scans_every_unlinked_prefix() {
        let d = tempfile::tempdir().unwrap();
        let mk = |appid: &str, save: &str| {
            let prefix = d.path().join(appid);
            touch(&prefix.join("pfx/drive_c/users/steamuser").join(save), 10);
            SteamGame {
                appid: appid.into(),
                name: String::new(),
                library: d.path().to_path_buf(),
                prefix,
                prefix_exists: true,
            }
        };
        let mut balatro = mk("2379780", "AppData/Roaming/Balatro/1/save.jkr");
        balatro.name = "Balatro".into();
        let mut hades = mk("1145360", "Documents/Saved Games/Hades/Profile1.sav");
        hades.name = "Hades™".into();
        // The same game from another store, with no saves: folded into the other.
        let hades_heroic_prefix = d.path().join("heroic-hades");
        fs::create_dir_all(hades_heroic_prefix.join("drive_c/users/me/AppData")).unwrap();
        let hades_heroic = HeroicGame {
            app_name: "Min".into(),
            title: "Hades".into(),
            prefix: hades_heroic_prefix,
            prefix_exists: true,
        };
        let mut linked = mk("1", "AppData/Roaming/Linked/save.sav");
        linked.name = "Linked".into();

        let mut config = SharedConfig::default();
        // Balatro is set up on Windows only: it keeps that name.
        config.games.insert(
            "Balatro".into(),
            GameEntry {
                windows: Some(SideEntry {
                    linked: true,
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        let here = SideEntry {
            linked: true,
            steam_appid: Some("1".into()),
            ..Default::default()
        };
        let mut e = GameEntry::default();
        *e.side_mut(Os::current()) = Some(here);
        config.games.insert("Linked".into(), e);

        let r = scan_all(&config, &[balatro, hades, linked], &[hades_heroic], &ScanLimits::default());
        assert!(r.complete);
        let names: Vec<_> = r.games.iter().map(|g| g.name.as_str()).collect();
        if cfg!(windows) {
            assert!(names.contains(&"Hades"));
        } else {
            assert_eq!(names, ["Balatro", "Hades"]);
            assert!(r.games[0].in_config);
            assert_eq!(r.games[0].hits[0].relative, "AppData/Roaming/Balatro");
            assert_eq!(r.games[1].hits[0].relative, "Documents/Saved Games/Hades");
            assert!(matches!(r.games[1].source, GameSource::Steam { .. }));
            assert!(r.unclaimed.is_empty());
        }
    }
}
