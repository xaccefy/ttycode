//! The settings editor: every setting with what it does, to be searched and changed. As in the
//! original it opens over the window, or in a tab if `workbench.editor.useModal` is off.

use std::collections::HashSet;
use std::path::PathBuf;

use serde_json::{Value, json};

use super::documents::Show;
use super::field::{Field, Look};
use super::groups::{Content, GroupId};
use super::list::Bar;
use super::offers::Offers;
use super::popups::{Entry, Menu};
use super::settingsearch::Query;
use super::{App, Area, Focus, Hit};
use crate::config::{Scope, Setting};
use crate::gfx::{Ink, Painter, Pointer, Rect, icons::codicon, ui};

/// The group what is shown over the window is painted for: no editor group has this number.
pub const MODAL: GroupId = GroupId(u32::MAX - 1);

/// The settings over the window.
pub struct Modal {
    pub view: Box<SettingsView>,
    maximized: bool,
}

/// A part of the table of contents, and what the names of its settings are like.
struct Chapter {
    id: &'static str,
    label: &'static str,
    patterns: &'static [&'static str],
    children: &'static [Chapter],
}

const fn part(id: &'static str, label: &'static str, patterns: &'static [&'static str]) -> Chapter {
    Chapter { id, label, patterns, children: &[] }
}

/// The chapters of the original; those nothing belongs to do not show.
static BOOK: &[Chapter] = &[
    Chapter {
        id: "editor",
        label: "Text Editor",
        patterns: &["editor.*"],
        children: &[
            part("editor/cursor", "Cursor", &["editor.cursor*"]),
            part("editor/find", "Find", &["editor.find.*"]),
            part("editor/font", "Font", &["editor.font*"]),
            part("editor/format", "Formatting", &["editor.format*"]),
            part("editor/diffEditor", "Diff Editor", &["diffEditor.*"]),
            part("editor/minimap", "Minimap", &["editor.minimap.*"]),
            part("editor/suggestions", "Suggestions", &["editor.*suggest*"]),
            part("editor/files", "Files", &["files.*"]),
        ],
    },
    Chapter {
        id: "workbench",
        label: "Workbench",
        patterns: &["workbench.*"],
        children: &[
            part("workbench/appearance", "Appearance", &["workbench.activityBar.*", "workbench.*color*", "workbench.iconTheme", "workbench.sidebar.location", "workbench.*.visible", "workbench.tree.*"]),
            part("workbench/breadcrumbs", "Breadcrumbs", &["breadcrumbs.*"]),
            part("workbench/editor", "Editor Management", &["workbench.editor.*"]),
            part("workbench/zenmode", "Zen Mode", &["zenMode.*"]),
        ],
    },
    Chapter { id: "window", label: "Window", patterns: &["window.*"], children: &[] },
    Chapter {
        id: "features",
        label: "Features",
        patterns: &[],
        children: &[
            part("features/explorer", "Explorer", &["explorer.*", "outline.*"]),
            part("features/search", "Search", &["search.*"]),
            part("features/scm", "Source Control", &["scm.*"]),
            part("features/extensions", "Extensions", &["extensions.*"]),
            part("features/terminal", "Terminal", &["terminal.*"]),
            part("features/task", "Task", &["task.*"]),
            part("features/problems", "Problems", &["problems.*"]),
            part("features/output", "Output", &["output.*"]),
        ],
    },
    Chapter {
        id: "extensions",
        label: "Extensions",
        patterns: &[],
        children: &[
            part("extensions/emmet", "Emmet", &["emmet.*"]),
            part("extensions/git", "Git", &["git.*"]),
            part("extensions/html", "HTML", &["html.*"]),
            part("extensions/json", "JSON", &["json.*"]),
            part("extensions/merge-conflict", "Merge Conflict", &["merge-conflict.*"]),
            part("extensions/npm", "NPM", &["npm.*"]),
            part("extensions/ttycode", "ttycode", &["ttycode.*"]),
            part("extensions/typescript", "TypeScript", &["typescript.*", "javascript.*"]),
        ],
    },
];

const COMMON: &[&str] = &[
    "editor.fontSize", "editor.formatOnSave", "files.autoSave", "editor.fontFamily", "editor.wordWrap", "files.exclude", "workbench.colorTheme", "editor.tabSize", "editor.mouseWheelZoom", "editor.formatOnPaste",
];

/// Whether a name is like `editor.*suggest*`, whatever the case.
fn fits(pattern: &str, key: &str) -> bool {
    let (pattern, key) = (pattern.to_lowercase(), key.to_lowercase());
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or("");
    let Some(mut rest) = key.strip_prefix(first) else { return false };
    let mut last = first;
    for part in parts {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
        last = part;
    }
    last.is_empty() || key.ends_with(last)
}

/// A chapter with the settings there are, by their numbers.
struct Part {
    id: String,
    label: String,
    settings: Vec<usize>,
    children: Vec<Part>,
}

impl Part {
    fn count(&self, among: &dyn Fn(usize) -> bool) -> usize {
        self.settings.iter().filter(|s| among(**s)).count() + self.children.iter().map(|c| c.count(among)).sum::<usize>()
    }
}

/// A line of the list as it was laid out.
#[derive(Clone)]
enum Line {
    Heading { label: String, size: f32 },
    Setting { index: usize, category: String, text: Vec<TextLine> },
}

#[derive(Clone)]
struct Placed {
    line: Line,
    top: f32,
    height: f32,
}

/// A line of the table of contents: chapter, part of it, and how many settings were found there.
#[derive(Clone, Copy)]
struct Entrance {
    chapter: usize,
    child: Option<usize>,
    count: usize,
    open: Option<bool>,
}

/// The parts of the page below the search, from the outside in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Level {
    Contents,
    #[default]
    Row,
    /// The box, field or button by which a setting is changed.
    Control,
}

#[derive(Default)]
pub struct SettingsView {
    pub field: Field,
    /// Whose settings are changed, and for which language.
    scope: Scope,
    /// Filters offered below the search.
    offers: Offers,
    /// What has the keyboard while the search does not.
    level: Level,
    /// The setting the keyboard is at, and whether it is to come into view.
    row: Option<usize>,
    reveal: bool,
    /// The chapter that shows, and the part of it.
    chosen: (usize, Option<usize>),
    /// Chapters whose parts are listed.
    open: HashSet<usize>,
    all: Vec<Setting>,
    /// The first of them are those that are used most.
    book: Vec<Part>,
    contents: Vec<Entrance>,
    placed: Vec<Placed>,
    laid_out: Option<(String, u32, (usize, Option<usize>), u64, Scope, usize)>,
    found: usize,
    height: f32,
    scroll: f32,
    shown: f32,
    /// The setting whose value is being typed.
    pub editing: Option<(usize, Field)>,
    /// What is wrong with it, and where to say so.
    complaint: Option<(Rect, String)>,
}

impl SettingsView {
    pub fn scroll_by(&mut self, by: f32) {
        self.scroll = (self.scroll + by).clamp(0.0, (self.height - self.shown).max(0.0));
    }

    pub fn bar(&self) -> Bar {
        Bar { content: self.height, scroll: self.scroll, width: 10.0 }
    }

    fn changed(&mut self) {
        self.laid_out = None;
        self.scroll = 0.0;
        self.row = None;
        self.level = Level::Row;
        self.scope.language = Query::read(self.field.text()).language;
    }

    /// The settings that are listed, from the top.
    fn listed(&self) -> Vec<usize> {
        self.placed.iter().filter_map(|p| if let Line::Setting { index, .. } = &p.line { Some(*index) } else { None }).collect()
    }

    /// Scrolls so that the row in focus shows.
    fn show_row(&mut self) {
        let Some(place) = self.placed.iter().find(|p| matches!(&p.line, Line::Setting { index, .. } if Some(*index) == self.row)) else { return };
        let (top, bottom) = (place.top, place.top + place.height);
        if top < self.scroll {
            self.scroll = top;
        } else if bottom > self.scroll + self.shown {
            self.scroll = (bottom - self.shown).min(top);
        }
    }

    /// Where the word at the cursor begins.
    fn word_start(&self) -> usize {
        self.field.text()[..self.field.head].rfind(' ').map_or(0, |at| at + 1)
    }

    /// There may be other settings now.
    pub fn forget(&mut self) {
        self.all.clear();
    }
}

/// `editor.fontSize` as people read it: where it belongs, and what it is.
pub fn title(key: &str) -> (String, String) {
    let words = |part: &str| {
        let mut out = String::new();
        let chars: Vec<char> = part.chars().collect();
        for (at, c) in chars.iter().enumerate() {
            if at == 0 {
                out.extend(c.to_uppercase());
                continue;
            }
            let begins = c.is_uppercase() && (!chars[at - 1].is_uppercase() || chars.get(at + 1).is_some_and(|n| n.is_lowercase()));
            if begins && chars[at - 1] != ' ' {
                out.push(' ');
            }
            out.push(*c);
        }
        out
    };
    let mut parts: Vec<String> = key.split('.').map(words).collect();
    let last = parts.pop().unwrap_or_default();
    (parts.join(" › "), last)
}

/// The part of a category that is not already said by the heading it is under.
fn trimmed(category: &str, chapter: &str) -> String {
    let parts: Vec<&str> = chapter.split('/').collect();
    let cut = |prefix: &str| -> Option<String> {
        let start = category.get(..prefix.len()).filter(|s| s.eq_ignore_ascii_case(prefix))?;
        let rest = &category[start.len()..];
        (rest.is_empty() || rest.starts_with('.')).then(|| rest.trim_start_matches('.').to_string())
    };
    for end in (1..=parts.len()).rev() {
        if let Some(rest) = cut(&parts[..end].join(".")) {
            return rest;
        }
    }
    for start in 1..parts.len() {
        if let Some(rest) = cut(&parts[start..].join(".")) {
            return rest;
        }
    }
    category.to_string()
}

/// How a setting is shown under a heading: its category and its name.
fn shown_as(key: &str, chapter: &str) -> (String, String) {
    let (category, name) = key.rsplit_once('.').unwrap_or(("", key));
    let rest = trimmed(category, chapter);
    if rest.is_empty() { (String::new(), title(name).1) } else { title(&format!("{rest}.{name}")) }
}

// Descriptions.

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Text,
    Code,
    /// The dot in front of an item of a list.
    Bullet,
    /// Leads to another setting.
    Setting(String),
    Link(String),
}

/// A stretch of a line and where it begins.
#[derive(Debug, Clone)]
struct Word {
    x: f32,
    width: f32,
    text: String,
    kind: Kind,
}

/// A line of a description and how far down it is.
#[derive(Debug, Clone, Default)]
struct TextLine {
    y: f32,
    words: Vec<Word>,
}

