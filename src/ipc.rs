//! How `ttycode` on a command line talks to windows that are open: one line of JSON each way, over a
//! socket every window has. The requests are those of the original.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenFile {
    pub path: PathBuf,
    /// Counted from one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Request {
    pub files: Vec<OpenFile>,
    pub folders: Vec<PathBuf>,
    pub add: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub wait: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub diff: Vec<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
    /// Look at the live theme file again.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub theme: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transparency: Option<bool>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub shutdown: bool,
    /// Something to be asked for in the window, such as a password for git.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ask: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Answer {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
}

/// Answers whoever sent a request. Dropped without an answer, the other side hears that it
/// worked.
pub struct Reply {
    stream: Option<UnixStream>,
}

impl Reply {
    pub fn done(mut self) {
        self.send(&Answer { ok: true, error: None, text: None });
    }

    pub fn say(mut self, text: &str) {
        self.send(&Answer { ok: true, error: None, text: Some(text.to_string()) });
    }

    pub fn refuse(mut self, error: &str) {
        self.send(&Answer { ok: false, error: Some(error.to_string()), text: None });
    }

    fn send(&mut self, answer: &Answer) {
        if let Some(mut stream) = self.stream.take() {
            let text = serde_json::to_string(answer).unwrap_or_default() + "\n";
            let _ = stream.write_all(text.as_bytes());
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        self.send(&Answer { ok: true, error: None, text: None });
    }
}

/// The socket of this window; gone from the disk when dropped.
pub struct Listener {
    pub path: PathBuf,
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Opens the socket of this window and calls `each` with every request.
pub fn listen(each: impl Fn(Request, Reply) + Send + 'static) -> std::io::Result<Listener> {
    listen_as('w', each)
}

/// The same for what is not a window: its socket begins with another letter.
pub fn listen_as(kind: char, each: impl Fn(Request, Reply) + Send + 'static) -> std::io::Result<Listener> {
    use std::os::unix::fs::PermissionsExt;
    let folder = crate::paths::ipc_dir();
    std::fs::create_dir_all(&folder)?;
    // Whoever can write here can have files opened: nobody else should.
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700))?;
    let path = folder.join(format!("{kind}{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    std::thread::Builder::new().name("ipc".into()).stack_size(256 << 10).spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut line = String::new();
            let Ok(copy) = stream.try_clone() else { continue };
            if BufReader::new(copy).read_line(&mut line).is_err() {
                continue;
            }
            let reply = Reply { stream: Some(stream) };
            match serde_json::from_str(&line) {
                Ok(request) => each(request, reply),
                Err(error) => reply.refuse(&format!("bad request: {error}")),
            }
        }
    })?;
    Ok(Listener { path })
}

/// The window this command line belongs to, if it runs in the terminal of one.
pub fn own_window() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("TTYCODE_IPC")?);
    std::fs::metadata(&path).ok().filter(|m| m.file_type().is_socket()).map(|_| path)
}

/// The sockets of all windows.
pub fn windows() -> Vec<PathBuf> {
    sockets('w')
}

/// The sockets of one kind; those nobody listens on any more are cleared away.
pub fn sockets(kind: char) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(crate::paths::ipc_dir())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "sock") && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(kind)))
        .filter(|p| {
            let alive = UnixStream::connect(p).is_ok();
            if !alive {
                let _ = std::fs::remove_file(p);
            }
            alive
        })
        .collect();
    out.sort();
    out
}

/// Sends a request to a window and waits for its answer, without limit when `timeout` is `None`.
pub fn send(socket: &Path, request: &Request, timeout: Option<Duration>) -> Result<Option<String>, String> {
    let mut stream = UnixStream::connect(socket).map_err(|e| e.to_string())?;
    let _ = stream.set_read_timeout(timeout);
    let text = serde_json::to_string(request).map_err(|e| e.to_string())? + "\n";
    stream.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    let mut line = String::new();
    match BufReader::new(stream).read_line(&mut line) {
        Ok(0) => Err("the window went away".into()),
        Ok(_) => match serde_json::from_str::<Answer>(&line) {
            Ok(Answer { ok: true, text, .. }) => Ok(text),
            Ok(answer) => Err(answer.error.unwrap_or_else(|| "the window refused".into())),
            Err(_) => Err("the window sent something unreadable".into()),
        },
        Err(_) => Err("the ttycode window did not answer".into()),
    }
}

/// Reads `file:line:column`. A file that has such a name wins.
pub fn parse_goto(argument: &str) -> OpenFile {
    let plain = OpenFile { path: argument.into(), ..OpenFile::default() };
    if Path::new(argument).exists() {
        return plain;
    }
    let mut parts = argument.rsplitn(3, ':');
    let number = |part: Option<&str>| part.and_then(|p| p.parse::<usize>().ok());
    let (last, middle, first) = (parts.next(), parts.next(), parts.next());
    match (number(last), number(middle), middle, first) {
        (Some(column), Some(line), _, Some(path)) => OpenFile { path: path.into(), line: Some(line), column: Some(column) },
        (Some(line), None, Some(_), _) => {
            let end = argument.rfind(':').unwrap_or(argument.len());
            OpenFile { path: argument[..end].into(), line: Some(line), column: Some(1) }
        }
        (Some(line), Some(_), Some(path), None) => OpenFile { path: path.into(), line: Some(line), column: Some(1) },
        _ => plain,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_read_from_the_end() {
        let file = |path: &str, line, column| OpenFile { path: path.into(), line, column };
        assert_eq!(parse_goto("a.rs"), file("a.rs", None, None));
        assert_eq!(parse_goto("a.rs:12"), file("a.rs", Some(12), Some(1)));
        assert_eq!(parse_goto("a.rs:12:5"), file("a.rs", Some(12), Some(5)));
        assert_eq!(parse_goto("a:b.rs:12:5"), file("a:b.rs", Some(12), Some(5)));
        assert_eq!(parse_goto("a:b"), file("a:b", None, None));
    }

    #[test]
    fn requests_look_like_those_of_the_original() {
        let request = Request { files: vec![OpenFile { path: "/a".into(), line: Some(1), column: None }], ..Request::default() };
        assert_eq!(serde_json::to_string(&request).unwrap(), r#"{"files":[{"path":"/a","line":1}],"folders":[],"add":false}"#);
        let read: Request = serde_json::from_str(r#"{"files":[],"folders":["/x"],"add":true,"wait":true}"#).unwrap();
        assert!(read.add && read.wait);
    }
}
