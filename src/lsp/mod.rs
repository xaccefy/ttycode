//! A client for language servers: starts them, frames messages, and matches answers to requests.
//! What the messages mean is the business of `workbench::language`.

pub mod inside;
pub mod servers;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{Sender, channel};

use serde_json::{Value, json};

use crate::files::Files;
use crate::text::Buffer;
use servers::Server;

/// What to do with the answer to a request.
pub type Then<A> = Box<dyn FnOnce(&mut A, Result<Value, String>)>;

/// What comes from a server, by the thread that reads it.
pub enum Incoming {
    Message(Value),
    /// A line it wrote to its error output.
    Log(String),
    Ended(Option<i32>),
}

/// The way to a server: to a program, or to a thread of this one.
enum Pipe {
    Program(Sender<Vec<u8>>),
    Inside(Sender<Value>),
}

pub struct Client<A> {
    pub id: u32,
    pub server: Server,
    pub root: PathBuf,
    child: Option<Child>,
    writer: Pipe,
    next: i64,
    pending: HashMap<i64, Then<A>>,
    pub capabilities: Value,
    pub ready: bool,
    /// Messages for after it is ready.
    waiting: Vec<Value>,
    /// Work it told of, by token: what it says at the moment.
    pub progress: Vec<(String, String)>,
    /// Registered later than at the start, by method.
    pub registered: HashMap<String, Vec<(String, Value)>>,
    /// The settings it was told last, as one number.
    settings: u64,
}

/// Writes every message to the file `TTYCODE_TRACE` names, for finding out who is wrong.
fn trace(direction: &str, message: &str) {
    use std::sync::LazyLock;
    static FILE: LazyLock<Option<std::path::PathBuf>> = LazyLock::new(|| std::env::var_os("TTYCODE_TRACE").map(Into::into));
    if let Some(path) = &*FILE
        && let Ok(mut file) = std::fs::OpenOptions::new().append(true).create(true).open(path)
    {
        let _ = file.write_all(format!("{direction} {message}\n").as_bytes());
    }
}

fn frame(message: &Value) -> Vec<u8> {
    let body = message.to_string();
    trace(">", &body);
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body.as_bytes());
    out
}

/// Reads one message; `None` at the end.
fn read_message(from: &mut impl BufRead) -> Option<Value> {
    let mut length = 0usize;
    loop {
        let mut line = String::new();
        if from.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            if length == 0 {
                continue;
            }
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().ok()?;
        }
    }
    let mut body = vec![0; length];
    from.read_exact(&mut body).ok()?;
    trace("<", &String::from_utf8_lossy(&body));
    Some(serde_json::from_slice(&body).unwrap_or(Value::Null))
}

