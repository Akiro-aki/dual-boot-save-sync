//! Linking a game's local save folder to the shared folder.
//!
//! `plan_link` only looks at the disk and returns a list of steps;
//! `apply_link` carries them out. The UI shows the plan first so nothing
//! happens by surprise, and every step that would delete data is preceded by
//! a backup.

use crate::config::{GameEntry, Os, SharedConfig, SideEntry, BACKUP_DIR, CONFIG_FILENAME};
use crate::fsutil::{self, DirStats};
use crate::platform::{self, LinkKind};
use anyhow::{anyhow, bail, Context, Result};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalState {
    /// Nothing at the local path yet.
    Missing,
    EmptyDir,
    HasData(DirStats),
    /// Already a link to the right shared folder.
    LinkedToShared,
    /// A link that points somewhere else (or is broken).
    LinkedElsewhere(Option<PathBuf>),
    /// A file, not a folder.
    NotADirectory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictChoice {
    /// Keep the shared copy; the local copy is backed up, then removed.
    KeepShared,
    /// Keep the local copy; the shared copy is backed up, then replaced.
    KeepLocal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    CreateSharedDir(PathBuf),
    Backup { from: PathBuf, label: &'static str },
    MoveContents { from: PathBuf, to: PathBuf },
    ClearDir(PathBuf),
    RemoveDir(PathBuf),
    RemoveEmptyDir(PathBuf),
    RemoveLink(PathBuf),
    CreateParent(PathBuf),
    CreateLink { link: PathBuf, target: PathBuf },
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Step::CreateSharedDir(p) => write!(f, "Create the shared folder {}", p.display()),
            Step::Backup { from, .. } => write!(f, "Back up {} to {}", from.display(), BACKUP_DIR),
            Step::MoveContents { from, to } => {
                write!(f, "Move the saves from {} to {} (copy, check, then delete)", from.display(), to.display())
            }
            Step::ClearDir(p) => write!(f, "Empty {}", p.display()),
            Step::RemoveDir(p) => write!(f, "Delete {}", p.display()),
            Step::RemoveEmptyDir(p) => write!(f, "Remove the empty folder {}", p.display()),
            Step::RemoveLink(p) => write!(f, "Remove the old link at {}", p.display()),
            Step::CreateParent(p) => write!(f, "Create the folder {}", p.display()),
            Step::CreateLink { link, target } => {
                write!(f, "Link {} to {}", link.display(), target.display())
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct LinkPlan {
    pub game: String,
    pub shared_root: PathBuf,
    pub local_path: PathBuf,
    pub shared_path: PathBuf,
    pub local_state: LocalState,
    /// `None` when the shared folder is missing or empty.
    pub shared_stats: Option<DirStats>,
    /// Both sides hold saves, so the user has to pick one.
    pub conflict: bool,
    pub choice: Option<ConflictChoice>,
    pub steps: Vec<Step>,
    pub warnings: Vec<String>,
}

impl LinkPlan {
    /// False while there is a conflict that has no choice yet.
    pub fn ready(&self) -> bool {
        (!self.conflict || self.choice.is_some()) && !self.steps.is_empty()
    }

    pub fn local_stats(&self) -> Option<DirStats> {
        match &self.local_state {
            LocalState::HasData(s) => Some(*s),
            _ => None,
        }
    }
}

/// Game names become folder names on both OSes, so keep them portable.
pub fn validate_game_name(name: &str) -> Result<()> {
    let n = name.trim();
    if n.is_empty() {
        bail!("the game name can't be empty");
    }
    if n != name {
        bail!("the game name can't start or end with spaces");
    }
    if n.starts_with('.') {
        bail!("the game name can't start with a dot");
    }
    if n.eq_ignore_ascii_case(CONFIG_FILENAME) {
        bail!("that name is reserved");
    }
    if let Some(c) = n.chars().find(|c| r#"<>:"/\|?*"#.contains(*c) || c.is_control()) {
        bail!("the game name can't contain '{c}' (it has to work as a folder name on Windows and Linux)");
    }
    let upper = n.to_ascii_uppercase();
    let stem = upper.split('.').next().unwrap_or("");
    let reserved = ["CON", "PRN", "AUX", "NUL"];
    if reserved.contains(&stem)
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit())
    {
        bail!("'{n}' is a reserved name on Windows");
    }
    Ok(())
}

fn local_state(local: &Path, shared: &Path) -> Result<LocalState> {
    if fsutil::is_link(local) {
        let target = fsutil::link_target(local);
        let ok = local.exists() && fsutil::same_path(local, shared);
        return Ok(if ok {
            LocalState::LinkedToShared
        } else {
            LocalState::LinkedElsewhere(target)
        });
    }
    if !local.exists() {
        return Ok(LocalState::Missing);
    }
    if !local.is_dir() {
        return Ok(LocalState::NotADirectory);
    }
    if fsutil::dir_has_entries(local) {
        Ok(LocalState::HasData(fsutil::dir_stats(local)?))
    } else {
        Ok(LocalState::EmptyDir)
    }
}

/// Works out what linking `local_path` to `<shared_root>/<game>` would do.
/// Nothing on disk changes.
pub fn plan_link(
    shared_root: &Path,
    game: &str,
    local_path: &Path,
    choice: Option<ConflictChoice>,
) -> Result<LinkPlan> {
    validate_game_name(game)?;
    // Links must hold absolute paths, or they would resolve relative to
    // the folder the link sits in.
    let shared_root = &std::path::absolute(shared_root)?;
    let local_path = &std::path::absolute(local_path)?;
    if !shared_root.is_dir() {
        bail!("the shared folder {} isn't there (is the drive mounted?)", shared_root.display());
    }
    if local_path.as_os_str().is_empty() {
        bail!("pick the game's save folder first");
    }
    let shared_path = shared_root.join(game);
    if local_path.starts_with(shared_root) || shared_path.starts_with(local_path) {
        bail!("the save folder can't be inside the shared folder (or the other way round)");
    }

    let local_state = local_state(local_path, &shared_path)?;
    let shared_has = shared_path.is_dir() && fsutil::dir_has_entries(&shared_path);
    let shared_stats = if shared_has {
        Some(fsutil::dir_stats(&shared_path)?)
    } else {
        None
    };

    let mut steps = Vec::new();
    let mut warnings = Vec::new();
    let mut conflict = false;
    let link = Step::CreateLink {
        link: local_path.to_path_buf(),
        target: shared_path.clone(),
    };

    if !shared_path.exists() {
        steps.push(Step::CreateSharedDir(shared_path.clone()));
    }

    match &local_state {
        LocalState::NotADirectory => {
            bail!("{} is a file, not a folder", local_path.display());
        }
        LocalState::LinkedToShared => {
            // Re-create it so a stale junction or relative link gets fixed.
            steps.push(Step::RemoveLink(local_path.to_path_buf()));
            steps.push(link);
        }
        LocalState::LinkedElsewhere(target) => {
            let shown = target
                .as_ref()
                .map(|t| t.display().to_string())
                .unwrap_or_else(|| "an unknown place".into());
            warnings.push(format!(
                "{} is already a link to {shown}; it will point to the shared folder instead",
                local_path.display()
            ));
            steps.push(Step::RemoveLink(local_path.to_path_buf()));
            steps.push(link);
        }
        LocalState::Missing => {
            if let Some(parent) = local_path.parent() {
                if !parent.exists() {
                    warnings.push(format!(
                        "{} doesn't exist yet. If this is a Proton or Wine prefix, start the game once first.",
                        parent.display()
                    ));
                    steps.push(Step::CreateParent(parent.to_path_buf()));
                }
            }
            steps.push(link);
        }
        LocalState::EmptyDir => {
            steps.push(Step::RemoveEmptyDir(local_path.to_path_buf()));
            steps.push(link);
        }
        LocalState::HasData(_) if !shared_has => {
            steps.push(Step::MoveContents {
                from: local_path.to_path_buf(),
                to: shared_path.clone(),
            });
            steps.push(link);
        }
        LocalState::HasData(_) if fsutil::dirs_identical(local_path, &shared_path) => {
            // Same saves on both sides: nothing to choose.
            steps.push(Step::RemoveDir(local_path.to_path_buf()));
            steps.push(link);
        }
        LocalState::HasData(_) => {
            conflict = true;
            match choice {
                None => steps.clear(),
                Some(ConflictChoice::KeepShared) => {
                    steps.push(Step::Backup {
                        from: local_path.to_path_buf(),
                        label: "local",
                    });
                    steps.push(Step::RemoveDir(local_path.to_path_buf()));
                    steps.push(link);
                }
                Some(ConflictChoice::KeepLocal) => {
                    steps.push(Step::Backup {
                        from: shared_path.clone(),
                        label: "shared",
                    });
                    steps.push(Step::ClearDir(shared_path.clone()));
                    steps.push(Step::MoveContents {
                        from: local_path.to_path_buf(),
                        to: shared_path.clone(),
                    });
                    steps.push(link);
                }
            }
        }
    }

    Ok(LinkPlan {
        game: game.to_string(),
        shared_root: shared_root.to_path_buf(),
        local_path: local_path.to_path_buf(),
        shared_path,
        local_state,
        shared_stats,
        conflict,
        choice: if conflict { choice } else { None },
        steps,
        warnings,
    })
}

#[derive(Debug, Clone, Default)]
pub struct ApplyReport {
    pub done: Vec<String>,
    pub backups: Vec<PathBuf>,
    pub link_kind: Option<LinkKind>,
}

/// Carries out a plan. Stops at the first step that fails; steps already done
/// are listed in the error, and any data that was going to be deleted has
/// already been backed up.
pub fn apply_link(plan: &LinkPlan) -> Result<ApplyReport> {
    if !plan.ready() {
        bail!("both copies have saves: choose which one to keep first");
    }
    // Re-check: the disk may have changed since the plan was made.
    let fresh = plan_link(&plan.shared_root, &plan.game, &plan.local_path, plan.choice)?;
    if fresh.steps != plan.steps {
        bail!("the folders changed since this preview was made; look at the new preview and try again");
    }

    let mut report = ApplyReport::default();
    for step in &plan.steps {
        run_step(plan, step, &mut report).map_err(|e| {
            let done = if report.done.is_empty() {
                "nothing".to_string()
            } else {
                report.done.join("; ")
            };
            anyhow!("{e:#}\n(step: {step})\nalready done: {done}")
        })?;
        report.done.push(step.to_string());
    }
    Ok(report)
}

fn run_step(plan: &LinkPlan, step: &Step, report: &mut ApplyReport) -> Result<()> {
    match step {
        Step::CreateSharedDir(p) | Step::CreateParent(p) => {
            fs::create_dir_all(p).with_context(|| format!("creating {}", p.display()))?;
        }
        Step::Backup { from, label } => {
            let to = fsutil::backup_dir(&plan.shared_root, &plan.game, from, label)?;
            report.backups.push(to);
        }
        Step::MoveContents { from, to } => fsutil::move_dir_contents(from, to)?,
        Step::ClearDir(p) => fsutil::clear_dir(p)?,
        Step::RemoveDir(p) => {
            fs::remove_dir_all(p).with_context(|| format!("deleting {}", p.display()))?
        }
        Step::RemoveEmptyDir(p) => {
            fs::remove_dir(p).with_context(|| format!("removing {}", p.display()))?
        }
        Step::RemoveLink(p) => {
            fsutil::remove_link(p).with_context(|| format!("removing the link {}", p.display()))?
        }
        Step::CreateLink { link, target } => {
            report.link_kind = Some(platform::create_dir_link(link, target)?);
        }
    }
    Ok(())
}

/// Records a finished link in `sync_config.json`.
pub fn record_link(shared_root: &Path, game: &str, os: Os, side: SideEntry) -> Result<()> {
    SharedConfig::update(shared_root, |cfg| {
        let entry = cfg.games.entry(game.to_string()).or_insert_with(GameEntry::default);
        entry.shared_folder = game.to_string();
        let mut side = side;
        side.linked = true;
        if let Some(old) = entry.side(os) {
            // Keep fields that other tools may have added.
            let mut merged = old.extra.clone();
            merged.extend(side.extra);
            side.extra = merged;
        }
        *entry.side_mut(os) = Some(side);
    })
}

#[derive(Debug, Clone)]
pub struct UnlinkReport {
    pub removed_link: bool,
    pub copied_back: bool,
    pub path: Option<PathBuf>,
}

/// Removes this OS's link for a game. The shared saves are never deleted.
/// With `copy_back`, a copy of the shared saves is left at the local path so
/// the game keeps its progress on this OS.
pub fn unlink_game(shared_root: &Path, game: &str, os: Os, copy_back: bool) -> Result<UnlinkReport> {
    let cfg = SharedConfig::load(shared_root)?;
    let entry = cfg
        .games
        .get(game)
        .ok_or_else(|| anyhow!("'{game}' isn't in {}", CONFIG_FILENAME))?;
    let path = entry
        .side(os)
        .map(|s| PathBuf::from(&s.path))
        .filter(|p| !p.as_os_str().is_empty());

    let mut report = UnlinkReport {
        removed_link: false,
        copied_back: false,
        path: path.clone(),
    };
    if let Some(p) = &path {
        if fsutil::is_link(p) {
            fsutil::remove_link(p).with_context(|| format!("removing the link {}", p.display()))?;
            report.removed_link = true;
            let shared = shared_root.join(game);
            if copy_back && shared.is_dir() {
                fsutil::copy_dir_verified(&shared, p)?;
                report.copied_back = true;
            }
        }
    }
    SharedConfig::update(shared_root, |cfg| {
        if let Some(Some(side)) = cfg.games.get_mut(game).map(|g| g.side_mut(os)) {
            side.linked = false;
        }
    })?;
    Ok(report)
}

/// Removes a game from the config entirely. Its shared folder stays on disk.
pub fn forget_game(shared_root: &Path, game: &str) -> Result<()> {
    SharedConfig::update(shared_root, |cfg| {
        cfg.games.remove(game);
    })
}

/// Whether this OS's link for a game is in place and points to the right folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkStatus {
    NotSetUp,
    Ok,
    /// The config says linked, but the path is missing or not a link.
    Missing,
    /// A link that points somewhere other than the shared folder.
    WrongTarget(Option<PathBuf>),
    /// Unlinked on purpose.
    Unlinked,
}

pub fn link_status(shared_root: &Path, game: &str, side: Option<&SideEntry>) -> LinkStatus {
    let Some(side) = side else {
        return LinkStatus::NotSetUp;
    };
    if !side.linked {
        return LinkStatus::Unlinked;
    }
    let p = Path::new(&side.path);
    if !fsutil::is_link(p) {
        return LinkStatus::Missing;
    }
    if p.exists() && fsutil::same_path(p, &shared_root.join(game)) {
        LinkStatus::Ok
    } else {
        LinkStatus::WrongTarget(fsutil::link_target(p))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let shared = d.path().join("GameSaves");
        fs::create_dir(&shared).unwrap();
        let local = d.path().join("prefix/AppData/Roaming/Balatro");
        (d, shared, local)
    }

    #[test]
    fn names_are_checked() {
        assert!(validate_game_name("Balatro").is_ok());
        assert!(validate_game_name("Hades II").is_ok());
        assert!(validate_game_name("a/b").is_err());
        assert!(validate_game_name("CON").is_err());
        assert!(validate_game_name(".hidden").is_err());
        assert!(validate_game_name("").is_err());
    }

    #[test]
    fn moves_local_saves_when_shared_is_empty() {
        let (_d, shared, local) = setup();
        fs::create_dir_all(&local).unwrap();
        fs::write(local.join("save.dat"), b"progress").unwrap();

        let plan = plan_link(&shared, "Balatro", &local, None).unwrap();
        assert!(!plan.conflict);
        assert!(plan.ready());
        apply_link(&plan).unwrap();

        assert!(fsutil::is_link(&local));
        assert_eq!(fs::read(local.join("save.dat")).unwrap(), b"progress");
        assert_eq!(fs::read(shared.join("Balatro/save.dat")).unwrap(), b"progress");
    }

    #[test]
    fn creates_link_when_local_is_missing() {
        let (_d, shared, local) = setup();
        let plan = plan_link(&shared, "Balatro", &local, None).unwrap();
        assert_eq!(plan.local_state, LocalState::Missing);
        assert!(!plan.warnings.is_empty()); // parent missing
        apply_link(&plan).unwrap();
        assert!(fsutil::is_link(&local));
        assert_eq!(
            link_status(&shared, "Balatro", Some(&SideEntry { path: local.display().to_string(), linked: true, ..Default::default() })),
            LinkStatus::Ok
        );
    }

    #[test]
    fn conflict_needs_a_choice_and_backs_up() {
        let (_d, shared, local) = setup();
        fs::create_dir_all(&local).unwrap();
        fs::write(local.join("save.dat"), b"local").unwrap();
        fs::create_dir_all(shared.join("Balatro")).unwrap();
        fs::write(shared.join("Balatro/save.dat"), b"shared").unwrap();

        let plan = plan_link(&shared, "Balatro", &local, None).unwrap();
        assert!(plan.conflict);
        assert!(!plan.ready());
        assert!(apply_link(&plan).is_err());

        let plan = plan_link(&shared, "Balatro", &local, Some(ConflictChoice::KeepLocal)).unwrap();
        let report = apply_link(&plan).unwrap();
        assert_eq!(report.backups.len(), 1);
        assert_eq!(fs::read(report.backups[0].join("save.dat")).unwrap(), b"shared");
        assert_eq!(fs::read(shared.join("Balatro/save.dat")).unwrap(), b"local");
        assert!(fsutil::is_link(&local));
    }

    #[test]
    fn keep_shared_backs_up_local() {
        let (_d, shared, local) = setup();
        fs::create_dir_all(&local).unwrap();
        fs::write(local.join("save.dat"), b"local").unwrap();
        fs::create_dir_all(shared.join("Balatro")).unwrap();
        fs::write(shared.join("Balatro/save.dat"), b"shared").unwrap();

        let plan = plan_link(&shared, "Balatro", &local, Some(ConflictChoice::KeepShared)).unwrap();
        let report = apply_link(&plan).unwrap();
        assert_eq!(fs::read(report.backups[0].join("save.dat")).unwrap(), b"local");
        assert_eq!(fs::read(local.join("save.dat")).unwrap(), b"shared");
    }

    #[test]
    fn relinking_is_safe_and_unlink_keeps_shared_data() {
        let (_d, shared, local) = setup();
        fs::create_dir_all(&local).unwrap();
        fs::write(local.join("save.dat"), b"x").unwrap();
        apply_link(&plan_link(&shared, "Balatro", &local, None).unwrap()).unwrap();
        record_link(&shared, "Balatro", Os::Linux, SideEntry { path: local.display().to_string(), ..Default::default() }).unwrap();

        let again = plan_link(&shared, "Balatro", &local, None).unwrap();
        assert_eq!(again.local_state, LocalState::LinkedToShared);
        apply_link(&again).unwrap();

        let r = unlink_game(&shared, "Balatro", Os::Linux, true).unwrap();
        assert!(r.removed_link && r.copied_back);
        assert!(!fsutil::is_link(&local));
        assert_eq!(fs::read(local.join("save.dat")).unwrap(), b"x");
        assert_eq!(fs::read(shared.join("Balatro/save.dat")).unwrap(), b"x");
        let cfg = SharedConfig::load(&shared).unwrap();
        assert!(!cfg.games["Balatro"].is_linked(Os::Linux));
    }

    #[test]
    fn identical_copies_are_not_a_conflict() {
        let (_d, shared, local) = setup();
        fs::create_dir_all(&local).unwrap();
        fs::write(local.join("save.dat"), b"same").unwrap();
        fs::create_dir_all(shared.join("Balatro")).unwrap();
        fs::write(shared.join("Balatro/save.dat"), b"same").unwrap();
        let plan = plan_link(&shared, "Balatro", &local, None).unwrap();
        assert!(!plan.conflict);
        apply_link(&plan).unwrap();
        assert!(fsutil::is_link(&local));
    }

    #[test]
    fn stale_plan_is_refused() {
        let (_d, shared, local) = setup();
        let plan = plan_link(&shared, "Balatro", &local, None).unwrap();
        fs::create_dir_all(&local).unwrap();
        fs::write(local.join("new.dat"), b"x").unwrap();
        assert!(apply_link(&plan).is_err());
    }
}
