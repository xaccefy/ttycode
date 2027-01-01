//! What is in the active file by name, and the history of it: the outline and the timeline.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::popups::Entry;
use super::tree::{Opened, Row, RowIcon};
use super::{App, Area, now_ms};
use crate::editor::DocumentId;
use crate::git::{self, Commit};
use crate::gfx::{Color, Ink, Painter, Rect};
use crate::theme::Theme;

/// A named part of a file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Symbol {
    pub name: String,
    pub detail: String,
    /// What it is, by the name of its icon: `class`, `method`...
    pub kind: &'static str,
    /// In characters: all of it, and its name.
    pub range: std::ops::Range<usize>,
    pub name_range: std::ops::Range<usize>,
    pub children: Vec<Symbol>,
    pub deprecated: bool,
}

/// The kinds of symbols, as numbered by the language server protocol.
pub const KINDS: [&str; 27] = [
    "", "file", "module", "namespace", "package", "class", "method", "property", "field", "constructor", "enum", "interface", "function", "variable", "constant", "string", "number", "boolean", "array", "object", "key", "null", "enum-member", "struct", "event", "operator", "type-parameter",
];

/// The icon of a kind of symbol, and the theme's color for it.
pub fn kind_icon(kind: &str, theme: &Theme) -> (&'static str, Color) {
    let (icon, color) = match kind {
        "class" => ("symbol-class", "classForeground"),
        "method" => ("symbol-method", "methodForeground"),
        "function" => ("symbol-method", "functionForeground"),
        "constructor" => ("symbol-method", "constructorForeground"),
        "property" => ("symbol-property", "propertyForeground"),
        "field" => ("symbol-field", "fieldForeground"),
        "enum" => ("symbol-enum", "enumeratorForeground"),
        "enum-member" => ("symbol-enum-member", "enumeratorMemberForeground"),
        "interface" => ("symbol-interface", "interfaceForeground"),
        "variable" => ("symbol-variable", "variableForeground"),
        "constant" => ("symbol-constant", "constantForeground"),
        "string" => ("symbol-string", "stringForeground"),
        "number" => ("symbol-numeric", "numberForeground"),
        "boolean" => ("symbol-boolean", "booleanForeground"),
        "array" => ("symbol-array", "arrayForeground"),
        "object" => ("symbol-namespace", "objectForeground"),
        "key" => ("symbol-key", "keyForeground"),
        "null" => ("symbol-variable", "nullForeground"),
        "struct" => ("symbol-structure", "structForeground"),
        "event" => ("symbol-event", "eventForeground"),
        "operator" => ("symbol-operator", "operatorForeground"),
        "type-parameter" => ("symbol-parameter", "typeParameterForeground"),
        "file" => ("symbol-file", "fileForeground"),
        "module" => ("symbol-namespace", "moduleForeground"),
        "namespace" => ("symbol-namespace", "namespaceForeground"),
        "package" => ("symbol-namespace", "packageForeground"),
        "keyword" => ("symbol-keyword", "keywordForeground"),
        "snippet" => ("symbol-snippet", "snippetForeground"),
        "color" => ("symbol-color", "colorForeground"),
        "reference" => ("symbol-reference", "referenceForeground"),
        "folder" => ("symbol-folder", "folderForeground"),
        "unit" => ("symbol-unit", "unitForeground"),
        "value" => ("symbol-value", "enumeratorForeground"),
        "text" => ("symbol-text", "textForeground"),
        _ => ("symbol-misc", "variableForeground"),
    };
    (icon, theme.color(&format!("symbolIcon.{color}")))
}

/// A symbol as a row, without what is in it.
#[derive(Debug, Clone)]
pub struct SymbolRow {
    pub symbol: Symbol,
    pub depth: usize,
    pub open: Option<bool>,
    /// Its place in the tree, for remembering whether it is open.
    key: String,
    /// The names around it.
    pub around: String,
}

#[derive(Default)]
pub struct Outline {
    /// The document it was made for, at what version.
    pub made_for: Option<(DocumentId, u64)>,
    pub symbols: Vec<Symbol>,
    pub rows: Vec<SymbolRow>,
    closed: HashSet<String>,
    pub waiting: bool,
}

#[derive(Default)]
pub struct Timeline {
    path: Option<PathBuf>,
    pub entries: Vec<Commit>,
    reading: bool,
    /// A file that was asked for by itself, while this one is active.
    asked: Option<(PathBuf, Option<PathBuf>)>,
}

