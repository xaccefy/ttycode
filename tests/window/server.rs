//! A small language server for the tests, so that they do not depend on what is installed. The test
//! program is one itself when `TOY_SERVER` names a file for it to write down what it is told.
//!
//! It serves a language of its own. `def NAME` begins a function and `class NAME < OTHER` a type;
//! what is indented below belongs to it, and a name anywhere else is a use of it. `fixme` is a
//! problem that can be fixed.

use std::collections::BTreeMap;
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::Place;

/// The line for a shell that starts it.
pub fn command(place: &Place) -> String {
    let own = std::env::current_exe().unwrap().display().to_string();
    format!("TOY_SERVER='{}' exec '{own}' --exact server::acts_as_a_language_server --nocapture", log(place).display())
}

/// Settings with which files that end in `.toy` are served by it, and `more` of them.
pub fn settings(place: &Place, more: &str) {
    let servers = json!({"toy": {"command": ["sh", "-c", command(place)], "languages": ["toy"]}});
    let more = if more.is_empty() { String::new() } else { format!(", {more}") };
    place.settings(&format!("{{\"ttycode.languageServers\": {servers}, \"files.associations\": {{\"*.toy\": \"toy\"}}{more}}}"));
}

/// Settings with two servers for `.toy` files that can both format them, each leaving its name.
pub fn formatting_settings(place: &Place) {
    let server = |name: &str| json!({"command": ["sh", "-c", format!("TOY_FORMATS={name} {}", command(place))], "languages": ["toy"]});
    let servers = json!({"toy": server("toy"), "other": server("other")});
    place.settings(&format!("{{\"ttycode.languageServers\": {servers}, \"files.associations\": {{\"*.toy\": \"toy\"}}}}"));
}

fn log(place: &Place) -> PathBuf {
    place.root.join("server.log")
}

/// What it was told so far: a line for each message, with the method and the parameters.
pub fn told(place: &Place) -> Vec<String> {
    std::fs::read_to_string(log(place)).unwrap_or_default().lines().map(str::to_string).collect()
}

/// Whether it was told something with all of these words in it.
pub fn heard(place: &Place, words: &[&str]) -> bool {
    told(place).iter().any(|line| words.iter().all(|w| line.contains(w)))
}

struct Server {
    log: PathBuf,
    files: BTreeMap<String, String>,
}

fn send(message: &Value) {
    let body = message.to_string();
    let mut out = std::io::stdout().lock();
    let _ = write!(out, "Content-Length: {}\r\n\r\n{body}", body.len());
    let _ = out.flush();
}

/// The words of a line with the columns they begin at.
fn words(line: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut from = None;
    for (at, c) in line.char_indices().chain([(line.len(), ' ')]) {
        match (c.is_alphanumeric() || c == '_', from) {
            (true, None) => from = Some(at),
            (false, Some(start)) => {
                out.push((start, &line[start..at]));
                from = None;
            }
            _ => {}
        }
    }
    out
}

fn range(line: usize, from: usize, to: usize) -> Value {
    json!({"start": {"line": line, "character": from}, "end": {"line": line, "character": to}})
}

/// Something that is defined: its name and kind, where that stands, and the last line that belongs
/// to it.
#[derive(Clone, Debug)]
struct Thing {
    uri: String,
    name: String,
    class: bool,
    line: usize,
    column: usize,
    last: usize,
}

impl Thing {
    fn item(&self) -> Value {
        json!({
            "name": self.name, "kind": if self.class { 5 } else { 12 }, "uri": self.uri,
            "range": {"start": {"line": self.line, "character": 0}, "end": {"line": self.last, "character": 99}},
            "selectionRange": range(self.line, self.column, self.column + self.name.len()),
        })
    }
}

impl Server {
    fn text(&self, uri: &str) -> String {
        let read = || std::fs::read_to_string(uri.strip_prefix("file://").unwrap_or(uri)).unwrap_or_default();
        self.files.get(uri).cloned().unwrap_or_else(read)
    }

