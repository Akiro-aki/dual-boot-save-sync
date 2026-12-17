//! Health checks that catch the usual reasons dual-boot saves stop working.

use crate::config::{Os, SharedConfig};
use crate::link::{link_status, LinkStatus};
use crate::platform;
use std::path::Path;
#[cfg(target_os = "linux")]
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Ok,
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone)]
pub struct Check {
    pub level: Level,
    pub title: String,
    pub detail: String,
    pub hint: Option<String>,
}

impl Check {
    fn new(level: Level, title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            level,
            title: title.into(),
            detail: detail.into(),
            hint: None,
        }
    }

    fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

const FAST_STARTUP_HINT: &str = "Turn off Windows Fast Startup: Control Panel → Power Options → \
Choose what the power buttons do → Change settings that are currently unavailable → untick \
\"Turn on fast startup\". Then shut Windows down fully once.";

/// Runs every check that applies to this OS.
pub fn run_checks(shared_root: Option<&Path>) -> Vec<Check> {
    let mut out = Vec::new();
    let os = Os::current();

    match shared_root {
        None => out.push(
            Check::new(Level::Error, "No shared folder", "Pick the folder on your shared drive where saves will live.")
                .hint("It must be on a drive both Windows and Linux can write to, such as an NTFS or exFAT partition."),
        ),
        Some(root) if !root.is_dir() => out.push(
            Check::new(Level::Error, "Shared folder not found", format!("{} isn't there.", root.display()))
                .hint("Is the shared drive mounted? On Linux, check your file manager or `lsblk`."),
        ),
        Some(root) => {
            out.push(writable_check(root));
            #[cfg(target_os = "linux")]
            if let Some(c) = linux_mount_check(root) {
                out.push(c);
            }
            out.extend(link_checks(root, os));
            let busy = processes_using(root);
            if !busy.is_empty() {
                out.push(
                    Check::new(
                        Level::Warn,
                        "A game may be running",
                        format!("These programs have files open in the shared folder: {}", busy.join(", ")),
                    )
                    .hint("Close the game before you link, unlink or sync it."),
                );
            }
        }
    }

    if os == Os::Windows {
        match platform::fast_startup_enabled() {
            Some(true) => out.push(
                Check::new(
                    Level::Error,
                    "Fast Startup is on",
                    "Windows keeps the shared drive locked when it shuts down, so Linux can only read it.",
                )
                .hint(FAST_STARTUP_HINT),
            ),
            Some(false) => out.push(Check::new(Level::Ok, "Fast Startup is off", "Linux can write to the shared drive.")),
            None => {}
        }
        let admin = platform::is_admin();
        let dev = platform::developer_mode().unwrap_or(false);
        out.push(Check::new(
            Level::Ok,
            "Links",
            if admin || dev {
                "SaveSync uses directory junctions, with symlinks as a fallback."
            } else {
                "SaveSync uses directory junctions, which work without admin rights."
            },
        ));
    }
    out
}

fn writable_check(root: &Path) -> Check {
    match tempfile::Builder::new().prefix(".savesync-write-test").tempfile_in(root) {
        Ok(_) => Check::new(Level::Ok, "Shared folder is writable", root.display().to_string()),
        Err(e) => {
            let mut c = Check::new(
                Level::Error,
                "Can't write to the shared folder",
                format!("{}: {e}", root.display()),
            );
            if cfg!(target_os = "linux") {
                c = c.hint(format!(
                    "The drive is probably mounted read-only because Windows didn't shut down fully. {FAST_STARTUP_HINT}"
                ));
            }
            c
        }
    }
}