fn flatten(symbols: &[Symbol], depth: usize, around: &str, key: &str, closed: &HashSet<String>, all: bool, out: &mut Vec<SymbolRow>) {
    for symbol in symbols {
        let key = format!("{key}/{}", symbol.name);
        let open = !closed.contains(&key);
        let row = Symbol { children: Vec::new(), ..symbol.clone() };
        out.push(SymbolRow { symbol: row, depth, open: (!symbol.children.is_empty()).then_some(open), key: key.clone(), around: around.to_string() });
        if open || all {
            flatten(&symbol.children, depth + 1, &symbol.name, &key, closed, all, out);
        }
    }
}

impl Outline {
    /// What tells a row from others.
    pub fn key(&self, index: usize) -> Option<&str> {
        self.rows.get(index).map(|r| r.key.as_str())
    }
}

impl App {
    /// Closes all symbols with others in them.
    pub fn close_outline(&mut self) {
        let mut all = Vec::new();
        flatten(&self.outline.symbols, 0, "", "", &HashSet::new(), true, &mut all);
        self.outline.closed = all.into_iter().filter(|r| r.open.is_some()).map(|r| r.key).collect();
        self.outline_rows();
    }

    pub fn set_symbols(&mut self, id: DocumentId, version: u64, mut symbols: Vec<Symbol>) {
        fn sort(symbols: &mut [Symbol]) {
            symbols.sort_by_key(|s| s.range.start);
            symbols.iter_mut().for_each(|s| sort(&mut s.children));
        }
        sort(&mut symbols);
        self.outline.waiting = false;
        self.outline.made_for = Some((id, version));
        self.outline.symbols = symbols;
        self.outline_rows();
    }

    pub fn outline_rows(&mut self) {
        let mut rows = Vec::new();
        flatten(&self.outline.symbols, 0, "", "", &self.outline.closed, false, &mut rows);
        if self.finding_in(super::Area::Outline).is_some_and(|f| f.filters()) {
            // What was found, and all that it is in.
            let mut keep = vec![false; rows.len()];
            let mut depth = 0;
            for at in (0..rows.len()).rev() {
                keep[at] = !self.filtered_out(super::Area::Outline, &rows[at].symbol.name) || at + 1 < rows.len() && rows[at].depth < depth;
                depth = if keep[at] { rows[at].depth } else { depth.min(rows[at].depth) };
            }
            let mut kept = keep.into_iter();
            rows.retain(|_| kept.next() == Some(true));
        }
        self.outline.rows = rows;
    }

    /// Every symbol of the active file, whatever is open in the outline.
    pub fn all_symbols(&self) -> Vec<SymbolRow> {
        let mut rows = Vec::new();
        flatten(&self.outline.symbols, 0, "", "", &HashSet::new(), true, &mut rows);
        rows
    }

    /// The symbols around a place, the outermost first.
    pub fn symbols_at(&self, at: usize) -> Vec<Symbol> {
        let mut out = Vec::new();
        let mut level = &self.outline.symbols;
        while let Some(symbol) = level.iter().find(|s| s.range.start <= at && at <= s.range.end) {
            out.push(Symbol { children: Vec::new(), ..symbol.clone() });
            level = &symbol.children;
        }
        out
    }

    pub fn outline_row(&self, index: usize) -> Option<Row> {
        let row = self.outline.rows.get(index)?;
        let (icon, color) = kind_icon(row.symbol.kind, &self.theme);
        Some(Row {
            open: row.open,
            icon: if self.config.bool("outline.icons") { RowIcon::Codicon(icon, Some(color)) } else { RowIcon::None },
            description: row.symbol.detail.clone(),
            strike: row.symbol.deprecated,
            ..Row::new(row.depth, &row.symbol.name)
        })
    }

    pub fn toggle_outline_row(&mut self, index: usize) {
        if let Some(row) = self.outline.rows.get(index) {
            let key = row.key.clone();
            if !self.outline.closed.remove(&key) {
                self.outline.closed.insert(key);
            }
            self.outline_rows();
        }
    }

    pub fn open_outline_row(&mut self, index: usize, how: Opened) {
        let Some(range) = self.outline.rows.get(index).map(|r| r.symbol.name_range.clone()) else { return };
        if let Some((view, document)) = self.active_mut() {
            view.select(crate::text::Selections::single(crate::text::Selection::caret(range.start.min(document.buffer.len()))));
            view.reveal_folded(&document.buffer);
            view.reveal = Some(crate::editor::view::Reveal::CenterIfOutside);
        }
        if !how.show().keep_focus {
            self.focus_editor();
        }
    }