impl<A: 'static> Client<A> {
    /// Starts the server that is built in.
    fn start_inside(id: u32, server: Server, root: PathBuf, tell: impl Fn(Incoming) + Send + 'static) -> Result<Client<A>, String> {
        let (writer, messages) = channel::<Value>();
        let run = move || inside::serve(&messages, tell);
        std::thread::Builder::new().name("help".into()).stack_size(2 << 20).spawn(run).map_err(|e| e.to_string())?;
        Ok(Client { id, server, root, child: None, writer: Pipe::Inside(writer), next: 0, pending: HashMap::new(), capabilities: Value::Null, ready: false, waiting: Vec::new(), progress: Vec::new(), registered: HashMap::new(), settings: 0 })
    }

    /// Starts a server; `tell` is called with everything it sends, on another thread.
    pub fn start(id: u32, server: Server, root: PathBuf, files: &Files, env: &[(String, String)], tell: impl Fn(Incoming) + Send + Clone + 'static) -> Result<Client<A>, String> {
        if server.command[0] == inside::PROGRAM {
            return Client::start_inside(id, server, root, tell);
        }
        let args: Vec<&str> = server.command[1..].iter().map(String::as_str).collect();
        let mut command = files.command(&server.command[0], &args, &root);
        command.envs(env.iter().map(|(k, v)| (k, v)));
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        crate::git::detach(&mut command);
        let mut child = command.spawn().map_err(|e| format!("could not start {}: {e}", server.command[0]))?;
        let (Some(mut stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else { return Err("no pipes".into()) };
        let (writer, bytes) = channel::<Vec<u8>>();
        let spawn = |name: &str, run: Box<dyn FnOnce() + Send>| {
            let _ = std::thread::Builder::new().name(name.into()).stack_size(512 << 10).spawn(run);
        };
        spawn(
            "server input",
            Box::new(move || {
                while let Ok(bytes) = bytes.recv() {
                    if stdin.write_all(&bytes).and_then(|()| stdin.flush()).is_err() {
                        break;
                    }
                }
            }),
        );
        let told = tell.clone();
        spawn(
            "server output",
            Box::new(move || {
                let mut from = BufReader::with_capacity(64 << 10, stdout);
                while let Some(message) = read_message(&mut from) {
                    told(Incoming::Message(message));
                }
                told(Incoming::Ended(None));
            }),
        );
        spawn(
            "server errors",
            Box::new(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    tell(Incoming::Log(line));
                }
            }),
        );
        Ok(Client { id, server, root, child: Some(child), writer: Pipe::Program(writer), next: 0, pending: HashMap::new(), capabilities: Value::Null, ready: false, waiting: Vec::new(), progress: Vec::new(), registered: HashMap::new(), settings: 0 })
    }

    fn send(&mut self, message: Value) {
        let now = self.ready || matches!(message["method"].as_str(), Some("initialize" | "exit") | None);
        if now {
            match &self.writer {
                Pipe::Program(writer) => drop(writer.send(frame(&message))),
                Pipe::Inside(writer) => drop(writer.send(message)),
            }
        } else {
            self.waiting.push(message);
        }
    }

    /// Sends a request. Returns its number, for taking it back.
    pub fn request(&mut self, method: &str, params: Value, then: impl FnOnce(&mut A, Result<Value, String>) + 'static) -> i64 {
        self.next += 1;
        self.pending.insert(self.next, Box::new(then));
        self.send(json!({"jsonrpc": "2.0", "id": self.next, "method": method, "params": params}));
        self.next
    }

    pub fn cancel(&mut self, id: i64) {
        if self.pending.remove(&id).is_some() {
            self.waiting.retain(|m| m["id"] != id);
            self.notify("$/cancelRequest", json!({"id": id}));
        }
    }

    pub fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    pub fn answer(&mut self, id: Value, result: Value) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    pub fn refuse(&mut self, id: Value, message: &str) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": message}}));
    }

    /// Takes the function that waits for an answer.
    pub fn take(&mut self, id: &Value) -> Option<Then<A>> {
        self.pending.remove(&id.as_i64()?)
    }

    /// The server answered the first request: everything held back goes out.
    pub fn initialized(&mut self, capabilities: Value) {
        self.capabilities = capabilities;
        self.ready = true;
        self.notify("initialized", json!({}));
        for message in std::mem::take(&mut self.waiting) {
            self.send(message);
        }
    }

    /// Tells the server its settings, unless it knows them. `watched` are others it wants to hear of.
    pub fn configure(&mut self, settings: Value, watched: &[Value]) {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::hash::DefaultHasher::new();
        (settings.to_string(), watched.iter().map(Value::to_string).collect::<Vec<_>>()).hash(&mut hasher);
        let number = hasher.finish();
        if std::mem::replace(&mut self.settings, number) != number {
            self.notify("workspace/didChangeConfiguration", json!({"settings": settings}));
        }
    }

    /// Whether the server can do something, by the name of the capability.
    pub fn can(&self, capability: &str) -> bool {
        match &self.capabilities[capability] {
            Value::Null | Value::Bool(false) => self.registered.contains_key(capability),
            _ => true,
        }
    }

    /// Asks the server to end, and makes sure it does.
    pub fn stop(&mut self) {
        if self.ready {
            self.request("shutdown", Value::Null, |_, _| {});
            self.notify("exit", Value::Null);
        }
        if let Some(mut child) = self.child.take() {
            std::thread::spawn(move || {
                for _ in 0..20 {
                    if !matches!(child.try_wait(), Ok(None)) {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                let _ = child.kill();
                let _ = child.wait();
            });
        }
    }

    /// How it ended, if it did.
    pub fn exit_code(&mut self) -> Option<i32> {
        self.child.as_mut()?.wait().ok()?.code()
    }
}

impl<A> Drop for Client<A> {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

// Places.

pub fn uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for part in path.components() {
        if let std::path::Component::Normal(name) = part {
            out.push('/');
            out.push_str(&crate::web::escape(&name.to_string_lossy()));
        }
    }
    if out.len() == 7 {
        out.push('/');
    }
    out
}

pub fn path_of(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = &rest[rest.find('/')?..];
    Some(PathBuf::from(crate::web::unescape(rest)))
}

/// A place in a buffer as the protocol has it: line and UTF-16 units.
pub fn position(buffer: &Buffer, at: usize) -> Value {
    json!({"line": buffer.line_of(at), "character": buffer.utf16_column(at)})
}

pub fn range(buffer: &Buffer, range: &std::ops::Range<usize>) -> Value {
    json!({"start": position(buffer, range.start), "end": position(buffer, range.end)})
}

pub fn offset(buffer: &Buffer, position: &Value) -> usize {
    let number = |key: &str| position[key].as_u64().unwrap_or(0) as usize;
    buffer.offset_utf16(number("line"), number("character"))
}

pub fn offsets(buffer: &Buffer, range: &Value) -> std::ops::Range<usize> {
    let (start, end) = (offset(buffer, &range["start"]), offset(buffer, &range["end"]));
    start.min(end)..end.max(start)
}

/// Line and column of a place, for files that are not open.
pub fn line_column(position: &Value) -> (usize, usize) {
    (position["line"].as_u64().unwrap_or(0) as usize, position["character"].as_u64().unwrap_or(0) as usize)
}

/// What this client can do, as told to servers.
pub fn client_capabilities() -> Value {
    let dynamic = json!({"dynamicRegistration": true});
    let kinds: Vec<u32> = (1..=26).collect();
    let items: Vec<u32> = (1..=25).collect();
    json!({
        "workspace": {
            "applyEdit": true,
            "workspaceEdit": {"documentChanges": true, "resourceOperations": ["create", "rename", "delete"], "failureHandling": "abort"},
            "didChangeConfiguration": dynamic,
            "didChangeWatchedFiles": {"dynamicRegistration": true, "relativePatternSupport": true},
            "symbol": {"symbolKind": {"valueSet": kinds}, "resolveSupport": {"properties": ["location.range"]}},
            "executeCommand": dynamic,
            "workspaceFolders": true,
            "configuration": true,
            "semanticTokens": {"refreshSupport": true},
            "codeLens": {"refreshSupport": true},
            "inlayHint": {"refreshSupport": true},
            "diagnostics": {"refreshSupport": true},
            "fileOperations": {"didCreate": true, "didRename": true, "didDelete": true, "willRename": true}
        },
        "textDocument": {
            "synchronization": {"dynamicRegistration": true, "didSave": true, "willSave": false},
            "publishDiagnostics": {"relatedInformation": true, "tagSupport": {"valueSet": [1, 2]}, "versionSupport": true, "codeDescriptionSupport": true, "dataSupport": true},
            "diagnostic": {"dynamicRegistration": true, "relatedDocumentSupport": false, "relatedInformation": true, "tagSupport": {"valueSet": [1, 2]}, "codeDescriptionSupport": true, "dataSupport": true},
            "completion": {
                "dynamicRegistration": true,
                "contextSupport": true,
                "insertTextMode": 2,
                "completionItem": {
                    "snippetSupport": true, "commitCharactersSupport": true, "documentationFormat": ["markdown", "plaintext"], "deprecatedSupport": true, "preselectSupport": true,
                    "tagSupport": {"valueSet": [1]}, "insertReplaceSupport": true, "labelDetailsSupport": true,
                    "resolveSupport": {"properties": ["documentation", "detail", "additionalTextEdits"]},
                    "insertTextModeSupport": {"valueSet": [1, 2]}
                },
                "completionItemKind": {"valueSet": items},
                "completionList": {"itemDefaults": ["commitCharacters", "editRange", "insertTextFormat", "insertTextMode", "data"]}
            },
            "hover": {"dynamicRegistration": true, "contentFormat": ["markdown", "plaintext"]},
            "signatureHelp": {"dynamicRegistration": true, "contextSupport": true, "signatureInformation": {"documentationFormat": ["markdown", "plaintext"], "parameterInformation": {"labelOffsetSupport": true}, "activeParameterSupport": true}},
            "definition": {"dynamicRegistration": true, "linkSupport": true},
            "typeDefinition": {"dynamicRegistration": true, "linkSupport": true},
            "implementation": {"dynamicRegistration": true, "linkSupport": true},
            "declaration": {"dynamicRegistration": true, "linkSupport": true},
            "references": dynamic,
            "callHierarchy": dynamic,
            "typeHierarchy": dynamic,
            "documentHighlight": dynamic,
            "documentSymbol": {"dynamicRegistration": true, "symbolKind": {"valueSet": kinds}, "hierarchicalDocumentSymbolSupport": true, "tagSupport": {"valueSet": [1]}},
            "codeAction": {
                "dynamicRegistration": true, "isPreferredSupport": true, "disabledSupport": true, "dataSupport": true, "resolveSupport": {"properties": ["edit"]}, "honorsChangeAnnotations": false,
                "codeActionLiteralSupport": {"codeActionKind": {"valueSet": ["", "quickfix", "refactor", "refactor.extract", "refactor.inline", "refactor.rewrite", "source", "source.organizeImports", "source.fixAll"]}}
            },
            "codeLens": dynamic,
            "formatting": dynamic,
            "rangeFormatting": dynamic,
            "onTypeFormatting": dynamic,
            "rename": {"dynamicRegistration": true, "prepareSupport": true, "prepareSupportDefaultBehavior": 1},
            "documentLink": dynamic,
            "foldingRange": {"dynamicRegistration": true, "lineFoldingOnly": true},
            "selectionRange": dynamic,
            "inlayHint": {"dynamicRegistration": true},
            "semanticTokens": {
                "dynamicRegistration": true,
                "requests": {"range": true, "full": {"delta": false}},
                "tokenTypes": ["namespace", "type", "class", "enum", "interface", "struct", "typeParameter", "parameter", "variable", "property", "enumMember", "event", "function", "method", "macro", "keyword", "modifier", "comment", "string", "number", "regexp", "operator", "decorator"],
                "tokenModifiers": ["declaration", "definition", "readonly", "static", "deprecated", "abstract", "async", "modification", "documentation", "defaultLibrary"],
                "formats": ["relative"], "overlappingTokenSupport": false, "multilineTokenSupport": false, "augmentsSyntaxTokens": true
            }
        },
        "window": {"workDoneProgress": true, "showMessage": {"messageActionItem": {"additionalPropertiesSupport": false}}, "showDocument": {"support": true}},
        "general": {"positionEncodings": ["utf-16"], "markdown": {"parser": "pulldown-cmark"}},
        // The server of TypeScript itself tells more about a type when it is asked for it.
        "experimental": {"hoverVerbosityLevel": true}
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_framed_and_read_back() {
        let mut bytes = frame(&json!({"a": "é"}));
        bytes.extend(b"content-length: 2\r\nContent-Type: x\r\n\r\n{}");
        let mut from = BufReader::new(&bytes[..]);
        assert_eq!(read_message(&mut from), Some(json!({"a": "é"})));
        assert_eq!(read_message(&mut from), Some(json!({})));
        assert_eq!(read_message(&mut from), None);
    }

    #[test]
    fn paths_become_addresses_and_back() {
        let path = Path::new("/home/a b/ö#1.rs");
        assert_eq!(uri(path), "file:///home/a%20b/%C3%B6%231.rs");
        assert_eq!(path_of(&uri(path)).as_deref(), Some(path));
        assert_eq!(path_of("untitled:x"), None);
    }

    #[test]
    fn places_count_utf16_units() {
        let buffer = Buffer::new("a😀b\nc");
        assert_eq!(position(&buffer, 2), json!({"line": 0, "character": 3}));
        assert_eq!(offset(&buffer, &json!({"line": 0, "character": 3})), 2);
        assert_eq!(offsets(&buffer, &json!({"start": {"line": 0, "character": 1}, "end": {"line": 1, "character": 1}})), 1..5);
    }
}
