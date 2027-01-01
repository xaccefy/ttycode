//! Tasks: those of `.vscode/tasks.json`, and those a project offers by itself. They run in
//! terminals, and what compilers say there becomes problems.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use regex::Regex;
use serde_json::{Map, Value, json};

use super::documents::Show;
use super::quick::Item;
use super::terminal::{Launch, Spot, note};
use super::{App, Message};
use crate::files::quote;

mod pick;

/// One task as it is defined, with what the whole file and this platform say about it.
#[derive(Debug, Clone, PartialEq)]
pub struct Task {
    pub label: String,
    /// What offers it, such as `npm`; empty for one of the file, and `User` for one of the user.
    pub source: &'static str,
    pub folder: PathBuf,
    definition: Value,
}

#[derive(Default)]
pub struct Tasks {
    running: Vec<(u32, Task)>,
    /// The worst that was found in what a task wrote, by terminal: 1 is an error.
    worst: HashMap<u32, u64>,
    /// The task that ran last, and what was answered to its questions.
    last: Option<(Task, Vec<(String, String)>)>,
    /// Whether tasks that begin with the folder were looked for.
    began: bool,
    /// Files with problems, by who found them.
    reported: HashMap<String, Vec<PathBuf>>,
    /// What goes on when a task that keeps running did its first round, by terminal.
    waiting: Vec<(u32, Rc<Cell<Option<Then>>>)>,
}

const PLATFORM: &str = if cfg!(target_os = "macos") { "osx" } else { "linux" };

fn strings(value: &Value) -> Vec<String> {
    match value {
        Value::String(one) => vec![one.clone()],
        Value::Array(all) => all.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
        _ => Vec::new(),
    }
}

/// Lays one definition over another; objects such as `options` are joined.
fn lay_over(below: &mut Map<String, Value>, above: &Value) {
    for (key, value) in above.as_object().into_iter().flatten() {
        match (below.get_mut(key), value) {
            (Some(Value::Object(own)), Value::Object(_)) => lay_over(own, value),
            _ => {
                below.insert(key.clone(), value.clone());
            }
        }
    }
}

/// The tasks a `tasks.json` defines.
pub fn of_file(file: &Value, folder: &Path) -> Vec<Task> {
    let mut shared = Map::new();
    for key in ["type", "command", "args", "options", "presentation", "problemMatcher", "isBackground"] {
        if let Some(value) = file.get(key) {
            shared.insert(key.into(), value.clone());
        }
    }
    lay_over(&mut shared, &file[PLATFORM]);
    let list = file["tasks"].as_array().into_iter().flatten();
    list.map(|own| {
        let mut definition = shared.clone();
        lay_over(&mut definition, own);
        lay_over(&mut definition, &own[PLATFORM]);
        let definition = Value::Object(definition);
        let name = |key: &str| definition[key].as_str().filter(|n| !n.is_empty()).map(str::to_string);
        let label = name("label").or_else(|| name("taskName")).unwrap_or_else(|| match name("type").as_deref() {
            Some("npm") => format!("npm: {}", name("script").unwrap_or_default()),
            Some("typescript") => format!("tsc: {} - {}", name("option").unwrap_or_else(|| "build".into()), name("tsconfig").unwrap_or_default()),
            Some("cargo") => format!("rust: cargo {}", name("command").unwrap_or_default()),
            _ => name("command").unwrap_or_else(|| "task".into()),
        });
        Task { label, source: "", folder: folder.to_path_buf(), definition }
    })
    .collect()
}

impl Task {
    /// Whether a file defines it, rather than the project offering it.
    fn is_defined(&self) -> bool {
        matches!(self.source, "" | "User")
    }

    fn kind(&self) -> &str {
        self.definition["type"].as_str().unwrap_or("shell")
    }

    /// How many of it may run side by side.
    fn limit(&self) -> usize {
        self.definition["runOptions"]["instanceLimit"].as_u64().unwrap_or(1).max(1) as usize
    }

    /// Whether it is a task for building or testing, and whether it is the one to run for that.
    fn group(&self) -> (Option<&str>, bool) {
        let group = &self.definition["group"];
        (group.as_str().or(group["kind"].as_str()), group["isDefault"] == true)
    }

    fn is_background(&self) -> bool {
        self.definition["isBackground"] == true
    }

    /// Its command line for a shell, before variables are filled in.
    fn line(&self, manager: &str) -> Option<String> {
        let text = |key: &str| self.definition[key].as_str();
        let line = match text("type") {
            Some("npm") => {
                let script = text("script")?;
                if script == "install" { format!("{manager} install") } else { format!("{manager} run {}", quoted(script)) }
            }
            Some("typescript") => {
                let own = self.folder.join("node_modules/.bin/tsc");
                let program = if own.exists() { "node_modules/.bin/tsc" } else { "tsc" };
                format!("{program} -p {}{}", quoted(text("tsconfig")?), if text("option") == Some("watch") { " --watch" } else { "" })
            }
            _ => {
                let command = match &self.definition["command"] {
                    Value::String(command) => command.clone(),
                    Value::Object(command) => quoted(command.get("value")?.as_str()?),
                    _ => return None,
                };
                let cargo = text("type") == Some("cargo");
                std::iter::once(if cargo { format!("cargo {command}") } else { command })
                    .chain(self.definition["args"].as_array().into_iter().flatten().filter_map(|a| match a {
                        Value::String(text) => Some(quoted(text)),
                        Value::Object(own) => Some(quote(own.get("value")?.as_str()?)),
                        _ => None,
                    }))
                    .collect::<Vec<_>>()
                    .join(" ")
            }
        };
        Some(line)
    }

    fn folder(&self) -> String {
        let own = self.definition["options"]["cwd"].as_str().map(str::to_string);
        own.or_else(|| self.definition["path"].as_str().map(|p| format!("${{workspaceFolder}}/{p}"))).unwrap_or_else(|| "${workspaceFolder}".into())
    }

    fn detail(&self) -> String {
        self.definition["detail"].as_str().map(str::to_string).or_else(|| self.line("npm").filter(|_| !self.is_defined())).unwrap_or_default()
    }
}

/// An argument that means the same in a shell, as it is when nothing in it is special.
fn quoted(text: &str) -> String {
    // Variables of a shell are left to it, as VS Code does.
    let plain = !text.is_empty() && !text.contains([' ', '"', '\'', '\\', '(', ')', '&', '|', ';', '<', '>', '*']);
    if plain { text.to_string() } else { quote(text) }
}

/// Fills in `${...}` with what `value` knows; the rest stays as it is.
pub fn fill(text: &str, value: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("${") {
        let Some(end) = rest[at..].find('}') else { break };
        out.push_str(&rest[..at]);
        let name = &rest[at + 2..at + end];
        match value(name) {
            Some(value) => out.push_str(&value),
            None => out.push_str(&rest[at..=at + end]),
        }
        rest = &rest[at + end + 1..];
    }
    out + rest
}

/// The names in `${input:...}` of a text.
fn inputs_in(text: &str, out: &mut Vec<String>) {
    for part in text.split("${input:").skip(1) {
        if let Some((name, _)) = part.split_once('}')
            && !out.iter().any(|n| n == name)
        {
            out.push(name.to_string());
        }
    }
}

// What compilers say.

/// Which group of the expression holds what.
#[derive(Debug, Clone)]
struct Pattern {
    expression: Regex,
    file: Option<usize>,
    location: Option<usize>,
    line: Option<usize>,
    column: Option<usize>,
    end_line: Option<usize>,
    end_column: Option<usize>,
    severity: Option<usize>,
    code: Option<usize>,
    message: Option<usize>,
    /// The problem is with the file as a whole.
    whole_file: bool,
    repeats: bool,
}

#[derive(Debug, Clone)]
pub struct Matcher {
    owner: String,
    source: String,
    patterns: Vec<Pattern>,
    severity: Option<u64>,
    /// What paths start from, if they are not absolute.
    base: Option<PathBuf>,
    /// Leaves files that are open to their language server.
    closed_only: bool,
    /// What says that a round of a program that keeps running begins and ends.
    begins: Option<Regex>,
    ends: Option<Regex>,
}

