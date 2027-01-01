//! Snippets: where they are read from, what their variables stand for, and choosing one by name.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use serde_json::Value;

use super::App;
use super::suggest::Suggestion;
use crate::editor::DocumentId;
use crate::text::words::{SEPARATORS, word_at};

impl App {
    /// The snippets for the language of a document, read once.
    pub fn snippets_for(&mut self, id: DocumentId) -> Rc<Vec<Suggestion>> {
        let Some(language) = self.documents.get(&id).map(|d| d.language.clone()) else { return Rc::default() };
        if let Some(known) = self.suggest.snippets.get(&language) {
            return known.clone();
        }
        let mut out = Vec::new();
        let mut take = |text: &str, all: bool| {
            let Some(value) = crate::jsonc::parse(text) else { return };
            for (name, snippet) in value.as_object().into_iter().flatten() {
                let scope = snippet["scope"].as_str().unwrap_or_default();
                if all && !scope.is_empty() && !scope.split(',').any(|s| s.trim() == language) {
                    continue;
                }
                let body = match &snippet["body"] {
                    Value::Array(lines) => lines.iter().filter_map(|l| l.as_str()).collect::<Vec<_>>().join("\n"),
                    Value::String(text) => text.clone(),
                    _ => continue,
                };
                let prefixes: Vec<&str> = match &snippet["prefix"] {
                    Value::Array(all) => all.iter().filter_map(|p| p.as_str()).collect(),
                    Value::String(one) => vec![one],
                    _ => continue,
                };
                let description = match &snippet["description"] {
                    Value::Array(lines) => lines.iter().filter_map(|l| l.as_str()).collect::<Vec<_>>().join(" "),
                    Value::String(text) => text.clone(),
                    _ => name.clone(),
                };
                for prefix in prefixes {
                    let preview = super::super::editor::snippet::expand(&body, &|_| None).text;
                    out.push(Suggestion::snippet(prefix, description.clone(), format!("```{language}\n{preview}\n```"), body.clone()));
                }
            }
        };
        for source in &self.languages.snippets {
            if source.language.as_deref().is_none_or(|l| l == language)
                && let Some(text) = source.resource.read().and_then(|b| String::from_utf8(b).ok())
            {
                take(&text, source.language.is_none());
            }
        }
        // Those of the user, a file per language and files for several, and those of the folders.
        let shared = self.folders.iter().map(|f| f.join(".vscode")).filter(|_| !self.files.is_remote());
        for entry in std::iter::once(crate::paths::snippets_dir()).chain(shared).filter_map(|f| std::fs::read_dir(f).ok()).flatten().flatten() {
            let path: PathBuf = entry.path();
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let global = name.ends_with(".code-snippets");
            if (global || name == format!("{language}.json")) && let Ok(text) = std::fs::read_to_string(&path) {
                take(&text, global);
            }
        }
        let out = Rc::new(out);
        self.suggest.snippets.insert(language, out.clone());
        out
    }

    /// The snippet whose prefix stands before the cursor, and where that begins.
    pub fn snippet_before(&self) -> Option<(usize, Suggestion)> {
        if !matches!(self.config.str("editor.tabCompletion"), "on" | "onlySnippets") {
            return None;
        }
        let (view, document) = self.active()?;
        if document.read_only || !view.selections.all_empty() || view.selections.len() > 1 {
            return None;
        }
        let position = document.buffer.position(view.head());
        let before: String = document.buffer.line(position.line).chars().take(position.column).collect();
        let known = self.suggest.snippets.get(&document.language)?;
        let fits = |s: &&Suggestion| before.ends_with(&s.label) && !before[..before.len() - s.label.len()].ends_with(|c: char| c.is_alphanumeric() || c == '_');
        let best = known.iter().filter(fits).max_by_key(|s| s.label.len())?;
        Some((view.head() - best.label.chars().count(), best.clone()))
    }

