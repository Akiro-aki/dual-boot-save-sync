//! File helpers that put safety first: copies are checked byte for byte
//! before anything is deleted, and backups go to `<shared>/.backups`.

use crate::config::BACKUP_DIR;
use anyhow::{bail, Context, Result};
use std::fs::{self, File};
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DirStats {
    pub files: u64,
    pub bytes: u64,
    pub newest: Option<SystemTime>,
}

/// Counts files and bytes under `path` and finds the newest modification
/// time. Links inside the folder are not followed.
pub fn dir_stats(path: &Path) -> io::Result<DirStats> {
    let mut stats = DirStats::default();
    walk(path, &mut |p, meta| {
        if meta.is_file() {
            stats.files += 1;
            stats.bytes += meta.len();
        }
        if let Ok(m) = meta.modified() {
            if p != path && stats.newest.map_or(true, |n| m > n) {
                stats.newest = Some(m);
            }
        }
    })?;
    Ok(stats)
}

fn walk(path: &Path, f: &mut dyn FnMut(&Path, &fs::Metadata)) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    f(path, &meta);
    if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            walk(&entry?.path(), f)?;
        }
    }
    Ok(())
}

/// True if `path` is a directory with at least one entry in it.
pub fn dir_has_entries(path: &Path) -> bool {
    fs::read_dir(path)
        .map(|mut it| it.next().is_some())
        .unwrap_or(false)
}

/// Is `path` a symlink, or on Windows a directory junction?
pub fn is_link(path: &Path) -> bool {
    if fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
    {
        return true;
    }
    #[cfg(windows)]
    {
        if junction::exists(path).unwrap_or(false) {
            return true;
        }
    }
    false
}

/// Where a symlink or junction points.
pub fn link_target(path: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Ok(t) = junction::get_target(path) {
            return Some(t);
        }
    }
    fs::read_link(path).ok()
}

/// Removes a symlink or junction without touching what it points to.
pub fn remove_link(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        // Directory symlinks and junctions are removed like empty directories.
        fs::remove_dir(path).or_else(|_| fs::remove_file(path))
    }
    #[cfg(not(windows))]
    {
        fs::remove_file(path)
    }
}

/// Compares two paths after resolving links, ignoring case on Windows.
pub fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let p = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let s = p.to_string_lossy().replace('\\', "/");
        let s = s.trim_start_matches("//?/").trim_end_matches('/').to_string();
        if cfg!(windows) {
            s.to_lowercase()
        } else {
            s
        }
    };
    norm(a) == norm(b)
}

/// Copies `src` into `dst` (merging into `dst` if it exists), then reads both
/// copies back and compares them. Returns an error if anything differs.
pub fn copy_dir_verified(src: &Path, dst: &Path) -> Result<()> {
    copy_tree(src, dst)?;
    verify_tree(src, dst)
}