/// The patterns VS Code and its extensions have names for.
fn known_pattern(name: &str) -> Option<Value> {
    Some(match name {
        "msCompile" => json!({"regexp": r"^\s*(?:\s*\d+>)?(\S.*?)(?:\((\d+|\d+,\d+|\d+,\d+,\d+,\d+)\))?\s*:\s+(?:(\S+)\s+)?((?:fatal +)?error|warning|info)\s+(\w+\d+)?\s*:\s*(.*)$", "file": 1, "location": 2, "severity": 4, "code": 5, "message": 6}),
        "gulp-tsc" => json!({"regexp": r"^([^\s].*)\((\d+|\d+,\d+|\d+,\d+,\d+,\d+)\):\s+(\d+)\s+(.*)$", "file": 1, "location": 2, "code": 3, "message": 4}),
        "cpp" => json!({"regexp": r"^(\S.*)\((\d+|\d+,\d+|\d+,\d+,\d+,\d+)\):\s+(error|warning|info)\s+(C\d+)\s*:\s*(.*)$", "file": 1, "location": 2, "severity": 3, "code": 4, "message": 5}),
        "csc" => json!({"regexp": r"^(\S.*)\((\d+|\d+,\d+|\d+,\d+,\d+,\d+)\):\s+(error|warning|info)\s+(CS\d+)\s*:\s*(.*)$", "file": 1, "location": 2, "severity": 3, "code": 4, "message": 5}),
        "vb" => json!({"regexp": r"^(\S.*)\((\d+|\d+,\d+|\d+,\d+,\d+,\d+)\):\s+(error|warning|info)\s+(BC\d+)\s*:\s*(.*)$", "file": 1, "location": 2, "severity": 3, "code": 4, "message": 5}),
        "lessCompile" => json!({"regexp": r"^\s*(.*) in file (.*) line no. (\d+)$", "message": 1, "file": 2, "line": 3}),
        "jshint" => json!({"regexp": r"^(.*):\s+line\s+(\d+),\s+col\s+(\d+),\s(.+?)(?:\s+\((\w)(\d+)\))?$", "file": 1, "line": 2, "column": 3, "message": 4, "severity": 5, "code": 6}),
        "jshint-stylish" => json!([{"regexp": r"^(.+)$", "file": 1}, {"regexp": r"^\s+line\s+(\d+)\s+col\s+(\d+)\s+(.+?)(?:\s+\((\w)(\d+)\))?$", "line": 1, "column": 2, "message": 3, "severity": 4, "code": 5, "loop": true}]),
        "eslint-compact" => json!({"regexp": r"^(.+):\sline\s(\d+),\scol\s(\d+),\s(Error|Warning|Info)\s-\s(.+)\s\((.+)\)$", "file": 1, "line": 2, "column": 3, "severity": 4, "message": 5, "code": 6}),
        "eslint-stylish" => json!([{"regexp": r"^((?:[a-zA-Z]:)*[./\\]+.*?)$", "file": 1}, {"regexp": r"^\s+(\d+):(\d+)\s+(error|warning|info)\s+(.+?)(?:\s\s+(.*))?$", "line": 1, "column": 2, "severity": 3, "message": 4, "code": 5, "loop": true}]),
        "go" => json!({"regexp": r"^([^:]*: )?((.:)?[^:]*):(\d+)(:(\d+))?: (.*)$", "file": 2, "line": 4, "column": 6, "message": 7}),
        "tsc" => json!({"regexp": r"^([^\s].*)[\(:](\d+)[,:](\d+)(?:\):\s+|\s+-\s+)(error|warning|info)\s+TS(\d+)\s*:\s*(.*)$", "file": 1, "line": 2, "column": 3, "severity": 4, "code": 5, "message": 6}),
        "nvcc-location" => json!({"regexp": r"^(.*)\((\d+)\):\s+(warning|error):\s+(.*)", "file": 1, "location": 2, "severity": 3, "message": 4}),
        "gcc" => json!({"regexp": r"^(.*?):(\d+):(\d*):?\s+(?:fatal\s+)?(warning|error):\s+(.*)$", "file": 1, "line": 2, "column": 3, "severity": 4, "message": 5}),
        "rustc" => json!([{"regexp": r"^(warning|warn|error)(?:\[(.*?)\])?: (.*)$", "severity": 1, "code": 2, "message": 3}, {"regexp": r"^[\s->=]*(.*?):(\d*):(\d*)\s*$", "file": 1, "line": 2, "column": 3}]),
        "rust-panic" => json!({"regexp": r"^thread '.*' panicked at (.*):(\d*):(\d*):$", "file": 1, "line": 2, "column": 3}),
        _ => return None,
    })
}

/// The matchers VS Code and its extensions have names for.
fn known_matcher(name: &str) -> Option<Value> {
    let relative = json!(["relative", "${workspaceFolder}"]);
    let watch = json!({
        "beginsPattern": r"^\s*(?:message TS6032:|\[?\D*.{1,2}[:.].{1,2}[:.].{1,2}\D*(├\D*\d{1,2}\D+┤)?(?:\]| -)) (Starting compilation in watch mode|File change detected\. Starting incremental compilation)\.\.\.",
        "endsPattern": r"^\s*(?:message TS6042:|\[?\D*.{1,2}[:.].{1,2}[:.].{1,2}\D*(├\D*\d{1,2}\D+┤)?(?:\]| -)) (?:Compilation complete\.|Found \d+ errors?\.) Watching for file changes\.",
    });
    Some(match name {
        "msCompile" => json!({"owner": "msCompile", "source": "cpp", "fileLocation": "absolute", "pattern": "$msCompile"}),
        "lessCompile" => json!({"owner": "lessCompile", "source": "less", "fileLocation": "absolute", "pattern": "$lessCompile", "severity": "error"}),
        "gulp-tsc" => json!({"owner": "typescript", "source": "ts", "applyTo": "closedDocuments", "fileLocation": relative, "pattern": "$gulp-tsc"}),
        "jshint" => json!({"owner": "jshint", "source": "jshint", "fileLocation": "absolute", "pattern": "$jshint"}),
        "jshint-stylish" => json!({"owner": "jshint", "source": "jshint", "fileLocation": "absolute", "pattern": "$jshint-stylish"}),
        "eslint-compact" => json!({"owner": "eslint", "source": "eslint", "fileLocation": "absolute", "pattern": "$eslint-compact"}),
        "eslint-stylish" => json!({"owner": "eslint", "source": "eslint", "fileLocation": "absolute", "pattern": "$eslint-stylish"}),
        "go" => json!({"owner": "go", "source": "go", "fileLocation": relative, "pattern": "$go"}),
        "tsc" => json!({"owner": "typescript", "source": "ts", "applyTo": "closedDocuments", "fileLocation": ["relative", "${cwd}"], "pattern": "$tsc"}),
        "tsc-watch" => json!({"owner": "typescript", "source": "ts", "applyTo": "closedDocuments", "fileLocation": ["relative", "${cwd}"], "pattern": "$tsc", "background": watch}),
        "tsgo-watch" => json!({"owner": "typescript", "source": "ts", "applyTo": "closedDocuments", "fileLocation": ["relative", "${cwd}"], "pattern": "$tsc", "background": {"beginsPattern": "^build starting at .*$", "endsPattern": "^build finished in .*$"}}),
        "nvcc" => json!({"owner": "cuda-cpp", "fileLocation": relative, "pattern": "$nvcc-location"}),
        "gcc" => json!({"owner": "cpptools", "source": "gcc", "fileLocation": ["autoDetect", "${cwd}"], "pattern": "$gcc"}),
        "rustc" => json!({"owner": "rustc", "source": "rustc", "fileLocation": ["autoDetect", "${workspaceFolder}"], "pattern": "$rustc"}),
        "rustc-watch" => json!({"owner": "rustc", "source": "rustc", "fileLocation": ["autoDetect", "${workspaceFolder}"], "pattern": "$rustc", "background": {"beginsPattern": r"^\[Running\b", "endsPattern": r"^\[Finished running\b"}}),
        "rust-panic" => json!({"owner": "rust-panic", "source": "rust", "fileLocation": ["autoDetect", "${workspaceFolder}"], "pattern": "$rust-panic"}),
        _ => return None,
    })
}

