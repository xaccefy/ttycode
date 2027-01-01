//! The files being worked on: on this machine, or on another one reached with `ssh`.
//!
//! Everything goes through [`Files`], so that nothing else has to know which of the two it is.
//! A remote machine needs nothing installed: a POSIX shell does all the work, over one connection
//! that stays open.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub is_link: bool,
    /// Neither a file nor a folder, such as a socket or a pipe.
    pub is_other: bool,
    /// Only known where it was asked for.
    pub modified: Option<SystemTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Meta {
    pub is_dir: bool,
    /// Something that can be read to its end.
    pub is_file: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub read_only: bool,
}

/// Another machine: how `ssh` finds it, and the socket its connection is shared through.
#[derive(Debug)]
pub struct Host {
    pub destination: String,
    pub options: Vec<String>,
    pub socket: PathBuf,
    /// The connection is gone: whoever asks for something is told so at once.
    pub lost: AtomicBool,
}

impl PartialEq for Host {
    fn eq(&self, other: &Host) -> bool {
        (&self.destination, &self.options, &self.socket) == (&other.destination, &other.options, &other.socket)
    }
}

impl Eq for Host {}

impl Host {
    /// Opens the connection that all others join, and leaves it in the background. This is the one
    /// that may ask for a password.
    pub fn connect(&self) -> Command {
        let mut command = Command::new("ssh");
        // It goes a minute after the last one that uses it, also when this program was killed.
        command.args(["-f", "-N", "-o", "ControlMaster=yes", "-o", "ControlPersist=60", "-o", "ConnectTimeout=20", "-o", "ServerAliveInterval=5", "-o", "ServerAliveCountMax=3"]);
        command.arg("-o").arg(format!("ControlPath={}", self.socket.display()));
        command.args(&self.options).arg(&self.destination);
        command
    }

    /// An `ssh` command that joins the open connection. It never asks anything.
    pub fn ssh(&self) -> Command {
        let mut command = Command::new("ssh");
        command.args(["-o", "ControlMaster=no", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10"]);
        command.arg("-o").arg(format!("ControlPath={}", self.socket.display()));
        command.args(&self.options);
        command
    }

    /// Returns when the connection is gone, and keeps it open until then.
    pub fn hold(&self) {
        let Ok(mut child) = self.script("exec cat").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return };
        // Waiting would close it.
        let stdin = child.stdin.take();
        let _ = child.wait();
        drop(stdin);
    }

    /// Runs a shell script there.
    pub fn script(&self, script: &str) -> Command {
        let mut command = self.ssh();
        // The login shell may be any; the script is for a POSIX one.
        command.arg(&self.destination).arg(format!("exec sh -c {}", quote(script)));
        command
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Files {
    #[default]
    Local,
    Remote(Arc<Host>),
}

/// Quotes a word for a POSIX shell.
pub fn quote(word: &str) -> String {
    if !word.is_empty() && word.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-./:=@%+,".contains(&b)) {
        return word.to_string();
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

fn text(path: &Path) -> String {
    quote(&path.to_string_lossy())
}

impl Files {
    pub fn is_remote(&self) -> bool {
        matches!(self, Files::Remote(_))
    }

    /// Runs a script on the remote machine and returns what it wrote.
    fn run(host: &Host, script: &str, input: Option<&[u8]>) -> io::Result<Vec<u8>> {
        if host.lost.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::NotConnected, format!("there is no connection to {}", host.destination)));
        }
        let mut command = host.script(script);
        command.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn()?;
        if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
            stdin.write_all(input)?;
        }
        let out = child.wait_with_output()?;
        if out.status.success() {
            return Ok(out.stdout);
        }
        let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let kind = if said.contains("No such file") {
            io::ErrorKind::NotFound
        } else if said.contains("Permission denied") {
            io::ErrorKind::PermissionDenied
        } else {
            io::ErrorKind::Other
        };
        Err(io::Error::new(kind, if said.is_empty() { format!("ssh ended with {}", out.status) } else { said }))
    }