const LINE: f32 = 18.2;
/// The least width of what is said about a setting.
const LEAST_WIDTH: f32 = 415.0;
/// Between paragraphs and the items of a list.
const GAP: f32 = 8.0;
/// Where the words of a list item begin.
const INDENT: f32 = 40.0;

fn height_of(text: &[TextLine]) -> f32 {
    text.last().map_or(0.0, |line| line.y + LINE)
}

/// Reads the little Markdown there is in descriptions.
fn spans(text: &str) -> Vec<(String, Kind)> {
    let mut out: Vec<(String, Kind)> = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    let flush = |plain: &mut String, out: &mut Vec<(String, Kind)>| {
        if !plain.is_empty() {
            out.push((std::mem::take(plain), Kind::Text));
        }
    };
    while let Some(c) = rest.chars().next() {
        if let Some(inside) = rest.strip_prefix('`').and_then(|r| r.split_once('`')).map(|(i, _)| i).filter(|i| !i.is_empty()) {
            flush(&mut plain, &mut out);
            match inside.strip_prefix('#').and_then(|i| i.strip_suffix('#')) {
                Some(key) => {
                    let (category, name) = title(key);
                    out.push((if category.is_empty() { name } else { format!("{category}: {name}") }, Kind::Setting(key.to_string())));
                }
                None => out.push((inside.to_string(), Kind::Code)),
            }
            rest = &rest[inside.len() + 2..];
            continue;
        }
        if c == '[' && let Some((label, after)) = rest[1..].split_once("](") && !label.contains(['[', '\n']) && let Some((url, _)) = after.split_once(')') {
            flush(&mut plain, &mut out);
            let kind = match url.strip_prefix('#').map(|u| u.trim_end_matches('#')) {
                Some(key) => Kind::Setting(key.to_string()),
                None => Kind::Link(url.split(' ').next().unwrap_or(url).to_string()),
            };
            out.push((label.replace('`', ""), kind));
            rest = &rest[1 + label.len() + 2 + url.len() + 1..];
            continue;
        }
        if let Some(after) = rest.strip_prefix("**") {
            rest = after;
            continue;
        }
        if let Some(after) = rest.strip_prefix("&nbsp;") {
            plain.push(' ');
            rest = after;
            continue;
        }
        if c == '\\' && rest[1..].starts_with(['`', '*', '_', '[', '#', '\\']) {
            rest = &rest[1..];
            plain.extend(rest.chars().next());
            rest = &rest[rest.chars().next().map_or(0, char::len_utf8)..];
            continue;
        }
        plain.push(c);
        rest = &rest[c.len_utf8()..];
    }
    flush(&mut plain, &mut out);
    out
}

/// A description without its marks, with settings it speaks of by their names in quotes.
fn plain_words(text: &str) -> String {
    spans(text.trim()).into_iter().map(|(words, kind)| if matches!(kind, Kind::Setting(_)) { format!("\"{words}\"") } else { words }).collect()
}

/// "Editor: Word Wrap", as a setting is headed.
fn heading_of(category: &str, key: &str) -> String {
    let name = title(key).1;
    if category.is_empty() { name } else { format!("{category}: {name}") }
}

/// Breaks a description into lines no wider than `width`.
fn flow<H>(p: &Painter<H>, text: &str, width: f32) -> Vec<TextLine> {
    let mut lines = vec![TextLine::default()];
    let next = |lines: &mut Vec<TextLine>, gap: f32| lines.push(TextLine { y: height_of(lines) + gap, words: Vec::new() });
    let (mut x, mut indent) = (0.0, 0.0);
    for (text, kind) in spans(text.trim()) {
        let code = kind == Kind::Code;
        let font = ui(if code { 11.0 } else { 13.0 });
        let pad = if code { 6.0 } else { 0.0 };
        for (number, mut paragraph) in text.split('\n').enumerate() {
            if number > 0 {
                next(&mut lines, GAP);
                (x, indent) = (0.0, 0.0);
            }
            if let (true, Some(item), Some(line)) = (x == 0.0, paragraph.strip_prefix("- "), lines.last_mut()) {
                line.words.push(Word { x: INDENT - 13.0, width: 8.0, text: "\u{2022}".into(), kind: Kind::Bullet });
                (x, indent, paragraph) = (INDENT, INDENT, item);
            }
            let words: Vec<&str> = if code { vec![paragraph] } else { paragraph.split_inclusive(' ').collect() };
            for word in words {
                let wide = p.measure(word.trim_end(), font) + pad;
                if x > indent && x + wide > width {
                    next(&mut lines, 0.0);
                    x = indent;
                }
                let full = p.measure(word, font) + pad;
                let line = &mut lines.last_mut().expect("there is a line").words;
                match line.last_mut().filter(|l| l.kind == kind && !code) {
                    Some(last) => {
                        last.text.push_str(word);
                        last.width += full;
                    }
                    None => line.push(Word { x, width: full, text: word.to_string(), kind: kind.clone() }),
                }
                x += full;
            }
        }
    }
    while lines.len() > 1 && lines.last().is_some_and(|l| l.words.is_empty()) {
        lines.pop();
    }
    lines
}

fn as_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// How a value is changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Control {
    Check,
    Choice,
    Text,
    Number,
    /// A list of texts, of patterns that are on or off, or of names with values.
    List,
    Patterns,
    Pairs,
    File,
}

/// Settings whose choices depend on what is installed.
fn chosen_elsewhere(key: &str) -> bool {
    matches!(key, "workbench.colorTheme" | "workbench.preferredDarkColorTheme" | "workbench.preferredLightColorTheme" | "workbench.iconTheme" | "workbench.productIconTheme" | "terminal.integrated.defaultProfile.linux")
}

/// What a choice is called.
fn choice_name(setting: &Setting, value: &Value) -> String {
    let text = if value.is_null() { "null".to_string() } else { as_text(value) };
    let label = setting.choices.iter().position(|(c, _)| *c == text).and_then(|at| setting.labels.get(at)).filter(|l| !l.is_empty());
    label.cloned().unwrap_or(text).replace('\r', "\\r").replace('\n', "\\n")
}

/// What is wrong with a value that was typed, in the words of the original.
fn wrong(setting: &Setting, text: &str) -> Option<String> {
    let rules = &setting.rules;
    if text.trim().is_empty() && setting.may_be("null") {
        return None;
    }
    let mut said = Vec::new();
    if control_of(setting) == Control::Number {
        match text.trim().parse::<f64>() {
            Err(_) => said.push("Value must be a number.".to_string()),
            Ok(value) => {
                let limits: [(&str, &str, fn(f64, f64) -> bool); 4] = [
                    ("exclusiveMaximum", "strictly less than", |v, l| v < l),
                    ("exclusiveMinimum", "strictly greater than", |v, l| v > l),
                    ("maximum", "less than or equal to", |v, l| v <= l),
                    ("minimum", "greater than or equal to", |v, l| v >= l),
                ];
                said.extend(limits.iter().filter(|(name, _, fine)| rules[name].as_f64().is_some_and(|limit| !fine(value, limit))).map(|(name, words, _)| format!("Value must be {words} {}.", rules[name])));
                if setting.may_be("integer") && !setting.may_be("number") && value.fract() != 0.0 {
                    said.push("Value must be an integer.".into());
                }
            }
        }
    } else if setting.may_be("string") {
        let count = text.chars().count() as u64;
        if let Some(most) = rules["maxLength"].as_u64().filter(|m| count > *m) {
            said.push(format!("Value must be {most} or fewer characters long."));
        }
        if let Some(least) = rules["minLength"].as_u64().filter(|m| count < *m) {
            said.push(format!("Value must be {least} or more characters long."));
        }
        if let Some(pattern) = rules["pattern"].as_str()
            && regex::Regex::new(pattern).is_ok_and(|r| !r.is_match(text))
        {
            said.push(rules["patternErrorMessage"].as_str().map_or(format!("Value must match regex `{pattern}`."), str::to_string));
        }
    }
    if said.is_empty() {
        return None;
    }
    said.splice(0..0, rules["errorMessage"].as_str().map(str::to_string));
    Some(said.join(" "))
}

fn control_of(setting: &Setting) -> Control {
    if chosen_elsewhere(&setting.key) || !setting.choices.is_empty() {
        return Control::Choice;
    }
    match &setting.default {
        Value::Bool(_) => Control::Check,
        Value::Number(_) => Control::Number,
        Value::String(_) => Control::Text,
        Value::Array(all) if all.iter().all(Value::is_string) && !matches!(setting.key.as_str(), "editor.rulers") => Control::List,
        Value::Object(all) if !all.is_empty() && all.values().all(|v| v.is_boolean() || v.is_object() && setting.key.ends_with("xclude")) => Control::Patterns,
        Value::Object(all) if all.values().all(Value::is_string) && matches!(setting.key.as_str(), "files.associations" | "emmet.includeLanguages" | "emmet.variables") => Control::Pairs,
        _ => Control::File,
    }
}

/// The rows of a value that is a list.
fn rows_of(value: &Value) -> Vec<(String, Option<String>)> {
    match value {
        Value::Array(all) => all.iter().map(|v| (as_text(v), None)).collect(),
        Value::Object(all) => all.iter().map(|(k, v)| (k.clone(), (!v.is_boolean()).then(|| as_text(v)))).collect(),
        _ => Vec::new(),
    }
}

/// Settings that are not finished or not for everybody say so.
const TAGS: [(&str, &str, &str); 3] = [
    ("preview", "Preview", "Preview setting: this setting controls a new feature that is still under refinement yet ready to use. Feedback is welcome."),
    ("experimental", "Experimental", "Experimental setting: this setting controls a new feature that is actively being developed and may be unstable. It is subject to change or removal."),
    ("advanced", "Advanced", "Advanced setting: this setting is intended for advanced scenarios and configurations. Only modify this if you know what it does."),
];

impl App {
    pub fn open_settings(&mut self, query: &str) {
        if self.config.str("workbench.editor.useModal") == "off" {
            let open = self.groups.iter().find_map(|g| g.tabs.iter().position(|t| matches!(t.content, Content::Settings(_))).map(|at| (g.id, at)));
            match open {
                Some((group, at)) => {
                    self.active_group = group;
                    self.group_mut().activate(at);
                }
                None => self.open_content(Content::Settings(Box::default()), &Show::default()),
            }
        } else if self.modal.is_none() {
            self.modal = Some(Modal { view: Box::default(), maximized: false });
        }
        if let Some(view) = self.settings_view() {
            view.all.clear();
            if !query.is_empty() {
                view.field.set(query);
            }
            view.changed();
        }
        self.focus = Focus::SettingsField;
    }