    /// Puts a snippet in the place of what is between `from` and the cursor.
    pub fn insert_snippet(&mut self, from: usize, body: &str) {
        let variables = self.snippet_variables();
        self.edit(|editor| {
            let before = editor.view.head().saturating_sub(from);
            editor.insert_snippet(body, before, &|name| variables.get(name).cloned());
        });
        self.offer_choices();
    }

    fn pick_snippet(&mut self, around: bool) {
        let Some((id, head)) = self.active().map(|(v, d)| (d.id, v.head())) else { return };
        let items = self
            .snippets_for(id)
            .iter()
            .filter(|s| !around || s.insert.contains("TM_SELECTED_TEXT"))
            .map(|s| {
                let body = s.insert.clone();
                super::quick::Item::new(s.label.clone(), move |app: &mut App| {
                    let from = app.active().map_or(head, |(v, _)| v.head());
                    app.insert_snippet(from, &body);
                })
                .describe(s.detail.clone())
            })
            .collect();
        self.pick("Select a snippet", items);
    }

    /// Opens a file with snippets, made if it is not there.
    fn configure_snippets(&mut self) {
        let folder = crate::paths::snippets_dir();
        let example = |scope: &str| {
            format!("{{\n\t// Place your {scope}snippets here. Each snippet is defined under a snippet name and has a prefix, body and\n\t// description. The prefix is what is used to trigger the snippet and the body will be expanded and inserted.\n\t// Possible variables are: $1, $2 for tab stops, $0 for the final cursor position, and ${{1:label}}, ${{2:another}} for\n\t// placeholders. Placeholders with the same ids are connected.\n\t// Example:\n\t// \"Print to console\": {{\n\t// \t\"prefix\": \"log\",\n\t// \t\"body\": [\n\t// \t\t\"console.log('$1');\",\n\t// \t\t\"$2\"\n\t// \t],\n\t// \t\"description\": \"Log output to console\"\n\t// }}\n}}\n")
        };
        let mut items = Vec::new();
        let mut offer = |label: String, description: String, path: PathBuf, text: String| {
            items.push(
                super::quick::Item::new(label, move |app: &mut App| {
                    if !path.exists() {
                        let _ = crate::paths::write_atomic(&path, text.as_bytes());
                    }
                    app.open(&path, super::documents::Show::default());
                })
                .describe(description),
            );
        };
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".code-snippets") {
                offer(name, "global".into(), entry.path(), String::new());
            }
        }
        offer("New Global Snippets file...".into(), String::new(), folder.join("global.code-snippets"), example("global "));
        if let Some(root) = self.folders.first() {
            let name = super::editors::file_name(root);
            offer(format!("New Snippets file for '{name}'..."), String::new(), root.join(".vscode").join(format!("{name}.code-snippets")), example("workspace "));
        }
        for language in self.languages.named() {
            offer(format!("{} ({})", language.id, language.name), String::new(), folder.join(format!("{}.json", language.id)), example(&format!("snippets for {} here. ", language.name)).replacen("snippets here", "", 1));
        }
        self.pick("Select Snippets File or Create Snippets", items);
    }

    pub fn forget_snippets(&mut self) {
        self.suggest.snippets.clear();
    }

    /// Commands about snippets. False when `id` is not one, or there is none here.
    pub fn snippet_command(&mut self, id: &str) -> bool {
        match id {
            "insertSnippet" => {
                let Some((from, snippet)) = self.snippet_before() else { return false };
                self.insert_snippet(from, &snippet.insert);
            }
            "editor.action.insertSnippet" => self.pick_snippet(false),
            "editor.action.surroundWithSnippet" => self.pick_snippet(true),
            "workbench.action.openSnippets" => self.configure_snippets(),
            _ => return false,
        }
        true
    }

    /// What `$TM_FILENAME` and the like stand for.
    pub fn snippet_variables(&mut self) -> HashMap<String, String> {
        let mut out = HashMap::new();
        let clipboard = self.clipboard.read_text();
        let Some((view, document)) = self.active() else { return out };
        let mut put = |name: &str, value: String| {
            out.insert(name.to_string(), value);
        };
        let buffer = &document.buffer;
        let position = buffer.position(view.head());
        put("TM_SELECTED_TEXT", buffer.slice(view.selections.primary().range()));
        put("TM_CURRENT_LINE", buffer.line(position.line).into_owned());
        put("TM_CURRENT_WORD", word_at(buffer, view.head(), SEPARATORS).map(|w| buffer.slice(w)).unwrap_or_default());
        put("TM_LINE_INDEX", position.line.to_string());
        put("TM_LINE_NUMBER", (position.line + 1).to_string());
        put("CLIPBOARD", clipboard);
        if let Some(path) = document.path() {
            let name = super::editors::file_name(path);
            put("TM_FILENAME_BASE", name.rsplit_once('.').map_or(name.clone(), |(base, _)| base.to_string()));
            put("TM_FILENAME", name);
            put("TM_DIRECTORY", path.parent().map(|p| p.display().to_string()).unwrap_or_default());
            put("TM_FILEPATH", path.display().to_string());
            put("RELATIVE_FILEPATH", self.relative(path));
        }
        put("WORKSPACE_NAME", self.folders.first().map(|f| super::editors::file_name(f)).unwrap_or_default());
        put("WORKSPACE_FOLDER", self.folders.first().map(|f| f.display().to_string()).unwrap_or_default());
        put("LINE_COMMENT", document.config.line_comment.clone().unwrap_or_default());
        if let Some((open, close)) = document.config.block_comment.clone() {
            put("BLOCK_COMMENT_START", open);
            put("BLOCK_COMMENT_END", close);
        }
        for (name, value) in dates() {
            put(name, value);
        }
        let random = super::now_ms();
        put("RANDOM", format!("{:06}", random % 1_000_000));
        put("RANDOM_HEX", format!("{:06x}", random % 0x100_0000));
        put("UUID", uuid());
        out
    }
}