    pub fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        match self {
            Files::Local => std::fs::read(path),
            Files::Remote(host) => Self::run(host, &format!("cat -- {}", text(path)), None),
        }
    }

    /// Writes a file whole, keeping its permissions, and through a link if it is one.
    pub fn write(&self, path: &Path, contents: &[u8]) -> io::Result<()> {
        match self {
            Files::Local => {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                // In place rather than by renaming: owners, hard links and watchers stay as they are.
                std::fs::write(path, contents)
            }
            Files::Remote(host) => {
                let parent = path.parent().map(text).unwrap_or_else(|| ".".into());
                Self::run(host, &format!("mkdir -p -- {parent} && cat > {}", text(path)), Some(contents)).map(|_| ())
            }
        }
    }

    pub fn meta(&self, path: &Path) -> io::Result<Meta> {
        match self {
            Files::Local => {
                let meta = std::fs::metadata(path)?;
                Ok(Meta {
                    is_dir: meta.is_dir(),
                    is_file: meta.is_file(),
                    size: meta.len(),
                    modified: meta.modified().ok(),
                    read_only: !meta.is_dir() && !writable(path),
                })
            }
            Files::Remote(host) => {
                let path = text(path);
                // GNU and BSD `stat` take different formats.
                let script = format!(
                    "[ -e {path} ] || {{ echo 'No such file' >&2; exit 1; }}; \
                     if [ -d {path} ]; then echo d; elif [ -f {path} ]; then echo f; else echo o; fi; \
                     if [ -w {path} ]; then echo w; else echo r; fi; \
                     stat -L -c '%s %Y' -- {path} 2>/dev/null || stat -L -f '%z %m' {path}"
                );
                let out = Self::run(host, &script, None)?;
                let out = String::from_utf8_lossy(&out);
                let mut words = out.split_whitespace();
                let (kind, access) = (words.next(), words.next());
                let mut number = || words.next().and_then(|w| w.parse::<u64>().ok());
                Ok(Meta {
                    is_dir: kind == Some("d"),
                    is_file: kind == Some("f"),
                    size: number().unwrap_or(0),
                    modified: number().map(|s| UNIX_EPOCH + Duration::from_secs(s)),
                    read_only: access == Some("r") && kind != Some("d"),
                })
            }
        }
    }

    pub fn is_dir(&self, path: &Path) -> bool {
        self.meta(path).is_ok_and(|m| m.is_dir)
    }

    /// The home directory there.
    pub fn home(&self) -> PathBuf {
        match self {
            Files::Local => crate::paths::home(),
            Files::Remote(host) => Self::run(host, "printf %s \"$HOME\"", None).ok().map(|out| String::from_utf8_lossy(&out).trim().to_string()).filter(|h| h.starts_with('/')).map_or_else(|| "/".into(), PathBuf::from),
        }
    }

    pub fn exists(&self, path: &Path) -> bool {
        self.meta(path).is_ok()
    }

    /// Whether something has this name, be it a link that leads nowhere.
    pub fn is_there(&self, path: &Path) -> bool {
        match self {
            Files::Local => std::fs::symlink_metadata(path).is_ok(),
            Files::Remote(host) => Self::run(host, &format!("[ -e {0} ] || [ -L {0} ]", text(path)), None).is_ok(),
        }
    }

    pub fn list(&self, path: &Path) -> io::Result<Vec<Entry>> {
        self.list_with(path, false)
    }

    /// What is in a folder, on wish with the times it was changed.
    pub fn list_with(&self, path: &Path, times: bool) -> io::Result<Vec<Entry>> {
        match self {
            Files::Local => Ok(list_local(path, times, usize::MAX)?.unwrap_or_default()),
            Files::Remote(host) => {
                // One name per line, with a letter for what it is; names with line breaks are rare
                // enough to be left out.
                let time = if times { "t=$(stat -L -c %Y -- \"$f\" 2>/dev/null || stat -L -f %m \"$f\" 2>/dev/null)" } else { "t=" };
                let script = format!(
                    "cd -- {} && for f in * .*; do case \"$f\" in .|..) continue;; esac; \
                     [ -e \"$f\" ] || [ -L \"$f\" ] || continue; \
                     if [ -d \"$f\" ]; then k=d; elif [ -f \"$f\" ] || [ ! -e \"$f\" ]; then k=f; else k=o; fi; if [ -L \"$f\" ]; then l=l; else l=-; fi; \
                     {time}; printf '%s%s%s/%s\\n' $k $l \"$t\" \"$f\"; done",
                    text(path)
                );
                let out = Self::run(host, &script, None)?;
                Ok(String::from_utf8_lossy(&out).lines().filter_map(remote_entry).collect())
            }
        }
    }

    /// What is in a folder on this machine, unless there is more than `most`.
    pub fn list_few(&self, path: &Path, times: bool, most: usize) -> Option<io::Result<Vec<Entry>>> {
        match self {
            Files::Local => list_local(path, times, most).transpose(),
            Files::Remote(_) => None,
        }
    }

    pub fn create_dir(&self, path: &Path) -> io::Result<()> {
        match self {
            Files::Local => std::fs::create_dir_all(path),
            Files::Remote(host) => Self::run(host, &format!("mkdir -p -- {}", text(path)), None).map(|_| ()),
        }
    }

    pub fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        match self {
            Files::Local => {
                if let Some(parent) = to.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                match std::fs::rename(from, to) {
                    // Onto another disk it takes two steps.
                    Err(error) if error.raw_os_error() == Some(libc::EXDEV) => {
                        self.copy(from, to)?;
                        self.delete(from)
                    }
                    done => done,
                }
            }
            Files::Remote(host) => {
                let parent = to.parent().map(text).unwrap_or_else(|| ".".into());
                Self::run(host, &format!("mkdir -p -- {parent} && mv -- {} {}", text(from), text(to)), None).map(|_| ())
            }
        }
    }

    pub fn copy(&self, from: &Path, to: &Path) -> io::Result<()> {
        match self {
            Files::Local => {
                let kind = std::fs::symlink_metadata(from)?.file_type();
                if kind.is_symlink() {
                    return std::os::unix::fs::symlink(std::fs::read_link(from)?, to);
                }
                if kind.is_dir() {
                    std::fs::create_dir_all(to)?;
                    for entry in std::fs::read_dir(from)? {
                        let entry = entry?;
                        self.copy(&entry.path(), &to.join(entry.file_name()))?;
                    }
                    return Ok(());
                }
                std::fs::copy(from, to).map(|_| ())
            }
            Files::Remote(host) => Self::run(host, &format!("cp -RP -- {} {}", text(from), text(to)), None).map(|_| ()),
        }
    }

    /// The programs that move files to the trash of the desktop.
    const TRASH: [&'static [&'static str]; 3] = [&["gio", "trash", "--"], &["trash-put", "--"], &["kioclient", "move"]];

    /// Whether there is something to move files to the trash with.
    pub fn has_trash() -> bool {
        let there = |program: &str| std::env::var_os("PATH").iter().flat_map(std::env::split_paths).any(|folder| folder.join(program).is_file());
        cfg!(target_os = "macos") || Self::TRASH.iter().any(|command| there(command[0]))
    }

    /// Moves a file to the trash of the desktop; `Unsupported` when there is none.
    pub fn trash(&self, path: &Path) -> io::Result<()> {
        if self.is_remote() {
            return Err(io::ErrorKind::Unsupported.into());
        }
        if cfg!(target_os = "macos") {
            let name = path.file_name().unwrap_or_default();
            let bin = crate::paths::home().join(".Trash");
            let mut to = bin.join(name);
            let mut number = 1;
            while to.exists() {
                number += 1;
                to = bin.join(format!("{} {number}", name.to_string_lossy()));
            }
            return std::fs::rename(path, to);
        }
        for command in Self::TRASH {
            let mut run = Command::new(command[0]);
            run.args(&command[1..]).arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            if command[0] == "kioclient" {
                run.arg("trash:/");
            }
            if run.status().is_ok_and(|s| s.success()) {
                return Ok(());
            }
        }
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn delete(&self, path: &Path) -> io::Result<()> {
        match self {
            Files::Local => {
                if std::fs::symlink_metadata(path)?.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) }
            }
            Files::Remote(host) => Self::run(host, &format!("rm -rf -- {}", text(path)), None).map(|_| ()),
        }
    }

    /// A program to be run where the files are, in `folder`.
    pub fn command(&self, program: &str, args: &[&str], folder: &Path) -> Command {
        match self {
            Files::Local => {
                let mut command = Command::new(program);
                command.args(args).current_dir(folder);
                command
            }
            Files::Remote(host) => {
                let words: Vec<String> = std::iter::once(program).chain(args.iter().copied()).map(quote).collect();
                // Through a login shell, whose profile knows where programs are.
                let script = format!("cd -- {} && exec {}", text(folder), words.join(" "));
                let mut command = host.ssh();
                command.arg(&host.destination).arg(format!("exec \"${{SHELL:-sh}}\" -lc {}", quote(&script)));
                command
            }
        }
    }
}