    /// The settings of the folder that is open.
    pub fn open_workspace_settings(&mut self) {
        self.open_settings("");
        if let Some(view) = self.settings_view() {
            view.scope.workspace = true;
            view.changed();
        }
    }

    pub fn close_modal(&mut self) {
        if self.modal.take().is_some() && matches!(self.focus, Focus::Settings | Focus::SettingsField) {
            self.focus_editor();
        }
    }

    /// Commands for what is shown over the window.
    pub fn modal_command(&mut self, id: &str) -> bool {
        match id {
            "workbench.action.closeModalEditor" if self.modal.is_some() => self.close_modal(),
            "workbench.action.moveModalEditorToMain" => {
                if let Some(modal) = self.modal.take() {
                    self.open_content(Content::Settings(modal.view), &Show::default());
                }
            }
            "workbench.action.toggleModalEditorMaximized" => {
                if let Some(modal) = &mut self.modal {
                    modal.maximized ^= true;
                }
            }
            "settings.action.search" => {
                if let Some(view) = self.settings_view() {
                    view.field.select_all();
                }
                self.focus = Focus::SettingsField;
            }
            "settings.action.focusSearchFromSettings" => self.focus = Focus::SettingsField,
            "settings.action.focusTOC" => self.focus_settings(Level::Contents),
            "settings.action.focusSettingsList" => self.focus_settings(Level::Row),
            "settings.action.focusSettingControl" => self.focus_settings(Level::Control),
            "settings.action.showContextMenu" => self.focused_setting_menu(),
            "settings.action.clearSearchResults" => {
                // The second time the key leaves the settings.
                match self.settings_view() {
                    Some(view) if !view.field.is_empty() => {
                        view.field.set("");
                        view.changed();
                    }
                    _ => self.close_modal(),
                }
            }
            "settings.action.focusLevelUp" => match self.settings_view().map(|v| v.level) {
                Some(Level::Control) => self.focus_settings(Level::Row),
                Some(Level::Row) if self.focus == Focus::Settings => self.focus_settings(Level::Contents),
                Some(_) => self.focus = Focus::SettingsField,
                None => return false,
            },
            "settings.action.focusSettingsFromSearch" | "settings.action.focusSettingsFromSearchOnEnter" => self.focus_settings(Level::Row),
            "settings.action.showPreviousSearch" => {}
            _ => return false,
        }
        true
    }

    pub fn open_settings_file(&mut self) {
        let path = crate::paths::settings_file();
        if !path.exists() {
            let _ = crate::paths::write_atomic(&path, b"{\n}\n");
        }
        self.open(&path, Show::default());
    }

    fn workspace_settings_file(&self) -> Option<PathBuf> {
        Some(self.folders.first()?.join(".vscode/settings.json"))
    }

    /// Every setting: those built in, and those of installed extensions, by chapters.
    fn all_settings(&self) -> (Vec<Setting>, Vec<Part>) {
        let mut all: Vec<Setting> = crate::config::settings().to_vec();
        let mut own: Vec<Part> = Vec::new();
        for extension in &self.extensions.installed {
            let mut settings = Vec::new();
            for (key, value) in extension.configuration().flat_map(|g| g["properties"].as_object().into_iter().flatten()) {
                if all.iter().any(|s| s.key == *key) {
                    continue;
                }
                let description = value["markdownDescription"].as_str().or(value["description"].as_str()).unwrap_or_default().to_string();
                let texts = value["enumDescriptions"].as_array().or(value["markdownEnumDescriptions"].as_array());
                let choices = value["enum"].as_array().into_iter().flatten().enumerate().map(|(i, c)| (as_text(c), texts.and_then(|t| t.get(i)).and_then(|t| t.as_str()).unwrap_or_default().to_string())).collect();
                let default = if value["default"].is_null() && value["type"] == "boolean" { json!(false) } else { value["default"].clone() };
                settings.push(all.len());
                let texts = |key: &str| value[key].as_array().into_iter().flatten().filter_map(|t| t.as_str().map(str::to_string)).collect::<Vec<_>>();
                let scope = match value["scope"].as_str() {
                    Some("application") => 1,
                    Some("machine") => 2,
                    Some("resource") => 5,
                    Some("language-overridable") => 6,
                    _ => 4,
                };
                all.push(Setting { choices, labels: texts("enumItemLabels"), rules: value.clone(), tags: texts("tags"), scope, ..Setting::new(key, default, &description) });
            }
            if !settings.is_empty() {
                own.push(Part { id: format!("extensions/{}", extension.name), label: extension.name.clone(), settings, children: Vec::new() });
            }
        }
        // The more special ones take theirs first.
        let mut taken: HashSet<usize> = own.iter().flat_map(|p| p.settings.iter().copied()).collect();
        fn build(chapter: &Chapter, all: &[Setting], taken: &mut HashSet<usize>) -> Part {
            let children: Vec<Part> = chapter.children.iter().map(|c| build(c, all, taken)).filter(|p| !p.settings.is_empty()).collect();
            let mut settings: Vec<usize> = (0..all.len()).filter(|i| !taken.contains(i) && chapter.patterns.iter().any(|p| fits(p, &all[*i].key))).collect();
            settings.sort_by_key(|i| all[*i].key.to_lowercase());
            taken.extend(&settings);
            Part { id: chapter.id.into(), label: chapter.label.into(), settings, children }
        }
        let common = COMMON.iter().filter_map(|key| all.iter().position(|s| s.key == *key)).collect();
        let mut book = vec![Part { id: String::new(), label: "Commonly Used".into(), settings: common, children: Vec::new() }];
        book.extend(BOOK.iter().map(|c| build(c, &all, &mut taken)).filter(|p| !p.settings.is_empty() || !p.children.is_empty()));
        if let Some(last) = book.last_mut() {
            last.children.extend(own);
            last.children.sort_by_key(|c| c.label.to_lowercase());
        }
        (all, book)
    }

    /// Moves the keyboard to a part of the page.
    fn focus_settings(&mut self, level: Level) {
        let Some(view) = self.settings_view() else { return };
        view.level = level;
        if view.row.is_none_or(|row| !view.listed().contains(&row)) {
            view.row = view.listed().first().copied();
        }
        view.reveal = level != Level::Contents;
        let start = view.row.filter(|_| level == Level::Control);
        self.focus = Focus::Settings;
        // What is typed into is typed into at once.
        if let Some(at) = start
            && let Some(setting) = self.settings_view().and_then(|v| v.all.get(at).cloned())
            && matches!(control_of(&setting), Control::Text | Control::Number)
        {
            self.use_setting(at, &setting);
        }
    }

    /// Moves within the list or the table of contents.
    fn step_settings(&mut self, id: &str) -> bool {
        let Some(view) = self.settings_view() else { return false };
        let contents = view.level == Level::Contents;
        let listed = view.listed();
        let count = if contents { view.contents.len() } else { listed.len() };
        let now = if contents { view.contents.iter().position(|e| (e.chapter, e.child) == view.chosen) } else { listed.iter().position(|i| Some(*i) == view.row) };
        let last = count.saturating_sub(1);
        let next = match (id, now) {
            ("list.focusDown", Some(at)) => (at + 1).min(last),
            ("list.focusUp", Some(at)) => at.saturating_sub(1),
            ("list.focusPageDown", Some(at)) => (at + 5).min(last),
            ("list.focusPageUp", Some(at)) => at.saturating_sub(5),
            ("list.focusLast", _) => last,
            ("list.focusDown" | "list.focusUp" | "list.focusPageDown" | "list.focusPageUp" | "list.focusFirst", _) => 0,
            ("list.expand", Some(at)) if contents => {
                view.open.insert(view.contents[at].chapter);
                view.laid_out = None;
                return true;
            }
            ("list.collapse", Some(at)) if contents => {
                let entrance = view.contents[at];
                if entrance.child.is_some() {
                    view.chosen.1 = None;
                } else {
                    view.open.remove(&entrance.chapter);
                }
                view.laid_out = None;
                return true;
            }
            _ => return false,
        };
        if contents {
            if let Some(entrance) = view.contents.get(next).copied() {
                view.chosen = (entrance.chapter, entrance.child);
                view.changed();
                view.level = Level::Contents;
            }
        } else {
            view.level = Level::Row;
            view.row = listed.get(next).copied();
            view.reveal = true;
        }
        true
    }

    /// Which part of the page has the keyboard: the contents, a row, and whether that is the first.
    pub fn settings_level(&self) -> (bool, bool, bool) {
        let view = match (&self.modal, self.group().tab().map(|t| &t.content)) {
            (Some(modal), _) => &modal.view,
            (None, Some(Content::Settings(view))) => view,
            _ => return Default::default(),
        };
        let row = view.level == Level::Row && self.focus == Focus::Settings;
        (view.level == Level::Contents && self.focus == Focus::Settings, row, row && view.listed().first().copied() == view.row)
    }

    /// Keys before shortcuts get them: for the filters that are offered, and for what has the
    /// keyboard.
    pub fn settings_key(&mut self, event: &crate::term::input::KeyEvent) -> bool {
        use crate::term::input::Key;
        let searching = self.focus == Focus::SettingsField;
        if self.focus == Focus::Settings && !self.editing_setting() && !event.mods.any() && matches!(event.key, Key::Enter | Key::Char(' ')) {
            let Some(view) = self.settings_view() else { return false };
            let Some((at, setting)) = view.row.filter(|_| view.level == Level::Control).and_then(|at| Some((at, view.all.get(at)?.clone()))) else { return false };
            self.use_setting(at, &setting);
            return true;
        }
        let Some(view) = self.settings_view().filter(|_| searching) else { return false };
        let from = view.word_start();
        let taken = view.offers.key(event, &mut view.field, from);
        if taken == super::offers::Taken::Written {
            view.changed();
            self.offer_filters();
        }
        taken != super::offers::Taken::No
    }

    /// Offers filters for the word at the cursor.
    fn offer_filters(&mut self) {
        let languages: Vec<String> = self.languages.named().iter().map(|l| format!("@lang:{} ", l.id)).collect();
        let extensions: Vec<String> = self.extensions.installed.iter().filter(|e| e.configuration().next().is_some()).map(|e| format!("@ext:{} ", e.id)).collect();
        let Some(view) = self.settings_view() else { return };
        let from = view.word_start();
        let word = view.field.text()[from..view.field.head].to_string();
        if !word.starts_with('@') {
            return view.offers.clear();
        }
        let mut all = if word.starts_with("@lang:") {
            languages
        } else if word.starts_with("@ext:") {
            extensions
        } else {
            let mut all: Vec<String> = ["@modified ", "@id:", "@ext:", "@lang:", "@stable "].map(String::from).into();
            all.extend(view.book.iter().flat_map(|p| &p.children).filter_map(|c| Some(format!("@feature:{} ", c.id.strip_prefix("features/")?))));
            let tags: std::collections::BTreeSet<&str> = view.all.iter().flat_map(|s| &s.tags).map(String::as_str).filter(|t| !matches!(*t, "onExP" | "colorThemeConfiguration")).collect();
            all.extend(tags.into_iter().map(|t| format!("@tag:{t} ")));
            all
        };
        let rest = format!("{} ", &view.field.text()[..from]);
        all.retain(|name| !rest.contains(name.as_str()));
        all.sort();
        view.offers.offer(&word, all.into_iter());
    }

