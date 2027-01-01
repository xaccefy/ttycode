//! Help with JSON, style sheets and HTML that needs no other program. It is a language server like
//! any other, but for running on a thread of this one: the original brings its own along, which
//! are written for Node and take 50 MB each.

pub mod color;
pub mod json;
pub mod schemas;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use serde_json::{Value, json};

use super::Incoming;

/// The languages there is help for, by the server that gives it.
pub const SERVERS: &[(&str, &[&str])] = &[("json", &["json", "jsonc"])];

/// Stands in the place of a program.
pub const PROGRAM: &str = "(built in)";

/// Problems are looked for once nobody has typed for so long.
const PAUSE: Duration = Duration::from_millis(300);
/// Longer texts get no help but colors.
const LONGEST: usize = 8 << 20;

/// The text of a file, with what it takes to find places in it.
pub struct Text {
    pub language: String,
    pub path: Option<PathBuf>,
    pub text: String,
    lines: Vec<usize>,
}

impl Text {
    pub fn new(language: &str, path: Option<PathBuf>, text: String) -> Text {
        let mut out = Text { language: language.into(), path, text, lines: Vec::new() };
        out.count_lines();
        out
    }

    fn count_lines(&mut self) {
        self.lines.clear();
        self.lines.push(0);
        self.lines.extend(self.text.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(at, _)| at + 1));
    }

    /// The byte a place of the protocol stands for.
    pub fn offset(&self, position: &Value) -> usize {
        let line = position["line"].as_u64().unwrap_or(0) as usize;
        let Some(start) = self.lines.get(line).copied() else { return self.text.len() };
        let end = self.lines.get(line + 1).map_or(self.text.len(), |next| next - 1);
        let mut units = position["character"].as_u64().unwrap_or(0) as usize;
        for (at, c) in self.text[start..end].char_indices() {
            if units < c.len_utf16() {
                return start + at;
            }
            units -= c.len_utf16();
        }
        end
    }

    pub fn line_of(&self, at: usize) -> usize {
        self.lines.partition_point(|start| *start <= at) - 1
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.lines.get(line).copied().unwrap_or(self.text.len())
    }

    pub fn position(&self, at: usize) -> Value {
        let at = at.min(self.text.len());
        let line = self.line_of(at);
        json!({"line": line, "character": self.text[self.lines[line]..at].encode_utf16().count()})
    }

    pub fn range(&self, range: Range<usize>) -> Value {
        json!({"start": self.position(range.start), "end": self.position(range.end)})
    }

    fn change(&mut self, change: &Value) {
        let new = change["text"].as_str().unwrap_or_default();
        if change["range"].is_object() {
            let (from, to) = (self.offset(&change["range"]["start"]), self.offset(&change["range"]["end"]));
            self.text.replace_range(from..to.max(from), new);
        } else {
            self.text = new.to_string();
        }
        self.count_lines();
    }
}

/// A problem as the protocol has it.
pub fn problem(text: &Text, range: Range<usize>, severity: u8, code: Value, source: &str, message: &str) -> Value {
    json!({"range": text.range(range), "severity": severity, "code": code, "source": source, "message": message})
}

/// The indentation and the line breaks to write with, as asked for with a request.
pub struct Style {
    pub unit: String,
}

impl Style {
    fn read(options: &Value) -> Style {
        let size = options["tabSize"].as_u64().unwrap_or(4) as usize;
        Style { unit: if options["insertSpaces"] == false { "\t".into() } else { " ".repeat(size) } }
    }
}

struct Server<T> {
    tell: T,
    texts: BTreeMap<String, Text>,
    /// Files that changed since problems were looked for in them.
    changed: BTreeSet<String>,
    schemas: schemas::Schemas,
    /// The settings of the languages.
    settings: Value,
}

fn capabilities() -> Value {
    json!({
        "textDocumentSync": {"openClose": true, "change": 2},
        "completionProvider": {"triggerCharacters": ["\"", ":"]},
        "hoverProvider": true,
        "documentSymbolProvider": true,
        "documentFormattingProvider": true,
        "documentRangeFormattingProvider": true,
    })
}

impl<T: Fn(Incoming)> Server<T> {
    fn send(&self, message: Value) {
        (self.tell)(Incoming::Message(message));
    }

    fn answer(&mut self, method: &str, params: &Value) -> Value {
        if method == "initialize" {
            return json!({"capabilities": capabilities()});
        }
        let Some(text) = self.texts.get(params["textDocument"]["uri"].as_str().unwrap_or_default()).filter(|t| t.text.len() <= LONGEST) else { return Value::Null };
        let at = text.offset(&params["position"]);
        match method {
            "textDocument/completion" => json::complete(text, at, self.schemas.of(text)),
            "textDocument/hover" => json::hover(text, at, self.schemas.of(text)),
            "textDocument/documentSymbol" => json::symbols(text),
            "textDocument/formatting" | "textDocument/rangeFormatting" if self.settings["json"]["format"]["enable"] == false => Value::Null,
            "textDocument/formatting" | "textDocument/rangeFormatting" => {
                let range = if params["range"].is_object() { text.offset(&params["range"]["start"])..text.offset(&params["range"]["end"]) } else { 0..text.text.len() };
                json::format(text, range, &Style::read(&params["options"]))
            }
            _ => Value::Null,
        }
    }