#[cfg(target_os = "linux")]
fn linux_mount_check(root: &Path) -> Option<Check> {
    let canon = std::fs::canonicalize(root).ok()?;
    let text = std::fs::read_to_string("/proc/self/mountinfo").ok()?;
    let mut best: Option<(PathBuf, String, bool)> = None;
    for line in text.lines() {
        // id parent maj:min root mountpoint options [optional...] - fstype source superopts
        let fields: Vec<&str> = line.split(' ').collect();
        let Some(dash) = fields.iter().position(|f| *f == "-") else { continue };
        if fields.len() < 6 || dash + 1 >= fields.len() {
            continue;
        }
        let mnt = PathBuf::from(unescape_mount(fields[4]));
        if !canon.starts_with(&mnt) {
            continue;
        }
        let ro = fields[5].split(',').any(|o| o == "ro");
        let fstype = fields[dash + 1].to_string();
        if best.as_ref().map_or(true, |(b, _, _)| mnt.as_os_str().len() >= b.as_os_str().len()) {
            best = Some((mnt, fstype, ro));
        }
    }
    let (mnt, fstype, ro) = best?;
    let shared_fs = ["ntfs", "ntfs3", "fuseblk", "exfat", "vfat"].contains(&fstype.as_str());
    Some(if ro {
        Check::new(
            Level::Error,
            "Shared drive is read-only",
            format!("{} ({fstype}) is mounted read-only.", mnt.display()),
        )
        .hint(FAST_STARTUP_HINT)
    } else if shared_fs {
        Check::new(Level::Ok, "Shared drive", format!("{} ({fstype}), writable", mnt.display()))
    } else {
        Check::new(
            Level::Info,
            "Shared drive",
            format!("{} uses {fstype}. Windows usually can't read that; NTFS or exFAT is what works on both.", mnt.display()),
        )
    })
}

#[cfg(target_os = "linux")]
fn unescape_mount(s: &str) -> String {
    s.replace("\\040", " ").replace("\\011", "\t").replace("\\134", "\\")
}

fn link_checks(root: &Path, os: Os) -> Vec<Check> {
    let Ok(cfg) = SharedConfig::load(root) else {
        return vec![Check::new(Level::Error, "sync_config.json can't be read", "The shared config file is damaged.")
            .hint("Open it in a text editor and fix it, or move it away and add the games again.")];
    };
    let mut out = Vec::new();
    for (name, entry) in &cfg.games {
        match link_status(root, name, entry.side(os)) {
            LinkStatus::Missing => out.push(
                Check::new(Level::Error, format!("{name}: link missing"), format!(
                    "The {} save folder isn't linked any more. The game may have recreated it.",
                    os.label()
                ))
                .hint("Use Re-link to put the link back. Your shared saves are safe."),
            ),
            LinkStatus::WrongTarget(t) => out.push(
                Check::new(Level::Warn, format!("{name}: link points elsewhere"), format!(
                    "It points to {}.",
                    t.map(|t| t.display().to_string()).unwrap_or_else(|| "nothing".into())
                ))
                .hint("Use Re-link to point it at the shared folder."),
            ),
            _ => {}
        }
        if !root.join(name).is_dir() && entry.is_linked(os) {
            out.push(Check::new(
                Level::Error,
                format!("{name}: shared folder missing"),
                format!("{} doesn't exist.", root.join(name).display()),
            ));
        }
    }
    out
}

/// Programs that have a file open inside `root` (Linux only; empty elsewhere).
pub fn processes_using(root: &Path) -> Vec<String> {
    #[cfg(target_os = "linux")]
    {
        let Ok(canon) = std::fs::canonicalize(root) else { return Vec::new() };
        let me = std::process::id().to_string();
        let mut names = Vec::new();
        let Ok(procs) = std::fs::read_dir("/proc") else { return names };
        for p in procs.flatten() {
            let pid = p.file_name().to_string_lossy().to_string();
            if !pid.chars().all(|c| c.is_ascii_digit()) || pid == me {
                continue;
            }
            let base = p.path();
            let mut hit = std::fs::read_link(base.join("cwd")).map(|c| c.starts_with(&canon)).unwrap_or(false);
            if !hit {
                if let Ok(fds) = std::fs::read_dir(base.join("fd")) {
                    hit = fds.flatten().any(|fd| {
                        std::fs::read_link(fd.path())
                            .map(|t| t.starts_with(&canon) && !t.starts_with(canon.join(".git")))
                            .unwrap_or(false)
                    });
                }
            }
            if hit {
                let name = std::fs::read_to_string(base.join("comm")).unwrap_or_default().trim().to_string();
                if !name.is_empty() && !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        names
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = root;
        Vec::new()
    }
}

/// The worst level among `checks`.
pub fn worst(checks: &[Check]) -> Level {
    checks.iter().map(|c| c.level).max().unwrap_or(Level::Ok)
}

