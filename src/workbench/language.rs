//! What language servers do for the window: they are told of every edit, and asked for problems,
//! names, colors and places.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::code::Mention;
use super::documents::Show;
use super::fixes::Bulb;
use super::outline::{KINDS, Symbol};
use super::panel::Problem;
use super::quick::{Action, Item};
use super::{App, Focus, Message};
use crate::editor::document::{Diagnostic, InlayHint, Origin, SemanticToken, Severity};
use crate::editor::folding::{Fold, FoldKind};
use crate::editor::{Document, DocumentId};
use crate::lsp::{self, Client, Incoming, servers};
use crate::text::buffer::{Edit, EditKind};
use crate::text::{Buffer, Change, Selections, words};

/// A document the servers know of.
struct Synced {
    clients: Vec<u32>,
    uri: String,
}

/// A place in some file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub path: PathBuf,
    /// Lines, and columns in UTF-16 units.
    pub start: (usize, usize),
    pub end: (usize, usize),
}

impl Location {
    /// Reads a `Location` or a `LocationLink`.
    pub fn read(value: &Value) -> Option<Location> {
        let uri = value["uri"].as_str().or(value["targetUri"].as_str())?;
        let range = if value["targetSelectionRange"].is_object() { &value["targetSelectionRange"] } else { &value["range"] };
        Some(Location { path: lsp::path_of(uri)?, start: lsp::line_column(&range["start"]), end: lsp::line_column(&range["end"]) })
    }

    pub fn show(&self) -> Show {
        Show { at: Some(self.start), utf16: true, ..Show::default() }
    }
}

/// Something above a line that can be clicked, such as `Run Test`.
#[derive(Debug, Clone)]
pub struct Lens {
    pub at: usize,
    pub title: String,
    pub command: Value,
    raw: Value,
    client: u32,
}

#[derive(Default)]
pub struct Services {
    pub clients: Vec<Client<App>>,
    synced: BTreeMap<DocumentId, Synced>,
    /// How often a server ended by itself, by name and root.
    ended: HashMap<(String, PathBuf), u32>,
    /// Programs looked for, and where they were found.
    programs: HashMap<String, Option<String>>,
    /// Servers that were offered to be fetched since the start.
    pub offered: HashSet<&'static str>,
    /// When to ask about what is shown again, after the last edit.
    pub due: Option<Instant>,
    /// What was asked for last: the document, its version, and the lines that show.
    asked: Option<(DocumentId, u64, usize)>,
    /// The places of the name at the cursor, with the document and its version.
    pub occurrences: Option<(DocumentId, u64, Rc<[(Range<usize>, Mention)]>)>,
    /// What was selected in the last frame: the document, its version, and both ends.
    cursor: Option<(DocumentId, u64, usize, usize)>,
    /// When to ask for those places, and for what can be done about the line.
    cursor_due: Option<Instant>,
    bulb_due: Option<Instant>,
    pub bulb: Option<Bulb>,
    /// Changes that cannot be made now are listed, too.
    pub all_fixes: bool,
    /// A command that waits for the servers of a document to have started, and the cursor there.
    later: Option<(String, DocumentId, usize)>,
    pub lenses: HashMap<DocumentId, Vec<Lens>>,
}

/// Commands that have to wait while a server starts, as nobody knows yet what it can do.
const NEED_SERVERS: &[&str] = &[
    "editor.action.revealDefinition", "editor.action.revealDefinitionAside", "editor.action.peekDefinition", "editor.action.revealDeclaration", "editor.action.peekDeclaration", "editor.action.goToDeclaration",
    "editor.action.goToTypeDefinition", "editor.action.peekTypeDefinition", "editor.action.goToImplementation", "editor.action.peekImplementation", "editor.action.goToReferences",
    "editor.action.referenceSearch.trigger", "editor.action.rename", "editor.action.formatDocument", "editor.action.formatDocument.none", "editor.action.formatSelection", "editor.action.showHover", "editor.showCallHierarchy", "editor.showTypeHierarchy",
    "editor.action.quickFix", "editor.action.refactor", "editor.action.sourceAction", "editor.action.organizeImports", "editor.action.fixAll", "editor.action.autoFix", "editor.action.triggerParameterHints",
];

/// The capability a method registered later belongs to.
fn capability(method: &str) -> Option<&'static str> {
    Some(match method {
        "textDocument/completion" => "completionProvider",
        "textDocument/hover" => "hoverProvider",
        "textDocument/signatureHelp" => "signatureHelpProvider",
        "textDocument/definition" => "definitionProvider",
        "textDocument/typeDefinition" => "typeDefinitionProvider",
        "textDocument/implementation" => "implementationProvider",
        "textDocument/declaration" => "declarationProvider",
        "textDocument/references" => "referencesProvider",
        "textDocument/documentHighlight" => "documentHighlightProvider",
        "textDocument/documentSymbol" => "documentSymbolProvider",
        "textDocument/codeAction" => "codeActionProvider",
        "textDocument/codeLens" => "codeLensProvider",
        "textDocument/formatting" => "documentFormattingProvider",
        "textDocument/rangeFormatting" => "documentRangeFormattingProvider",
        "textDocument/onTypeFormatting" => "documentOnTypeFormattingProvider",
        "textDocument/rename" => "renameProvider",
        "textDocument/prepareCallHierarchy" => "callHierarchyProvider",
        "textDocument/prepareTypeHierarchy" => "typeHierarchyProvider",
        "textDocument/foldingRange" => "foldingRangeProvider",
        "textDocument/selectionRange" => "selectionRangeProvider",
        "textDocument/inlayHint" => "inlayHintProvider",
        "textDocument/semanticTokens" => "semanticTokensProvider",
        "textDocument/diagnostic" => "diagnosticProvider",
        "workspace/symbol" => "workspaceSymbolProvider",
        "workspace/didChangeWatchedFiles" => "watchedFiles",
        "workspace/didChangeConfiguration" => "configuration",
        _ => return None,
    })
}

/// Whether the TypeScript a program would use, or is, has a file in its library.
fn near_package(program: &Path, file: &str) -> bool {
    let Ok(real) = program.canonicalize() else { return false };
    let packages = real.ancestors().filter(|a| a.file_name().is_some_and(|n| n == "node_modules"));
    packages.map(|p| p.join("typescript/lib").join(file)).any(|p| p.is_file())
}

/// Lays one object of settings over another.
fn overlay(base: &mut Value, over: &Value) {
    match (base, over) {
        (Value::Object(base), Value::Object(over)) => {
            for (key, value) in over {
                overlay(base.entry(key.clone()).or_insert(Value::Null), value);
            }
        }
        (base, over) if !over.is_null() => *base = over.clone(),
        _ => {}
    }
}

/// The text edits of a list, for a buffer.
pub fn text_edits(buffer: &Buffer, edits: &Value) -> Vec<Edit> {
    edits.as_array().into_iter().flatten().filter_map(|e| Some(Edit::new(lsp::offsets(buffer, &e["range"]), e["newText"].as_str()?))).collect()
}