fn copy_tree(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst).with_context(|| format!("creating {}", dst.display()))?;
    for entry in fs::read_dir(src).with_context(|| format!("reading {}", src.display()))? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let ft = entry.file_type()?;
        if ft.is_dir() {
            copy_tree(&from, &to)?;
        } else if ft.is_symlink() {
            copy_symlink(&from, &to)?;
        } else {
            fs::copy(&from, &to)
                .with_context(|| format!("copying {} to {}", from.display(), to.display()))?;
            if let Ok(m) = fs::metadata(&from).and_then(|m| m.modified()) {
                if let Ok(f) = File::options().write(true).open(&to) {
                    let _ = f.set_modified(m);
                }
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn copy_symlink(from: &Path, to: &Path) -> Result<()> {
    let target = fs::read_link(from)?;
    if to.exists() || is_link(to) {
        fs::remove_file(to)?;
    }
    std::os::unix::fs::symlink(target, to)?;
    Ok(())
}

#[cfg(not(unix))]
fn copy_symlink(from: &Path, _to: &Path) -> Result<()> {
    bail!(
        "{} is a link inside a save folder; copy it by hand, then try again",
        from.display()
    )
}

fn verify_tree(src: &Path, dst: &Path) -> Result<()> {
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let ft = entry.file_type()?;
        if ft.is_dir() {
            verify_tree(&from, &to)?;
        } else if ft.is_file() && !files_equal(&from, &to)? {
            bail!(
                "the copy of {} doesn't match the original; nothing was deleted",
                from.display()
            );
        }
    }
    Ok(())
}

/// True if both folders hold exactly the same files with the same contents.
pub fn dirs_identical(a: &Path, b: &Path) -> bool {
    verify_tree(a, b).is_ok() && verify_tree(b, a).is_ok()
}

fn files_equal(a: &Path, b: &Path) -> Result<bool> {
    let (ma, mb) = (fs::metadata(a)?, match fs::metadata(b) {
        Ok(m) => m,
        Err(_) => return Ok(false),
    });
    if ma.len() != mb.len() {
        return Ok(false);
    }
    let mut ra = BufReader::new(File::open(a)?);
    let mut rb = BufReader::new(File::open(b)?);
    let mut ba = [0u8; 64 * 1024];
    let mut bb = [0u8; 64 * 1024];
    loop {
        let n = read_full(&mut ra, &mut ba)?;
        let m = read_full(&mut rb, &mut bb)?;
        if n != m || ba[..n] != bb[..m] {
            return Ok(false);
        }
        if n == 0 {
            return Ok(true);
        }
    }
}

fn read_full(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut total = 0;
    while total < buf.len() {
        match r.read(&mut buf[total..])? {
            0 => break,
            n => total += n,
        }
    }
    Ok(total)
}

/// Moves everything inside `src` into `dst`: copy, verify, and only then
/// delete `src`. Works across drives.
pub fn move_dir_contents(src: &Path, dst: &Path) -> Result<()> {
    copy_dir_verified(src, dst)?;
    fs::remove_dir_all(src).with_context(|| format!("removing {}", src.display()))?;
    Ok(())
}

/// Deletes everything inside `dir` but keeps `dir` itself.
pub fn clear_dir(dir: &Path) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let p = entry?.path();
        if is_link(&p) {
            remove_link(&p)?;
        } else if p.is_dir() {
            fs::remove_dir_all(&p)?;
        } else {
            fs::remove_file(&p)?;
        }
    }
    Ok(())
}

/// `<shared>/.backups/<game>/<timestamp>-<label>`, not created yet.
pub fn backup_path(shared_root: &Path, game: &str, label: &str) -> PathBuf {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let base = shared_root.join(BACKUP_DIR).join(game);
    let mut p = base.join(format!("{stamp}-{label}"));
    let mut n = 2;
    while p.exists() {
        p = base.join(format!("{stamp}-{label}-{n}"));
        n += 1;
    }
    p
}

/// Copies `src` to a new backup folder and returns where it went.
pub fn backup_dir(shared_root: &Path, game: &str, src: &Path, label: &str) -> Result<PathBuf> {
    let dst = backup_path(shared_root, game, label);
    copy_dir_verified(src, &dst).with_context(|| format!("backing up {}", src.display()))?;
    Ok(dst)
}

/// Lists backups of one game, newest first.
pub fn list_backups(shared_root: &Path, game: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(shared_root.join(BACKUP_DIR).join(game))
        .map(|it| it.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    v.sort();
    v.reverse();
    v
}

/// Formats a byte count for people.
pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

/// Formats a time as local `YYYY-MM-DD HH:MM`.
pub fn human_time(t: SystemTime) -> String {
    let dt: chrono::DateTime<chrono::Local> = t.into();
    dt.format("%Y-%m-%d %H:%M").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_verify_and_move() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("src");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("a.sav"), b"hello").unwrap();
        fs::write(src.join("sub/b.sav"), vec![7u8; 200_000]).unwrap();
        let dst = d.path().join("dst");
        move_dir_contents(&src, &dst).unwrap();
        assert!(!src.exists());
        assert_eq!(fs::read(dst.join("a.sav")).unwrap(), b"hello");
        assert_eq!(fs::read(dst.join("sub/b.sav")).unwrap().len(), 200_000);
        let s = dir_stats(&dst).unwrap();
        assert_eq!(s.files, 2);
        assert_eq!(s.bytes, 200_005);
        assert!(s.newest.is_some());
    }

    #[test]
    fn backups_get_unique_names() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("g");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("x"), b"1").unwrap();
        let a = backup_dir(d.path(), "Game", &src, "local").unwrap();
        let b = backup_dir(d.path(), "Game", &src, "local").unwrap();
        assert_ne!(a, b);
        assert_eq!(list_backups(d.path(), "Game").len(), 2);
    }

    #[test]
    fn bytes_are_readable() {
        assert_eq!(human_bytes(10), "10 B");
        assert_eq!(human_bytes(2048), "2.0 KB");
    }
}