    fn hear(&mut self, method: &str, params: &Value) {
        let document = &params["textDocument"];
        let uri = document["uri"].as_str().unwrap_or_default().to_string();
        match method {
            "textDocument/didOpen" => {
                let text = Text::new(document["languageId"].as_str().unwrap_or_default(), super::path_of(&uri), document["text"].as_str().unwrap_or_default().into());
                self.texts.insert(uri.clone(), text);
                self.look(&uri);
            }
            "textDocument/didChange" => {
                if let Some(text) = self.texts.get_mut(&uri) {
                    params["contentChanges"].as_array().into_iter().flatten().for_each(|change| text.change(change));
                    self.changed.insert(uri);
                }
            }
            "workspace/didChangeConfiguration" => {
                self.settings = params["settings"].clone();
                let own = &self.settings["json"];
                self.schemas.fetching = own["schemaDownload"]["enable"] != false;
                self.schemas.own = own["schemas"].clone();
                self.changed.extend(self.texts.keys().cloned());
            }
            "textDocument/didClose" => {
                self.texts.remove(&uri);
                self.changed.remove(&uri);
                self.send(json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "diagnostics": []}}));
            }
            _ => {}
        }
    }

    /// Looks for problems in a file and tells of them.
    fn look(&mut self, uri: &str) {
        let Some(text) = self.texts.get(uri).filter(|t| t.text.len() <= LONGEST) else { return };
        let quiet = self.settings["json"]["validate"]["enable"] == false;
        let problems = if quiet { Vec::new() } else { json::problems(text, self.schemas.of(text)) };
        self.send(json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "diagnostics": problems}}));
    }

    fn run(&mut self, messages: &Receiver<Value>) {
        loop {
            let idle = self.changed.is_empty() && !self.schemas.waiting();
            let message = if idle { messages.recv().map_err(|_| RecvTimeoutError::Disconnected) } else { messages.recv_timeout(PAUSE) };
            let message = match message {
                Ok(message) => message,
                Err(RecvTimeoutError::Timeout) => {
                    if self.schemas.take() {
                        self.changed.extend(self.texts.keys().cloned());
                    }
                    std::mem::take(&mut self.changed).iter().for_each(|uri| self.look(uri));
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            };
            let Some(method) = message["method"].as_str() else { continue };
            match message.get("id") {
                Some(id) => {
                    let result = self.answer(method, &message["params"]);
                    self.send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
                }
                None if method == "exit" => return,
                None => self.hear(method, &message["params"]),
            }
        }
    }
}

/// Serves until the other end goes away.
pub fn serve(messages: &Receiver<Value>, tell: impl Fn(Incoming)) {
    Server { tell, texts: BTreeMap::new(), changed: BTreeSet::new(), schemas: schemas::Schemas::default(), settings: Value::Null }.run(messages);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_counted_in_utf16() {
        let mut text = Text::new("json", None, "a😀b\nc\n".into());
        assert_eq!(text.offset(&json!({"line": 0, "character": 3})), 5);
        assert_eq!(text.offset(&json!({"line": 0, "character": 99})), 6);
        assert_eq!(text.position(7), json!({"line": 1, "character": 0}));
        text.change(&json!({"range": {"start": {"line": 0, "character": 1}, "end": {"line": 1, "character": 0}}, "text": "-"}));
        assert_eq!(text.text, "a-c\n");
        assert_eq!(text.position(4), json!({"line": 1, "character": 0}));
    }

    #[test]
    fn it_answers_like_any_server() {
        let (to, from) = std::sync::mpsc::channel();
        let (out, said) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            serve(&from, |m| {
                if let Incoming::Message(m) = m {
                    out.send(m).unwrap();
                }
            });
        });
        to.send(json!({"id": 1, "method": "initialize", "params": {}})).unwrap();
        assert_eq!(said.recv().unwrap()["result"]["capabilities"]["hoverProvider"], true);
        let uri = "file:///none/a.json";
        to.send(json!({"method": "textDocument/didOpen", "params": {"textDocument": {"uri": uri, "languageId": "json", "text": "{\"a\": }"}}})).unwrap();
        assert_eq!(said.recv().unwrap()["params"]["diagnostics"][0]["message"], "Value expected");
        to.send(json!({"method": "textDocument/didChange", "params": {"textDocument": {"uri": uri}, "contentChanges": [{"range": {"start": {"line": 0, "character": 6}, "end": {"line": 0, "character": 6}}, "text": "1"}]}})).unwrap();
        assert_eq!(said.recv().unwrap()["params"]["diagnostics"], json!([]));
        to.send(json!({"method": "exit"})).unwrap();
        server.join().unwrap();
    }
}