    fn focused_setting_menu(&mut self) {
        let Some(view) = self.settings_view() else { return };
        let Some((at, setting)) = view.row.and_then(|at| Some((at, view.all.get(at)?.clone()))) else { return };
        let gear = self.regions.iter().rev().find(|r| matches!(r.hit, Hit::Page(_, action) if action == 1000 + at * 4 + 1)).map(|r| r.rect);
        if let Some(gear) = gear {
            self.mouse = (gear.x, gear.bottom());
        }
        self.setting_menu(&setting);
    }

    /// Writes a setting where the page that is open changes them.
    fn write_in(&mut self, scope: &Scope, key: &str, value: Option<&Value>) {
        let Some(language) = &scope.language else { return self.write_to(scope.workspace, key, value) };
        let block = format!("[{language}]");
        let plain = Scope { language: None, ..scope.clone() };
        let mut own = self.config.said(&plain, &block).cloned().filter(Value::is_object).unwrap_or_else(|| json!({}));
        match (value, own.as_object_mut()) {
            (Some(value), Some(map)) => drop(map.insert(key.to_string(), value.clone())),
            (None, Some(map)) => drop(map.shift_remove(key)),
            _ => {}
        }
        let empty = own.as_object().is_none_or(|m| m.is_empty());
        self.write_to(scope.workspace, &block, (!empty).then_some(&own));
    }