/// An expression as JavaScript has it.
fn expression(value: &Value) -> Result<Option<Regex>, String> {
    let Some(source) = value.as_str().or(value["regexp"].as_str()) else { return Ok(None) };
    // What need not be escaped may not be, here.
    let source = ["\\s-", "\\d-", "\\w-"].iter().fold(source.replace("\\/", "/"), |s, class| s.replace(class, &class.replace('-', "\\-")));
    Regex::new(&source).map(Some).map_err(|e| format!("invalid expression '{source}': {e}"))
}

fn read_pattern(value: &Value) -> Result<Vec<Pattern>, String> {
    if let Some(name) = value.as_str() {
        let known = known_pattern(name.trim_start_matches('$')).ok_or_else(|| format!("there is no problem pattern '{name}'"))?;
        return read_pattern(&known);
    }
    if let Some(all) = value.as_array() {
        return Ok(all.iter().map(read_pattern).collect::<Result<Vec<_>, _>>()?.into_iter().flatten().collect());
    }
    let number = |key: &str| value[key].as_u64().map(|n| n as usize);
    let expression = expression(&value["regexp"])?.ok_or("a problem pattern has no 'regexp'")?;
    // Without any of them, the first groups are the file, the line, the column and the message.
    let bare = ["file", "location", "line", "message"].iter().all(|k| number(k).is_none());
    Ok(vec![Pattern {
        expression,
        file: number("file").or(bare.then_some(1)),
        location: number("location"),
        line: number("line").or(bare.then_some(2)),
        column: number("column").or(bare.then_some(3)),
        end_line: number("endLine"),
        end_column: number("endColumn"),
        severity: number("severity"),
        code: number("code"),
        message: number("message").or(bare.then_some(4)),
        whole_file: value["kind"] == "file",
        repeats: value["loop"] == true,
    }])
}

/// Reads the matchers of a task: names, definitions, or a list of either.
fn read_matchers(value: &Value, folder: &Path, resolve: &dyn Fn(&str) -> String) -> Result<Vec<Matcher>, String> {
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Array(all) => Ok(all.iter().map(|v| read_matchers(v, folder, resolve)).collect::<Result<Vec<_>, _>>()?.into_iter().flatten().collect()),
        Value::String(name) => {
            let known = known_matcher(name.trim_start_matches('$')).ok_or_else(|| format!("there is no problem matcher '{name}'"))?;
            read_matchers(&known, folder, resolve)
        }
        _ => {
            // One can build on another.
            let mut whole = value["base"].as_str().and_then(|b| known_matcher(b.trim_start_matches('$'))).and_then(|v| v.as_object().cloned()).unwrap_or_default();
            lay_over(&mut whole, value);
            let whole = Value::Object(whole);
            let location = &whole["fileLocation"];
            let kind = location.as_str().or(location[0].as_str()).unwrap_or("relative");
            let base = location[1].as_str().map(resolve).map(PathBuf::from).unwrap_or_else(|| folder.to_path_buf());
            let background = whole.get("background").or(whole.get("watching")).cloned().unwrap_or_default();
            Ok(vec![Matcher {
                owner: whole["owner"].as_str().unwrap_or("external").to_string(),
                source: whole["source"].as_str().unwrap_or_default().to_string(),
                patterns: read_pattern(&whole["pattern"])?,
                severity: whole["severity"].as_str().and_then(severity_of),
                base: (kind != "absolute").then_some(base),
                closed_only: whole["applyTo"] == "closedDocuments",
                begins: expression(&background["beginsPattern"])?,
                ends: expression(&background["endsPattern"])?,
            }])
        }
    }
}

/// The severity a word stands for, by the number language servers give it.
fn severity_of(word: &str) -> Option<u64> {
    let word = word.trim().to_lowercase();
    Some(match word.as_str() {
        "warning" | "warn" | "w" => 2,
        "info" | "information" | "note" | "i" => 3,
        "hint" => 4,
        "" => return None,
        // Such as `error`, `fatal error` and `E`.
        _ => 1,
    })
}

type Found = BTreeMap<PathBuf, Vec<Value>>;

/// Reads lines and gathers the problems in them.
struct Reader {
    matcher: Matcher,
    /// How many of the patterns matched one line after the other, and what was read from them.
    at: usize,
    parts: Map<String, Value>,
    found: Found,
}

impl Reader {
    fn new(matcher: Matcher) -> Reader {
        Reader { matcher, at: 0, parts: Map::new(), found: Found::new() }
    }

    /// The gravest of what was found.
    fn worst(&self) -> Option<u64> {
        self.found.values().flatten().filter_map(|p| p["severity"].as_u64()).min()
    }

    fn read(&mut self, line: &str) {
        for _ in 0..2 {
            let Some(pattern) = self.matcher.patterns.get(self.at).cloned() else { return };
            let last = self.at + 1 == self.matcher.patterns.len();
            match pattern.expression.captures(line) {
                Some(groups) => {
                    let mut own = self.parts.clone();
                    let mut take = |key: &str, group: Option<usize>| {
                        if let Some(text) = group.and_then(|g| groups.get(g)).filter(|m| !m.as_str().is_empty()) {
                            own.insert(key.into(), json!(text.as_str().trim()));
                        }
                    };
                    take("file", pattern.file);
                    take("location", pattern.location);
                    take("line", pattern.line);
                    take("column", pattern.column);
                    take("endLine", pattern.end_line);
                    take("endColumn", pattern.end_column);
                    take("severity", pattern.severity);
                    take("code", pattern.code);
                    take("message", pattern.message);
                    if last {
                        self.report(&own, pattern.whole_file);
                        if !pattern.repeats {
                            self.at = 0;
                            self.parts.clear();
                        }
                    } else {
                        self.parts = own;
                        self.at += 1;
                    }
                    return;
                }
                // What does not go on may be the beginning of the next.
                None if self.at > 0 => {
                    self.at = 0;
                    self.parts.clear();
                }
                None => return,
            }
        }
    }

    fn report(&mut self, parts: &Map<String, Value>, whole_file: bool) {
        let text = |key: &str| parts.get(key).and_then(Value::as_str);
        let Some(file) = text("file") else { return };
        let path = Path::new(file);
        let path = match &self.matcher.base {
            Some(base) if !path.is_absolute() => crate::paths::absolute(path, base),
            _ => path.to_path_buf(),
        };
        let number = |key: &str| text(key).and_then(|t| t.parse::<u64>().ok());
        // `12`, `12,5` or `12,5,12,9`.
        let place: Vec<u64> = text("location").into_iter().flat_map(|l| l.split(',')).filter_map(|n| n.trim().parse().ok()).collect();
        let line = number("line").or(place.first().copied()).unwrap_or(1).max(1);
        let column = number("column").or(place.get(1).copied());
        let end_line = number("endLine").or(place.get(2).copied()).unwrap_or(line).max(1);
        let end_column = number("endColumn").or(place.get(3).copied());
        if text("line").is_none() && place.is_empty() && !whole_file {
            return;
        }
        let (start, end) = match (column, end_column) {
            (Some(start), Some(end)) => (start.max(1) - 1, end.max(1) - 1),
            // As wide as one character, like VS Code has it.
            (Some(start), None) => (start.max(1) - 1, start.max(1)),
            _ => (0, 10_000),
        };
        let severity = text("severity").and_then(severity_of).or(self.matcher.severity).unwrap_or(1);
        let problem = json!({
            "range": {"start": {"line": line - 1, "character": start}, "end": {"line": end_line - 1, "character": end}},
            "severity": severity,
            "message": text("message").unwrap_or_default(),
            "source": self.matcher.source,
            "code": text("code").map(|c| json!(c)).unwrap_or(Value::Null),
        });
        let list = self.found.entry(path).or_default();
        if !list.contains(&problem) {
            list.push(problem);
        }
    }
}

/// Follows what a task writes, and tells the application about problems.
struct Watcher {
    readers: Vec<Reader>,
    jobs: std::sync::mpsc::Sender<Message>,
    terminal: u32,
    ready: bool,
}

