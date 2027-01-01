//! Where `ttycode` keeps things, following the XDG directories.

use std::path::{Path, PathBuf};

/// Tests get a home of their own, so that they neither see nor touch the real one.
#[cfg(test)]
pub fn home() -> PathBuf {
    static HOME: std::sync::LazyLock<PathBuf> = std::sync::LazyLock::new(|| {
        let home = std::env::temp_dir().join(format!("ttycode-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&home);
        home
    });
    HOME.clone()
}

#[cfg(test)]
fn base(_: &str, fallback: &str) -> PathBuf {
    home().join(fallback)
}

#[cfg(not(test))]
pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| PathBuf::from("/"))
}

#[cfg(not(test))]
fn base(variable: &str, fallback: &str) -> PathBuf {
    std::env::var_os(variable).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(fallback))
}

pub fn data_home() -> PathBuf {
    base("XDG_DATA_HOME", ".local/share")
}

/// Settings, extensions and what the editor remembers.
pub fn data_dir() -> PathBuf {
    data_home().join("ttycode")
}

pub fn state_dir() -> PathBuf {
    base("XDG_STATE_HOME", ".local/state").join("ttycode")
}

pub fn cache_dir() -> PathBuf {
    base("XDG_CACHE_HOME", ".cache").join("ttycode")
}

pub fn config_home() -> PathBuf {
    base("XDG_CONFIG_HOME", ".config")
}

/// Laid out as the original lays out its own folder.
pub fn user_dir() -> PathBuf {
    data_dir().join("vscode").join("user-data").join("User")
}

pub fn extensions_dir() -> PathBuf {
    data_dir().join("vscode").join("extensions")
}

pub fn settings_file() -> PathBuf {
    user_dir().join("settings.json")
}

pub fn keybindings_file() -> PathBuf {
    user_dir().join("keybindings.json")
}

pub fn snippets_dir() -> PathBuf {
    user_dir().join("snippets")
}

pub fn palette_cache() -> PathBuf {
    data_dir().join("palette.json")
}

pub fn live_theme_file() -> PathBuf {
    data_dir().join("live-theme.json")
}

/// One socket per open window.
pub fn ipc_dir() -> PathBuf {
    state_dir().join("ipc")
}

pub fn logs_dir() -> PathBuf {
    state_dir().join("logs")
}

/// Shortens a path under the home directory to `~`.
pub fn tildify(path: &Path) -> String {
    match path.strip_prefix(home()) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// An absolute path without `.` and `..`, whether or not it exists.
pub fn absolute(path: &Path, cwd: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in cwd.join(path).components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// Writes a file whole or not at all: a crash never leaves half of it.
pub fn write_atomic(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Through a link, so that a dotfiles manager's link stays one.
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let temporary = target.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    std::fs::write(&temporary, contents)?;
    if let Ok(meta) = std::fs::metadata(&target) {
        let _ = std::fs::set_permissions(&temporary, meta.permissions());
    }
    std::fs::rename(&temporary, &target).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary);
    })
}

/// Writes only when the contents differ; true when it wrote.
pub fn write_if_changed(path: &Path, contents: &str) -> std::io::Result<bool> {
    if std::fs::read_to_string(path).is_ok_and(|old| old == contents) {
        return Ok(false);
    }
    write_atomic(path, contents.as_bytes())?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_paths_lose_their_dots() {
        let cwd = Path::new("/a/b");
        assert_eq!(absolute(Path::new("../c/./d"), cwd), Path::new("/a/c/d"));
        assert_eq!(absolute(Path::new("."), cwd), Path::new("/a/b"));
        assert_eq!(absolute(Path::new("/x/../../y"), cwd), Path::new("/y"));
    }
}