    pub fn write_to(&mut self, workspace: bool, key: &str, value: Option<&Value>) {
        if !workspace {
            return match value {
                Some(value) => self.write_setting(key, value.clone()),
                None => self.reset_setting(key),
            };
        }
        let Some(path) = self.workspace_settings_file() else { return };
        let source = self.files.read(&path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let text = match value {
            Some(value) => crate::jsonc::set_key(&source, key, value),
            None => crate::jsonc::remove_key(&source, key),
        };
        if let Err(error) = self.files.write(&path, text.as_bytes()) {
            self.error(&format!("Unable to write the settings: {error}"));
        }
        self.reload_settings();
        self.refresh_explorer();
    }

    pub fn settings_view(&mut self) -> Option<&mut SettingsView> {
        if self.modal.is_some() {
            return self.modal.as_mut().map(|m| &mut *m.view);
        }
        match self.group_mut().tab_mut().map(|t| &mut t.content) {
            Some(Content::Settings(view)) => Some(view),
            _ => None,
        }
    }

    // What pages have in common.

    pub fn page_field(&mut self) -> Option<&mut Field> {
        let typing = self.focus == Focus::Settings;
        if matches!(self.focus, Focus::Settings | Focus::SettingsField) {
            let view = self.settings_view()?;
            return if typing { view.editing.as_mut().map(|(_, f)| f) } else { Some(&mut view.field) };
        }
        let condition = self.focus == Focus::KeybindingsWhen;
        match self.group_mut().tab_mut().map(|t| &mut t.content) {
            Some(Content::Keybindings(view)) => {
                if condition { view.when_field() } else { Some(&mut view.field) }
            }
            _ => None,
        }
    }

    /// Whether the value of a setting is being typed.
    pub fn editing_setting(&self) -> bool {
        let view = match (&self.modal, self.group().tab().map(|t| &t.content)) {
            (Some(modal), _) => &modal.view,
            (None, Some(Content::Settings(view))) => view,
            _ => return false,
        };
        view.editing.is_some()
    }

    pub fn page_field_changed(&mut self) {
        if self.focus == Focus::SettingsField {
            if let Some(view) = self.settings_view() {
                view.changed();
            }
            return self.offer_filters();
        }
        if let Some(Content::Keybindings(view)) = self.group_mut().tab_mut().map(|t| &mut t.content) {
            view.changed();
        }
    }

    pub fn page_command(&mut self, id: &str) -> bool {
        if matches!(self.focus, Focus::Keybindings | Focus::KeybindingsField | Focus::KeybindingsWhen) {
            return self.keybindings_command(id);
        }
        if self.modal_command(id) {
            return true;
        }
        if self.focus != Focus::SettingsField && !self.editing_setting() {
            let step = match id {
                "list.scrollDown" => 40.0,
                "list.scrollUp" => -40.0,
                _ => return self.step_settings(id),
            };
            if let Some(view) = self.settings_view() {
                view.scroll_by(step);
            }
            return true;
        }
        false
    }

    /// Takes over the value that was typed, or drops it.
    pub fn finish_setting(&mut self, accept: bool) {
        let Some(view) = self.settings_view() else { return };
        let scope = view.scope.clone();
        view.level = Level::Row;
        let Some((index, field)) = view.editing.take() else { return };
        let setting = view.all.get(index).cloned();
        self.focus = Focus::Settings;
        let (Some(setting), true) = (setting, accept) else { return };
        let text = field.text();
        if wrong(&setting, text).is_some() {
            return;
        }
        let value = match &setting.default {
            _ if text.trim().is_empty() && setting.may_be("null") => Value::Null,
            _ if control_of(&setting) == Control::Text => json!(text),
            _ if control_of(&setting) == Control::Number => match text.trim().parse::<i64>().map(|n| json!(n)).or_else(|_| text.trim().parse::<f64>().map(|n| json!(n))) {
                Ok(value) => value,
                Err(_) => return self.warn(&format!("'{text}' is not a number.")),
            },
            _ => crate::jsonc::parse(text).unwrap_or_else(|| json!(text)),
        };
        if value != self.scoped(&setting.key, &scope) {
            self.write_in(&scope, &setting.key, Some(&value));
        }
    }

    pub fn press_page(&mut self, group: GroupId, index: usize, count: u32) {
        if group != MODAL {
            match self.group_by_id(group).and_then(|g| g.tab()).map(|t| &t.content) {
                Some(Content::Extension(_)) => return self.press_details(group, index),
                Some(Content::Keybindings(_)) => return self.press_keybindings(group, index, count),
                Some(Content::Settings(_)) => {}
                _ => return self.focus_editor(),
            }
        }
        if self.editing_setting() {
            self.finish_setting(true);
        }
        let Some(view) = self.settings_view() else { return };
        match index {
            1 | 2 => {
                view.scope.workspace = index == 2;
                view.changed();
            }
            3 => {
                let (workspace, path) = (view.scope.workspace, self.workspace_settings_file());
                self.close_modal();
                match path.filter(|_| workspace) {
                    Some(path) => self.open(&path, Show::default()),
                    None => self.open_settings_file(),
                }
            }
            4 => {
                view.field.set("");
                view.changed();
                self.focus = Focus::SettingsField;
            }
            5 => self.filter_settings(),
            500..=599 => {
                let from = view.word_start();
                view.offers.take(index - 500, &mut view.field, from);
                view.changed();
                self.focus = Focus::SettingsField;
                self.offer_filters();
            }
            100..=299 => {
                let Some(entrance) = view.contents.get(index - 100).copied() else { return };
                view.chosen = (entrance.chapter, entrance.child);
                if entrance.child.is_none() {
                    view.open.insert(entrance.chapter);
                }
                view.changed();
                view.level = Level::Contents;
                self.focus = Focus::Settings;
            }
            300..=499 => {
                let Some(entrance) = view.contents.get(index - 300).copied() else { return };
                if !view.open.remove(&entrance.chapter) {
                    view.open.insert(entrance.chapter);
                }
                view.laid_out = None;
            }
            1_000_000.. => {
                let (at, row, remove) = ((index - 1_000_000) / 2000, (index - 1_000_000) % 2000 / 2, index % 2 == 1);
                let scope = view.scope.clone();
                let Some(setting) = view.all.get(at).cloned() else { return };
                (view.row, view.level) = (Some(at), Level::Row);
                self.focus = Focus::Settings;
                self.change_row(&setting, &scope, Some(row), remove);
            }
            1000.. => {
                let (at, part) = ((index - 1000) / 4, (index - 1000) % 4);
                let scope = view.scope.clone();
                let Some(setting) = view.all.get(at).cloned() else { return };
                (view.row, view.level) = (Some(at), Level::Row);
                self.focus = Focus::Settings;
                match part {
                    1 => self.setting_menu(&setting),
                    2 => self.change_row(&setting, &scope, None, false),
                    3 => self.go_to_other_place(&setting, &scope),
                    _ => self.use_setting(at, &setting),
                }
            }
            _ => self.focus = Focus::Settings,
        }
    }

    /// Shows a setting another one mentions.
    pub fn show_setting(&mut self, key: &str) {
        let text = format!("@id:{key}");
        self.open_settings(&text);
    }

    /// Writes into the search and shows what comes of it.
    fn search_settings(&mut self, text: &str) {
        if let Some(view) = self.settings_view() {
            view.field.set(text);
            view.changed();
        }
        self.focus = Focus::SettingsField;
        self.offer_filters();
    }

    fn filter_settings(&mut self) {
        let Some(view) = self.settings_view() else { return };
        let now = view.field.text().trim_end().to_string();
        let words: Vec<String> = now.split(' ').filter(|w| !w.is_empty()).map(str::to_string).collect();
        // Those with more to type are written at the end; the others are on or off.
        let more = |label: &str, filter: &str| {
            let text = format!("{now} {filter}").trim_start().to_string();
            Entry::action(label, move |app: &mut App| app.search_settings(&text))
        };
        let turn = |label: &str, filter: &str, instead: &[&str]| {
            let on = words.iter().any(|w| w == filter);
            let mut next: Vec<&str> = words.iter().map(String::as_str).filter(|w| *w != filter && !instead.contains(w)).collect();
            if !on {
                next.push(filter);
            }
            let text = next.join(" ");
            Entry::action(label, move |app: &mut App| app.search_settings(&text)).checked(on)
        };
        let entries = vec![
            turn("Modified", "@modified", &[]),
            Entry::Separator,
            more("Extension ID...", "@ext:"),
            more("Feature...", "@feature:"),
            more("Tag...", "@tag:"),
            more("Language...", "@lang:"),
            more("Setting ID...", "@id:"),
            Entry::Separator,
            turn("Online services", "@tag:usesOnlineServices", &[]),
            Entry::Separator,
            turn("Stable", "@stable", &["@tag:preview", "@tag:experimental"]),
            turn("Preview", "@tag:preview", &["@stable", "@tag:experimental"]),
            turn("Experimental", "@tag:experimental", &["@stable", "@tag:preview"]),
            Entry::Separator,
            turn("Advanced", "@tag:advanced", &[]),
        ];
        let at = self.mouse;
        self.open_menu(Menu::new(at, entries));
    }

    /// The value of a setting where it is changed, which is the default if nothing is said there.
    fn scoped(&self, key: &str, scope: &Scope) -> Value {
        self.config.said(scope, key).unwrap_or_else(|| self.config.default_in(scope, key)).clone()
    }

    /// Where else a setting is given.
    fn other_places(&self, key: &str, scope: &Scope) -> Vec<Scope> {
        self.config.places_of(key).into_iter().filter(|p| p != scope).collect()
    }

    /// `Rust > User`, as the original names a place.
    fn name_of_place(&self, place: &Scope) -> String {
        let file = if place.workspace { "Workspace" } else { "User" };
        place.language.as_ref().map_or(file.to_string(), |l| format!("{} > {file}", self.languages.name(l)))
    }

    /// Shows a setting where else it is given, if that is one place.
    fn go_to_other_place(&mut self, setting: &Setting, scope: &Scope) {
        let places = self.other_places(&setting.key, scope);
        let [place] = places.as_slice() else { return };
        let mut text = format!("@id:{}", setting.key);
        if let Some(language) = &place.language {
            text = format!("@lang:{language} {text}");
        }
        if let Some(view) = self.settings_view() {
            view.scope.workspace = place.workspace;
        }
        self.search_settings(&text);
        if let Some(view) = self.settings_view() {
            view.offers.clear();
        }
    }

    fn use_setting(&mut self, at: usize, setting: &Setting) {
        let Some(scope) = self.settings_view().map(|v| v.scope.clone()) else { return };
        self.change_setting(at, setting, &scope);
    }

    /// What a press on the value of a setting does depends on its kind.
    fn change_setting(&mut self, at: usize, setting: &Setting, scope: &Scope) {
        let now = self.scoped(&setting.key, scope);
        match control_of(setting) {
            Control::Check => self.write_in(scope, &setting.key, Some(&json!(now != true))),
            Control::Choice if chosen_elsewhere(&setting.key) => match setting.key.as_str() {
                "workbench.iconTheme" => self.pick_icon_theme("iconThemes", None),
                "workbench.productIconTheme" => self.pick_icon_theme("productIconThemes", None),
                "terminal.integrated.defaultProfile.linux" => self.run("workbench.action.terminal.selectDefaultShell"),
                "workbench.colorTheme" => self.pick_theme(),
                _ => self.choose_preferred_theme(&setting.key, &now, scope),
            },
            Control::Choice => {
                let entries: Vec<Entry> = setting
                    .choices
                    .iter()
                    .map(|(choice, _)| {
                        let (key, scope, chosen) = (setting.key.clone(), scope.clone(), setting.choice(choice));
                        Entry::action(&choice_name(setting, &chosen), move |app: &mut App| app.write_in(&scope, &key, Some(&chosen)))
                    })
                    .collect();
                let details = setting.choices.iter().map(|(_, about)| plain_words(about)).collect();
                let default = setting.choices.iter().position(|(c, _)| setting.choice(c) == setting.default);
                let from = self.box_of_setting(at).unwrap_or(Rect::new(self.mouse.0, self.mouse.1, 320.0, 0.0));
                let mut menu = Menu::of_select(from, entries, details, default);
                // As a select box, which starts at the value it has.
                menu.focus = setting.choices.iter().position(|(c, _)| setting.choice(c) == now);
                self.open_menu(menu);
            }
            Control::Text | Control::Number => {
                let mut field = Field::new(&as_text(&now));
                field.select_all();
                if let Some(view) = self.settings_view() {
                    view.editing = Some((at, field));
                    // However it was begun, Enter is then for the field and not for the row.
                    view.level = Level::Control;
                }
            }
            _ => {
                // What has no form of its own is changed in the file.
                if self.config.said(scope, &setting.key).is_none() {
                    self.write_in(scope, &setting.key, Some(&now));
                }
                self.close_modal();
                if scope.workspace && let Some(path) = self.workspace_settings_file() {
                    self.open(&path, Show::default());
                } else {
                    self.open_settings_file();
                }
                let line = self.active().and_then(|(_, d)| (0..d.buffer.line_count()).find(|l| d.buffer.line(*l).contains(&format!("\"{}\"", setting.key))));
                if let Some(line) = line {
                    self.go_to_line(line, 0);
                }
            }
        }
    }

    /// The box a setting is changed with.
    fn box_of_setting(&self, at: usize) -> Option<Rect> {
        self.regions.iter().rev().find(|r| matches!(r.hit, Hit::Page(_, action) if action == 1000 + at * 4)).map(|r| r.rect)
    }

    /// Offers the themes for when the system is dark or light.
    fn choose_preferred_theme(&mut self, key: &str, now: &Value, scope: &Scope) {
        let entries = self
            .themes
            .iter()
            .map(|theme| {
                let (key, scope, id) = (key.to_string(), scope.clone(), json!(theme.id));
                Entry::action(&theme.label, move |app: &mut App| app.write_in(&scope, &key, Some(&id))).checked(*now == theme.id.as_str())
            })
            .collect();
        self.open_menu(Menu::new(self.mouse, entries));
    }

    /// Changes, removes or adds a row of a setting that is a list.
    fn change_row(&mut self, setting: &Setting, scope: &Scope, row: Option<usize>, remove: bool) {
        let now = self.scoped(&setting.key, scope);
        let rows = rows_of(&now);
        let old = row.and_then(|r| rows.get(r)).cloned();
        let key = setting.key.clone();
        if remove {
            let Some((name, _)) = old else { return };
            let value = match &now {
                Value::Array(all) => json!(all.iter().filter(|v| as_text(v) != name).collect::<Vec<_>>()),
                // What is there by default can only be turned off.
                Value::Object(_) if setting.default.get(&name).is_some() => {
                    let mut own = self.config.said(scope, &key).cloned().unwrap_or_else(|| json!({}));
                    own[&name] = json!(false);
                    own
                }
                Value::Object(all) => Value::Object(all.iter().filter(|(k, _)| **k != name).map(|(k, v)| (k.clone(), v.clone())).collect()),
                _ => return,
            };
            return self.write_in(scope, &key, Some(&value));
        }
        let pairs = control_of(setting) == Control::Pairs;
        let patterns = control_of(setting) == Control::Patterns;
        let what = if patterns { "Exclude Pattern..." } else if pairs { "Item" } else { "Add Item" };
        let start = old.as_ref().map(|(n, _)| n.clone()).unwrap_or_default();
        let scope = scope.clone();
        let put = move |app: &mut App, name: &str, value: Option<&str>| {
            let mut next = app.scoped(&key, &scope);
            match &mut next {
                Value::Array(all) => match row {
                    Some(at) if at < all.len() => all[at] = json!(name),
                    _ => all.push(json!(name)),
                },
                Value::Object(all) => {
                    let before = old.as_ref().and_then(|(n, _)| if n == name { all.get(n).cloned() } else { all.shift_remove(n) });
                    all.insert(name.to_string(), value.map(|v| json!(v)).or(before).unwrap_or(json!(true)));
                }
                _ => return,
            }
            app.write_in(&scope, &key, Some(&next));
        };
        let second = rows.get(row.unwrap_or(usize::MAX)).and_then(|(_, v)| v.clone()).unwrap_or_default();
        self.prompt(what, &start, |_, text| text.trim().is_empty().then(|| "Please enter a value.".into()), move |app, name| {
            if !pairs {
                return app.in_settings(|app| put(app, name.trim(), None));
            }
            let (name, put) = (name.trim().to_string(), put.clone());
            app.prompt("Value", &second, |_, _| None, move |app, value| app.in_settings(|app| put(app, &name, Some(value.trim()))));
        });
    }

    /// Goes back to the settings after a question.
    fn in_settings(&mut self, then: impl FnOnce(&mut App)) {
        then(self);
        self.focus = Focus::Settings;
    }

    fn setting_menu(&mut self, setting: &Setting) {
        let Some(scope) = self.settings_view().map(|v| v.scope.clone()) else { return };
        let key = setting.key.clone();
        let (copy, link) = (key.clone(), key.clone());
        let set = self.config.said(&scope, &key).is_some();
        let line = format!("\"{key}\": {}", self.scoped(&key, &scope));
        let entries = vec![
            Entry::action("Reset Setting", move |app: &mut App| app.write_in(&scope, &key, None)).enabled(set),
            Entry::Separator,
            Entry::action("Copy Setting ID", move |app: &mut App| app.clipboard.write_text(&copy)),
            Entry::action("Copy Setting as JSON", move |app: &mut App| app.clipboard.write_text(&line)),
            Entry::action("Copy Setting as URL", move |app: &mut App| app.clipboard.write_text(&format!("vscode://settings/{link}"))),
        ];
        let at = self.mouse;
        self.open_menu(Menu::new(at, entries));
    }

    pub fn scroll_page(&mut self, group: GroupId, by: f32) {
        if let Some(modal) = self.modal.as_mut().filter(|_| group == MODAL) {
            return modal.view.scroll_by(by);
        }
        match self.group_by_id(group).and_then(|g| g.tab_mut()).map(|t| &mut t.content) {
            Some(Content::Markdown(preview)) => preview.scroll_by(by),
            Some(Content::Extension(details)) => details.scroll_by(by),
            Some(Content::Settings(view)) => view.scroll_by(by),
            Some(Content::Keybindings(view)) => view.list.scroll_by(by),
            Some(Content::Multi(multi)) => multi.scroll_by(by),
            _ => {}
        }
    }

    pub fn page_bar(&self, group: GroupId) -> Option<Bar> {
        if let Some(modal) = self.modal.as_ref().filter(|_| group == MODAL) {
            return Some(modal.view.bar());
        }
        match &self.groups.iter().find(|g| g.id == group)?.tab()?.content {
            Content::Markdown(preview) => Some(preview.bar()),
            Content::Extension(details) => Some(details.bar()),
            Content::Settings(view) => Some(view.bar()),
            Content::Multi(multi) => Some(multi.bar()),
            Content::Keybindings(view) => Some(Bar { content: view.list.content(), scroll: view.list.scroll, width: 10.0 }),
            _ => None,
        }
    }

    // Painting.

    /// The settings over the window, which is dimmed behind them.
    pub fn paint_modal(&mut self, p: &mut Painter<Hit>) {
        let Some(mut modal) = self.modal.take() else { return };
        let theme = self.theme.clone();
        let (w, h) = p.size;
        let above = self.layout.title.bottom();
        p.region(p.bounds(), Hit::Behind, Pointer::Default);
        p.fill(p.bounds(), crate::gfx::Color::hex(0).alpha(0.5));
        let (width, height) = if modal.maximized {
            (w - 32.0, h - above - 32.0)
        } else {
            ((w * 0.8).min(1400.0).max(400.0).min(w), ((h - above) * 0.8).min(900.0).max(300.0).min(h - above))
        };
        let (left, top) = (((w - width) / 2.0).max(0.0), if modal.maximized { above + 16.0 } else { ((h - height) / 2.0).max(above) });
        // Whole pixels, as a browser has them.
        let (x, y) = (left.round(), top.round());
        let place = Rect::new(x, y, (left + width).round() - x, (top + height).round() - y);
        p.floating(place, 8.0);
        p.rounded(place, 8.0, theme.color("editor.background"));
        p.region(place, Hit::Nothing, Pointer::Default);
        let head = Rect::new(place.x + 1.0, place.y + 1.0, place.w - 2.0, 32.0);
        p.rounded_corners(head, [7.0, 7.0, 0.0, 0.0], theme.color("titleBar.activeBackground"));
        if let Some(color) = theme.get("titleBar.border") {
            p.hline(head.x, head.bottom(), head.w, color);
        }
        let ink = theme.color("titleBar.activeForeground");
        p.icon(Rect::new(head.x + 10.0, head.y, 16.0, head.h), codicon("settings"), 16.0, ink);
        p.text(Rect::new(head.x + 32.0, head.y, 200.0, head.h), "Settings", Ink::new(12.0, ink));
        let mut right = head.right() - 30.0;
        for (icon, tooltip, hit) in [
            ("close", "Close (Escape)", Hit::command("workbench.action.closeModalEditor")),
            (if modal.maximized { "screen-normal" } else { "screen-full" }, if modal.maximized { "Restore Modal Editor" } else { "Maximize Modal Editor" }, Hit::command("workbench.action.toggleModalEditorMaximized")),
            ("open-in-product", "Open Modal Editor in Main Window", Hit::command("workbench.action.moveModalEditorToMain")),
            ("", "", Hit::Nothing),
            ("go-to-file", "Open Settings (JSON)", Hit::Page(MODAL, 3)),
        ] {
            if icon.is_empty() {
                p.fill(Rect::new(right + 21.0, head.y + 8.0, 1.0, 16.0), ink.alpha(ink.a * 0.3));
                right -= 5.0;
                continue;
            }
            self.paint_action(p, Rect::new(right, head.y + 5.0, 22.0, 22.0), icon, ink, tooltip, hit);
            right -= 26.0;
        }
        let body = Rect::new(place.x + 1.0, head.bottom() + 1.0, place.w - 2.0, place.bottom() - head.bottom() - 2.0);
        p.clipped(body, |p| self.paint_settings(p, MODAL, body, &mut modal.view));
        p.border(place, 8.0, p.hairline(), theme.get("editorWidget.border").unwrap_or(theme.color("editor.background")));
        self.modal = Some(modal);
    }

    pub fn paint_settings(&mut self, p: &mut Painter<Hit>, id: GroupId, body: Rect, view: &mut SettingsView) {
        let theme = self.theme.clone();
        if id != MODAL {
            p.fill(body, theme.color("editor.background"));
        }
        p.region(body, Hit::Page(id, 0), Pointer::Default);
        if view.all.is_empty() {
            (view.all, view.book) = self.all_settings();
            view.laid_out = None;
        }
        let whole = (body.w - 48.0).clamp(120.0, 1400.0);
        let left = body.x + ((body.w - whole) / 2.0).max(24.0).floor();
        let field = Rect::new(left, body.y + 14.0, whole, 26.0);
        // Whose settings.
        let icon = theme.color("icon.foreground");
        let tabs = field.bottom() + 10.0;
        let mut x = left;
        for (index, name) in [(1, "User"), (2, "Workspace")] {
            if index == 2 && self.folders.is_empty() {
                continue;
            }
            let on = view.scope.workspace == (index == 2);
            let color = if on { theme.color("settings.headerForeground") } else { theme.color("foreground").alpha(0.9) };
            let ink = Ink::new(13.0, color);
            let wide = p.measure(name, ink.font) + 16.0;
            p.text(Rect::new(x + 8.0, tabs, wide, 32.0), name, ink);
            if on {
                p.fill(Rect::new(x, tabs + 32.0, wide, 1.0), color);
            }
            p.region(Rect::new(x, tabs, wide, 33.0), Hit::Page(id, index), Pointer::Hand);
            x += wide;
        }
        if id != MODAL {
            self.paint_action(p, Rect::new(left + whole - 24.0, tabs + 5.0, 22.0, 22.0), "go-to-file", icon, "Open Settings (JSON)", Hit::Page(id, 3));
        }
        p.hline(left, tabs + 33.0, whole, theme.color("settings.headerBorder"));
        let top = tabs + 48.0;
        // Too narrow for both, the original leaves the table of contents out.
        let contents = if body.w >= 700.0 { left - body.x + 176.0 } else { 0.0 };
        let list = Rect::new(body.x + contents, top, body.w - contents, (body.bottom() - top).max(0.0));
        let text_x = if contents > 0.0 { list.x + 38.0 } else { left + 14.0 };
        // The list is not made narrower than this, and is cut off where there is less room.
        let width = (left + whole - 14.0 - text_x).max(LEAST_WIDTH);
        self.lay_out_settings(p, view, width);
        let mut look = Look { placeholder: "Search settings", focused: self.focus == Focus::SettingsField, size: 13.0, invalid: false, right: 48.0, letters: super::field::Letters::Typed };
        let count = (view.found != usize::MAX).then(|| {
            let text = match view.found {
                0 => "No Settings Found".to_string(),
                1 => "1 Setting Found".into(),
                n => format!("{n} Settings Found"),
            };
            let ink = Ink::new(11.0, theme.color("badge.foreground").alpha(0.7));
            let wide = p.measure(&text, ink.font);
            // What is typed stops before it.
            look.right += wide + 6.0;
            (text, ink, Rect::new(field.right() - 50.0 - wide, field.y, wide, field.h))
        });
        view.field.paint(p, field, &theme, look, Hit::PageField(id));
        let empty = view.field.is_empty();
        self.paint_action(p, Rect::new(field.right() - 45.0, field.y + 2.0, 22.0, 22.0), "clear-all", if empty { icon.alpha(icon.a * 0.6) } else { icon }, "Clear Settings Search Input", Hit::Page(id, 4));
        self.paint_action(p, Rect::new(field.right() - 23.0, field.y + 2.0, 22.0, 22.0), "filter", icon, "Filter Settings", Hit::Page(id, 5));
        if let Some((text, ink, place)) = count {
            p.text(place, &text, ink);
        }
        if contents > 0.0 {
            self.paint_contents(p, id, view, Rect::new(left, top, 176.0, list.h));
            p.vline(list.x, top, list.h, theme.color("settings.sashBorder"));
        }
        view.shown = list.h;
        if std::mem::take(&mut view.reveal) {
            view.show_row();
        }
        view.scroll_by(0.0);
        view.complaint = None;
        let ink = Ink::new(13.0, theme.color("foreground"));
        if view.placed.is_empty() {
            p.text(Rect::new(text_x, top + 10.0, width, 20.0), "No Settings Found", ink);
        }
        p.clipped(list, |p| {
            for at in 0..view.placed.len() {
                let (y, height) = (list.y + view.placed[at].top - view.scroll, view.placed[at].height);
                if y + height < list.y || y > list.bottom() {
                    continue;
                }
                let row = Rect::new(text_x - 14.0, p.snap(y), width + 28.0, height);
                match view.placed[at].line.clone() {
                    Line::Heading { label, size } => {
                        p.text(Rect::new(row.x + 15.0, row.y, row.w, row.h - 4.0), &label, Ink::new(size, theme.color("settings.headerForeground")));
                    }
                    Line::Setting { index, category, text } => self.paint_setting(p, id, view, index, &category, &text, row, ink),
                }
            }
        });
        let state = self.bar_state(list, &Area::Page(id));
        super::list::scrollbar(p, list, &theme, view.bar(), state, Hit::Scrollbar(Area::Page(id)));
        if let Some((place, said)) = view.complaint.take() {
            let ink = Ink::new(13.0, theme.get("inputValidation.errorForeground").unwrap_or(theme.color("foreground")));
            let lines = flow(p, &said, place.w - 12.0);
            let place = Rect { h: height_of(&lines) + 12.0, ..place };
            p.fill(place, theme.color("inputValidation.errorBackground"));
            p.border(place, 0.0, p.hairline(), theme.color("inputValidation.errorBorder"));
            for line in &lines {
                for word in &line.words {
                    p.text(Rect::new(place.x + 6.0 + word.x, place.y + 6.0 + line.y, word.width, LINE), &word.text, ink);
                }
            }
        }
        if self.focus == Focus::SettingsField && !view.offers.is_empty() {
            let before = p.measure(&view.field.text()[..view.field.head], crate::gfx::reading_font(13.0));
            view.offers.paint(p, (field.x + 7.0 + before, field.bottom() - 1.0), 430.0, &theme, |at| Hit::Page(id, 500 + at));
        }
    }

    /// The table of contents.
    fn paint_contents(&self, p: &mut Painter<Hit>, id: GroupId, view: &SettingsView, rect: Rect) {
        let theme = &self.theme;
        let searching = view.found != usize::MAX;
        p.clipped(rect, |p| {
            for (at, entrance) in view.contents.iter().enumerate() {
                let row = Rect::new(rect.x, rect.y + at as f32 * 22.0, rect.w, 22.0);
                let on = !searching && view.chosen == (entrance.chapter, entrance.child);
                let color = if on { theme.color("settings.headerForeground") } else { theme.color("foreground").alpha(0.9) };
                let part = &view.book[entrance.chapter];
                let label = entrance.child.map_or(&part.label, |c| &part.children[c].label);
                let x = row.x + if entrance.child.is_some() { 42.0 } else { 30.0 };
                p.region(row, Hit::Page(id, 100 + at), Pointer::Hand);
                if let Some(open) = entrance.open {
                    let twistie = Rect::new(row.x + 11.0, row.y, 16.0, row.h);
                    p.icon(twistie, codicon(if open { "chevron-down" } else { "chevron-right" }), 16.0, if on { color } else { theme.color("icon.foreground") });
                    p.region(twistie, Hit::Page(id, 300 + at), Pointer::Hand);
                }
                let count = if searching { format!("({})", entrance.count) } else { String::new() };
                let ink = Ink::new(13.0, color);
                let room = row.right() - x - if searching { p.measure(&count, ink.font) + 4.0 } else { 0.0 };
                let wide = p.text_fit(Rect::new(x, row.y, room, row.h), label, ink);
                if searching {
                    p.text(Rect::new(x + wide + 3.0, row.y, 50.0, row.h), &count, ink.fade(0.8));
                }
            }
        });
    }

    fn lay_out_settings(&self, p: &Painter<Hit>, view: &mut SettingsView, width: f32) {
        let query = view.field.text().trim().to_lowercase();
        let key = (query.clone(), width as u32, view.chosen, self.config.version, view.scope.clone(), view.open.len());
        if view.laid_out.as_ref() == Some(&key) {
            return;
        }
        view.laid_out = Some(key);
        let mut lines: Vec<(Line, f32)> = Vec::new();
        let add = |view: &SettingsView, index: usize, chapter: &str| {
            let setting = &view.all[index];
            let (category, _) = shown_as(&setting.key, chapter);
            let control = control_of(setting);
            let check = control == Control::Check;
            let text = flow(p, &setting.description, width - if check { 27.0 } else { 0.0 });
            let said = height_of(&text);
            let rows = rows_of(&self.scoped(&setting.key, &view.scope)).len() as f32;
            let below = match control {
                Control::Check => 26.0,
                Control::Choice => 9.0 + 26.0 + 18.0,
                Control::Text | Control::Number => 9.0 + 27.0 + 18.0,
                Control::List | Control::Patterns => 10.0 + rows * 24.0 + 28.0 + 28.0,
                Control::Pairs => 10.0 + (rows + 1.0) * 24.0 + 28.0 + 28.0,
                Control::File => 9.0 + 18.0 + 18.0,
            };
            let wrapped = (flow(p, &heading_of(&category, &setting.key), width).len() - 1) as f32 * LINE;
            let height = (12.0 + 24.4 + wrapped + said.max(if check { 18.0 } else { 0.0 }) + below).round();
            (Line::Setting { index, category, text }, height)
        };
        let mut among: Option<HashSet<usize>> = None;
        let asked = Query::read(view.field.text());
        if asked.is_empty() {
            view.found = usize::MAX;
            let (chapter, child) = view.chosen;
            let fits_here = |s: &usize| !view.scope.workspace || view.all[*s].for_folders();
            let part = &view.book[chapter.min(view.book.len() - 1)];
            let heading = |label: &str, size: f32| (Line::Heading { label: label.into(), size }, 42.0);
            if let Some(child) = child.and_then(|c| part.children.get(c)) {
                lines.push(heading(&child.label, 22.0));
                lines.extend(child.settings.iter().filter(|s| fits_here(s)).map(|s| add(view, *s, &child.id)));
            } else {
                lines.push(heading(&part.label, 26.0));
                lines.extend(part.settings.iter().filter(|s| fits_here(s)).map(|s| add(view, *s, &part.id)));
                for child in &part.children {
                    lines.push(heading(&child.label, 22.0));
                    lines.extend(child.settings.iter().filter(|s| fits_here(s)).map(|s| add(view, *s, &child.id)));
                }
            }
        } else {
            let found = self.find_settings(view, &asked);
            view.found = found.len();
            lines.extend(found.iter().map(|s| add(view, *s, "")));
            among = Some(found.into_iter().collect());
        }
        let mut top = 0.0;
        view.placed.clear();
        for (line, height) in lines {
            view.placed.push(Placed { line, top, height });
            top += height;
        }
        view.height = top;
        // What the table of contents lists: everything, or only where something was found.
        view.contents.clear();
        let counts = |index: usize| among.as_ref().is_none_or(|a| a.contains(&index));
        for (chapter, part) in view.book.iter().enumerate() {
            let count = part.count(&counts);
            if among.is_some() && count == 0 {
                continue;
            }
            let children: Vec<(usize, usize)> = part.children.iter().enumerate().map(|(i, c)| (i, c.count(&counts))).filter(|(_, n)| among.is_none() || *n > 0).collect();
            let open = among.is_some() || view.open.contains(&chapter);
            view.contents.push(Entrance { chapter, child: None, count, open: (!children.is_empty()).then_some(open) });
            if open {
                view.contents.extend(children.into_iter().map(|(child, count)| Entrance { chapter, child: Some(child), count, open: None }));
            }
        }
    }

    /// The settings a search finds, the best first.
    fn find_settings(&self, view: &SettingsView, query: &Query) -> Vec<usize> {
        // Where each is in the book, by which those that fit alike are ordered.
        fn gather(part: &Part, out: &mut Vec<usize>) {
            out.extend(&part.settings);
            part.children.iter().for_each(|c| gather(c, out));
        }
        let mut order = Vec::new();
        view.book.iter().for_each(|p| gather(p, &mut order));
        let mut place = vec![usize::MAX; view.all.len()];
        for (at, index) in order.iter().enumerate().rev() {
            place[*index] = at;
        }
        let known = query.language.as_ref().is_none_or(|l| self.languages.get(l).is_some());
        let declared = |key: &str| self.extensions.installed.iter().filter(|e| query.extensions.iter().any(|id| e.is(id))).any(|e| e.configuration().any(|g| g["properties"].get(key).is_some()));
        let of_features: Vec<usize> = view.book.iter().flat_map(|p| &p.children).filter(|c| query.features.iter().any(|f| c.id.strip_prefix("features/") == Some(f))).flat_map(|c| c.settings.iter().copied()).collect();
        let mut among: Vec<usize> = (0..view.all.len())
            .filter(|i| {
                let setting = &view.all[*i];
                let has = |tag: &str| setting.tags.iter().any(|t| t == tag);
                known
                    && !query.policy
                    && (!view.scope.workspace || setting.for_folders())
                    && (query.language.is_none() || setting.for_languages())
                    && (!query.modified || self.config.said(&view.scope, &setting.key).is_some())
                    && !(query.stable && (has("preview") || has("experimental")))
                    && query.tags.iter().all(|t| has(t))
                    && (query.ids.is_empty() || query.ids.iter().any(|id| fits(id, &setting.key)))
                    && (query.extensions.is_empty() || declared(&setting.key))
                    && (query.features.is_empty() || of_features.contains(i))
            })
            .collect();
        if query.words.is_empty() {
            among.sort_by_key(|i| place[*i]);
            return among;
        }
        let value = |key: &str| self.config.get(key).as_str();
        super::settingsearch::rank(&query.words, &view.all, among.into_iter(), &|i| place[i], &value)
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_setting(&self, p: &mut Painter<Hit>, id: GroupId, view: &mut SettingsView, index: usize, category: &str, text: &[TextLine], row: Rect, ink: Ink) {
        let theme = &self.theme;
        let setting = view.all[index].clone();
        let action = 1000 + index * 4;
        let kind = control_of(&setting);
        let hovered = self.hovered(Rect::new(row.x - 22.0, row.y, row.w + 22.0, row.h));
        let here = view.row == Some(index);
        let keyed = here && self.focus == Focus::Settings;
        if here || hovered {
            p.fill(row, theme.color(if here { "settings.focusedRowBackground" } else { "settings.rowHoverBackground" }));
            self.paint_action(p, Rect::new(row.x - 22.0, row.y + 8.0, 22.0, 22.0), "gear", theme.color("icon.foreground"), "More Actions...", Hit::Page(id, action + 1));
        }
        if keyed && view.level == Level::Row {
            p.border(row, 0.0, p.hairline(), theme.color("settings.focusedRowBorder"));
        }
        let set = self.config.said(&view.scope, &setting.key).is_some();
        if set {
            let less = if matches!(kind, Control::Check | Control::List | Control::Patterns | Control::Pairs) { 23.0 } else { 18.0 };
            p.fill(Rect::new(row.x + 5.0, row.y + 15.0, 2.0, row.h - 15.0 - less), theme.color("settings.modifiedItemIndicator"));
        }
        let left = row.x + 14.0;
        let width = row.w - 28.0;
        let title_row = Rect::new(left, row.y + 12.0, width, 17.0);
        let mut x = left;
        // A title too long for its line goes on in the next.
        let heading = heading_of(category, &setting.key);
        let mut faint = if category.is_empty() { 0 } else { category.len() + 2 };
        let lines = flow(p, &heading, width);
        let wrapped = (lines.len() - 1) as f32 * LINE;
        for line in &lines {
            let words: String = line.words.iter().map(|w| w.text.as_str()).collect();
            let (before, name) = words.split_at(faint.min(words.len()));
            faint -= before.len();
            let y = title_row.y + line.y;
            x = left + p.text(Rect::new(left, y, width, 17.0), before, ink.fade(0.9));
            x += p.text(Rect::new(x, y, width, 17.0), name, ink.color(theme.color("settings.headerForeground")));
        }
        let title_row = Rect { y: title_row.y + wrapped, ..title_row };
        let named = format!("{}{}", setting.key, if set { " - Modified" } else { "" });
        p.region_with(Rect::new(left, title_row.y - wrapped, x - left, 17.0 + wrapped), Hit::Nothing, Pointer::Default, Some(named));
        x = self.paint_places(p, id, &setting, &view.scope, set, Rect::new(x, title_row.y, title_row.right() - x, 17.0), action + 3);
        for (tag, name, what) in TAGS {
            if setting.tags.iter().any(|t| t == tag) {
                let ink = Ink::new(11.0, theme.color("badge.foreground"));
                let place = Rect::new(x + 8.0, title_row.y + 1.0, p.measure(name, ink.font) + 8.0, 16.0);
                p.rounded(place, 3.0, theme.color("badge.background"));
                p.text_center(place, name, ink);
                p.region_with(place, Hit::Nothing, Pointer::Default, Some(what.to_string()));
                x = place.right();
            }
        }
        let value = self.scoped(&setting.key, &view.scope);
        let mut y = row.y + 36.4 + wrapped;
        let mut from = left;
        if kind == Control::Check {
            let mark = Rect::new(left, y.round(), 18.0, 18.0);
            p.rounded(mark, 3.0, theme.color("settings.checkboxBackground"));
            p.border(mark, 3.0, p.hairline(), theme.color("settings.checkboxBorder"));
            if value == Value::Bool(true) {
                p.icon(mark, codicon("check"), 16.0, theme.color("settings.checkboxForeground"));
            }
            if keyed && view.level == Level::Control {
                p.border(mark, 3.0, p.hairline(), theme.color("focusBorder"));
            }
            p.region(Rect::new(left, y, width, height_of(text)), Hit::Page(id, action), Pointer::Hand);
            from += 27.0;
        }
        for line in text {
            let y = y + line.y;
            for word in &line.words {
                let place = Rect::new(from + word.x, y, word.width, 17.0);
                match &word.kind {
                    Kind::Text | Kind::Bullet => drop(p.text(place, &word.text, ink.fade(0.9))),
                    Kind::Code => {
                        let back = Rect::new(place.x, (y + 3.0).round(), word.width, 14.0);
                        p.rounded(back, 4.0, theme.color("textPreformat.background"));
                        p.text(Rect::new(place.x + 3.0, y, word.width, 18.0), &word.text, Ink::new(11.0, theme.color("textPreformat.foreground")));
                    }
                    Kind::Setting(key) => {
                        p.text(place, &word.text, ink.color(theme.color("textLink.foreground")));
                        p.region(place, Hit::SettingLink(key.as_str().into()), Pointer::Hand);
                    }
                    Kind::Link(url) => {
                        p.text(place, &word.text, ink.color(theme.color("textLink.foreground")));
                        p.region_with(place, Hit::Link(url.as_str().into()), Pointer::Hand, Some(url.clone()));
                    }
                }
            }
        }
        y += height_of(text);
        if kind == Control::Check {
            return;
        }
        if matches!(kind, Control::List | Control::Patterns | Control::Pairs) {
            return self.paint_setting_rows(p, id, index, kind, &value, Rect::new(left, (y + 10.0).round(), width, row.bottom() - y));
        }
        let y = (y + 9.0).round();
        if kind == Control::File {
            let link = Ink::new(13.0, theme.color("textLink.foreground"));
            let text = "Edit in settings.json";
            let spot = Rect::new(left, y, p.measure(text, link.font), 18.0);
            p.text(spot, text, link);
            return p.region(spot, Hit::Page(id, action), Pointer::Hand);
        }
        let numeric = kind == Control::Number;
        let (wide, high) = match kind {
            Control::Choice => (320.0, 26.0),
            Control::Number => (200.0, 27.0),
            _ => (420.0, 27.0),
        };
        let place = Rect::new(left, y, f32::min(wide, width), high);
        if let Some((_, field)) = view.editing.as_mut().filter(|(at, _)| *at == index) {
            let said = wrong(&setting, field.text());
            let look = Look { placeholder: "", focused: self.focus == Focus::Settings, size: 13.0, invalid: said.is_some(), right: 0.0, letters: super::field::Letters::Own };
            field.paint(p, place, theme, look, Hit::Page(id, action));
            view.complaint = said.map(|said| (Rect::new(place.x, place.bottom() - 1.0, place.w, 0.0), said));
            return;
        }
        let choice = kind == Control::Choice;
        let name = if choice { "dropdown" } else if numeric { "numberInput" } else { "textInput" };
        p.rounded(place, 4.0, theme.color(if choice { "dropdown.background" } else { "input.background" }));
        p.border(place, 4.0, p.hairline(), theme.color(&format!("settings.{name}Border")));
        let text = Ink::new(13.0, theme.color(&format!("settings.{name}Foreground")));
        p.text_fit(Rect::new(place.x + 7.0, place.y, place.w - if choice { 32.0 } else { 14.0 }, place.h), &if choice { choice_name(&setting, &value) } else { as_text(&value) }, text);
        if keyed && view.level == Level::Control {
            p.border(place, 4.0, p.hairline(), theme.color("focusBorder"));
        }
        if choice {
            p.icon(Rect::new(place.right() - 21.0, place.y, 16.0, place.h), codicon("chevron-down"), 16.0, text.color);
        }
        p.region(place, Hit::Page(id, action), if choice { Pointer::Hand } else { Pointer::Text });
    }

    /// Says where else a setting is given, behind its name. Returns where that ends.
    #[allow(clippy::too_many_arguments)]
    fn paint_places(&self, p: &mut Painter<Hit>, id: GroupId, setting: &Setting, scope: &Scope, set: bool, room: Rect, action: usize) -> f32 {
        let places = self.other_places(&setting.key, scope);
        let ink = Ink::new(13.0, self.color("foreground")).italic().fade(0.9);
        let mut x = room.x + 8.0;
        match places.as_slice() {
            [] => return room.x,
            [place] => {
                x += p.text(Rect { x, ..room }, if set { "(Also modified in " } else { "(Modified in " }, ink);
                let name = self.name_of_place(place);
                let spot = Rect::new(x, room.y, p.measure(&name, ink.font), room.h);
                p.text(spot, &name, ink.color(self.color("textLink.foreground")));
                p.region(spot, Hit::Page(id, action), Pointer::Hand);
                x = spot.right();
                x += p.text(Rect { x, ..room }, ")", ink);
            }
            places => {
                let text = if set { "(Also modified elsewhere)" } else { "(Modified elsewhere)" };
                let wide = p.text(Rect { x, ..room }, text, ink);
                let names: String = places.iter().map(|place| format!("\n- {}", self.name_of_place(place))).collect();
                let said = format!("The setting has {}been modified in the following scopes:{names}", if set { "also " } else { "" });
                p.region_with(Rect::new(x, room.y, wide, room.h), Hit::Nothing, Pointer::Default, Some(said));
                x += wide;
            }
        }
        x
    }

    /// The rows of a list with what can be done to each, and the button for another one.
    fn paint_setting_rows(&self, p: &mut Painter<Hit>, id: GroupId, index: usize, kind: Control, value: &Value, rect: Rect) {
        let theme = &self.theme;
        let ink = Ink::new(13.0, theme.color("foreground"));
        let second = rect.x + 355.0f32.min(rect.w * 0.4);
        let mut y = rect.y;
        let stripe = theme.get("keybindingTable.rowsBackground").unwrap_or(theme.color("list.hoverBackground").alpha(0.3));
        if kind == Control::Pairs {
            p.fill(Rect::new(rect.x + 1.0, y, rect.w - 2.0, 24.0), stripe);
            p.text(Rect::new(rect.x + 5.0, y, 300.0, 24.0), "Item", ink);
            p.text(Rect::new(second, y, 300.0, 24.0), "Value", ink);
            y += 24.0;
        }
        for (at, (name, more)) in rows_of(value).into_iter().enumerate() {
            let row = Rect::new(rect.x + 1.0, y, rect.w - 2.0, 24.0);
            if self.hovered(row) {
                p.fill(row, theme.color("list.hoverBackground"));
                for (offset, icon, tooltip, part) in [(46.0, "edit", "Edit Item", 0), (24.0, "close", "Remove Item", 1)] {
                    self.paint_action(p, Rect::new(row.right() - offset, y + 1.0, 22.0, 22.0), icon, theme.color("icon.foreground"), tooltip, Hit::Page(id, 1_000_000 + index * 2000 + at.min(999) * 2 + part));
                }
            }
            let off = value.get(&name) == Some(&Value::Bool(false));
            p.text_fit(Rect::new(rect.x + 4.0, y, second - rect.x - 10.0, 24.0), &name, if off { ink.fade(0.5) } else { ink });
            if let Some(more) = more {
                p.text_fit(Rect::new(second, y, rect.right() - second - 60.0, 24.0), &more, ink);
            }
            y += 24.0;
        }
        let label = if kind == Control::Patterns { "Add Pattern" } else { "Add Item" };
        let text = Ink::new(12.0, theme.color("button.foreground"));
        let place = Rect::new(rect.x, y + 6.0, (p.measure(label, text.font) + 16.0).round(), 24.0);
        p.rounded(place, 4.0, theme.color(if self.hovered(place) { "button.hoverBackground" } else { "button.background" }));
        p.text_center(place, label, text);
        p.region(place, Hit::Page(id, 1000 + index * 4 + 2), Pointer::Hand);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_settings_are_made_readable() {
        let read = |key: &str| {
            let (place, name) = title(key);
            format!("{place}: {name}")
        };
        assert_eq!(read("editor.fontSize"), "Editor: Font Size");
        assert_eq!(read("terminal.integrated.defaultProfile.linux"), "Terminal › Integrated › Default Profile: Linux");
        assert_eq!(read("http.proxyURLStrict"), "Http: Proxy URL Strict");
        // Under a heading that says it already, the category is left out.
        assert_eq!(shown_as("editor.fontSize", "editor/font"), (String::new(), "Font Size".into()));
        assert_eq!(shown_as("terminal.integrated.fontSize", "features/terminal"), ("Integrated".into(), "Font Size".into()));
        assert_eq!(shown_as("diffEditor.wordWrap", "editor/diffEditor"), (String::new(), "Word Wrap".into()));
    }

    #[test]
    fn every_setting_belongs_to_a_chapter() {
        let app = crate::workbench::tests::app();
        let (all, book) = app.all_settings();
        fn gather(part: &Part, out: &mut Vec<usize>) {
            out.extend(&part.settings);
            part.children.iter().for_each(|c| gather(c, out));
        }
        let mut listed = Vec::new();
        book[1..].iter().for_each(|p| gather(p, &mut listed));
        listed.sort_unstable();
        let missing: Vec<&str> = (0..all.len()).filter(|i| listed.binary_search(i).is_err()).map(|i| all[i].key.as_str()).collect();
        assert_eq!(missing, Vec::<&str>::new());
        assert_eq!(listed.len(), all.len(), "each is in one place only");
        assert_eq!(book[0].settings.len(), COMMON.len());
    }

    #[test]
    fn wrong_values_are_explained() {
        let of = |key: &str| crate::config::settings().iter().find(|s| s.key == key).unwrap();
        assert_eq!(wrong(of("editor.fontSize"), "4").as_deref(), Some("Value must be greater than or equal to 6."));
        assert_eq!(wrong(of("editor.fontSize"), "x").as_deref(), Some("Value must be a number."));
        assert_eq!(wrong(of("editor.fontSize"), "14"), None);
    }

    #[test]
    fn descriptions_lead_to_other_settings() {
        let read = spans("Is `on` when `#files.autoSave#` is, see [this](https://a.b/c). **Note**");
        assert_eq!(read[1], ("on".into(), Kind::Code));
        assert_eq!(read[3], ("Files: Auto Save".into(), Kind::Setting("files.autoSave".into())));
        assert_eq!(read[5], ("this".into(), Kind::Link("https://a.b/c".into())));
        assert_eq!(read[6], (". Note".into(), Kind::Text));
    }

    #[test]
    fn patterns_are_like_those_of_the_original() {
        assert!(fits("editor.*suggest*", "editor.quickSuggestions") && fits("editor.*", "editor.x") && fits("workbench.*.visible", "workbench.statusBar.visible") && fits("a.b", "a.b"));
        assert!(!fits("editor.*", "diffEditor.x") && !fits("workbench.*.visible", "workbench.visibleX") && !fits("a.b", "a.bc"));
    }
}
