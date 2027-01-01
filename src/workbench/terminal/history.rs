//! Commands and folders of terminals, of this session and those before, to be chosen again.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use super::{Launch, Spot};
use crate::workbench::documents::Show;
use crate::workbench::quick::Item;
use crate::workbench::App;

const COMMANDS: &str = "terminalCommands";
const FOLDERS: &str = "terminalFolders";

/// Text on one line: ends of lines and wide gaps are shown by a sign.
fn on_one_line(text: &str) -> String {
    let joined = text.replace("\r\n", "\u{23ce}").replace('\n', "\u{23ce}");
    let mut out = String::new();
    let mut gap = String::new();
    for c in joined.chars().chain(['\0']) {
        if c.is_whitespace() {
            gap.push(c);
            continue;
        }
        if gap.chars().count() > 2 { out.push('\u{22ef}') } else { out.push_str(&gap) }
        gap.clear();
        if c != '\0' {
            out.push(c);
        }
    }
    out
}

impl App {
    /// A command in a terminal came to its end.
    pub fn terminal_ran(&mut self, id: u32) {
        let Some(terminal) = self.terminals.get(id) else { return };
        let (text, folder, shell) = {
            let screen = terminal.screen();
            let last = screen.marks.ran.last();
            (last.map(|r| r.text.trim().to_string()).unwrap_or_default(), screen.marks.folder.clone(), terminal.program.clone())
        };
        let most = self.config.number("terminal.integrated.shellIntegration.history").clamp(0.0, 10_000.0) as usize;
        let mut add = |key: &str, entry: Value| {
            let mut all = self.store.get(key).as_array().cloned().unwrap_or_default();
            all.retain(|e| *e != entry);
            all.push(entry);
            let extra = all.len().saturating_sub(most);
            all.drain(..extra);
            self.store.set(key, Value::Array(all));
        };
        if !text.is_empty() {
            add(COMMANDS, json!([text, shell]));
        }
        if let Some(folder) = folder {
            add(FOLDERS, json!(folder.display().to_string()));
        }
    }

    fn forget_entry(&mut self, key: &str, entry: &Value) {
        let mut all = self.store.get(key).as_array().cloned().unwrap_or_default();
        all.retain(|e| e != entry);
        self.store.set(key, Value::Array(all));
    }

    /// Commands that ran, to be run again, or changed first while Alt is held.
    pub(super) fn pick_command(&mut self) {
        let Some((id, terminal)) = self.terminals.active.and_then(|id| Some((id, self.terminals.get(id)?))) else { return };
        let shell = terminal.program.clone();
        let mut seen: Vec<String> = Vec::new();
        let mut items: Vec<Item> = Vec::new();
        let ran = terminal.screen().marks.ran.clone();
        for ran in ran.iter().rev() {
            let text = ran.text.trim().to_string();
            if text.is_empty() || seen.contains(&text) {
                continue;
            }
            let mut more = ran.folder.as_deref().map(crate::paths::tildify).unwrap_or_default();
            if let Some(code) = ran.code.filter(|c| *c != 0) {
                more += &format!(" exitCode: {code}");
            }
            let line = text.clone();
            let mut item = Item::new(on_one_line(&text), move |app: &mut App| app.choose_command(&line)).describe(more.trim());
            if ran.has_output() {
                let (name, at, from, to) = (text.clone(), ran.at, ran.output, ran.end.unwrap_or(usize::MAX));
                item = item.button("output", "View Command Output", move |app: &mut App| {
                    let Some(output) = app.terminals.get(id).map(|t| t.text_between(from, to)) else { return };
                    app.close_quick(true);
                    let title = format!("{name}... {}", super::elapsed(crate::workbench::now_ms().saturating_sub(at)));
                    let document = app.new_untitled(&output, None);
                    if let Some(document) = app.documents.get_mut(&document) {
                        document.origin = crate::editor::document::Origin::Virtual { title: title.clone(), path: PathBuf::from("output.txt") };
                        document.read_only = true;
                    }
                    app.open_document(document, &Show::default());
                });
            }
            items.push(if items.is_empty() { item.heading("current session") } else { item });
            seen.push(text);
        }
        let mut first = true;
        for entry in self.store.get(COMMANDS).as_array().into_iter().flatten().rev() {
            let Some(text) = entry[0].as_str().filter(|t| entry[1] == shell.as_str() && !seen.iter().any(|s| s == t)) else { continue };
            let (line, own) = (text.to_string(), entry.clone());
            let item = Item::new(on_one_line(text), move |app: &mut App| app.choose_command(&line)).button("close", "Remove from Command History", move |app: &mut App| {
                app.forget_entry(COMMANDS, &own);
                app.pick_command();
            });
            items.push(if std::mem::take(&mut first) { item.heading("previous sessions") } else { item });
            seen.push(text.to_string());
        }
        let mut first = true;
        let known: std::collections::HashSet<String> = seen.into_iter().collect();
        for text in shell_history(&shell).into_iter().filter(|l| !known.contains(l)).take(2000) {
            let line = text.clone();
            let item = Item::new(on_one_line(&text), move |app: &mut App| app.choose_command(&line));
            items.push(if std::mem::take(&mut first) { item.heading(format!("{shell} history")) } else { item });
        }
        if !items.is_empty() {
            self.pick("Select a command to run (hold Alt-key to edit the command)", items);
        }
    }