fn read_symbols(buffer: &Buffer, list: &Value) -> Vec<Symbol> {
    let mut out = Vec::new();
    for value in list.as_array().into_iter().flatten() {
        let kind = KINDS.get(value["kind"].as_u64().unwrap_or(0) as usize).copied().unwrap_or_default();
        let whole = if value["location"].is_object() { &value["location"]["range"] } else { &value["range"] };
        let name = if value["selectionRange"].is_object() { &value["selectionRange"] } else { whole };
        let deprecated = value["deprecated"] == true || value["tags"].as_array().is_some_and(|t| t.contains(&json!(1)));
        out.push(Symbol {
            name: value["name"].as_str().unwrap_or_default().to_string(),
            detail: value["detail"].as_str().unwrap_or_default().to_string(),
            kind,
            range: lsp::offsets(buffer, whole),
            name_range: lsp::offsets(buffer, name),
            children: read_symbols(buffer, &value["children"]),
            deprecated,
        });
    }
    out
}

impl Services {
    /// Programs may have come or gone: look for them again.
    pub fn forget_programs(&mut self) {
        self.programs.clear();
    }

    /// Something changed that decides whether there is a light bulb.
    pub fn look_for_bulb(&mut self) {
        self.bulb_due = Some(Instant::now() + Duration::from_millis(250));
    }
}

impl App {
    // Servers.

    /// Where a program is that the settings or the table of servers name.
    pub fn find_program(&mut self, name: &str) -> Option<String> {
        if let Some(known) = self.services.programs.get(name) {
            return known.clone();
        }
        let found = if self.files.is_remote() {
            let output = self.files.command("sh", &["-c", &format!("command -v {}", crate::files::quote(name))], &self.root()).output().ok()?;
            let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
            (output.status.success() && !path.is_empty()).then_some(path)
        } else if name.contains('/') {
            let path = self.resolve(name);
            path.is_file().then(|| path.display().to_string())
        } else {
            // Tools a project brings along come first.
            let mut places: Vec<PathBuf> = Vec::new();
            for folder in &self.folders {
                places.extend([folder.join("node_modules/.bin"), folder.join(".venv/bin"), folder.join("venv/bin")]);
            }
            places.extend(self.extensions.program_folders());
            places.extend(std::env::var_os("PATH").iter().flat_map(std::env::split_paths));
            let home = crate::paths::home();
            places.extend([".cargo/bin", ".local/bin", "go/bin", ".bun/bin", ".local/share/pnpm", ".npm-global/bin"].map(|p| home.join(p)));
            // Last come those that were fetched because there was nothing else.
            places.extend(super::provide::programs());
            let fits = |path: &PathBuf| match name {
                // This one works through TypeScript's own server, which version 7 no longer has;
                // that is a language server itself.
                "typescript-language-server" => self.folders.iter().any(|f| f.join("node_modules/typescript/lib/tsserver.js").is_file()) || near_package(path, "tsserver.js"),
                "tsc" => near_package(path, "getExePath.js"),
                _ => true,
            };
            places.iter().map(|p| p.join(name)).find(|p| p.is_file() && fits(p)).map(|p| p.display().to_string())
        };
        self.services.programs.insert(name.to_string(), found.clone());
        found
    }

    /// Lets the servers for a document know of it, starting those that do not run yet.
    pub fn serve(&mut self, id: DocumentId) {
        if self.services.synced.contains_key(&id) {
            return;
        }
        let Some(document) = self.documents.get(&id) else { return };
        let (Origin::File(path) | Origin::New(path)) = &document.origin else { return };
        let (path, language) = (path.clone(), document.language.clone());
        if document.buffer.len() > 20 << 20 {
            return;
        }
        let custom = self.config.get(crate::config::LANGUAGE_SERVERS).clone();
        if custom == Value::Bool(false) {
            return;
        }
        let workspace = self.folders.iter().find(|f| path.starts_with(f)).cloned();
        let files = self.files.clone();
        let exists = |p: &Path| files.exists(p);
        // Which programs are there is found out before, as looking changes what is remembered.
        let mut names: Vec<String> = servers::servers_for(&language, &custom, &|_| true, &|name| Some(name.to_string())).into_iter().map(|s| s.command[0].clone()).collect();
        names.extend(servers::suggestions(&language));
        let found: HashMap<String, Option<String>> = names.into_iter().map(|name| (name.clone(), self.find_program(&name))).collect();
        let near = |roots: &[String]| {
            let top = workspace.clone();
            path.ancestors().skip(1).take_while(|f| top.as_ref().is_none_or(|t| f.starts_with(t))).any(|f| roots.iter().any(|r| exists(&f.join(r))))
        };
        let wanted = servers::servers_for(&language, &custom, &near, &|name| found.get(name).cloned().flatten());
        let mut clients = Vec::new();
        for server in wanted {
            let root = servers::root_of(&path, workspace.as_deref(), &server.roots, &exists);
            let running = self.services.clients.iter().find(|c| c.server.name == server.name && (c.root == root || root.starts_with(&c.root)));
            match running.map(|c| c.id) {
                Some(client) => clients.push(client),
                None => clients.extend(self.start_server(server, root)),
            }
        }
        if clients.is_empty() {
            return self.offer_server(&language);
        }
        let uri = lsp::uri(&path);
        let Some(document) = self.documents.get(&id) else { return };
        // The names of languages are those of VS Code, which the protocol took over.
        let item = json!({"uri": uri, "languageId": language, "version": document.buffer.version, "text": document.buffer.plain()});
        for client in &clients {
            if let Some(client) = self.services.clients.iter_mut().find(|c| c.id == *client) {
                client.notify("textDocument/didOpen", json!({"textDocument": item}));
            }
        }
        self.services.synced.insert(id, Synced { clients, uri });
        // What a server says of the symbols is better than what was guessed without one.
        if self.outline.made_for.is_some_and(|(of, _)| of == id) {
            self.outline.made_for = None;
        }
        self.services.due = Some(Instant::now() + Duration::from_millis(100));
        self.services.asked = None;
    }

    /// Serves a document anew, as other servers may be there for it now.
    pub fn serve_better(&mut self, id: DocumentId) {
        self.forget_document(id);
        self.serve(id);
    }

    fn start_server(&mut self, server: servers::Server, root: PathBuf) -> Option<u32> {
        let key = (server.name.clone(), root.clone());
        if self.services.ended.get(&key).is_some_and(|n| *n >= 4) {
            return None;
        }
        let id = self.next_id();
        let jobs = self.jobs.clone();
        let tell = move |incoming: Incoming| {
            let _ = jobs.send(Message::Finish(Box::new(move |app| app.server_says(id, incoming))));
        };
        let name = server.name.clone();
        self.output.append(&name, &format!("[info] starting {} in {}", server.command.join(" "), root.display()));
        let options = server.options.clone();
        let mut client = match Client::start(id, server, root.clone(), &self.files, &[], tell) {
            Ok(client) => client,
            Err(error) => {
                self.output.append(&name, &format!("[error] {error}"));
                *self.services.ended.entry(key).or_default() += 4;
                return None;
            }
        };
        // Settings under the name of the server are its options too, as rust-analyzer wants it.
        let mut options = options;
        let section = self.config.section(&name);
        if section.as_object().is_some_and(|s| !s.is_empty()) && name == "rust-analyzer" {
            if options.is_null() {
                options = json!({});
            }
            overlay(&mut options, &section);
        }
        let folder = json!({"uri": lsp::uri(&root), "name": super::editors::file_name(&root)});
        let params = json!({
            "processId": if self.files.is_remote() { Value::Null } else { json!(std::process::id()) },
            "clientInfo": {"name": "ttycode", "version": env!("CARGO_PKG_VERSION")},
            "locale": "en",
            "rootPath": root.display().to_string(),
            "rootUri": lsp::uri(&root),
            "capabilities": lsp::client_capabilities(),
            "initializationOptions": options,
            "trace": "off",
            "workspaceFolders": [folder],
        });
        client.request("initialize", params, move |app: &mut App, answer| app.server_ready(id, answer));
        self.services.clients.push(client);
        Some(id)
    }

