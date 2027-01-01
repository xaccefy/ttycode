//! Which formats a file when several could: the one `editor.defaultFormatter` names, asked for where
//! none is named, and "Format Document With...".

use std::rc::Rc;

use serde_json::{Value, json};

use super::App;
use super::quick::Item;
use crate::editor::DocumentId;

const SETTING: &str = "editor.defaultFormatter";

/// Servers that VS Code has as extensions: their names, the identifiers the setting is written with
/// there, and what the extensions are called.
const EXTENSIONS: &[(&str, &str, &str)] = &[
    ("typescript", "vscode.typescript-language-features", "TypeScript and JavaScript Language Features"),
    ("json", "vscode.json-language-features", "JSON Language Features"),
    ("css", "vscode.css-language-features", "CSS Language Features"),
    ("html", "vscode.html-language-features", "HTML Language Features"),
    ("biome", "biomejs.biome", "Biome"),
    ("deno", "denoland.vscode-deno", "Deno"),
    ("rust-analyzer", "rust-lang.rust-analyzer", "rust-analyzer"),
    ("gopls", "golang.go", "Go"),
    ("ruff", "charliermarsh.ruff", "Ruff"),
    ("clangd", "llvm-vs-code-extensions.vscode-clangd", "clangd"),
    ("yaml", "redhat.vscode-yaml", "YAML"),
];

/// A server that can format.
#[derive(Clone)]
pub struct Formatter {
    pub client: u32,
    /// The name of the server, which the setting may give as well.
    server: String,
    id: String,
    name: String,
}

impl Formatter {
    fn new(client: u32, server: &str) -> Formatter {
        let known = EXTENSIONS.iter().find(|(name, ..)| *name == server);
        let (id, name) = known.map_or((server, server), |(_, id, name)| (id, name));
        Formatter { client, server: server.into(), id: id.into(), name: name.into() }
    }

    /// Whether the setting means this one.
    fn is(&self, wanted: &str) -> bool {
        self.server == wanted || self.id.eq_ignore_ascii_case(wanted)
    }
}

/// What is to format.
#[derive(Debug, PartialEq)]
pub enum Chosen {
    Nobody,
    Server(u32),
    /// One has to be named first, and why.
    Unsettled(String),
}

/// `others` are the servers of the file that cannot format.
fn choose(able: &[Formatter], others: &[Formatter], wanted: Option<&str>, language: &str, selection: bool) -> Chosen {
    let Some(first) = able.first() else { return Chosen::Nobody };
    match wanted {
        Some(wanted) => match able.iter().find(|f| f.is(wanted)) {
            Some(found) => Chosen::Server(found.client),
            None => Chosen::Unsettled(match others.iter().find(|f| f.is(wanted)) {
                Some(other) if selection => format!("Extension '{}' is configured as formatter but it can only format '{language}'-files as a whole, not selections or parts of it.", other.name),
                Some(other) => format!("Extension '{}' is configured as formatter but it cannot format '{language}'-files", other.name),
                None => format!("Extension '{wanted}' is configured as formatter but not available. Select a different default formatter to continue."),
            }),
        },
        None if able.len() == 1 => Chosen::Server(first.client),
        None => Chosen::Unsettled(format!("There are multiple formatters for '{}' files. One of them should be configured as default formatter.", quoted(language))),
    }
}

/// A name with spaces in it is put in quotes, as the original does.
fn quoted(name: &str) -> String {
    if name.contains(char::is_whitespace) { format!("'{name}'") } else { name.to_string() }
}

fn capability(selection: bool) -> &'static str {
    if selection { "documentRangeFormattingProvider" } else { "documentFormattingProvider" }
}

impl App {
    /// The servers of a document that can format it, and those that cannot.
    pub fn formatters(&self, id: DocumentId, selection: bool) -> (Vec<Formatter>, Vec<Formatter>) {
        let (mut able, mut others) = (Vec::<Formatter>::new(), Vec::new());
        for number in self.servers_of(id) {
            let Some(client) = self.services.clients.iter().find(|c| c.id == number && c.ready) else { continue };
            let formatter = Formatter::new(number, &client.server.name);
            if client.can(capability(selection)) {
                able.push(formatter);
            } else {
                others.push(formatter);
            }
        }
        (able, others)
    }

    /// The name of the language of a document, and what the setting says for it.
    fn formatter_setting(&self, id: DocumentId) -> (String, Option<String>) {
        let Some(document) = self.documents.get(&id) else { return Default::default() };
        let wanted = self.config.get_for(SETTING, &document.language).as_str().filter(|w| !w.is_empty() && *w != "null");
        (self.languages.name(&document.language), wanted.map(str::to_string))
    }

    pub fn formatter_for(&self, id: DocumentId, selection: bool) -> Chosen {
        let (able, others) = self.formatters(id, selection);
        let (language, wanted) = self.formatter_setting(id);
        choose(&able, &others, wanted.as_deref(), &language, selection)
    }