/// Reads a folder; nothing when there is more in it than `most`.
fn list_local(path: &Path, times: bool, most: usize) -> io::Result<Option<Vec<Entry>>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        if out.len() == most {
            return Ok(None);
        }
        let kind = entry.file_type()?;
        // What a link leads to is what it is; one that leads nowhere is a file.
        let (is_dir, is_other) = if kind.is_symlink() {
            std::fs::metadata(entry.path()).map_or((false, false), |m| (m.is_dir(), !m.is_dir() && !m.is_file()))
        } else {
            (kind.is_dir(), !kind.is_dir() && !kind.is_file())
        };
        let modified = if times { std::fs::metadata(entry.path()).ok().and_then(|m| m.modified().ok()) } else { None };
        out.push(Entry { name: entry.file_name().to_string_lossy().into_owned(), is_dir, is_link: kind.is_symlink(), is_other, modified });
    }
    Ok(Some(out))
}

/// `dl1700000000/name`: a folder that is a link, when it was changed, and how it is called.
fn remote_entry(line: &str) -> Option<Entry> {
    let (about, name) = line.split_once('/')?;
    let mut letters = about.chars();
    let (kind, link) = (letters.next()?, letters.next()?);
    let modified = letters.as_str().parse::<u64>().ok().map(|s| UNIX_EPOCH + Duration::from_secs(s));
    Some(Entry { name: name.to_string(), is_dir: kind == 'd', is_link: link == 'l', is_other: kind == 'o', modified })
}