    fn server_ready(&mut self, id: u32, answer: Result<Value, String>) {
        let Some(at) = self.services.clients.iter().position(|c| c.id == id) else { return };
        match answer {
            Ok(result) => {
                self.services.clients[at].initialized(result["capabilities"].clone());
                self.tell_settings();
                self.services.asked = None;
                self.services.due = Some(Instant::now());
                // What is at the cursor may be known now.
                self.services.cursor = None;
            }
            Err(error) => {
                let name = self.services.clients[at].server.name.clone();
                self.output.append(&name, &format!("[error] it did not start: {error}"));
                self.services.clients.remove(at);
            }
        }
    }

    /// Tells servers their settings where those have changed.
    pub fn tell_settings(&mut self) {
        for at in 0..self.services.clients.len() {
            if !self.services.clients[at].ready {
                continue;
            }
            let mut sections: Vec<String> = Vec::new();
            for (_, options) in self.services.clients[at].registered.get("configuration").into_iter().flatten() {
                sections.extend(options["section"].as_str().map(str::to_string));
                sections.extend(options["section"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_string)));
            }
            let watched: Vec<Value> = sections.iter().map(|s| self.settings_for(at, s)).collect();
            let settings = self.settings_for(at, "");
            self.services.clients[at].configure(settings, &watched);
        }
    }

    /// The settings a server sees: its defaults with those of the user on top.
    fn settings_for(&self, client: usize, section: &str) -> Value {
        let server = &self.services.clients[client].server;
        let mut value = match section {
            "" => server.settings.clone(),
            section => section.split('.').fold(server.settings.clone(), |at, part| at.get(part).cloned().unwrap_or(Value::Null)),
        };
        // ESLint asks for everything at once, under no name.
        if server.name == "eslint" {
            value = server.settings.clone();
        }
        let own = if section.is_empty() {
            let mut all = serde_json::Map::new();
            for name in server.settings.as_object().into_iter().flatten().map(|(k, _)| k.clone()).chain([server.name.clone()]) {
                all.insert(name.clone(), self.config.section(&name));
            }
            Value::Object(all)
        } else {
            let exact = self.config.get(section);
            if exact.is_null() { self.config.section(section) } else { exact.clone() }
        };
        overlay(&mut value, &own);
        value
    }

    fn server_says(&mut self, id: u32, incoming: Incoming) {
        let Some(at) = self.services.clients.iter().position(|c| c.id == id) else { return };
        let name = self.services.clients[at].server.name.clone();
        match incoming {
            Incoming::Log(line) => self.output.append(&name, &line),
            Incoming::Ended(_) => self.server_ended(at),
            Incoming::Message(message) => {
                let method = message["method"].as_str().map(str::to_string);
                match (method, message.get("id").filter(|i| !i.is_null()).cloned()) {
                    (Some(method), Some(request)) => {
                        let answer = self.server_asks(id, &method, &message["params"], &request);
                        if let Some(client) = self.services.clients.iter_mut().find(|c| c.id == id) {
                            match answer {
                                Some(Ok(answer)) => client.answer(request, answer),
                                Some(Err(error)) => client.refuse(request, &error),
                                // It is answered later.
                                None => {}
                            }
                        }
                    }
                    (Some(method), None) => self.server_tells(id, &method, &message["params"]),
                    (None, Some(request)) => {
                        let then = self.services.clients[at].take(&request);
                        let answer = match &message["error"] {
                            Value::Null => Ok(message["result"].clone()),
                            error => Err(error["message"].as_str().unwrap_or("it failed").to_string()),
                        };
                        if let Some(then) = then {
                            then(self, answer);
                        }
                    }
                    (None, None) => {}
                }
            }
        }
    }

    fn server_ended(&mut self, at: usize) {
        let mut client = self.services.clients.remove(at);
        let (name, root) = (client.server.name.clone(), client.root.clone());
        let code = client.exit_code();
        let count = {
            let count = self.services.ended.entry((name.clone(), root)).or_default();
            // One that never got as far as to answer is as good as not installed.
            *count += if client.ready { 1 } else { 1000 };
            *count
        };
        self.output.append(&name, &format!("[error] the server ended{}", code.map_or(String::new(), |c| format!(" with code {c}"))));
        let gone = client.id;
        let documents: Vec<DocumentId> = self.services.synced.iter().filter(|(_, s)| s.clients.contains(&gone)).map(|(id, _)| *id).collect();
        for synced in self.services.synced.values_mut() {
            synced.clients.retain(|c| *c != gone);
        }
        for path in self.problems.files.keys().cloned().collect::<Vec<_>>() {
            self.set_problems(&path, &name, Vec::new());
        }
        if count >= 1000 {
            self.output.append(&name, "[info] it will not be started again; \"Developer: Restart Language Servers\" tries once more");
        } else if count < 4 {
            // It gets another chance or three.
            for id in documents {
                self.forget_document(id);
                self.serve(id);
            }
        } else {
            let show: Action = { let name = name.clone(); Rc::new(move |app: &mut App| app.show_output(&name)) };
            self.notify("error", &format!("The {name} server crashed several times. It will not be restarted. See the output for more information."), vec![("Go to output", show)]);
        }
    }

    pub fn restart_servers(&mut self) {
        for client in &mut self.services.clients {
            client.stop();
        }
        self.services.clients.clear();
        self.services.ended.clear();
        self.services.programs.clear();
        let documents: Vec<DocumentId> = std::mem::take(&mut self.services.synced).into_keys().collect();
        for id in documents {
            if let Some(document) = self.documents.get_mut(&id) {
                document.diagnostics.clear();
            }
            self.serve(id);
        }
        self.problems.files.clear();
        self.problems_changed();
    }

    pub fn stop_servers(&mut self) {
        self.services.clients.iter_mut().for_each(Client::stop);
        // They get a moment to write what they have to.
        if !self.services.clients.is_empty() {
            std::thread::sleep(Duration::from_millis(60));
        }
        self.services.clients.clear();
    }

    /// Answers a request of a server; `None` when the answer comes later.
    fn server_asks(&mut self, id: u32, method: &str, params: &Value, request: &Value) -> Option<Result<Value, String>> {
        let at = self.services.clients.iter().position(|c| c.id == id)?;
        Some(Ok(match method {
            "workspace/configuration" => {
                let items = params["items"].as_array().cloned().unwrap_or_default();
                Value::Array(items.iter().map(|i| self.settings_for(at, i["section"].as_str().unwrap_or_default())).collect())
            }
            "client/registerCapability" => {
                for one in params["registrations"].as_array().into_iter().flatten() {
                    if let (Some(name), Some(key)) = (one["method"].as_str().and_then(capability), one["id"].as_str()) {
                        self.services.clients[at].registered.entry(name.to_string()).or_default().push((key.to_string(), one["registerOptions"].clone()));
                    }
                }
                self.services.asked = None;
                self.services.due = Some(Instant::now() + Duration::from_millis(50));
                Value::Null
            }
            "client/unregisterCapability" => {
                for one in params["unregisterations"].as_array().into_iter().flatten() {
                    if let (Some(name), Some(key)) = (one["method"].as_str().and_then(capability), one["id"].as_str()) {
                        let registered = &mut self.services.clients[at].registered;
                        if let Some(list) = registered.get_mut(name) {
                            list.retain(|(k, _)| k != key);
                            if list.is_empty() {
                                registered.remove(name);
                            }
                        }
                    }
                }
                Value::Null
            }
            "window/workDoneProgress/create" => Value::Null,
            "workspace/workspaceFolders" => {
                let client = &self.services.clients[at];
                json!([{"uri": lsp::uri(&client.root), "name": super::editors::file_name(&client.root)}])
            }
            "workspace/applyEdit" => {
                let applied = self.apply_workspace_edit(&params["edit"]);
                json!({"applied": applied})
            }
            "window/showDocument" => {
                let uri = params["uri"].as_str().unwrap_or_default().to_string();
                match lsp::path_of(&uri).filter(|_| params["external"] != true) {
                    Some(path) => {
                        let at = params["selection"].is_object().then(|| lsp::line_column(&params["selection"]["start"]));
                        self.open(&path, Show { at, utf16: true, ..Show::default() });
                    }
                    None => self.open_url(&uri),
                }
                json!({"success": true})
            }
            "window/showMessageRequest" => {
                let severity = message_severity(params);
                let text = params["message"].as_str().unwrap_or_default().to_string();
                let actions: Vec<Value> = params["actions"].as_array().cloned().unwrap_or_default();
                if actions.is_empty() {
                    self.notify(severity, &text, Vec::new());
                    return Some(Ok(Value::Null));
                }
                let titles: Vec<String> = actions.iter().map(|a| a["title"].as_str().unwrap_or_default().to_string()).collect();
                let buttons: Vec<(&str, Action)> = titles
                    .iter()
                    .zip(&actions)
                    .map(|(title, action)| {
                        let (request, action) = (request.clone(), action.clone());
                        let act: Action = Rc::new(move |app: &mut App| {
                            if let Some(client) = app.services.clients.iter_mut().find(|c| c.id == id) {
                                client.answer(request.clone(), action.clone());
                            }
                        });
                        (title.as_str(), act)
                    })
                    .collect();
                self.notify(severity, &text, buttons);
                return None;
            }
            "workspace/semanticTokens/refresh" | "workspace/inlayHint/refresh" | "workspace/codeLens/refresh" | "workspace/diagnostic/refresh" | "workspace/foldingRange/refresh" => {
                self.services.asked = None;
                self.services.due = Some(Instant::now() + Duration::from_millis(100));
                Value::Null
            }
            // tsserver plugins of Vue and the like are not there.
            _ => return Some(Err(format!("{method} is not supported"))),
        }))
    }

    fn server_tells(&mut self, id: u32, method: &str, params: &Value) {
        let Some(at) = self.services.clients.iter().position(|c| c.id == id) else { return };
        let name = self.services.clients[at].server.name.clone();
        match method {
            "textDocument/publishDiagnostics" => {
                if let Some(path) = params["uri"].as_str().and_then(lsp::path_of) {
                    self.take_diagnostics(&path, &name, &params["diagnostics"]);
                }
            }
            "window/logMessage" => {
                let text = params["message"].as_str().unwrap_or_default().to_string();
                self.output.append(&name, &format!("[{}] {text}", message_severity(params)));
            }
            "window/showMessage" => {
                let text = params["message"].as_str().unwrap_or_default().to_string();
                self.notify(message_severity(params), &format!("{name}: {text}"), Vec::new());
            }
            "$/progress" => {
                let token = params["token"].to_string();
                let value = &params["value"];
                let progress = &mut self.services.clients[at].progress;
                let known = progress.iter().position(|(t, _)| *t == token);
                match value["kind"].as_str() {
                    Some("end") => {
                        if let Some(known) = known {
                            progress.remove(known);
                        }
                        // What it found out meanwhile may change all that it says.
                        self.services.asked = None;
                        self.services.due = Some(Instant::now() + Duration::from_millis(200));
                    }
                    Some(_) => {
                        let title = value["title"].as_str().map(str::to_string).or_else(|| known.map(|k| progress[k].1.split(':').next().unwrap_or_default().to_string())).unwrap_or_default();
                        let mut text = title;
                        if let Some(message) = value["message"].as_str() {
                            text.push_str(&format!(": {message}"));
                        }
                        if let Some(percent) = value["percentage"].as_f64() {
                            text.push_str(&format!(" ({}%)", percent.round()));
                        }
                        match known {
                            Some(known) => progress[known].1 = text,
                            None => progress.push((token, text)),
                        }
                    }
                    None => {}
                }
            }
            _ => {}
        }
    }

    // Documents.

    /// Tells servers of edits, given from the end of the text to its start.
    pub fn sync_changes(&mut self, id: DocumentId, changes: &[Change]) {
        let Some(synced) = self.services.synced.get(&id) else { return };
        let Some(document) = self.documents.get(&id) else { return };
        let version = document.buffer.version;
        for client in &synced.clients {
            let Some(client) = self.services.clients.iter_mut().find(|c| c.id == *client) else { continue };
            let sync = &client.capabilities["textDocumentSync"];
            let kind = sync.as_u64().or(sync["change"].as_u64()).unwrap_or(1);
            let changes: Vec<Value> = if kind == 2 || !client.ready {
                changes
                    .iter()
                    .map(|c| json!({"range": {"start": {"line": c.start.line, "character": c.start_utf16}, "end": {"line": c.end.line, "character": c.end_utf16}}, "text": c.text}))
                    .collect()
            } else {
                vec![json!({"text": document.buffer.plain()})]
            };
            client.notify("textDocument/didChange", json!({"textDocument": {"uri": synced.uri, "version": version}, "contentChanges": changes}));
        }
        self.services.due = Some(Instant::now() + Duration::from_millis(250));
    }

    pub fn sync_saved(&mut self, path: &Path) {
        let Some((id, synced)) = self.services.synced.iter().find(|(id, _)| self.documents.get(id).is_some_and(|d| d.path() == Some(path))) else {
            // A new file, or one that was not served before.
            if let Some(id) = self.document_at(path) {
                self.serve(id);
            }
            return;
        };
        let text = self.documents.get(id).map(|d| d.buffer.plain()).unwrap_or_default();
        for client in &synced.clients {
            let Some(client) = self.services.clients.iter_mut().find(|c| c.id == *client) else { continue };
            let mut params = json!({"textDocument": {"uri": synced.uri}});
            if client.capabilities["textDocumentSync"]["save"]["includeText"] == true {
                params["text"] = json!(text);
            }
            client.notify("textDocument/didSave", params);
        }
        self.files_changed(&[(path.to_path_buf(), 2)]);
        self.services.asked = None;
        self.services.due = Some(Instant::now() + Duration::from_millis(100));
    }

    /// Tells servers that files were made (1), changed (2) or deleted (3).
    pub fn files_changed(&mut self, files: &[(PathBuf, u8)]) {
        let changes: Vec<Value> = files.iter().map(|(p, kind)| json!({"uri": lsp::uri(p), "type": kind})).collect();
        for client in self.services.clients.iter_mut().filter(|c| c.registered.contains_key("watchedFiles")) {
            let mine: Vec<&Value> = files.iter().zip(&changes).filter(|((p, _), _)| p.starts_with(&client.root)).map(|(_, c)| c).collect();
            if !mine.is_empty() {
                client.notify("workspace/didChangeWatchedFiles", json!({"changes": mine}));
            }
        }
    }

    /// Takes a document for one in another language, and tells the servers of both.
    pub fn speak(&mut self, id: DocumentId, language: &str) {
        let Some(document) = self.documents.get_mut(&id).filter(|d| d.language != language) else { return };
        document.set_language(language, &self.languages, &self.config, &self.theme);
        document.diagnostics = Default::default();
        self.forget_document(id);
        self.serve(id);
    }

    /// The document is closed, or belongs to another language now.
    pub fn forget_document(&mut self, id: DocumentId) {
        self.services.lenses.remove(&id);
        let Some(synced) = self.services.synced.remove(&id) else { return };
        for client in &synced.clients {
            if let Some(client) = self.services.clients.iter_mut().find(|c| c.id == *client) {
                client.notify("textDocument/didClose", json!({"textDocument": {"uri": synced.uri}}));
            }
        }
    }

    /// Whether a server of a document can do something.
    pub fn served(&self, id: DocumentId, capability: &str) -> Option<u32> {
        let synced = self.services.synced.get(&id)?;
        synced.clients.iter().copied().find(|c| self.services.clients.iter().any(|client| client.id == *c && client.ready && client.can(capability)))
    }

    /// Whether the active document has a server that can do something, for `when` clauses. One
    /// that just starts gets the benefit of the doubt.
    pub fn active_can(&self, capability: &str) -> bool {
        self.active().is_some_and(|(_, d)| self.served(d.id, capability).is_some() || self.starting(d.id))
    }

    /// Whether a server of a document has yet to tell what it can do.
    fn starting(&self, id: DocumentId) -> bool {
        self.services.synced.get(&id).is_some_and(|s| self.services.clients.iter().any(|c| !c.ready && s.clients.contains(&c.id)))
    }

    /// Puts a command off until the servers it needs have started. False when it need not wait.
    pub fn wait_for_servers(&mut self, command: &str) -> bool {
        let Some((id, head)) = self.active().map(|(view, document)| (document.id, view.head())) else { return false };
        let wait = NEED_SERVERS.contains(&command) && self.starting(id);
        if wait {
            self.services.later = Some((command.to_string(), id, head));
        }
        wait
    }

    pub fn servers_of(&self, id: DocumentId) -> Vec<u32> {
        self.services.synced.get(&id).map(|s| s.clients.clone()).unwrap_or_default()
    }

    /// Asks the first server of a document that can answer. `params` gets the document filled in.
    pub fn ask_server(&mut self, id: DocumentId, capability: &str, method: &str, params: Value, then: impl FnOnce(&mut App, Value) + 'static) -> bool {
        match self.served(id, capability) {
            Some(client) => self.ask_client(client, id, method, params, then),
            None => false,
        }
    }

    pub fn ask_client(&mut self, client: u32, id: DocumentId, method: &str, mut params: Value, then: impl FnOnce(&mut App, Value) + 'static) -> bool {
        let Some(synced) = self.services.synced.get(&id) else { return false };
        params["textDocument"] = json!({"uri": synced.uri});
        let Some(client) = self.services.clients.iter_mut().find(|c| c.id == client) else { return false };
        client.request(method, params, move |app, answer| then(app, answer.unwrap_or(Value::Null)));
        true
    }

    pub fn take_diagnostics(&mut self, path: &Path, owner: &str, list: &Value) {
        let owned = |value: &Value| (value["source"].as_str().unwrap_or(owner).to_string(), value["code"].as_str().map(str::to_string).or_else(|| value["code"].as_i64().map(|n| n.to_string())).unwrap_or_default());
        let severity = |value: &Value| match value["severity"].as_u64() {
            Some(2) => Severity::Warning,
            Some(3) => Severity::Info,
            Some(4) => Severity::Hint,
            _ => Severity::Error,
        };
        let problems = list
            .as_array()
            .into_iter()
            .flatten()
            .map(|value| {
                let (source, code) = owned(value);
                Problem {
                    at: lsp::line_column(&value["range"]["start"]),
                    until: lsp::line_column(&value["range"]["end"]),
                    severity: severity(value),
                    message: value["message"].as_str().unwrap_or_default().to_string(),
                    source,
                    code,
                    owner: owner.to_string(),
                }
            })
            .collect();
        if let Some(id) = self.document_at(path)
            && let Some(document) = self.documents.get_mut(&id)
        {
            document.diagnostics.retain(|d| d.owner != owner);
            for value in list.as_array().into_iter().flatten() {
                let (source, code) = owned(value);
                let tags: Vec<u64> = value["tags"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
                document.diagnostics.push(Diagnostic {
                    range: lsp::offsets(&document.buffer, &value["range"]),
                    severity: severity(value),
                    message: value["message"].as_str().unwrap_or_default().to_string(),
                    source,
                    code,
                    code_link: value["codeDescription"]["href"].as_str().map(str::to_string),
                    unnecessary: tags.contains(&1),
                    deprecated: tags.contains(&2),
                    owner: owner.to_string(),
                    raw: value.clone(),
                });
            }
            document.diagnostics.sort_by_key(|d| (d.range.start, d.severity));
            self.services.look_for_bulb();
        }
        self.set_problems(path, owner, problems);
    }

    // What is asked again whenever text or place change.

    /// Called with every frame: notices that the cursor or the visible part moved, and asks
    /// servers once things have been still for a moment.
    pub fn follow_language(&mut self) {
        let now = Instant::now();
        let Some((view, document)) = self.active() else { return };
        let (id, version, primary) = (document.id, document.buffer.version, view.selections.primary());
        let top = view.first_row() / 40;
        if let Some((_, of, head)) = &self.services.later {
            let moved = (*of, *head) != (id, primary.head);
            if moved || !self.starting(id) {
                let command = self.services.later.take().filter(|_| !moved);
                return command.into_iter().for_each(|(command, ..)| self.run(&command));
            }
        }
        if self.services.cursor != Some((id, version, primary.anchor, primary.head)) {
            let typed = self.services.cursor.is_some_and(|(of, was, ..)| of == id && was != version);
            self.services.cursor = Some((id, version, primary.anchor, primary.head));
            self.services.look_for_bulb();
            let known = self.services.occurrences.as_ref().is_some_and(|(of, at, places)| *of == id && *at == version && places.iter().any(|(r, _)| r.start <= primary.start() && primary.end() <= r.end));
            if !known {
                self.services.occurrences = None;
                // While one writes nothing is lit up, only once the cursor is moved again.
                self.services.cursor_due = (!typed).then(|| now + Duration::from_millis(50).max(Duration::from_millis(self.config.number("editor.occurrencesHighlightDelay").max(0.0) as u64)));
            }
        }
        if self.services.asked != Some((id, version, top)) && self.services.due.is_none() {
            self.services.due = Some(now + Duration::from_millis(if self.services.asked.is_none_or(|(of, ..)| of != id) { 0 } else { 150 }));
        }
        if self.services.due.is_some_and(|at| at <= now) {
            self.services.due = None;
            self.services.asked = Some((id, version, top));
            self.ask_about_text(id, version);
        }
        if self.services.cursor_due.is_some_and(|at| at <= now) {
            self.services.cursor_due = None;
            self.ask_occurrences(id, version);
        }
        if self.services.bulb_due.is_some_and(|at| at <= now) {
            self.services.bulb_due = None;
            self.ask_bulb(id, version);
        }
        for at in [self.services.due, self.services.cursor_due, self.services.bulb_due].into_iter().flatten() {
            self.wake_in(at.saturating_duration_since(now));
        }
    }

    fn ask_about_text(&mut self, id: DocumentId, version: u64) {
        self.want_symbols_now(id, version);
        if self.config.str("editor.semanticHighlighting.enabled") != "false" {
            self.ask_tokens(id, version);
        }
        // Nothing tells when Ctrl and Alt are held alone, so what waits for them stays as it is.
        if matches!(self.config.str("editor.inlayHints.enabled"), "on" | "onUnlessPressed") {
            self.ask_hints(id, version);
        }
        if self.config.bool("editor.folding") {
            self.ask_server(id, "foldingRangeProvider", "textDocument/foldingRange", json!({}), move |app, found| app.take_folds(id, version, &found));
        }
        if self.config.bool("editor.codeLens") {
            self.ask_lenses(id, version);
        }
        if let Some(client) = self.served(id, "diagnosticProvider") {
            let name = self.services.clients.iter().find(|c| c.id == client).map(|c| c.server.name.clone()).unwrap_or_default();
            self.ask_client(client, id, "textDocument/diagnostic", json!({}), move |app, found| {
                if found["kind"] == "full"
                    && let Some(path) = app.documents.get(&id).and_then(|d| d.path()).map(Path::to_path_buf)
                {
                    app.take_diagnostics(&path, &format!("{name} "), &found["items"]);
                }
            });
        }
    }

    /// Finds everywhere the name at the cursor stands: what the servers say, or else the same word.
    fn ask_occurrences(&mut self, id: DocumentId, version: u64) {
        if self.config.str("editor.occurrencesHighlight") == "off" {
            return;
        }
        let Some((view, document)) = self.active().filter(|(_, d)| d.id == id) else { return };
        let primary = view.selections.primary();
        // What is selected has to be a part of one word.
        let word = words::word_at(&document.buffer, primary.start(), words::SEPARATORS).filter(|w| w.start <= primary.start() && primary.end() <= w.end);
        let Some(word) = word else { return };
        let position = lsp::position(&document.buffer, primary.head);
        let same = move |app: &App| {
            let document = app.documents.get(&id).filter(|d| d.buffer.version == version && d.buffer.len() <= 2 << 20)?;
            let options = super::find::Options { case: true, word: true, regex: false };
            let places = super::find::search(document, &document.buffer.slice(word.clone()), options, None).ok()?;
            Some((id, version, places.into_iter().map(|r| (r, Mention::Text)).collect::<Vec<_>>().into()))
        };
        let otherwise = same.clone();
        let asked = self.ask_server(id, "documentHighlightProvider", "textDocument/documentHighlight", json!({"position": position}), move |app, found| {
            let Some(document) = app.documents.get(&id).filter(|d| d.buffer.version == version) else { return };
            let kind = |value: &Value| match value["kind"].as_u64() {
                Some(1) => Mention::Text,
                Some(3) => Mention::Write,
                _ => Mention::Read,
            };
            let mut places: Vec<(Range<usize>, Mention)> = found.as_array().into_iter().flatten().map(|h| (lsp::offsets(&document.buffer, &h["range"]), kind(h))).collect();
            places.sort_by_key(|(r, _)| r.start);
            // An empty list is an answer, too: there is nothing like it.
            app.services.occurrences = if found.is_array() { Some((id, version, places.into())) } else { otherwise(app) };
        });
        if !asked {
            self.services.occurrences = same(self);
        }
    }

    fn ask_tokens(&mut self, id: DocumentId, version: u64) {
        let Some(client) = self.served(id, "semanticTokensProvider") else { return };
        let Some(found) = self.services.clients.iter().find(|c| c.id == client) else { return };
        let provider = match &found.capabilities["semanticTokensProvider"] {
            Value::Null => found.registered.get("semanticTokensProvider").and_then(|r| r.last()).map(|(_, o)| o.clone()).unwrap_or_default(),
            provider => provider.clone(),
        };
        let names = |key: &str| -> Vec<String> { provider["legend"][key].as_array().into_iter().flatten().filter_map(|t| t.as_str().map(str::to_string)).collect() };
        let (types, modifiers) = (names("tokenTypes"), names("tokenModifiers"));
        let full = !matches!(provider["full"], Value::Null | Value::Bool(false));
        let Some(document) = self.documents.get(&id) else { return };
        let (method, params) = if full {
            ("textDocument/semanticTokens/full", json!({}))
        } else {
            ("textDocument/semanticTokens/range", json!({"range": lsp::range(&document.buffer, &(0..document.buffer.len()))}))
        };
        self.ask_client(client, id, method, params, move |app, found| {
            let Some(document) = app.documents.get_mut(&id).filter(|d| d.buffer.version == version) else { return };
            let Some(data) = found["data"].as_array() else { return };
            let theme = app.theme.clone();
            let mut styles: HashMap<(u64, u64), Option<crate::theme::Style>> = HashMap::new();
            let (mut line, mut column) = (0usize, 0usize);
            let mut tokens = Vec::with_capacity(data.len() / 5);
            for five in data.chunks_exact(5) {
                let number = |i: usize| five[i].as_u64().unwrap_or(0);
                if number(0) > 0 {
                    line += number(0) as usize;
                    column = 0;
                }
                column += number(1) as usize;
                let (kind, bits) = (number(3), number(4));
                let style = *styles.entry((kind, bits)).or_insert_with(|| {
                    let on: Vec<&str> = modifiers.iter().enumerate().filter(|(i, _)| bits >> i & 1 == 1).map(|(_, m)| m.as_str()).collect();
                    types.get(kind as usize).and_then(|t| theme.semantic_style(t, &on, &document.language))
                });
                let Some(style) = style else { continue };
                let start = document.buffer.offset_utf16(line, column);
                let end = document.buffer.offset_utf16(line, column + number(2) as usize);
                tokens.push(SemanticToken { range: start..end, style });
            }
            document.semantic = tokens;
        });
    }

    fn ask_hints(&mut self, id: DocumentId, version: u64) {
        let Some((view, document)) = self.active().filter(|(_, d)| d.id == id) else { return };
        let buffer = &document.buffer;
        let first = view.map.row(buffer, view.first_row().saturating_sub(40)).line;
        let last = (first + view.page() + 120).min(buffer.line_count() - 1);
        let range = buffer.line_start(first)..buffer.line_end(last);
        let params = json!({"range": lsp::range(buffer, &range)});
        self.ask_server(id, "inlayHintProvider", "textDocument/inlayHint", params, move |app, found| {
            let Some(document) = app.documents.get_mut(&id).filter(|d| d.buffer.version == version) else { return };
            let mut hints: Vec<InlayHint> = found
                .as_array()
                .into_iter()
                .flatten()
                .map(|hint| {
                    let text = match &hint["label"] {
                        Value::String(text) => text.clone(),
                        parts => parts.as_array().into_iter().flatten().filter_map(|p| p["value"].as_str()).collect(),
                    };
                    InlayHint { at: lsp::offset(&document.buffer, &hint["position"]), text, parameter: hint["kind"] == 2, pad_left: hint["paddingLeft"] == true, pad_right: hint["paddingRight"] == true, color: None }
                })
                .collect();
            hints.sort_by_key(|h| h.at);
            document.set_hints(hints);
        });
    }

    fn take_folds(&mut self, id: DocumentId, version: u64, found: &Value) {
        let Some(document) = self.documents.get_mut(&id).filter(|d| d.buffer.version == version) else { return };
        let Some(list) = found.as_array().filter(|l| !l.is_empty()) else { return };
        let number = |value: &Value| value.as_u64().unwrap_or(0) as usize;
        let mut folds: Vec<Fold> = list.iter().map(|f| Fold { start: number(&f["startLine"]), end: number(&f["endLine"]), kind: match f["kind"].as_str() { Some("comment") => FoldKind::Comment, Some("imports") => FoldKind::Imports, Some("region") => FoldKind::Region, _ => FoldKind::Block } }).filter(|f| f.end > f.start).collect();
        folds.sort_by_key(|f| (f.start, std::cmp::Reverse(f.end)));
        folds.dedup_by_key(|f| f.start);
        document.server_folds = Some(folds.into());
    }

    fn ask_lenses(&mut self, id: DocumentId, version: u64) {
        let Some(client) = self.served(id, "codeLensProvider") else { return };
        self.ask_client(client, id, "textDocument/codeLens", json!({}), move |app, found| {
            let Some(document) = app.documents.get(&id).filter(|d| d.buffer.version == version) else { return };
            let lenses: Vec<Lens> = found
                .as_array()
                .into_iter()
                .flatten()
                .map(|lens| Lens {
                    at: lsp::offset(&document.buffer, &lens["range"]["start"]),
                    title: lens["command"]["title"].as_str().unwrap_or_default().to_string(),
                    command: lens["command"].clone(),
                    raw: lens.clone(),
                    client,
                })
                .collect();
            let unresolved: Vec<(usize, Value)> = lenses.iter().enumerate().filter(|(_, l)| l.title.is_empty()).map(|(i, l)| (i, l.raw.clone())).take(100).collect();
            app.services.lenses.insert(id, lenses);
            for (index, raw) in unresolved {
                let Some(client) = app.services.clients.iter_mut().find(|c| c.id == client) else { break };
                client.request("codeLens/resolve", raw, move |app, answer| {
                    if let (Ok(answer), Some(lens)) = (answer, app.services.lenses.get_mut(&id).and_then(|l| l.get_mut(index))) {
                        lens.title = answer["command"]["title"].as_str().unwrap_or_default().to_string();
                        lens.command = answer["command"].clone();
                    }
                });
            }
        });
    }

    pub fn run_lens(&mut self, id: DocumentId, index: usize) {
        if let Some(lens) = self.services.lenses.get(&id).and_then(|l| l.get(index)).cloned() {
            self.run_server_command(lens.client, &lens.command);
        }
    }

    // Symbols.

    /// Makes sure the symbols of the active document are asked for.
    pub fn want_symbols(&mut self) {
        let Some((_, document)) = self.active() else { return };
        let (id, version) = (document.id, document.buffer.version);
        if self.outline.made_for != Some((id, version)) && !self.outline.waiting {
            self.want_symbols_now(id, version);
        }
    }

    /// Asks for the symbols of a document that is not what the outline is about. Where no server
    /// has to be asked they are there at once.
    pub fn ask_symbols(&mut self, id: DocumentId, then: impl FnOnce(&mut App, Vec<Symbol>) + Send + 'static) -> Option<Vec<Symbol>> {
        if self.served(id, "documentSymbolProvider").is_none() {
            return self.documents.get(&id).map(simple_symbols);
        }
        self.ask_server(id, "documentSymbolProvider", "textDocument/documentSymbol", json!({}), move |app, found| {
            let symbols = app.documents.get(&id).map(|d| read_symbols(&d.buffer, &found)).unwrap_or_default();
            then(app, symbols);
        });
        None
    }

    fn want_symbols_now(&mut self, id: DocumentId, version: u64) {
        if self.outline.made_for == Some((id, version)) {
            return;
        }
        if self.outline.made_for.is_some_and(|(of, _)| of != id) {
            self.set_symbols(id, u64::MAX, Vec::new());
        }
        // One that is about to start will know them; it is asked as soon as it is there.
        let starting = self.services.synced.get(&id).is_some_and(|s| self.services.clients.iter().any(|c| s.clients.contains(&c.id) && !c.ready));
        if starting && self.served(id, "documentSymbolProvider").is_none() {
            self.outline.waiting = true;
            return;
        }
        let asked = self.ask_server(id, "documentSymbolProvider", "textDocument/documentSymbol", json!({}), move |app, found| {
            let Some(document) = app.documents.get(&id) else { return };
            let symbols = read_symbols(&document.buffer, &found);
            app.set_symbols(id, version, symbols);
        });
        self.outline.waiting = asked;
        if !asked {
            let symbols = self.documents.get(&id).map(simple_symbols).unwrap_or_default();
            self.set_symbols(id, version, symbols);
        }
    }

    // Edits.

    /// Applies an edit that may span files. False when a part of it could not be done.
    pub fn apply_workspace_edit(&mut self, edit: &Value) -> bool {
        let mut done = true;
        let mut texts: Vec<(PathBuf, Value)> = Vec::new();
        for (uri, edits) in edit["changes"].as_object().into_iter().flatten() {
            if let Some(path) = lsp::path_of(uri) {
                texts.push((path, edits.clone()));
            }
        }
        for change in edit["documentChanges"].as_array().into_iter().flatten() {
            let path = |key: &str| change[key].as_str().and_then(lsp::path_of);
            match change["kind"].as_str() {
                Some("create") => {
                    if let Some(path) = path("uri").filter(|p| !self.files.exists(p) || change["options"]["overwrite"] == true) {
                        done &= self.files.write(&path, b"").is_ok();
                    }
                }
                Some("rename") => {
                    if let (Some(from), Some(to)) = (path("oldUri"), path("newUri")) {
                        done &= self.move_file(&from, &to);
                    }
                }
                Some("delete") => {
                    if let Some(path) = path("uri") {
                        done &= self.files.trash(&path).is_ok();
                    }
                }
                _ => {
                    if let Some(path) = change["textDocument"]["uri"].as_str().and_then(lsp::path_of) {
                        texts.push((path, change["edits"].clone()));
                    }
                }
            }
        }
        for (path, edits) in texts {
            let Some(id) = self.document_for(&path) else {
                done = false;
                continue;
            };
            let Some(document) = self.documents.get(&id) else { continue };
            let edits = text_edits(&document.buffer, &edits);
            let shown = document.viewers > 0;
            self.edit_document(id, edits);
            // Files that are not open are written at once; there is no tab to save them from.
            if !shown {
                self.open_document(id, &Show { keep_focus: true, preview: false, background: true, ..Show::default() });
            }
        }
        self.refresh_explorer();
        done
    }

    /// Moves a file, with the document that shows it.
    pub fn move_file(&mut self, from: &Path, to: &Path) -> bool {
        if self.files.rename(from, to).is_err() {
            return false;
        }
        self.file_moved(from, to);
        true
    }

    /// Edits a document from outside of its view, as one step to undo.
    pub fn edit_document(&mut self, id: DocumentId, edits: Vec<Edit>) {
        if edits.is_empty() {
            return;
        }
        let active = self.active().filter(|(_, d)| d.id == id).map(|(v, _)| v.selections.clone());
        if active.is_some() && self.focus != Focus::Output {
            self.edit(|editor| editor.edit_with(edits, EditKind::Other));
            return;
        }
        let Some(document) = self.documents.get_mut(&id) else { return };
        document.edit(edits, EditKind::Other, &Selections::default(), |_| Selections::default());
        self.document_changed(id, None);
    }

    // Commands.

    /// Runs a command a server gave: one of its own, or one VS Code or its extension would know.
    pub fn run_server_command(&mut self, client: u32, command: &Value) {
        let Some(id) = command["command"].as_str().map(str::to_string) else { return };
        let arguments = command["arguments"].clone();
        let locations = |value: &Value| -> Vec<Location> { value.as_array().into_iter().flatten().filter_map(Location::read).collect() };
        match id.as_str() {
            "editor.action.triggerSuggest" | "editor.action.triggerParameterHints" => return self.run(&id),
            "rust-analyzer.runSingle" | "rust-analyzer.debugSingle" => {
                let runnable = &arguments[0]["args"];
                let list = |key: &str| -> Vec<String> { runnable[key].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(crate::files::quote)).collect() };
                let mut line = vec!["cargo".to_string()];
                line.extend(list("cargoArgs"));
                let more = list("executableArgs");
                if !more.is_empty() {
                    line.push("--".into());
                    line.extend(more);
                }
                let folder = runnable["cwd"].as_str().or(runnable["workspaceRoot"].as_str()).map(PathBuf::from).unwrap_or_else(|| self.root());
                let name = arguments[0]["label"].as_str().unwrap_or("cargo").to_string();
                return self.run_task(&name, &line.join(" "), folder, |_, _| {});
            }
            "rust-analyzer.showReferences" | "editor.action.showReferences" | "gopls.showReferences" => {
                let found = locations(&arguments[2]);
                return self.show_locations("References", found);
            }
            "rust-analyzer.gotoLocation" => {
                if let Some(location) = Location::read(&arguments[0]) {
                    self.open(&location.path, location.show());
                }
                return;
            }
            "rust-analyzer.applyActionGroup" | "rust-analyzer.resolveCodeAction" => return,
            _ => {}
        }
        if let Some(client) = self.services.clients.iter_mut().find(|c| c.id == client) {
            client.request("workspace/executeCommand", json!({"command": id, "arguments": arguments}), |app, answer| {
                if let Err(error) = answer {
                    app.warn(&error);
                }
            });
        }
    }

    /// What the status bar and its menu say of the servers of the active document.
    pub fn server_menu(&mut self) {
        let Some((_, document)) = self.active() else { return };
        let (id, language) = (document.id, document.language.clone());
        let mut items = Vec::new();
        for client in self.servers_of(id) {
            let Some(client) = self.services.clients.iter().find(|c| c.id == client) else { continue };
            let name = client.server.name.clone();
            let state = client.progress.last().map_or_else(|| if client.ready { "ready".to_string() } else { "starting".into() }, |(_, text)| text.clone());
            items.push(Item::new(name.clone(), move |app| app.show_output(&name)).describe(state).detail(client.server.command.join(" ")).icon("server"));
        }
        items.extend(self.server_offers(&language));
        if items.is_empty() {
            let programs = servers::suggestions(&language);
            let name = self.languages.name(&language);
            if programs.is_empty() {
                items.push(Item::new(format!("No language server is known for {name}"), |app| app.open_settings("ttycode.languageServers")).detail("One can be named in the setting ttycode.languageServers").icon("info"));
            } else {
                items.push(Item::new(format!("No language server for {name} was found"), |app| app.run("workbench.view.extensions")).detail(format!("Install one of: {}", programs.join(", "))).icon("info"));
            }
        }
        items.push(Item::new("Restart Language Servers", |app| app.restart_servers()).icon("debug-restart"));
        self.pick("Language servers of the active file", items);
    }
}

