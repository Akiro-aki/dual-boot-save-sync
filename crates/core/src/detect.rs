//! Finding games and their save folders: Steam (Proton) and Heroic prefixes
//! on Linux, and likely save folders inside a Windows-style user folder.
//!
//! Everything here reads files only. On Windows the Steam and Heroic lookups
//! simply find nothing.

use crate::vdf;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamGame {
    pub appid: String,
    pub name: String,
    pub library: PathBuf,
    /// `.../steamapps/compatdata/<appid>`; may not exist yet.
    pub prefix: PathBuf,
    pub prefix_exists: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeroicGame {
    pub app_name: String,
    pub title: String,
    pub prefix: PathBuf,
    pub prefix_exists: bool,
}

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_default()
}

/// Steam install folders that exist (native, the old `~/.steam` links, and Flatpak).
pub fn steam_roots() -> Vec<PathBuf> {
    let h = home();
    let candidates = [
        h.join(".local/share/Steam"),
        h.join(".steam/steam"),
        h.join(".steam/root"),
        h.join(".steam/debian-installation"),
        h.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"),
        h.join(".var/app/com.valvesoftware.Steam/data/Steam"),
    ];
    dedup_existing(candidates.into_iter().filter(|p| p.join("steamapps").is_dir()))
}

fn dedup_existing(paths: impl Iterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for p in paths {
        let canon = fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
        if !seen.contains(&canon) {
            seen.push(canon);
            out.push(p);
        }
    }
    out
}

/// Every Steam library folder, from each root's `libraryfolders.vdf`.
pub fn steam_libraries() -> Vec<PathBuf> {
    steam_libraries_from(&steam_roots())
}

pub fn steam_libraries_from(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut libs: Vec<PathBuf> = roots.to_vec();
    for root in roots {
        let file = root.join("steamapps/libraryfolders.vdf");
        let Ok(text) = fs::read_to_string(&file) else { continue };
        let Ok(v) = vdf::parse(&text) else { continue };
        if let Some(lf) = v.get("libraryfolders") {
            for (_, entry) in lf.entries() {
                if let Some(p) = entry.str("path") {
                    libs.push(PathBuf::from(p));
                }
            }
        }
    }
    dedup_existing(libs.into_iter().filter(|p| p.join("steamapps").is_dir()))
}

/// Installed Steam games, sorted by name. Proton and runtime tools are left out.
pub fn steam_games() -> Vec<SteamGame> {
    steam_games_in(&steam_libraries())
}

pub fn steam_games_in(libraries: &[PathBuf]) -> Vec<SteamGame> {
    let mut games: BTreeMap<String, SteamGame> = BTreeMap::new();
    for lib in libraries {
        let Ok(rd) = fs::read_dir(lib.join("steamapps")) else { continue };
        for e in rd.flatten() {
            let fname = e.file_name().to_string_lossy().to_string();
            if !(fname.starts_with("appmanifest_") && fname.ends_with(".acf")) {
                continue;
            }
            let Ok(text) = fs::read_to_string(e.path()) else { continue };
            let Ok(v) = vdf::parse(&text) else { continue };
            let Some(state) = v.get("AppState") else { continue };
            let (Some(appid), Some(name)) = (state.str("appid"), state.str("name")) else { continue };
            if is_steam_tool(name) {
                continue;
            }
            let prefix = find_compatdata(libraries, appid)
                .unwrap_or_else(|| lib.join("steamapps/compatdata").join(appid));
            games.insert(
                appid.to_string(),
                SteamGame {
                    appid: appid.to_string(),
                    name: name.to_string(),
                    library: lib.clone(),
                    prefix_exists: prefix.join("pfx").is_dir(),
                    prefix,
                },
            );
        }
    }
    let mut v: Vec<_> = games.into_values().collect();
    v.sort_by_key(|g| g.name.to_lowercase());
    v
}

fn is_steam_tool(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with("proton")
        || n.starts_with("steam linux runtime")
        || n.starts_with("steamworks common")
        || n.contains("redistributable")
}

fn find_compatdata(libraries: &[PathBuf], appid: &str) -> Option<PathBuf> {
    libraries
        .iter()
        .map(|l| l.join("steamapps/compatdata").join(appid))
        .find(|p| p.is_dir())
}

/// The Proton prefix for a Steam AppID, searching every library.
pub fn find_steam_prefix(appid: &str) -> Option<PathBuf> {
    find_compatdata(&steam_libraries(), appid.trim())
}