impl Watcher {
    /// The next line, or that there are no more.
    fn line(&mut self, line: Option<&str>) {
        let id = self.terminal;
        for reader in &mut self.readers {
            let Some(line) = line else {
                Self::tell(&self.jobs, reader);
                continue;
            };
            if reader.matcher.begins.as_ref().is_some_and(|b| b.is_match(line)) {
                reader.found.clear();
                let _ = self.jobs.send(Message::Finish(Box::new(move |app| app.task_round(id, false, None))));
            } else if reader.matcher.ends.as_ref().is_some_and(|e| e.is_match(line)) {
                Self::tell(&self.jobs, reader);
                let worst = reader.worst();
                let _ = self.jobs.send(Message::Finish(Box::new(move |app| app.task_round(id, true, worst))));
                if !std::mem::replace(&mut self.ready, true) {
                    let _ = self.jobs.send(Message::Finish(Box::new(move |app| app.task_ready(id))));
                }
            } else {
                reader.read(line);
            }
        }
        if line.is_none() && !self.readers.is_empty() {
            let worst = self.readers.iter().filter_map(Reader::worst).min();
            let _ = self.jobs.send(Message::Finish(Box::new(move |app| app.task_round(id, true, worst))));
        }
    }

    fn tell(jobs: &std::sync::mpsc::Sender<Message>, reader: &Reader) {
        let (owner, found, closed) = (reader.matcher.owner.clone(), reader.found.clone(), reader.matcher.closed_only);
        let _ = jobs.send(Message::Finish(Box::new(move |app| app.task_problems(&owner, found, closed))));
    }
}

type Then = Box<dyn FnOnce(&mut App, bool)>;

impl App {
    /// All tasks there are, those of the file first.
    pub fn tasks(&self) -> Vec<Task> {
        let mut out: Vec<Task> = Vec::new();
        for folder in &self.folders {
            if let Some(file) = self.tasks_file(folder) {
                out.extend(of_file(&file, folder));
            }
        }
        // Those of the user are there in every folder.
        if let (Some(folder), Ok(bytes)) = (self.folders.first(), std::fs::read(crate::paths::settings_file().with_file_name("tasks.json")))
            && let Some(file) = crate::jsonc::parse(&String::from_utf8_lossy(&bytes))
        {
            out.extend(of_file(&file, folder).into_iter().map(|t| Task { source: "User", ..t }));
        }
        if self.config.str("task.autoDetect") == "off" {
            return out;
        }
        for folder in &self.folders {
            for task in self.offered_tasks(folder) {
                // Unless the file has something to say about it.
                if !out.iter().any(|t| t.label == task.label && t.folder == task.folder) {
                    out.push(task);
                }
            }
        }
        out
    }

    fn tasks_file(&self, folder: &Path) -> Option<Value> {
        let bytes = self.files.read(&folder.join(".vscode/tasks.json")).ok()?;
        crate::jsonc::parse(&String::from_utf8_lossy(&bytes))
    }

    /// What `package.json`, `tsconfig.json` and `Cargo.toml` stand for.
    fn offered_tasks(&self, folder: &Path) -> Vec<Task> {
        let mut out = Vec::new();
        let mut offer = |source, label: String, definition: Value| out.push(Task { label, source, folder: folder.to_path_buf(), definition });
        let mut packages = vec![String::new()];
        if let (Some(files), Some(root)) = (&self.index.files, self.folders.iter().position(|f| f == folder)) {
            let nested = files.iter().filter(|(at, file)| *at == root && file.ends_with("/package.json") && !file.contains("node_modules/"));
            packages.extend(nested.map(|(_, file)| file.trim_end_matches("/package.json").to_string()));
        }
        for path in packages.into_iter().filter(|_| self.config.str("npm.autoDetect") != "off") {
            let Some(package) = self.files.read(&folder.join(&path).join("package.json")).ok().and_then(|b| crate::jsonc::parse(&String::from_utf8_lossy(&b))) else { continue };
            let place = if path.is_empty() { String::new() } else { format!(" - {path}") };
            for (name, line) in package["scripts"].as_object().into_iter().flatten() {
                let group = match name.as_str() {
                    n if ["build", "compile", "watch"].iter().any(|b| n.contains(b)) => json!("build"),
                    "test" => json!("test"),
                    _ => Value::Null,
                };
                offer("npm", format!("npm: {name}{place}"), json!({"type": "npm", "script": name, "path": path, "group": group, "detail": line}));
            }
            offer("npm", format!("npm: install{place}"), json!({"type": "npm", "script": "install", "path": path, "detail": "install dependencies from package"}));
        }
        if self.files.exists(&folder.join("tsconfig.json")) {
            for option in ["build", "watch"].into_iter().filter(|o| matches!(self.config.str("typescript.tsc.autoDetect"), "on" | "") || self.config.str("typescript.tsc.autoDetect") == *o) {
                let watch = option == "watch";
                offer("tsc", format!("tsc: {option} - tsconfig.json"), json!({"type": "typescript", "tsconfig": "tsconfig.json", "option": option, "group": "build", "isBackground": watch, "problemMatcher": if watch { "$tsc-watch" } else { "$tsc" }}));
            }
        }
        if self.files.exists(&folder.join("Cargo.toml")) {
            for (command, group) in [("build", json!("build")), ("check", json!("build")), ("clippy", json!("build")), ("test", json!("test")), ("run", Value::Null), ("clean", Value::Null)] {
                offer("rust", format!("rust: cargo {command}"), json!({"type": "cargo", "command": command, "group": group, "problemMatcher": "$rustc"}));
            }
        }
        out
    }

    fn items_of(&self, mut tasks: Vec<Task>) -> Vec<Item> {
        let before = self.recent_tasks();
        let recent = |t: &Task| before.iter().position(|r| *r == t.label).unwrap_or(usize::MAX);
        tasks.retain(|t| t.definition["hide"] != true);
        tasks.sort_by_key(|t| (recent(t), !t.is_defined(), t.label.to_lowercase()));
        let several = self.folders.len() > 1;
        let mut last = "";
        tasks
            .into_iter()
            .map(|task| {
                let heading = match (recent(&task), task.source) {
                    (usize::MAX, "" | "User") => "configured tasks",
                    (usize::MAX, _) => "detected tasks",
                    _ => "recently used tasks",
                };
                let mut item = Item::new(task.label.clone(), {
                    let task = task.clone();
                    move |app: &mut App| app.start_task(task.clone())
                });
                if several {
                    item.description = super::editors::file_name(&task.folder);
                }
                item.detail = if self.config.bool("task.quickOpen.detail") { task.detail() } else { String::new() };
                if std::mem::replace(&mut last, heading) != heading {
                    item.heading = Some(heading.into());
                }
                item
            })
            .collect()
    }

    pub fn tasks_command(&mut self, id: &str, args: &Value) -> bool {
        let Some(name) = id.strip_prefix("workbench.action.tasks.") else { return false };
        match name {
            "runTask" => {
                let wanted = args.as_str().or(args["task"].as_str());
                match wanted.and_then(|w| self.tasks().into_iter().find(|t| t.label == w)) {
                    Some(task) => self.start_task(task),
                    None => self.pick_task(None),
                }
            }
            "build" | "test" => self.run_group(name),
            "reRunTask" => match self.tasks.last.clone() {
                Some((task, answers)) => self.run_last(task, answers),
                None => match self.recent_tasks().first().and_then(|l| self.tasks().into_iter().find(|t| t.label == *l)) {
                    Some(task) => self.start_task(task),
                    None => self.pick_task(None),
                },
            },
            "rerunForActiveTerminal" => {
                let active = self.terminals.active;
                match self.tasks.running.iter().find(|(t, _)| Some(*t) == active).cloned() {
                    Some((terminal, task)) => self.restart_task(terminal, &task),
                    None => return self.tasks_command("workbench.action.tasks.reRunTask", args),
                }
            }
            "rerunAllRunningTasks" => {
                let running = self.running_tasks();
                if running.is_empty() {
                    self.inform("No running tasks to restart");
                }
                running.into_iter().for_each(|(terminal, task)| self.restart_task(terminal, &task));
            }
            "terminate" if args == "terminateAll" => self.running_tasks().into_iter().for_each(|(terminal, _)| self.kill_terminal(terminal)),
            "terminate" => {
                self.pick_running("Select a task to terminate", "No task is currently running", |app, terminal, _| app.kill_terminal(terminal));
                if self.running_tasks().len() > 1
                    && let Some(quick) = &mut self.quick
                {
                    let all = Item::new("All Running Tasks", |app: &mut App| app.running_tasks().into_iter().for_each(|(t, _)| app.kill_terminal(t)));
                    quick.all.push(all.clone());
                    quick.items.push(all);
                }
            }
            "restartTask" => match self.running_tasks().as_slice() {
                [(terminal, task)] => self.restart_task(*terminal, task),
                _ => self.pick_running("Select the task to restart", "No task to restart", |app, terminal, task| app.restart_task(terminal, task)),
            },
            "showTasks" => self.pick_running("Select the task to show its output", "No task is running", |app, terminal, _| {
                app.activate_terminal(terminal);
                app.show_terminal(true);
            }),
            "manageAutomaticRunning" => {
                let item = |label: &str, value: &'static str| Item::new(label, move |app: &mut App| app.write_setting("task.allowAutomaticTasks", json!(value)));
                self.pick("", vec![item("Allow Automatic Tasks", "on"), item("Disallow Automatic Tasks", "off")]);
            }
            "showLog" => self.show_output("Tasks"),
            "openWorkspaceFileTasks" => self.open_tasks_file(),
            "configureTaskRunner" => self.configure_tasks(),
            "configureDefaultBuildTask" | "configureDefaultTestTask" => self.configure_default(if name.contains("Build") { "build" } else { "test" }),
            _ => return false,
        }
        true
    }