fn message_severity(params: &Value) -> &'static str {
    match params["type"].as_u64() {
        Some(1) => "error",
        Some(2) => "warning",
        _ => "info",
    }
}

/// Symbols found without a server: headings of Markdown, and keys of JSON.
fn simple_symbols(document: &Document) -> Vec<Symbol> {
    let buffer = &document.buffer;
    if document.language != "markdown" {
        return Vec::new();
    }
    // Each heading goes on to the next one of its level or above.
    let mut heads: Vec<(usize, usize, String)> = Vec::new();
    let mut fenced = false;
    for line in 0..buffer.line_count() {
        let text = buffer.line(line);
        if text.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        let level = text.bytes().take_while(|b| *b == b'#').count();
        if !fenced && (1..=6).contains(&level) && text[level..].starts_with(' ') {
            heads.push((line, level, text.trim_end().trim_end_matches('#').trim_end().to_string()));
        }
    }
    fn nest(buffer: &Buffer, heads: &[(usize, usize, String)], last: usize) -> Vec<Symbol> {
        let mut out = Vec::new();
        let mut at = 0;
        while at < heads.len() {
            let (line, level, name) = &heads[at];
            let end = heads[at + 1..].iter().position(|(_, l, _)| l <= level).map_or(heads.len(), |e| at + 1 + e);
            let until = heads.get(end).map_or(last, |(l, ..)| l.saturating_sub(1));
            out.push(Symbol {
                name: name.clone(),
                kind: "string",
                range: buffer.line_start(*line)..buffer.line_end(until),
                name_range: buffer.line_start(*line)..buffer.line_end(*line),
                children: nest(buffer, &heads[at + 1..end], until),
                ..Symbol::default()
            });
            at = end;
        }
        out
    }
    nest(buffer, &heads, buffer.line_count() - 1)
}