/// Heroic config folders that exist (native and Flatpak).
pub fn heroic_config_dirs() -> Vec<PathBuf> {
    let h = home();
    let mut v = Vec::new();
    if let Some(c) = dirs::config_dir() {
        v.push(c.join("heroic"));
    }
    v.push(h.join(".var/app/com.heroicgameslauncher.hgl/config/heroic"));
    dedup_existing(v.into_iter().filter(|p| p.join("GamesConfig").is_dir()))
}

/// Heroic games with a Wine/Proton prefix, sorted by title.
pub fn heroic_games() -> Vec<HeroicGame> {
    let mut out = Vec::new();
    for dir in heroic_config_dirs() {
        out.extend(heroic_games_in(&dir));
    }
    out.sort_by_key(|g| g.title.to_lowercase());
    out.dedup_by(|a, b| a.app_name == b.app_name);
    out
}

pub fn heroic_games_in(heroic_dir: &Path) -> Vec<HeroicGame> {
    let titles = heroic_titles(heroic_dir);
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(heroic_dir.join("GamesConfig")) else { return out };
    for e in rd.flatten() {
        let path = e.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let Some(app_name) = path.file_stem().map(|s| s.to_string_lossy().to_string()) else { continue };
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let Ok(json) = serde_json::from_str::<Value>(&text) else { continue };
        let Some(prefix) = json
            .get(&app_name)
            .and_then(|g| g.get("winePrefix"))
            .and_then(|p| p.as_str())
            .filter(|p| !p.is_empty())
        else {
            continue;
        };
        let prefix = expand_tilde(prefix);
        out.push(HeroicGame {
            title: titles.get(&app_name).cloned().unwrap_or_else(|| app_name.clone()),
            prefix_exists: prefix_drive_c(&prefix).is_some(),
            prefix,
            app_name,
        });
    }
    out
}

/// App name → title from Heroic's library caches (Epic, GOG, Amazon, sideloaded).
fn heroic_titles(dir: &Path) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let read = |p: PathBuf| -> Option<Value> { serde_json::from_str(&fs::read_to_string(p).ok()?).ok() };

    // Epic via Legendary: { "<app>": { "title": ... } }
    if let Some(Value::Object(obj)) = read(dir.join("legendaryConfig/legendary/installed.json")) {
        for (k, v) in obj {
            if let Some(t) = v.get("title").and_then(|t| t.as_str()) {
                map.insert(k, t.to_string());
            }
        }
    }
    // Library caches: { "games"|"library": [ { "app_name", "title" } ] }
    for file in [
        "store_cache/gog_library.json",
        "store_cache/legendary_library.json",
        "store_cache/nile_library.json",
        "sideload_apps/library.json",
    ] {
        if let Some(v) = read(dir.join(file)) {
            for key in ["games", "library"] {
                if let Some(arr) = v.get(key).and_then(|a| a.as_array()) {
                    for g in arr {
                        if let (Some(a), Some(t)) = (
                            g.get("app_name").and_then(|x| x.as_str()),
                            g.get("title").and_then(|x| x.as_str()),
                        ) {
                            map.entry(a.to_string()).or_insert_with(|| t.to_string());
                        }
                    }
                }
            }
        }
    }
    map
}

fn expand_tilde(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(rest) => home().join(rest),
        None => PathBuf::from(p),
    }
}

/// The `drive_c` folder of a Wine or Proton prefix (`<prefix>/pfx/drive_c`
/// for Proton, `<prefix>/drive_c` for plain Wine).
pub fn prefix_drive_c(prefix: &Path) -> Option<PathBuf> {
    [prefix.join("pfx/drive_c"), prefix.join("drive_c")]
        .into_iter()
        .find(|p| p.is_dir())
}

/// Wine user names inside a prefix; `steamuser` first, `Public` left out.
pub fn prefix_users(prefix: &Path) -> Vec<String> {
    let Some(drive_c) = prefix_drive_c(prefix) else { return Vec::new() };
    let mut users: Vec<String> = fs::read_dir(drive_c.join("users"))
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_dir())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| !n.eq_ignore_ascii_case("public"))
                .collect()
        })
        .unwrap_or_default();
    users.sort_by_key(|u| (u != "steamuser", u.to_lowercase()));
    users
}

/// The user folder inside a prefix (what `%USERPROFILE%` is to the game).
/// Falls back to the usual layout if the prefix isn't there yet.
pub fn prefix_user_dir(prefix: &Path, user: &str) -> PathBuf {
    let drive_c = prefix_drive_c(prefix).unwrap_or_else(|| prefix.join("pfx/drive_c"));
    drive_c.join("users").join(user)
}

/// A folder that might hold a game's saves, relative to a user folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveCandidate {
    /// For example `AppData/Roaming/Balatro`.
    pub relative: String,
    pub path: PathBuf,
    /// The name looks like the game's name.
    pub matches_name: bool,
}