    /// Runs the default task for building or testing, or asks which.
    fn run_group(&mut self, kind: &str) {
        let of_group: Vec<Task> = self.tasks().into_iter().filter(|t| t.group().0 == Some(kind)).collect();
        if let Some(task) = of_group.iter().find(|t| t.group().1).cloned() {
            return self.start_task(task);
        }
        let own: Vec<Task> = of_group.iter().filter(|t| t.source.is_empty()).cloned().collect();
        if let [only] = own.as_slice() {
            return self.start_task(only.clone());
        }
        let mut items = self.items_of(of_group);
        if items.is_empty() {
            let kind = kind.to_string();
            let label = if kind == "build" { "No build task to run found. Configure Build Task..." } else { "No test task to run found. Configure Tasks..." };
            items.push(Item { always: true, ..Item::new(label, move |app| app.configure_default(&kind)) });
        }
        self.pick(if kind == "build" { "Select the build task to run" } else { "Select the test task to run" }, items);
    }

    /// Makes one task the one to run for building or testing.
    fn configure_default(&mut self, kind: &str) {
        let Some(folder) = self.folders.first().cloned() else { return self.inform("Tasks are only available on a workspace folder.") };
        let tasks: Vec<Task> = self.tasks().into_iter().filter(|t| t.folder == folder).collect();
        if tasks.is_empty() {
            return self.configure_tasks();
        }
        let items = tasks
            .into_iter()
            .map(|task| {
                let current = task.group() == (Some(kind), true);
                let (kind, folder) = (kind.to_string(), folder.clone());
                let shown = self.item_of(&task);
                let item = Item::new(task.label.clone(), move |app: &mut App| {
                    let own = app.written(&task, Some(&kind));
                    app.add_to_tasks(&folder, own);
                });
                Item { icon: shown.icon, detail: shown.detail, ..item }.describe(if current { "default" } else { "" })
            })
            .collect();
        self.pick(&format!("Select the task to be used as the default {kind} task"), items);
    }

    /// Puts a task into the file of a folder, in the place of the one of its name, and shows it.
    fn add_to_tasks(&mut self, folder: &Path, own: Value) {
        let list = self.with_task(folder, own);
        self.write_tasks(&folder.join(".vscode/tasks.json"), &list);
    }

    /// The same without going to the file.
    fn save_task(&mut self, folder: &Path, own: Value) {
        let list = self.with_task(folder, own);
        let shown = self.active_path();
        self.write_tasks(&folder.join(".vscode/tasks.json"), &list);
        if let Some(path) = shown {
            self.open(&path, Show::default());
        }
    }

    fn with_task(&self, folder: &Path, own: Value) -> Vec<Value> {
        let file = self.tasks_file(folder).unwrap_or_default();
        let mut list: Vec<Value> = file["tasks"].as_array().cloned().unwrap_or_default();
        // The others stay, but none of them is the default any more if this one is.
        for other in list.iter_mut().filter(|_| own["group"]["isDefault"] == true) {
            if other["group"]["kind"] == own["group"]["kind"] {
                other["group"] = own["group"]["kind"].clone();
            }
        }
        match list.iter().position(|t| t["label"] == own["label"]) {
            Some(at) => list[at] = own,
            None => list.push(own),
        }
        list
    }

    /// A task as the file has it.
    fn written(&self, task: &Task, default: Option<&str>) -> Value {
        let mut out = Map::new();
        for (key, value) in task.definition.as_object().into_iter().flatten() {
            let empty = value.is_null() || value == "" || key == "detail" && task.source != "npm";
            if !empty {
                out.insert(key.clone(), value.clone());
            }
        }
        if let Some(kind) = default {
            out.insert("group".into(), json!({"kind": kind, "isDefault": true}));
        }
        out.insert("label".into(), json!(task.label));
        Value::Object(out)
    }

    fn write_tasks(&mut self, path: &Path, tasks: &[Value]) {
        // What else the file has stays.
        let before = self.files.read(path).ok().and_then(|b| crate::jsonc::parse(&String::from_utf8_lossy(&b)));
        let mut file = before.filter(Value::is_object).unwrap_or_else(|| json!({"version": "2.0.0"}));
        file["tasks"] = json!(tasks);
        let body = serde_json::to_string_pretty(&file).unwrap_or_default().replace("  ", "\t");
        let text = format!("{{\n\t// See https://go.microsoft.com/fwlink/?LinkId=733558\n\t// for the documentation about the tasks.json format{}\n", &body[1..]);
        if let Some(folder) = path.parent() {
            let _ = self.files.create_dir(folder);
        }
        match self.files.write(path, text.as_bytes()) {
            Ok(()) => {
                if let Some(id) = self.document_at(path) {
                    self.reload_document(id);
                }
                self.explorer.forget(path.parent().and_then(Path::parent));
                self.refresh_explorer();
                self.open(path, Show::default());
            }
            Err(error) => self.error(&format!("Unable to write '{}': {error}", self.relative(path))),
        }
    }

    // Running.

    /// The tasks that run now, by their terminals.
    fn running_tasks(&self) -> Vec<(u32, Task)> {
        self.tasks.running.iter().filter(|(t, _)| self.terminals.get(*t).is_some_and(|t| t.ended.is_none())).cloned().collect()
    }

    /// Runs a task and, before it, those it depends on.
    pub fn start_task(&mut self, task: Task) {
        self.ask_matcher(task, Rc::new(|app: &mut App, task: Task| app.save_and_start(task)));
    }

    /// Saves what is open first, as far as the settings want that.
    fn save_and_start(&mut self, task: Task) {
        self.remember_task(&task.label);
        let start = move |app: &mut App| app.task_with_others(task.clone(), 0, Box::new(|_, _| {}));
        match self.config.str("task.saveBeforeRun") {
            "never" => start(self),
            "prompt" if self.documents.values().any(|d| d.is_dirty()) => {
                let start = Rc::new(start);
                let after = start.clone();
                let save: super::quick::Action = Rc::new(move |app: &mut App| {
                    app.save_all(false);
                    after(app);
                });
                self.ask("info", "Save all editors?", "Do you want to save all editors before running the task?", vec![("Save", save), ("Don't Save", start)]);
            }
            _ => {
                self.save_all(false);
                start(self);
            }
        }
    }

    /// Runs the last task once more. What was asked for is asked again, unless it is to stay.
    fn run_last(&mut self, task: Task, answers: Vec<(String, String)>) {
        if task.definition["runOptions"]["reevaluateOnRerun"] == false {
            self.save_all(false);
            return self.launch_task(task, &answers, Box::new(|_, _| {}));
        }
        // The file may say something else about it by now.
        let now = self.tasks().into_iter().find(|t| t.label == task.label && t.folder == task.folder);
        self.save_and_start(now.unwrap_or(task));
    }

    fn restart_task(&mut self, terminal: u32, task: &Task) {
        self.kill_terminal(terminal);
        self.save_and_start(task.clone());
    }

