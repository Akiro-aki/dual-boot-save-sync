//! The parts that differ between Windows and Linux.

use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkKind {
    Symlink,
    /// A Windows directory junction: needs no admin rights or Developer Mode.
    Junction,
}

impl LinkKind {
    pub fn label(self) -> &'static str {
        match self {
            LinkKind::Symlink => "symlink",
            LinkKind::Junction => "junction",
        }
    }
}

/// Creates a directory link at `link` pointing to `target`.
///
/// On Windows a junction comes first, because it works without admin rights;
/// a directory symlink is the fallback (for example when `target` is on a
/// network share, which junctions can't point to).
pub fn create_dir_link(link: &Path, target: &Path) -> io::Result<LinkKind> {
    #[cfg(windows)]
    {
        let target = std::fs::canonicalize(target).map(strip_verbatim).unwrap_or_else(|_| target.to_path_buf());
        match junction::create(&target, link) {
            Ok(()) => Ok(LinkKind::Junction),
            Err(junction_err) => match std::os::windows::fs::symlink_dir(&target, link) {
                Ok(()) => Ok(LinkKind::Symlink),
                Err(e) => Err(io::Error::new(
                    e.kind(),
                    format!(
                        "couldn't create a junction ({junction_err}) or a symlink ({e}). \
                         Run SaveSync as Administrator or turn on Developer Mode."
                    ),
                )),
            },
        }
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)?;
        Ok(LinkKind::Symlink)
    }
}

#[cfg(windows)]
fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => p,
    }
}

/// The user's home folder for saves: `%USERPROFILE%` on Windows.
pub fn user_dir() -> Option<PathBuf> {
    dirs::home_dir()
}

/// A guess for a native Windows game's save folder: `%APPDATA%\<game>`.
pub fn default_windows_save_path(game: &str) -> Option<PathBuf> {
    if cfg!(windows) {
        dirs::config_dir().map(|d| d.join(game))
    } else {
        None
    }
}

/// Is this process running as Administrator? Always false off Windows.
pub fn is_admin() -> bool {
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Is Windows Developer Mode on (which lets normal users create symlinks)?
pub fn developer_mode() -> Option<bool> {
    #[cfg(windows)]
    {
        read_hklm_dword(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock",
            "AllowDevelopmentWithoutDevLicense",
        )
        .map(|v| v == 1)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Is Windows Fast Startup on? `None` when it can't be read (or off Windows).
pub fn fast_startup_enabled() -> Option<bool> {
    #[cfg(windows)]
    {
        read_hklm_dword(
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Power",
            "HiberbootEnabled",
        )
        .map(|v| v == 1)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(windows)]
fn read_hklm_dword(path: &str, name: &str) -> Option<u32> {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ};
    let key = winreg::RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(path, KEY_READ)
        .ok()?;
    key.get_value::<u32, _>(name).ok()
}

/// Is this binary running from an AppImage? Returns the AppImage's path.
pub fn appimage_path() -> Option<PathBuf> {
    if cfg!(target_os = "linux") {
        std::env::var_os("APPIMAGE").map(PathBuf::from)
    } else {
        None
    }
}

/// Quotes `arg` as one argument of a `.desktop` file's `Exec` key, following
/// the Desktop Entry spec: inside double quotes `"`, `` ` ``, `$` and `\`
/// take a backslash, every backslash is then doubled because the value is a
/// string, and `%` becomes `%%`. A line break would start a new key, so a
/// path with control characters is refused.
fn desktop_exec_arg(arg: &str) -> io::Result<String> {
    if arg.chars().any(char::is_control) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the AppImage's path has a line break or another control character; move it to a plainer folder",
        ));
    }
    let mut s = String::from("\"");
    for c in arg.chars() {
        match c {
            '"' | '`' | '$' => {
                s.push_str(r"\\");
                s.push(c);
            }
            '\\' => s.push_str(r"\\\\"),
            '%' => s.push_str("%%"),
            _ => s.push(c),
        }
    }
    s.push('"');
    Ok(s)
}

/// Adds the AppImage to the app menu by writing a `.desktop` file and icon to
/// `~/.local/share`. Returns the `.desktop` path.
pub fn install_desktop_entry(appimage: &Path, icon_png: &[u8]) -> io::Result<PathBuf> {
    let data = dirs::data_dir()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no data folder"))?;
    let apps = data.join("applications");
    let icons = data.join("icons/hicolor/256x256/apps");
    std::fs::create_dir_all(&apps)?;
    std::fs::create_dir_all(&icons)?;
    std::fs::write(icons.join("savesync.png"), icon_png)?;
    let exec = desktop_exec_arg(&appimage.display().to_string())?;
    let desktop = format!(
        "[Desktop Entry]\nType=Application\nName=SaveSync\nComment=Share game saves between Windows and Linux\n\
         Exec={exec}\nIcon=savesync\nTerminal=false\nCategories=Game;Utility;\nKeywords=saves;dual-boot;steam;proton;heroic;\n"
    );
    let path = apps.join("savesync.desktop");
    std::fs::write(&path, desktop)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_exec_is_escaped() {
        assert_eq!(desktop_exec_arg("/home/me/SaveSync.AppImage").unwrap(), r#""/home/me/SaveSync.AppImage""#);
        assert_eq!(desktop_exec_arg("/a b/100%/x").unwrap(), r#""/a b/100%%/x""#);
        assert_eq!(desktop_exec_arg(r#"/a"$`\b"#).unwrap(), r#""/a\\"\\$\\`\\\\b""#);
        assert!(desktop_exec_arg("/a\nExec=evil").is_err());
    }
}