/// The trigger characters of the servers of a document for one of their features.
pub fn triggers(app: &App, id: DocumentId, provider: &str, key: &str) -> HashSet<char> {
    let mut out = HashSet::new();
    for client in app.servers_of(id) {
        let Some(client) = app.services.clients.iter().find(|c| c.id == client) else { continue };
        let registered = client.registered.get(provider).into_iter().flatten().map(|(_, options)| options);
        for options in std::iter::once(&client.capabilities[provider]).chain(registered) {
            out.extend(options[key].as_array().into_iter().flatten().filter_map(|c| c.as_str()?.chars().next()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::document::sample;

    #[test]
    fn settings_are_laid_over_each_other() {
        let mut base = json!({"a": {"b": 1, "c": 2}, "d": [1]});
        overlay(&mut base, &json!({"a": {"b": 3, "e": null}, "d": [2], "f": true}));
        assert_eq!(base, json!({"a": {"b": 3, "c": 2, "e": null}, "d": [2], "f": true}));
    }

    #[test]
    fn headings_make_an_outline() {
        let symbols = simple_symbols(&sample("# A\ntext\n## B\n```\n# no\n```\n### C\n# D\n", "markdown"));
        assert_eq!(symbols.len(), 2);
        assert_eq!((symbols[0].name.as_str(), symbols[0].children[0].name.as_str(), symbols[0].children[0].children[0].name.as_str()), ("# A", "## B", "### C"));
        assert_eq!(symbols[1].name, "# D");
    }

    #[test]
    fn places_are_read_in_both_forms() {
        let range = json!({"start": {"line": 1, "character": 2}, "end": {"line": 1, "character": 5}});
        let plain = Location::read(&json!({"uri": "file:///a.rs", "range": range})).unwrap();
        assert_eq!((plain.path.display().to_string(), plain.start, plain.end), ("/a.rs".to_string(), (1, 2), (1, 5)));
        let link = Location::read(&json!({"targetUri": "file:///a.rs", "targetRange": {}, "targetSelectionRange": range}));
        assert_eq!(link, Some(plain));
    }
}