    pub fn paint_outline(&mut self, p: &mut Painter<super::Hit>, rect: Rect) {
        let ink = Ink::new(13.0, self.color("descriptionForeground"));
        let place = Rect::new(rect.x + 20.0, rect.y + 4.0, rect.w - 30.0, 20.0);
        let Some((view, document)) = self.active() else {
            p.text_fit(place, "The active editor cannot provide outline information.", ink);
            return;
        };
        let (at, id) = (view.head(), document.id);
        self.want_symbols();
        if self.outline.rows.is_empty() || self.outline.made_for.is_none_or(|(of, _)| of != id) {
            let text = if self.outline.waiting { "Loading document symbols..." } else { "No symbols found in document" };
            p.text_fit(place, text, ink);
            return;
        }
        // The row of what the cursor is in follows along.
        if self.focus != super::Focus::List(Area::Outline) {
            let current = self.outline.rows.iter().enumerate().filter(|(_, r)| r.symbol.range.start <= at && at <= r.symbol.range.end).map(|(i, _)| i).next_back();
            let list = self.list_mut(Area::Outline);
            if list.focus != current {
                list.focus = current;
                list.reveal = current.is_some();
            }
        }
        self.paint_rows(p, Area::Outline, rect);
    }

    // The timeline.

    pub fn refresh_timeline(&mut self) {
        self.timeline.path = None;
    }

    /// Shows the history of a file until another one becomes active.
    pub fn timeline_of(&mut self, path: &Path) {
        self.timeline.asked = Some((path.to_path_buf(), self.active_path()));
    }

    pub fn paint_timeline(&mut self, p: &mut Painter<super::Hit>, rect: Rect) {
        let mut path = self.active_path();
        match &self.timeline.asked {
            Some((asked, during)) if *during == path => path = Some(asked.clone()),
            _ => self.timeline.asked = None,
        }
        let ink = Ink::new(13.0, self.color("descriptionForeground"));
        let place = Rect::new(rect.x + 20.0, rect.y + 4.0, rect.w - 30.0, 20.0);
        let Some(path) = path else {
            p.text_fit(place, "The active editor cannot provide timeline information.", ink);
            return;
        };
        if self.timeline.path.as_ref() != Some(&path) && !self.timeline.reading {
            self.timeline.path = Some(path.clone());
            self.timeline.entries.clear();
            if let Some(git) = self.scm.of(&path).and_then(|r| self.git(r)) {
                self.timeline.reading = true;
                let wanted = path.clone();
                self.spawn(
                    move || git.log(&[], 100, 0, Some(&path)),
                    move |app, commits: Vec<Commit>| {
                        app.timeline.reading = false;
                        if app.timeline.path.as_ref() == Some(&wanted) {
                            app.timeline.entries = commits;
                        }
                    },
                );
            }
        }
        if self.timeline.entries.is_empty() {
            p.text_fit(place, if self.timeline.reading { "Loading timeline..." } else { "No timeline information was provided." }, ink);
            return;
        }
        self.paint_rows(p, Area::Timeline, rect);
    }

    pub fn timeline_row(&self, index: usize) -> Option<Row> {
        let commit = self.timeline.entries.get(index)?;
        let when = git::ago(commit.time, (now_ms() / 1000) as i64);
        Some(Row {
            icon: RowIcon::Codicon("git-commit", None),
            description: commit.author.clone(),
            letter: Some((when.replace(" ago", ""), self.color("descriptionForeground"))),
            tooltip: format!("{} <{}>\n{when}\n\n{}\n\n{}", commit.author, commit.email, commit.message, commit.short()),
            ..Row::new(0, commit.subject())
        })
    }

    pub fn open_timeline_row(&mut self, index: usize, how: Opened) {
        let (Some(commit), Some(path)) = (self.timeline.entries.get(index).cloned(), self.timeline.path.clone()) else { return };
        let Some(at) = self.scm.of(&path) else { return };
        let change = git::Change { path, from: None, group: git::Group::Index, status: git::Status::Modified };
        let show = how.show();
        self.open_commit_change(at, &commit.id, commit.parents.first().map(String::as_str), &change, &show);
    }

    pub fn timeline_menu(&mut self, index: usize) -> Vec<Entry> {
        let Some(commit) = self.timeline.entries.get(index).cloned() else { return Vec::new() };
        let Some(at) = self.timeline.path.as_ref().and_then(|p| self.scm.of(p)) else { return Vec::new() };
        let (id, message, whole) = (commit.id.clone(), commit.message.clone(), commit);
        vec![
            Entry::action("Open Changes", move |app: &mut App| app.open_timeline_row(index, Opened::Fully)),
            Entry::action("Open Commit", move |app: &mut App| app.show_commit(at, &whole)),
            Entry::Separator,
            Entry::action("Copy Commit Hash", move |app: &mut App| app.clipboard.write_text(&id)),
            Entry::action("Copy Commit Message", move |app: &mut App| app.clipboard.write_text(&message)),
        ]
    }
}