    /// Runs the tasks that begin with the folder, or asks whether they may.
    pub fn start_automatic_tasks(&mut self) {
        if std::mem::replace(&mut self.tasks.began, true) {
            return;
        }
        let set = self.config.user_value("task.allowAutomaticTasks").and_then(Value::as_str).map(str::to_string);
        if set.as_deref() == Some("off") {
            return;
        }
        let tasks: Vec<Task> = self.tasks().into_iter().filter(|t| t.definition["runOptions"]["runOn"] == "folderOpen").collect();
        if tasks.is_empty() {
            return;
        }
        let names = tasks.iter().map(|t| t.label.as_str()).collect::<Vec<_>>().join(", ");
        let start = move |app: &mut App| tasks.iter().for_each(|t| app.task_with_others(t.clone(), 0, Box::new(|_, _| {})));
        if set.as_deref() == Some("on") {
            return start(self);
        }
        let allow: super::quick::Action = Rc::new(move |app: &mut App| {
            app.write_setting("task.allowAutomaticTasks", json!("on"));
            start(app);
        });
        let disallow: super::quick::Action = Rc::new(|app: &mut App| app.write_setting("task.allowAutomaticTasks", json!("off")));
        let said = format!("This workspace has tasks ({names}) defined (tasks.json) that can launch processes automatically when you open this workspace. Do you want to allow automatic tasks to run in all trusted workspaces?");
        self.notify("info", &said, vec![("Allow", allow), ("Disallow", disallow)]);
    }

    fn task_with_others(&mut self, task: Task, depth: usize, then: Then) {
        let names: Vec<Value> = match &task.definition["dependsOn"] {
            Value::Null => Vec::new(),
            Value::Array(all) => all.clone(),
            one => vec![one.clone()],
        };
        if names.is_empty() || depth > 20 {
            return self.ask_inputs(task, Vec::new(), then);
        }
        let all = self.tasks();
        let mut others: Vec<Task> = Vec::new();
        for name in names {
            // By name, or by what defines it, such as `{"type": "npm", "script": "build"}`.
            let fits = |t: &&Task| match name.as_object() {
                Some(wanted) => wanted.iter().all(|(key, value)| t.definition[key] == *value),
                None => name == t.label.as_str(),
            };
            match all.iter().find(fits) {
                Some(other) => others.push(other.clone()),
                None => return self.warn(&format!("Couldn't resolve dependent task '{}' in workspace folder '{}'", name.as_str().map_or_else(|| name.to_string(), str::to_string), task.folder.display())),
            }
        }
        // A task that only gathers others has no command.
        let own = task.line("npm").is_some();
        let in_turn = task.definition["dependsOrder"] == "sequence";
        let finish: Then = Box::new(move |app, ok| if ok && own { app.ask_inputs(task, Vec::new(), then) } else { then(app, ok) });
        if in_turn {
            return self.tasks_in_turn(others, depth, finish);
        }
        // Side by side; the last one to end goes on.
        let left = Rc::new(Cell::new((others.len(), true)));
        let finish = Rc::new(Cell::new(Some(finish)));
        for other in others {
            let (left, finish) = (left.clone(), finish.clone());
            self.task_with_others(
                other,
                depth + 1,
                Box::new(move |app, ok| {
                    let (count, all) = left.get();
                    left.set((count - 1, all && ok));
                    if count == 1
                        && let Some(finish) = finish.take()
                    {
                        finish(app, all && ok);
                    }
                }),
            );
        }
    }

    fn tasks_in_turn(&mut self, mut others: Vec<Task>, depth: usize, finish: Then) {
        if others.is_empty() {
            return finish(self, true);
        }
        let next = others.remove(0);
        self.task_with_others(next, depth + 1, Box::new(move |app, ok| if ok { app.tasks_in_turn(others, depth, finish) } else { finish(app, false) }));
    }

    /// Asks for what `${input:...}` stands for, one after the other, and runs the task then.
    fn ask_inputs(&mut self, task: Task, known: Vec<(String, String)>, then: Then) {
        let mut names = Vec::new();
        inputs_in(&task.definition.to_string(), &mut names);
        let next = names.into_iter().find(|n| !known.iter().any(|(k, _)| k == n));
        let Some(name) = next else { return self.launch_task(task, &known, then) };
        let inputs = self.tasks_file(&task.folder).map(|f| f["inputs"].clone()).unwrap_or_default();
        let Some(input) = inputs.as_array().into_iter().flatten().find(|i| i["id"] == name.as_str()).cloned() else {
            return self.warn(&format!("Undefined input variable '{name}' encountered. Remove or define '{name}' to continue."));
        };
        let title = input["description"].as_str().unwrap_or(&name).to_string();
        // `then` can be called once only; the box calls what it was given at most once, too.
        let rest = Rc::new(Cell::new(Some((task, then))));
        let go_on = move |app: &mut App, value: String| {
            if let Some((task, then)) = rest.take() {
                let mut known = known.clone();
                known.push((name.clone(), value));
                app.ask_inputs(task, known, then);
            }
        };
        match input["type"].as_str() {
            Some("pickString") => {
                let go_on = Rc::new(go_on);
                let default = input["default"].as_str();
                let options = input["options"].as_array().into_iter().flatten().filter_map(|o| Some((o["label"].as_str().or(o.as_str())?.to_string(), o["value"].as_str().or(o.as_str())?.to_string())));
                let items = options
                    .map(|(label, value)| {
                        let (go_on, own) = (go_on.clone(), value.clone());
                        Item::new(label, move |app| go_on(app, own.clone())).describe(if default == Some(value.as_str()) { "(Default)" } else { "" })
                    })
                    .collect();
                self.pick(&title, items);
            }
            _ => {
                self.prompt(&title, input["default"].as_str().unwrap_or_default(), |_, _| None, move |app, text| go_on(app, text.to_string()));
                if let Some(quick) = &mut self.quick {
                    quick.field.secret = input["password"] == true;
                }
            }
        }
    }