/// The parts of the date snippets can ask for.
fn dates() -> Vec<(&'static str, String)> {
    const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    let seconds = (super::now_ms() / 1000) as libc::time_t;
    // SAFETY: localtime_r fills the structure it is given.
    let now = unsafe {
        let mut now: libc::tm = std::mem::zeroed();
        libc::localtime_r(&seconds, &mut now);
        now
    };
    let (month, day) = (MONTHS[now.tm_mon.clamp(0, 11) as usize], DAYS[now.tm_wday.clamp(0, 6) as usize]);
    let offset = now.tm_gmtoff / 60;
    vec![
        ("CURRENT_YEAR", (now.tm_year + 1900).to_string()),
        ("CURRENT_YEAR_SHORT", format!("{:02}", now.tm_year % 100)),
        ("CURRENT_MONTH", format!("{:02}", now.tm_mon + 1)),
        ("CURRENT_MONTH_NAME", month.into()),
        ("CURRENT_MONTH_NAME_SHORT", month[..3].into()),
        ("CURRENT_DATE", format!("{:02}", now.tm_mday)),
        ("CURRENT_DAY_NAME", day.into()),
        ("CURRENT_DAY_NAME_SHORT", day[..3].into()),
        ("CURRENT_HOUR", format!("{:02}", now.tm_hour)),
        ("CURRENT_MINUTE", format!("{:02}", now.tm_min)),
        ("CURRENT_SECOND", format!("{:02}", now.tm_sec)),
        ("CURRENT_SECONDS_UNIX", seconds.to_string()),
        ("CURRENT_TIMEZONE_OFFSET", format!("{}{:02}:{:02}", if offset < 0 { '-' } else { '+' }, offset.abs() / 60, offset.abs() % 60)),
    ]
}

fn uuid() -> String {
    let mut bytes = [0u8; 16];
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        let _ = std::io::Read::read_exact(&mut file, &mut bytes);
    }
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_are_random_and_well_formed() {
        let one = uuid();
        assert_eq!((one.len(), one.as_bytes()[14]), (36, b'4'));
        assert_ne!(one, uuid());
    }
}