    /// Nobody asked for formatting just now, as on saving: it is only noted among the notifications.
    pub fn note_unsettled(&mut self, id: DocumentId, why: &str) {
        let configure = Rc::new(move |app: &mut App| app.configure_formatter(id, false, None));
        self.notify_quietly(why, vec![("Configure...", configure)]);
    }

    /// Someone asked for formatting: says what is in the way, and goes on once that is settled.
    pub fn ask_formatter(&mut self, id: DocumentId, range: Option<std::ops::Range<usize>>, why: &str) {
        let configure = Rc::new(move |app: &mut App| app.configure_formatter(id, range.is_some(), Some(range.clone())));
        self.ask("info", "Configure Default Formatter", why, vec![("Configure...", configure), ("Cancel", Rc::new(|_: &mut App| {}))]);
    }

    /// Lets the default formatter for the language of a document be picked. `then` is what is to be
    /// formatted with it right away.
    fn configure_formatter(&mut self, id: DocumentId, selection: bool, then: Option<Option<std::ops::Range<usize>>>) {
        let (language, _) = self.formatter_setting(id);
        let items = self.formatters(id, selection).0.into_iter().map(|formatter| {
            let (description, then) = (formatter.id.clone(), then.clone());
            Item::new(formatter.name.clone(), move |app: &mut App| {
                app.set_default_formatter(id, &formatter.id);
                if let Some(range) = then.clone() {
                    app.format_with(formatter.client, id, range, |_| {});
                }
            })
            .describe(description)
        });
        let items = items.collect();
        self.pick(&format!("Select a default formatter for '{}' files", quoted(&language)), items);
    }

    /// Written where VS Code writes it: in the block for the language, of the folder's file if that
    /// says something there already.
    fn set_default_formatter(&mut self, id: DocumentId, formatter: &str) {
        let Some(document) = self.documents.get(&id) else { return };
        let key = format!("[{}]", document.language);
        let folder = self.config.workspace_value(&key).is_some_and(|b| b.get(SETTING).is_some()) || self.config.workspace_value(SETTING).is_some();
        let old = if folder { self.config.workspace_value(&key) } else { self.config.user_value(&key) };
        let mut block = old.filter(|b| b.is_object()).cloned().unwrap_or_else(|| json!({}));
        block[SETTING] = Value::String(formatter.into());
        self.write_to(folder, &key, Some(&block));
    }

    /// "Format Document With..." and "Format Selection With...".
    pub fn format_with_command(&mut self, selection: bool) {
        let Some((view, document)) = self.active() else { return };
        let (id, mut range) = (document.id, view.selections.primary().range());
        if range.is_empty() {
            let line = document.buffer.line_of(range.start);
            range = document.buffer.line_start(line)..document.buffer.line_end(line);
        }
        let (_, wanted) = self.formatter_setting(id);
        let able = self.formatters(id, selection).0;
        let default = able.iter().position(|f| wanted.as_deref().is_some_and(|w| f.is(w)));
        let mut items: Vec<Item> = able
            .into_iter()
            .enumerate()
            .map(|(at, formatter)| {
                let range = selection.then(|| range.clone());
                let item = Item::new(formatter.name.clone(), move |app: &mut App| {
                    app.format_with(formatter.client, id, range.clone(), |_| {});
                });
                if Some(at) == default { item.describe("(default)") } else { item }
            })
            .collect();
        items.push(Item::new("Configure Default Formatter...", move |app: &mut App| app.configure_formatter(id, selection, None)).heading(""));
        self.pick("Select a formatter", items);
        if let (Some(quick), Some(at)) = (&mut self.quick, default) {
            quick.list.focus = Some(at);
        }
    }

    /// Whether there is a choice of formatters for what is being edited.
    pub fn several_formatters(&self, selection: bool) -> bool {
        self.active().is_some_and(|(_, d)| self.formatters(d.id, selection).0.len() > 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_has_to_be_named_where_several_could() {
        let able = [Formatter::new(1, "typescript"), Formatter::new(2, "biome")];
        let others = [Formatter::new(3, "eslint")];
        let chosen = |wanted| choose(&able, &others, wanted, "TypeScript", false);
        assert_eq!(chosen(Some("biomejs.biome")), Chosen::Server(2));
        assert_eq!(chosen(Some("typescript")), Chosen::Server(1));
        assert_eq!(chosen(None), Chosen::Unsettled("There are multiple formatters for 'TypeScript' files. One of them should be configured as default formatter.".into()));
        assert_eq!(chosen(Some("eslint")), Chosen::Unsettled("Extension 'eslint' is configured as formatter but it cannot format 'TypeScript'-files".into()));
        assert_eq!(chosen(Some("a.gone")), Chosen::Unsettled("Extension 'a.gone' is configured as formatter but not available. Select a different default formatter to continue.".into()));
        assert_eq!(choose(&able[..1], &others, None, "TypeScript", false), Chosen::Server(1));
        assert_eq!(choose(&[], &others, None, "TypeScript", false), Chosen::Nobody);
        assert_eq!(quoted("Plain Text"), "'Plain Text'");
    }
}