const SAVE_PARENTS: [&str; 6] = [
    "AppData/Roaming",
    "AppData/Local",
    "AppData/LocalLow",
    "Documents/My Games",
    "Documents",
    "Saved Games",
];

const NOISE: [&str; 22] = [
    "microsoft", "temp", "packages", "wine", "openwith", "crashdumps", "connecteddevicesplatform",
    "d3dscache", "nvidia", "nvidia corporation", "amd", "intel", "comms", "virtualstore", "my games",
    "my music", "my pictures", "my videos", "desktop.ini", "programs", "history", "unity",
];

/// Turns a store title like "Hades™" into a folder-safe game name.
pub fn clean_name(title: &str) -> String {
    let s: String = title
        .chars()
        .filter(|c| !"™®©".contains(*c))
        .map(|c| if r#"<>:"/\|?*"#.contains(c) { ' ' } else { c })
        .collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn normalize(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

/// Lists folders under the usual save locations of `user_dir`, best matches first.
pub fn save_candidates(user_dir: &Path, game: &str) -> Vec<SaveCandidate> {
    let want = normalize(game);
    let mut out = Vec::new();
    for parent in SAVE_PARENTS {
        let Ok(rd) = fs::read_dir(user_dir.join(parent)) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if NOISE.contains(&name.to_lowercase().as_str()) || !e.path().is_dir() {
                continue;
            }
            let n = normalize(&name);
            let matches_name = !want.is_empty() && !n.is_empty() && (n.contains(&want) || want.contains(&n));
            out.push(SaveCandidate {
                relative: format!("{parent}/{name}"),
                path: e.path(),
                matches_name,
            });
        }
    }
    out.sort_by_key(|c| (!c.matches_name, c.relative.to_lowercase()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A path as Steam's VDF and Heroic's JSON write it: backslashes
    /// escaped, which matters for Windows temp paths.
    fn quoted(p: &Path) -> String {
        p.display().to_string().replace('\\', "\\\\")
    }

    #[test]
    fn finds_steam_games_across_libraries() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("Steam");
        let lib2 = d.path().join("Library2");
        fs::create_dir_all(root.join("steamapps/compatdata/2379780/pfx")).unwrap();
        fs::create_dir_all(lib2.join("steamapps")).unwrap();
        fs::write(
            root.join("steamapps/libraryfolders.vdf"),
            format!(
                "\"libraryfolders\" {{ \"0\" {{ \"path\" \"{}\" }} \"1\" {{ \"path\" \"{}\" }} }}",
                quoted(&root),
                quoted(&lib2)
            ),
        )
        .unwrap();
        fs::write(
            lib2.join("steamapps/appmanifest_2379780.acf"),
            "\"AppState\" { \"appid\" \"2379780\" \"name\" \"Balatro\" }",
        )
        .unwrap();
        fs::write(
            root.join("steamapps/appmanifest_1493710.acf"),
            "\"AppState\" { \"appid\" \"1493710\" \"name\" \"Proton Experimental\" }",
        )
        .unwrap();

        let libs = steam_libraries_from(&[root.clone()]);
        assert_eq!(libs.len(), 2);
        let games = steam_games_in(&libs);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].name, "Balatro");
        // compatdata lives in the first library, not the game's library.
        assert_eq!(games[0].prefix, root.join("steamapps/compatdata/2379780"));
        assert!(games[0].prefix_exists);
    }

    #[test]
    fn finds_heroic_games_and_titles() {
        let d = tempfile::tempdir().unwrap();
        let h = d.path();
        let prefix = h.join("Prefixes/Hades");
        fs::create_dir_all(prefix.join("pfx/drive_c/users/steamuser/AppData/Roaming/Hades")).unwrap();
        fs::create_dir_all(prefix.join("pfx/drive_c/users/Public")).unwrap();
        fs::create_dir_all(h.join("GamesConfig")).unwrap();
        fs::create_dir_all(h.join("store_cache")).unwrap();
        fs::write(
            h.join("GamesConfig/Min.json"),
            format!("{{\"Min\": {{\"winePrefix\": \"{}\"}}}}", quoted(&prefix)),
        )
        .unwrap();
        fs::write(h.join("store_cache/gog_library.json"), r#"{"games":[{"app_name":"Min","title":"Hades"}]}"#).unwrap();

        let games = heroic_games_in(h);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].title, "Hades");
        assert!(games[0].prefix_exists);
        assert_eq!(prefix_users(&prefix), ["steamuser"]);

        let cands = save_candidates(&prefix_user_dir(&prefix, "steamuser"), "Hades");
        assert_eq!(cands[0].relative, "AppData/Roaming/Hades");
        assert!(cands[0].matches_name);
    }
}