fn writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return true };
    // SAFETY: the path is a valid C string for the call.
    unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_quoted_for_a_shell() {
        assert_eq!(quote("plain/path.rs"), "plain/path.rs");
        assert_eq!(quote("with space"), "'with space'");
        assert_eq!(quote("it's"), "'it'\\''s'");
        assert_eq!(quote(""), "''");
        assert_eq!(quote("$(rm)"), "'$(rm)'");
    }

    #[test]
    fn folders_elsewhere_are_listed_by_lines() {
        assert_eq!(remote_entry("dl/a b"), Some(Entry { name: "a b".into(), is_dir: true, is_link: true, ..Entry::default() }));
        let time = Some(UNIX_EPOCH + Duration::from_secs(17));
        assert_eq!(remote_entry("f-17/x/y"), Some(Entry { name: "x/y".into(), modified: time, ..Entry::default() }));
        assert!(remote_entry("o-/pipe").unwrap().is_other);
        assert_eq!(remote_entry("nonsense"), None);
    }

    #[test]
    fn local_files_are_written_listed_and_moved() {
        let root = std::env::temp_dir().join(format!("ttycode-files-{}", std::process::id()));
        let files = Files::Local;
        files.write(&root.join("a/b.txt"), b"hi").unwrap();
        assert_eq!(files.read(&root.join("a/b.txt")).unwrap(), b"hi");
        assert!(files.list(&root).unwrap()[0].is_dir);
        files.copy(&root.join("a"), &root.join("c")).unwrap();
        files.rename(&root.join("c/b.txt"), &root.join("d/e.txt")).unwrap();
        assert_eq!(files.meta(&root.join("d/e.txt")).unwrap().size, 2);
        // A link is copied as one, also when it leads back to where it is.
        std::os::unix::fs::symlink("..", root.join("a/up")).unwrap();
        files.copy(&root.join("a"), &root.join("f")).unwrap();
        assert!(files.list(&root.join("f")).unwrap().iter().any(|e| e.name == "up" && e.is_link && e.is_dir));
        files.delete(&root).unwrap();
        assert!(!files.exists(&root));
    }
}