    /// Runs a command that was chosen, or only writes it when Alt is held.
    fn choose_command(&mut self, line: &str) {
        let edit = self.held.alt;
        self.put_command(line, !edit);
    }

    /// Runs a command line in the active terminal, in place of what is typed there.
    pub(super) fn type_command(&mut self, line: &str) {
        self.put_command(line, true);
    }

    pub(super) fn put_command(&mut self, line: &str, run: bool) {
        self.show_terminal(true);
        let Some(id) = self.terminals.active else { return };
        let Some(terminal) = self.terminals.get(id) else { return };
        let (typed, bracketed) = {
            let screen = terminal.screen();
            (screen.typed().is_none_or(|t| !t.is_empty()), screen.mode().contains(alacritty_terminal::term::TermMode::BRACKETED_PASTE))
        };
        let line = line.replace("\r\n", "\r").replace('\n', "\r");
        let text = if bracketed && line.contains('\r') { format!("\x1b[200~{line}\x1b[201~") } else { line };
        let text = if run { format!("{text}\r") } else { text };
        if !typed {
            return self.type_bytes(id, text.into_bytes());
        }
        // What was typed is given up first, and the shell needs a moment for that.
        self.type_bytes(id, b"\x03".to_vec());
        self.spawn(|| std::thread::sleep(Duration::from_millis(100)), move |app, ()| app.type_bytes(id, text.into_bytes()));
    }

    /// Folders terminals were in, to go to again.
    pub(super) fn pick_folder(&mut self) {
        let mut items: Vec<Item> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        let go = |path: String| {
            move |app: &mut App| {
                let line = format!("cd {}", crate::files::quote(&path));
                app.choose_command(&line);
            }
        };
        if let Some(terminal) = self.terminals.active() {
            let screen = terminal.screen();
            for folder in screen.marks.folder.iter().chain(screen.marks.ran.iter().rev().filter_map(|r| r.folder.as_ref())) {
                let path = folder.display().to_string();
                if !seen.contains(&path) {
                    let item = Item::new(crate::paths::tildify(folder), go(path.clone()));
                    items.push(if items.is_empty() { item.heading("current session") } else { item });
                    seen.push(path);
                }
            }
        }
        let mut first = true;
        for entry in self.store.get(FOLDERS).as_array().into_iter().flatten().rev() {
            let Some(path) = entry.as_str().filter(|p| !seen.iter().any(|s| s == p)) else { continue };
            let own = entry.clone();
            let item = Item::new(crate::paths::tildify(Path::new(path)), go(path.to_string())).button("close", "Remove from Command History", move |app: &mut App| {
                app.forget_entry(FOLDERS, &own);
                app.pick_folder();
            });
            items.push(if std::mem::take(&mut first) { item.heading("previous sessions") } else { item });
        }
        if !items.is_empty() {
            self.pick("Select a directory to go to (hold Alt-key to edit the command)", items);
        }
    }

    pub(super) fn forget_history(&mut self) {
        self.store.set(COMMANDS, json!([]));
        self.store.set(FOLDERS, json!([]));
    }

    /// Runs a program in a terminal of its own that is shown right away.
    pub fn run_in_terminal(&mut self, name: &str, program: &str, args: Vec<String>, folder: PathBuf) {
        self.new_terminal(Launch { program: Some((program.into(), args)), folder: Some(folder), name: Some(name.into()), keep: true, ..Launch::default() }, Spot::Panel);
        self.show_terminal(true);
    }
}

impl super::screen::Screen {
    /// What stands on the command line; `None` when nothing is known of one.
    pub fn typed(&self) -> Option<String> {
        let from = self.marks.waiting?.input?;
        let cursor = self.grid().cursor.point;
        let to = (self.number(cursor.line), cursor.column.0);
        (from <= to).then(|| self.text_from(from, to))
    }
}

/// What a shell remembers of earlier sessions, the last first.
fn shell_history(program: &str) -> Vec<String> {
    let home = crate::paths::home();
    let read = |path: PathBuf| std::fs::read(path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let mut lines: Vec<String> = match program {
        "bash" => read(home.join(".bash_history")).lines().filter(|l| !l.starts_with('#')).map(str::to_string).collect(),
        "zsh" => {
            let file = std::env::var_os("ZDOTDIR").map(PathBuf::from).unwrap_or_else(|| home.clone()).join(".zsh_history");
            // `: 1700000000:0;command`, and lines that go on after a backslash.
            read(file).replace("\\\n", "\u{0}").lines().map(|l| l.strip_prefix(": ").and_then(|r| r.split_once(';')).map_or(l, |(_, c)| c).replace('\u{0}', "\n")).collect()
        }
        "fish" => read(home.join(".local/share/fish/fish_history")).lines().filter_map(|l| l.strip_prefix("- cmd: ")).map(|l| l.replace("\\n", "\n")).collect(),
        _ => Vec::new(),
    };
    lines.reverse();
    let mut seen = std::collections::HashSet::new();
    lines.retain(|l| !l.trim().is_empty() && seen.insert(l.clone()));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_shown_on_one_line() {
        assert_eq!(on_one_line("for a in b; do\n    echo $a\ndone"), "for a in b; do\u{23ce}\u{22ef}echo $a\u{23ce}done");
        assert_eq!(on_one_line("a  b"), "a  b");
    }
}