    /// What `${...}` stands for in a task.
    pub(super) fn variable(&self, name: &str, folder: &Path, inputs: &[(String, String)]) -> Option<String> {
        let text = |path: &Path| path.display().to_string();
        let file = self.active_path();
        let position = || self.active().map(|(view, document)| document.buffer.position(view.head()));
        if let Some(name) = name.strip_prefix("env:") {
            return Some(std::env::var(name).unwrap_or_default());
        }
        if let Some(name) = name.strip_prefix("config:") {
            return Some(match self.config.get(name) {
                Value::String(text) => text.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            });
        }
        if let Some(name) = name.strip_prefix("input:") {
            return inputs.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone());
        }
        Some(match name {
            "workspaceFolder" | "workspaceRoot" | "cwd" => text(folder),
            _ if name.starts_with("workspaceFolder:") => text(self.folders.iter().find(|f| f.file_name().is_some_and(|n| n.to_string_lossy() == name[16..]))?),
            "workspaceFolderBasename" => super::editors::file_name(folder),
            "userHome" => text(&crate::paths::home()),
            "pathSeparator" | "/" => "/".into(),
            "file" => text(&file?),
            "fileWorkspaceFolder" => text(self.folders.iter().find(|f| file.as_ref().is_some_and(|p| p.starts_with(f)))?),
            "relativeFile" => file?.strip_prefix(folder).map(text).ok()?,
            "relativeFileDirname" => file?.parent()?.strip_prefix(folder).map(text).ok()?,
            "fileBasename" => super::editors::file_name(&file?),
            "fileBasenameNoExtension" => file?.file_stem()?.to_string_lossy().into_owned(),
            "fileExtname" => file?.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default(),
            "fileDirname" => text(file?.parent()?),
            "fileDirnameBasename" => super::editors::file_name(file?.parent()?),
            "lineNumber" => (position()?.line + 1).to_string(),
            "columnNumber" => (position()?.column + 1).to_string(),
            "selectedText" => self.active().map(|(view, document)| document.buffer.slice(view.selections.primary().range()))?,
            "execPath" => std::env::current_exe().map(|p| text(&p)).ok()?,
            _ => return None,
        })
    }

    /// A task runs as often as it may already: what now is for the task to say.
    fn too_many(&mut self, task: &Task, same: &[u32]) {
        let (Some(first), Some(last)) = (same.first().copied(), same.last().copied()) else { return };
        self.activate_terminal(last);
        self.show_terminal(false);
        match task.definition["runOptions"]["instancePolicy"].as_str().unwrap_or("prompt") {
            "terminateNewest" => self.restart_task(last, task),
            "terminateOldest" => self.restart_task(first, task),
            "silent" => {}
            "warn" => self.warn("The instance limit for this task has been reached."),
            _ => {
                let label = task.label.clone();
                self.pick_running("Select an instance to terminate", "No instance is currently running", |app, terminal, task| app.restart_task(terminal, task));
                if let Some(quick) = &mut self.quick {
                    quick.all.retain(|i| i.label == label);
                    quick.items.retain(|i| i.label == label);
                }
            }
        }
    }

    fn launch_task(&mut self, task: Task, inputs: &[(String, String)], then: Then) {
        let same: Vec<u32> = self.running_tasks().into_iter().filter(|(_, own)| own.label == task.label && own.folder == task.folder).map(|(t, _)| t).collect();
        if same.len() >= task.limit() {
            return self.too_many(&task, &same);
        }
        self.tasks.last = Some((task.clone(), inputs.to_vec()));
        let manager = self.package_manager(&task);
        let Some(line) = task.line(&manager) else { return self.warn(&format!("The task '{}' has no command.", task.label)) };
        let folder = task.folder.clone();
        let resolve = |text: &str| fill(text, &|name| self.variable(name, &folder, inputs));
        let line = resolve(&line);
        if let Some(missing) = line.find("${").and_then(|at| line[at..].split_once('}')).map(|(name, _)| format!("{name}}}")).filter(|m| m.starts_with("${file") || m.starts_with("${relativeFile") || m.starts_with("${lineNumber")) {
            return self.error(&format!("Variable {missing} can not be resolved. Please open an editor."));
        }
        let cwd = crate::paths::absolute(Path::new(&resolve(&task.folder())), &folder);
        let options = &task.definition["options"];
        let env = options["env"].as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), resolve(v.as_str()?)))).collect();
        let program = if task.definition["type"] == "process" {
            let args = task.definition["args"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(&resolve)).collect();
            (resolve(task.definition["command"].as_str().unwrap_or_default()), args)
        } else {
            let own = options["shell"]["executable"].as_str().map(str::to_string);
            let mut args = strings(&options["shell"]["args"]);
            if args.is_empty() {
                args.push("-c".into());
            }
            args.push(line.clone());
            (own.unwrap_or_else(|| self.shell().0), args)
        };
        let in_folder = |text: &str| fill(text, &|name| if name == "cwd" { Some(cwd.display().to_string()) } else { self.variable(name, &folder, inputs) });
        let matchers = match read_matchers(&task.definition["problemMatcher"], &folder, &in_folder) {
            Ok(matchers) => matchers,
            Err(error) => {
                self.warn(&format!("The problem matcher of the task '{}' can not be used: {error}", task.label));
                Vec::new()
            }
        };
        let look = task.definition["presentation"].clone();
        let shown = if program.1.is_empty() || task.definition["type"] != "process" { line } else { format!("{} {}", program.0, program.1.join(" ")) };
        let background = task.is_background() && matchers.iter().any(|m| m.ends.is_some());
        let intro = if look["echo"] == false {
            String::new()
        } else {
            let line = note(&format!("Executing task: {shown}"));
            format!("\x1b]633;A\x07\x1b]633;P;Cwd={}\x07\x1b]633;B\x07{}\r\n\x1b]633;C\x07", cwd.display(), line.trim_start_matches("\r\n"))
        };
        let ended = Rc::new(Cell::new(Some(then)));
        let waiting = ended.clone();
        let quiet = look["reveal"].as_str().unwrap_or("always").to_string();
        let closes = look["close"] == true;
        let (show_later, label) = (quiet.clone(), task.label.clone());
        // The number the terminal is going to have.
        let id = self.next_id + 1;
        let mut watcher = Watcher { readers: matchers.into_iter().map(Reader::new).collect(), jobs: self.jobs.clone(), terminal: id, ready: false };
        let mut launch = Launch {
            program: Some(program),
            folder: Some(cwd),
            env,
            shell: false,
            name: Some(task.label.clone()),
            intro,
            outro: match (closes, look["panel"].as_str()) {
                (true, _) => String::new(),
                (_, Some("new")) => note("Press any key to close the terminal."),
                _ if look["showReuseMessage"] == false => String::new(),
                _ => note("Terminal will be reused by tasks, press any key to close it."),
            },
            sign: task.definition["icon"]["id"].as_str().and_then(super::terminal::profiles::sign),
            tint: task.definition["icon"]["color"].as_str().map(str::to_string),
            keep: !closes,
            task: true,
            lines: (!watcher.readers.is_empty()).then(|| Box::new(move |line: Option<&str>| watcher.line(line)) as Box<dyn FnMut(Option<&str>) + Send>),
            then: Some(Box::new(move |app, code| {
                app.refresh_git();
                let worst = app.tasks.worst.get(&id).copied();
                app.task_status(id, true, code != 0, false);
                if (code != 0 || worst == Some(1)) && show_later == "silent" && app.terminals.get(id).is_some() {
                    app.activate_terminal(id);
                    app.show_terminal(false);
                }
                if code == 0 && closes {
                    app.status(format!("The task '{label}' is done."));
                }
                if let Some(then) = ended.take() {
                    then(app, code == 0);
                }
            })),
            ..Launch::default()
        };
        let before = self.terminals.active;
        // Tasks of one group stand side by side.
        let beside = look["group"].as_str().and_then(|group| self.tasks.running.iter().rev().find(|(t, own)| own.definition["presentation"]["group"] == group && self.terminals.group_of(*t).is_some()));
        let beside = beside.map(|(t, _)| *t);
        let spot = match self.ended_task(&task.label, look["panel"].as_str().unwrap_or("shared"), look["group"].as_str()) {
            Some(old) => {
                self.tasks.running.retain(|(t, _)| *t != old);
                if look["clear"] == true {
                    self.terminals.get(old).into_iter().for_each(|t| t.screen().clear());
                }
                launch.intro.insert_str(0, "\r\n");
                Spot::Instead(old)
            }
            None => beside.map_or(Spot::Panel, Spot::Beside),
        };
        let Some(terminal) = self.new_terminal(launch, spot) else { return };
        self.task_status(terminal, false, false, false);
        let reports = look["revealProblems"].as_str().unwrap_or("never");
        if reports == "always" {
            self.show_panel(super::panel::PanelView::Problems, false);
        }
        debug_assert_eq!(terminal, id);
        self.tasks.running.retain(|(t, _)| self.terminals.get(*t).is_some());
        self.tasks.running.push((terminal, task));
        if background {
            // Those that wait for it go on as soon as it did its first round.
            self.tasks.waiting.push((terminal, waiting));
        }
        match quiet.as_str() {
            "never" | "silent" if before.is_some() && self.shows(super::panel::PanelView::Terminal) => before.into_iter().filter(|b| self.terminals.get(*b).is_some()).collect::<Vec<_>>().into_iter().for_each(|id| self.activate_terminal(id)),
            "never" | "silent" => {}
            _ if reports == "always" => {}
            _ => self.show_terminal(look["focus"] == true),
        }
    }

    /// The sign beside the name of a task: that it runs, or how it went. One that keeps running
    /// `waits` between its rounds.
    fn task_status(&mut self, id: u32, done: bool, failed: bool, waits: bool) {
        let worst = self.tasks.worst.get(&id).copied();
        let (severity, icon, said) = match worst {
            _ if !done => ("info", "loading", "Task is running"),
            Some(1) => ("error", "error", "Task has errors"),
            _ if failed => ("error", "error", "Task has errors"),
            Some(2) => ("warning", "warning", "Task has warnings"),
            Some(3) => ("info", "info", "Task has infos"),
            _ => ("info", "check", "Task succeeded"),
        };
        let said = match (waits, icon) {
            (false, _) => said.to_string(),
            (true, "check") => format!("{said} and waiting..."),
            (true, _) => format!("{said} and is waiting..."),
        };
        if let Some(terminal) = self.terminals.get_mut(id) {
            terminal.set_status(super::terminal::Status { id: "task", severity, icon, said, until: None });
        }
    }

    /// A round of a task that keeps running began or ended.
    fn task_round(&mut self, id: u32, ended: bool, worst: Option<u64>) {
        match worst {
            Some(worst) => self.tasks.worst.insert(id, worst),
            None => self.tasks.worst.remove(&id),
        };
        match self.terminals.get(id).map(|t| t.ended) {
            Some(None) => self.task_status(id, ended, false, true),
            Some(Some(code)) => self.task_status(id, true, code != 0, false),
            None => {}
        }
        let shows = self.tasks.running.iter().find(|(t, _)| *t == id).is_some_and(|(_, t)| t.definition["presentation"]["revealProblems"] == "onProblem");
        if shows && ended && worst.is_some() {
            self.show_panel(super::panel::PanelView::Problems, false);
        }
    }

    /// The terminal of a task that is done, for the next one to go on in.
    fn ended_task(&self, label: &str, panel: &str, group: Option<&str>) -> Option<u32> {
        let fits = |id: u32, own: &Task| {
            let look = &own.definition["presentation"];
            let theirs = look["panel"].as_str().unwrap_or("shared");
            self.terminals.get(id).is_some_and(|t| t.ended.is_some() && self.terminals.group_of(id).is_some())
                && look["group"].as_str() == group
                && match panel {
                    "new" => false,
                    "dedicated" => theirs == "dedicated" && own.label == label,
                    _ => theirs == "shared",
                }
        };
        // The one this task had before, if it is still there.
        let ended = || self.tasks.running.iter().rev().filter(|(id, own)| fits(*id, own));
        ended().find(|(_, own)| own.label == label).or_else(|| ended().next()).map(|(id, _)| *id)
    }

    /// The program that runs the scripts of a package, going by the file it locks versions with.
    fn package_manager(&self, task: &Task) -> String {
        let set = self.config.str("npm.packageManager");
        if !matches!(set, "" | "auto") {
            return set.to_string();
        }
        let own = task.folder.join(task.definition["path"].as_str().unwrap_or_default());
        for folder in [own, task.folder.clone()] {
            for (file, manager) in [("pnpm-lock.yaml", "pnpm"), ("yarn.lock", "yarn"), ("bun.lock", "bun"), ("bun.lockb", "bun"), ("package-lock.json", "npm")] {
                if self.files.exists(&folder.join(file)) {
                    return manager.into();
                }
            }
        }
        "npm".into()
    }

    /// A task that keeps running did its first round.
    fn task_ready(&mut self, terminal: u32) {
        if let Some(at) = self.tasks.waiting.iter().position(|(t, _)| *t == terminal) {
            let (_, then) = self.tasks.waiting.remove(at);
            if let Some(then) = then.take() {
                then(self, true);
            }
        }
    }

    fn task_problems(&mut self, owner: &str, found: Found, closed_only: bool) {
        let owner = format!("task {owner}");
        let before = self.tasks.reported.insert(owner.clone(), found.keys().cloned().collect()).unwrap_or_default();
        for path in before.iter().filter(|p| !found.contains_key(*p)) {
            self.take_diagnostics(path, &owner, &Value::Null);
        }
        for (path, problems) in found {
            // A language server knows better about what is open.
            let served = closed_only && self.document_at(&path).is_some_and(|id| !self.servers_of(id).is_empty());
            self.take_diagnostics(&path, &owner, &if served { Value::Null } else { Value::Array(problems) });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(name: &str, text: &str) -> Vec<(String, u64, u64, u64, String)> {
        let matchers = read_matchers(&json!(name), Path::new("/w"), &|t: &str| t.replace("${workspaceFolder}", "/w").replace("${cwd}", "/w")).unwrap();
        let mut reader = Reader::new(matchers.into_iter().next().unwrap());
        text.lines().for_each(|l| reader.read(l));
        let place = |p: &Value, key: &str| p["range"]["start"][key].as_u64().unwrap();
        reader.found.iter().flat_map(|(path, all)| all.iter().map(|p| (path.display().to_string(), place(p, "line"), place(p, "character"), p["severity"].as_u64().unwrap(), p["message"].as_str().unwrap().to_string()))).collect()
    }

    #[test]
    fn compilers_are_understood() {
        let tsc = "src/a.ts(3,7): error TS2322: Type 'string' is not assignable to type 'number'.\nsrc/b.ts:1:2 - error TS1: x\nFound 2 errors.";
        assert_eq!(read("$tsc", tsc), [("/w/src/a.ts".into(), 2, 6, 1, "Type 'string' is not assignable to type 'number'.".into()), ("/w/src/b.ts".into(), 0, 1, 1, "x".into())]);
        let rustc = "warning: unused variable: `x`\n --> src/main.rs:2:9\n  |\nerror[E0308]: mismatched types\n  --> src/lib.rs:10:5\n";
        assert_eq!(read("$rustc", rustc), [("/w/src/lib.rs".into(), 9, 4, 1, "mismatched types".into()), ("/w/src/main.rs".into(), 1, 8, 2, "unused variable: `x`".into())]);
        let eslint = "/w/a.js\n  1:10  error    'x' is not defined  no-undef\n  2:1   warning  Unexpected console statement  no-console\n\n/w/b.js\n  5:2  error  y  z\n";
        let found = read("$eslint-stylish", eslint);
        assert_eq!(found.iter().map(|f| (f.0.as_str(), f.1, f.2, f.3)).collect::<Vec<_>>(), [("/w/a.js", 0, 9, 1), ("/w/a.js", 1, 0, 2), ("/w/b.js", 4, 1, 1)]);
        assert_eq!(read("$gcc", "main.c:4:10: fatal error: foo.h: No such file or directory\n")[0].4, "foo.h: No such file or directory");
        assert_eq!(read("$go", "./main.go:7:2: undefined: x\n")[0], ("/w/main.go".into(), 6, 1, 1, "undefined: x".into()));
    }

    #[test]
    fn every_known_matcher_can_be_read() {
        for name in ["msCompile", "lessCompile", "gulp-tsc", "jshint", "jshint-stylish", "eslint-compact", "eslint-stylish", "go", "tsc", "tsc-watch", "tsgo-watch", "nvcc", "gcc", "rustc", "rustc-watch", "rust-panic"] {
            assert_eq!(read_matchers(&json!(format!("${name}")), Path::new("/"), &str::to_string).unwrap().len(), 1, "{name}");
        }
        for name in ["cpp", "csc", "vb"] {
            read_pattern(&json!(name)).unwrap();
        }
        assert!(read_matchers(&json!("$nothing"), Path::new("/"), &str::to_string).is_err());
    }

    #[test]
    fn files_define_tasks() {
        let file = crate::jsonc::parse(
            r#"{
            "version": "2.0.0",
            "options": {"env": {"A": "1"}},
            "tasks": [
                {"label": "make", "command": "make", "args": ["-j", "all of it"], "options": {"env": {"B": "2"}}, "group": {"kind": "build", "isDefault": true}},
                {"type": "npm", "script": "lint:fix"},
                {"label": "other", "command": "x", "linux": {"command": "y"}, "osx": {"command": "y"}},
                {"label": "all", "dependsOn": ["make", "other"]},
            ]}"#,
        )
        .unwrap();
        let tasks = of_file(&file, Path::new("/w"));
        assert_eq!(tasks.iter().map(|t| t.label.as_str()).collect::<Vec<_>>(), ["make", "npm: lint:fix", "other", "all"]);
        assert_eq!(tasks[0].line("npm").unwrap(), "make -j 'all of it'");
        assert_eq!(tasks[0].group(), (Some("build"), true));
        assert_eq!(tasks[0].definition["options"]["env"], json!({"A": "1", "B": "2"}));
        assert_eq!(tasks[1].line("pnpm").unwrap(), "pnpm run lint:fix");
        assert_eq!(tasks[2].line("npm").unwrap(), "y");
        assert_eq!(tasks[3].line("npm"), None);
    }

    #[test]
    fn variables_are_filled_in() {
        let known = |name: &str| (name == "file").then(|| "/w/a.c".to_string());
        assert_eq!(fill("cc ${file} -o ${other} ${", &known), "cc /w/a.c -o ${other} ${");
        let mut names = Vec::new();
        inputs_in("a ${input:one} ${input:two} ${input:one}", &mut names);
        assert_eq!(names, ["one", "two"]);
    }
}