    /// Every file it knows, with those beside them.
    fn all(&self) -> Vec<String> {
        let mut out: Vec<String> = self.files.keys().cloned().collect();
        for uri in self.files.keys() {
            let folder = Path::new(uri.strip_prefix("file://").unwrap_or(uri)).parent().map(Path::to_path_buf).unwrap_or_default();
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "toy")) {
                let uri = format!("file://{}", entry.path().display());
                if !out.contains(&uri) {
                    out.push(uri);
                }
            }
        }
        out.sort();
        out
    }

    fn things(&self) -> Vec<Thing> {
        let mut out: Vec<Thing> = Vec::new();
        for uri in self.all() {
            let text = self.text(&uri);
            let lines: Vec<&str> = text.lines().collect();
            for (line, content) in lines.iter().enumerate() {
                let words = words(content);
                let Some([(_, kind @ ("def" | "class")), (column, name)]) = words.get(..2).map(|w| [w[0], w[1]]) else { continue };
                let last = (line + 1..lines.len()).take_while(|l| lines[*l].starts_with(' ')).last().unwrap_or(line);
                out.push(Thing { uri: uri.clone(), name: name.into(), class: kind == "class", line, column, last });
            }
        }
        out
    }

    /// The word at a place, with its column.
    fn word(&self, params: &Value) -> Option<(usize, String)> {
        let text = self.text(params["textDocument"]["uri"].as_str()?);
        let (line, column) = (params["position"]["line"].as_u64()? as usize, params["position"]["character"].as_u64()? as usize);
        let line = text.lines().nth(line)?.to_string();
        words(&line).into_iter().find(|(from, w)| *from <= column && column <= from + w.len()).map(|(from, w)| (from, w.to_string()))
    }

    fn thing(&self, params: &Value) -> Option<Thing> {
        let (_, word) = self.word(params)?;
        self.things().into_iter().find(|t| t.name == word)
    }

    /// The functions that call `name`, or those it calls, each with where that is written.
    fn calls(&self, name: &str, incoming: bool) -> Value {
        let things = self.things();
        let mut out: BTreeMap<String, (Value, Vec<Value>)> = BTreeMap::new();
        for thing in things.iter().filter(|t| !t.class) {
            let text = self.text(&thing.uri);
            for (line, content) in text.lines().enumerate().take(thing.last + 1).skip(thing.line + 1) {
                for (column, word) in words(content) {
                    let other = if incoming { Some(thing).filter(|_| word == name) } else { things.iter().find(|t| thing.name == name && t.name == word) };
                    if let Some(other) = other {
                        out.entry(other.name.clone()).or_insert_with(|| (other.item(), Vec::new())).1.push(range(line, column, column + word.len()));
                    }
                }
            }
        }
        out.into_values().map(|(item, ranges)| if incoming { json!({"from": item, "fromRanges": ranges}) } else { json!({"to": item, "fromRanges": ranges}) }).collect()
    }

    /// The types a type comes from, or those that come from it.
    fn types(&self, name: &str, up: bool) -> Value {
        let things = self.things();
        let parent = |t: &Thing| words(self.text(&t.uri).lines().nth(t.line).unwrap_or_default()).get(2).map(|(_, w)| w.to_string());
        let own = things.iter().find(|t| t.name == name).and_then(parent);
        things.iter().filter(|t| t.class && if up { own.as_deref() == Some(&t.name) } else { parent(t).as_deref() == Some(name) }).map(Thing::item).collect()
    }

    /// Everywhere a name stands: the file, the line, and the column.
    fn uses(&self, name: &str) -> Vec<(String, usize, usize)> {
        let mut out = Vec::new();
        for uri in self.all() {
            for (line, content) in self.text(&uri).lines().enumerate() {
                out.extend(words(content).into_iter().filter(|(_, w)| *w == name).map(|(column, _)| (uri.clone(), line, column)));
            }
        }
        out
    }

    fn problems(&self, uri: &str) -> Value {
        let mut out = Vec::new();
        for (line, content) in self.text(uri).lines().enumerate() {
            for (column, _) in words(content).into_iter().filter(|(_, w)| *w == "fixme") {
                out.push(json!({"range": range(line, column, column + 5), "severity": 2, "source": "toy", "code": "T1", "message": "This wants to be fixed."}));
            }
        }
        json!(out)
    }

    fn publish(&self, uri: &str) {
        send(&json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "diagnostics": self.problems(uri)}}));
    }

    fn actions(&self, params: &Value) -> Value {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
        let only = params["context"]["only"][0].as_str().unwrap_or_default();
        let line = params["range"]["start"]["line"].as_u64().unwrap_or(0) as usize;
        let text = self.text(uri);
        let content = text.lines().nth(line).unwrap_or_default();
        let mut out = Vec::new();
        let edit = |place: Value, new: &str| json!({"changes": {uri: [{"range": place, "newText": new}]}});
        for problem in params["context"]["diagnostics"].as_array().into_iter().flatten() {
            out.push(json!({"title": "Fix it", "kind": "quickfix", "isPreferred": true, "diagnostics": [problem], "edit": edit(problem["range"].clone(), "fixed")}));
            out.push(json!({"title": "Take it away", "kind": "quickfix", "diagnostics": [problem], "edit": edit(problem["range"].clone(), "")}));
        }
        if content.contains("def ") {
            out.push(json!({"title": "Shout", "kind": "refactor.rewrite", "data": {"uri": uri, "line": line, "text": content.to_uppercase()}}));
            out.push(json!({"title": "Extract it", "kind": "refactor.extract", "disabled": {"reason": "Nothing is selected"}}));
        }
        // Imports are put in order, and what can be fixed is fixed.
        let imports: Vec<(usize, &str)> = text.lines().enumerate().filter(|(_, l)| l.starts_with("import ")).collect();
        let mut sorted: Vec<&str> = imports.iter().map(|(_, l)| *l).collect();
        sorted.sort_unstable();
        let edits: Vec<Value> = imports.iter().zip(&sorted).map(|((line, old), new)| json!({"range": range(*line, 0, old.len()), "newText": new})).collect();
        out.push(json!({"title": "Organize Imports", "kind": "source.organizeImports", "edit": {"changes": {uri: edits}}}));
        let edits: Vec<Value> = self.problems(uri).as_array().into_iter().flatten().map(|p| json!({"range": p["range"], "newText": "fixed"})).collect();
        out.push(json!({"title": "Fix all", "kind": "source.fixAll", "edit": {"changes": {uri: edits}}}));
        out.retain(|a| a["kind"].as_str().is_some_and(|k| only.is_empty() || k.starts_with(only)));
        json!(out)
    }

    /// What is defined anywhere, a few fixed ones, and the members of anything after a point.
    fn completions(&self, params: &Value) -> Value {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
        if params["context"]["triggerKind"] == 2 {
            let (line, column) = (params["position"]["line"].as_u64().unwrap_or(0) as usize, params["position"]["character"].as_u64().unwrap_or(0) as usize);
            // One member of a box is reached with brackets, which take the point away with them.
            if self.text(uri).lines().nth(line).is_some_and(|l| l.ends_with("box.")) {
                return json!([{"label": "lid", "kind": 5, "sortText": "11"},
                    {"label": "odd one", "kind": 6, "sortText": "15", "filterText": ".odd one", "textEdit": {"range": range(line, column - 1, column), "newText": "[\"odd one\"]"}}]);
            }
            return json!([{"label": "near", "kind": 5}, {"label": "far", "kind": 5, "preselect": true}]);
        }
        let mut out: Vec<Value> = Vec::new();
        for thing in self.things() {
            let mut item = json!({"label": thing.name, "kind": 3, "commitCharacters": ["("]});
            if thing.uri != uri {
                item["data"] = json!(thing.uri.rsplit('/').next().unwrap_or_default().trim_end_matches(".toy"));
            }
            out.push(item);
        }
        out.push(json!({"label": "repeat", "kind": 15, "insertTextFormat": 2, "insertText": "repeat ${1|fast,slow,never|} times$0"}));
        json!(out)
    }

    fn answer(&mut self, method: &str, params: &Value) -> Value {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or_default().to_string();
        match method {
            "initialize" => json!({"capabilities": {
                "documentFormattingProvider": std::env::var_os("TOY_FORMATS").is_some(),
                "textDocumentSync": {"openClose": true, "change": 2, "save": true},
                "completionProvider": {"resolveProvider": true, "triggerCharacters": ["."]},
                "hoverProvider": true, "definitionProvider": true, "referencesProvider": true, "callHierarchyProvider": true, "typeHierarchyProvider": true, "documentHighlightProvider": true, "documentSymbolProvider": true,
                "codeActionProvider": {"codeActionKinds": ["quickfix", "refactor", "source.organizeImports", "source.fixAll"], "resolveProvider": true},
                "codeLensProvider": {"resolveProvider": true},
                "executeCommandProvider": {"commands": ["toy.run"]},
            }}),
            "textDocument/formatting" => {
                let name = std::env::var("TOY_FORMATS").unwrap_or_default();
                json!([{"range": range(0, 0, 0), "newText": format!("{name} ")}])
            }
            "textDocument/hover" => match self.thing(params) {
                Some(thing) => {
                    let level = params["verbosityLevel"].as_u64().unwrap_or(0);
                    json!({"contents": {"kind": "markdown", "value": format!("**{}** at level {level}", thing.name)}, "canIncreaseVerbosity": level < 2})
                }
                None => Value::Null,
            },
            "textDocument/prepareCallHierarchy" | "textDocument/prepareTypeHierarchy" => self.thing(params).map_or(Value::Null, |t| json!([t.item()])),
            "callHierarchy/incomingCalls" | "callHierarchy/outgoingCalls" => self.calls(params["item"]["name"].as_str().unwrap_or_default(), method.ends_with("incomingCalls")),
            "typeHierarchy/supertypes" | "typeHierarchy/subtypes" => self.types(params["item"]["name"].as_str().unwrap_or_default(), method.ends_with("supertypes")),
            "textDocument/completion" => self.completions(params),
            "completionItem/resolve" => {
                let mut item = params.clone();
                item["detail"] = json!(format!("from {}", params["data"].as_str().unwrap_or("nowhere")));
                if let Some(file) = params["data"].as_str() {
                    // Slow, so that it is taken before all is known of it.
                    std::thread::sleep(std::time::Duration::from_millis(1500));
                    item["additionalTextEdits"] = json!([{"range": range(0, 0, 0), "newText": format!("import {file}\n")}]);
                }
                item
            }
            "textDocument/definition" => self.thing(params).map_or(Value::Null, |t| json!({"uri": t.uri, "range": t.item()["selectionRange"]})),
            "textDocument/references" => match self.word(params) {
                Some((_, word)) => self.uses(&word).into_iter().map(|(uri, line, column)| json!({"uri": uri, "range": range(line, column, column + word.len())})).collect(),
                None => Value::Null,
            },
            "textDocument/documentHighlight" => match (self.thing(params), self.word(params)) {
                (Some(thing), Some((_, word))) => {
                    let here = self.uses(&word).into_iter().filter(|(of, ..)| *of == uri);
                    here.map(|(uri, line, column)| json!({"range": range(line, column, column + word.len()), "kind": if thing.uri == uri && thing.line == line { 3 } else { 2 }})).collect()
                }
                _ => json!([]),
            },
            "textDocument/documentSymbol" => self.things().iter().filter(|t| t.uri == uri).map(Thing::item).collect(),
            "textDocument/codeAction" => self.actions(params),
            "codeAction/resolve" => {
                let mut action = params.clone();
                let (uri, line) = (params["data"]["uri"].as_str().unwrap_or_default(), params["data"]["line"].as_u64().unwrap_or(0) as usize);
                action["edit"] = json!({"changes": {uri: [{"range": range(line, 0, 99), "newText": params["data"]["text"]}]}});
                action
            }
            "textDocument/codeLens" => {
                let here: Vec<Thing> = self.things().into_iter().filter(|t| t.uri == uri).collect();
                // The number of uses is only counted for those that show.
                let count = here.iter().map(|t| json!({"range": range(t.line, t.column, t.column + 1), "data": t.name}));
                let run = here.iter().filter(|t| !t.class).map(|t| json!({"range": range(t.line, t.column, t.column + 1), "command": {"title": "$(play) Run", "command": "toy.run", "arguments": [t.name]}}));
                count.chain(run).collect()
            }
            "codeLens/resolve" => {
                let mut lens = params.clone();
                let name = params["data"].as_str().unwrap_or_default().to_string();
                let places: Vec<Value> = self.uses(&name).into_iter().skip(1).map(|(uri, line, column)| json!({"uri": uri, "range": range(line, column, column + name.len())})).collect();
                let title = format!("{} use{}", places.len(), if places.len() == 1 { "" } else { "s" });
                lens["command"] = json!({"title": title, "command": "editor.action.showReferences", "arguments": [params["range"]["start"], params["range"]["start"], places]});
                lens
            }
            _ => Value::Null,
        }
    }

    fn hear(&mut self, method: &str, params: &Value) {
        let document = &params["textDocument"];
        let uri = document["uri"].as_str().unwrap_or_default().to_string();
        match method {
            "textDocument/didOpen" => {
                self.files.insert(uri.clone(), document["text"].as_str().unwrap_or_default().to_string());
                self.publish(&uri);
            }
            "textDocument/didChange" => {
                let mut text = self.text(&uri);
                for change in params["contentChanges"].as_array().into_iter().flatten() {
                    let new = change["text"].as_str().unwrap_or_default();
                    if change["range"].is_null() {
                        text = new.to_string();
                        continue;
                    }
                    let at = |place: &Value| {
                        let line = place["line"].as_u64().unwrap_or(0) as usize;
                        let start: usize = text.split_inclusive('\n').take(line).map(str::len).sum();
                        start + text[start..].chars().scan(0, |units, c| { *units += c.len_utf16() as u64; Some((*units, c.len_utf8())) }).take_while(|(units, _)| *units <= place["character"].as_u64().unwrap_or(0)).map(|(_, bytes)| bytes).sum::<usize>()
                    };
                    let (from, to) = (at(&change["range"]["start"]), at(&change["range"]["end"]));
                    text.replace_range(from..to, new);
                }
                self.files.insert(uri.clone(), text);
                self.publish(&uri);
            }
            "textDocument/didClose" => {
                self.files.remove(&uri);
            }
            _ => {}
        }
    }

    fn run(&mut self) {
        let mut input = std::io::stdin().lock();
        loop {
            let mut length = 0;
            loop {
                let mut line = String::new();
                if input.read_line(&mut line).unwrap_or(0) == 0 {
                    return;
                }
                if let Some(n) = line.strip_prefix("Content-Length: ") {
                    length = n.trim().parse().unwrap();
                }
                if line.trim().is_empty() {
                    break;
                }
            }
            let mut body = vec![0; length];
            input.read_exact(&mut body).unwrap();
            let message: Value = serde_json::from_slice(&body).unwrap();
            let Some(method) = message["method"].as_str() else { continue };
            let mut log = std::fs::OpenOptions::new().append(true).create(true).open(&self.log).unwrap();
            // In one piece: two servers may write to the same file.
            log.write_all(format!("{method} {}\n", message["params"]).as_bytes()).unwrap();
            match (method, message.get("id")) {
                ("exit", _) => return,
                (_, Some(id)) => {
                    let result = self.answer(method, &message["params"]);
                    send(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
                }
                _ => self.hear(method, &message["params"]),
            }
        }
    }
}

/// Not a test but the server itself, once it is started as one.
#[test]
fn acts_as_a_language_server() {
    if let Some(log) = std::env::var_os("TOY_SERVER") {
        Server { log: log.into(), files: BTreeMap::new() }.run();
        std::process::exit(0);
    }
}
