//! The two config files:
//!
//! * `sync_config.json` in the shared folder, read by both OSes. Its layout
//!   matches what the original Python scripts wrote, so existing setups keep
//!   working; unknown fields are kept as they are.
//! * `settings.json` on each OS, with the path of the shared folder and the
//!   GitHub sync settings. It sits where the Python scripts kept it.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const CONFIG_FILENAME: &str = "sync_config.json";
pub const CONFIG_VERSION: u32 = 2;
/// Folder inside the shared root where backups go before anything is deleted.
pub const BACKUP_DIR: &str = ".backups";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Os {
    Windows,
    Linux,
}

impl Os {
    pub fn current() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else {
            Os::Linux
        }
    }

    pub fn other(self) -> Os {
        match self {
            Os::Windows => Os::Linux,
            Os::Linux => Os::Windows,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Os::Windows => "Windows",
            Os::Linux => "Linux",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Launcher {
    /// A native Windows game (the save folder is on the real C: drive).
    Native,
    Steam,
    Heroic,
    Custom,
}

impl Launcher {
    pub fn label(self) -> &'static str {
        match self {
            Launcher::Native => "Native",
            Launcher::Steam => "Steam",
            Launcher::Heroic => "Heroic",
            Launcher::Custom => "Custom path",
        }
    }
}

/// How one OS sees a game.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SideEntry {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub linked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher: Option<Launcher>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_appid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heroic_app: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GameEntry {
    #[serde(default)]
    pub shared_folder: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<SideEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linux: Option<SideEntry>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl GameEntry {
    pub fn side(&self, os: Os) -> Option<&SideEntry> {
        match os {
            Os::Windows => self.windows.as_ref(),
            Os::Linux => self.linux.as_ref(),
        }
    }

    pub fn side_mut(&mut self, os: Os) -> &mut Option<SideEntry> {
        match os {
            Os::Windows => &mut self.windows,
            Os::Linux => &mut self.linux,
        }
    }

    pub fn is_linked(&self, os: Os) -> bool {
        self.side(os).map(|s| s.linked).unwrap_or(false)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SharedConfig {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub games: BTreeMap<String, GameEntry>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
    /// Games whose names can't be used as a folder name (for example
    /// `../x`, which would point outside the shared folder). The file sits
    /// on a drive other programs can write, so they're kept out of `games`
    /// and only written back unchanged.
    #[serde(skip)]
    pub ignored: BTreeMap<String, GameEntry>,
}

impl SharedConfig {
    pub fn path(shared_root: &Path) -> PathBuf {
        shared_root.join(CONFIG_FILENAME)
    }

    /// Loads the shared config, or returns an empty one if the file is missing.
    pub fn load(shared_root: &Path) -> Result<Self> {
        let path = Self::path(shared_root);
        if !path.exists() {
            return Ok(Self {
                version: CONFIG_VERSION,
                ..Default::default()
            });
        }
        let text = fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        let mut cfg: SharedConfig = serde_json::from_str(&text)
            .with_context(|| format!("{} is not valid JSON", path.display()))?;
        if cfg.version == 0 {
            cfg.version = 1; // written by the Python scripts
        }
        let bad: Vec<String> = cfg
            .games
            .keys()
            .filter(|k| crate::link::validate_game_name(k).is_err())
            .cloned()
            .collect();
        for k in bad {
            if let Some(v) = cfg.games.remove(&k) {
                cfg.ignored.insert(k, v);
            }
        }
        Ok(cfg)
    }

    pub fn save(&self, shared_root: &Path) -> Result<()> {
        let mut out = self.clone();
        out.version = CONFIG_VERSION;
        for (k, v) in &self.ignored {
            out.games.entry(k.clone()).or_insert_with(|| v.clone());
        }
        let json = serde_json::to_string_pretty(&out)?;
        write_atomic(&Self::path(shared_root), json.as_bytes())
    }

    /// Loads the config, lets `f` change it, and saves it again. Re-reading
    /// first means a change made on the other OS is never thrown away.
    pub fn update<R>(shared_root: &Path, f: impl FnOnce(&mut SharedConfig) -> R) -> Result<R> {
        let mut cfg = Self::load(shared_root)?;
        let r = f(&mut cfg);
        cfg.save(shared_root)?;
        Ok(r)
    }
}

/// Writes to a temporary file next to `path`, then renames it into place, so
/// a crash or a full disk never leaves a half-written file behind.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".savesync-")
        .suffix(".tmp")
        .tempfile_in(dir)
        .with_context(|| format!("creating a temporary file in {}", dir.display()))?;
    tmp.write_all(data)?;
    tmp.as_file().sync_all().ok();
    tmp.persist(path)
        .map_err(|e| e.error)
        .with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GithubSettings {
    /// `owner/name` of the private repository.
    pub repo: String,
    #[serde(default = "default_branch")]
    pub branch: String,
    #[serde(default)]
    pub sync_on_start: bool,
    /// Minutes between automatic syncs while the app is open; 0 turns it off.
    #[serde(default)]
    pub interval_minutes: u32,
}

fn default_branch() -> String {
    "main".to_string()
}

impl GithubSettings {
    pub fn new(repo: impl Into<String>) -> Self {
        Self {
            repo: repo.into(),
            branch: default_branch(),
            sync_on_start: false,
            interval_minutes: 0,
        }
    }

    pub fn remote_url(&self) -> String {
        format!("https://github.com/{}.git", self.repo)
    }
}

/// Per-OS settings, kept outside the shared folder.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LocalSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_root: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github: Option<GithubSettings>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl LocalSettings {
    /// Same place the Python scripts used:
    /// `%APPDATA%\SaveSyncTool` on Windows and `~/.config/save-sync` on Linux.
    pub fn dir() -> PathBuf {
        if let Some(dir) = std::env::var_os("SAVESYNC_CONFIG_DIR") {
            return PathBuf::from(dir);
        }
        let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        if cfg!(windows) {
            base.join("SaveSyncTool")
        } else {
            base.join("save-sync")
        }
    }

    pub fn path() -> PathBuf {
        Self::dir().join("settings.json")
    }

    /// Makes the GitHub branch match the repository already in the shared
    /// folder, so a repo made on `master` isn't synced as `main`. Returns
    /// true if the setting changed (the caller saves it).
    pub fn adopt_repo_branch(&mut self) -> bool {
        let Some(root) = self.existing_shared_root() else { return false };
        let (Some(gh), Some(branch)) = (self.github.as_mut(), crate::gitsync::current_branch(&root)) else {
            return false;
        };
        if gh.branch == branch {
            return false;
        }
        gh.branch = branch;
        true
    }

    pub fn load() -> Result<Self> {
        Self::load_from(&Self::path())
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = fs::read_to_string(path)?;
        serde_json::from_str(&text).with_context(|| format!("{} is not valid JSON", path.display()))
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&Self::path())
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        write_atomic(path, serde_json::to_string_pretty(self)?.as_bytes())
    }

    /// The shared folder, if one is set and it exists right now.
    pub fn existing_shared_root(&self) -> Option<PathBuf> {
        self.shared_root.clone().filter(|p| p.is_dir())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn unusable_game_names_are_kept_out_but_preserved() {
        let d = tempfile::tempdir().unwrap();
        let path = SharedConfig::path(d.path());
        fs::write(
            &path,
            r#"{"version":2,"games":{"Balatro":{"shared_folder":"Balatro"},"../../home":{"shared_folder":"x"},"/etc":{}}}"#,
        )
        .unwrap();
        let cfg = SharedConfig::load(d.path()).unwrap();
        assert_eq!(cfg.games.keys().collect::<Vec<_>>(), ["Balatro"]);
        assert_eq!(cfg.ignored.len(), 2);
        // Saving (as every change does) keeps them in the file untouched.
        SharedConfig::update(d.path(), |c| {
            c.games.remove("Balatro");
        })
        .unwrap();
        let raw: serde_json::Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let games = raw["games"].as_object().unwrap();
        assert!(games.contains_key("../../home") && games.contains_key("/etc") && !games.contains_key("Balatro"));
    }

    use super::*;

    const PYTHON_CONFIG: &str = r#"{
  "games": {
    "Balatro": {
      "shared_folder": "Balatro",
      "windows": {
        "path": "C:\\Users\\me\\AppData\\Roaming\\Balatro",
        "linked": true
      },
      "linux": {
        "path": "/home/me/.local/share/Steam/steamapps/compatdata/2379780/pfx/drive_c/users/steamuser/AppData/Roaming/Balatro",
        "linked": false
      }
    }
  }
}"#;

    #[test]
    fn reads_config_written_by_python_scripts() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(CONFIG_FILENAME), PYTHON_CONFIG).unwrap();
        let cfg = SharedConfig::load(dir.path()).unwrap();
        assert_eq!(cfg.version, 1);
        let g = &cfg.games["Balatro"];
        assert!(g.is_linked(Os::Windows));
        assert!(!g.is_linked(Os::Linux));
        assert_eq!(g.shared_folder, "Balatro");
    }

    #[test]
    fn round_trip_keeps_python_layout_and_unknown_fields() {
        let dir = tempfile::tempdir().unwrap();
        let with_extra = PYTHON_CONFIG.replacen("\"linked\": true", "\"linked\": true, \"note\": \"hi\"", 1);
        fs::write(dir.path().join(CONFIG_FILENAME), with_extra).unwrap();
        let cfg = SharedConfig::load(dir.path()).unwrap();
        cfg.save(dir.path()).unwrap();

        let v: Value = serde_json::from_str(&fs::read_to_string(dir.path().join(CONFIG_FILENAME)).unwrap()).unwrap();
        assert_eq!(v["version"], 2);
        let win = &v["games"]["Balatro"]["windows"];
        assert_eq!(win["linked"], true);
        assert_eq!(win["note"], "hi");
        assert!(win["path"].as_str().unwrap().ends_with("Balatro"));
        // No new keys that the Python scripts would trip over.
        assert!(win.get("launcher").is_none());
    }

    #[test]
    fn missing_config_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = SharedConfig::load(dir.path()).unwrap();
        assert!(cfg.games.is_empty());
    }

    #[test]
    fn local_settings_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        // Python wrote just this.
        fs::write(&p, r#"{"shared_root": "/mnt/shared/GameSaves"}"#).unwrap();
        let mut s = LocalSettings::load_from(&p).unwrap();
        assert_eq!(s.shared_root.as_deref(), Some(Path::new("/mnt/shared/GameSaves")));
        s.github = Some(GithubSettings::new("me/saves"));
        s.save_to(&p).unwrap();
        let again = LocalSettings::load_from(&p).unwrap();
        assert_eq!(again.github.unwrap().branch, "main");
    }
}
