//! What a search in all files found, as a list or as a tree of folders: its rows, what can be done
//! with them, and replacing.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::diff::DiffView;
use super::documents::Show;
use super::groups::Content;
use super::names::Case;
use super::popups::Entry;
use super::quick::Action;
use super::search::{Found, Match, compile, in_chars, matches_in};
use super::searchview::Said;
use super::tree::{Opened, Row, RowIcon};
use super::{App, Area, Focus};
use crate::editor::{Document, DocumentId};
use crate::text::buffer::{Edit, EditKind};

/// The place in `closed` for files outside of the workspace.
const ELSEWHERE: &str = "\0other files";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchRow {
    Folder(usize),
    File(usize, usize),
    Match(usize, usize, usize),
}

/// A folder among the results.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Group {
    pub path: PathBuf,
    label: String,
    depth: usize,
    /// The files in it and below, by their numbers.
    files: Vec<usize>,
    count: usize,
}

/// What a row of results stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Folder,
    File,
    Match,
}

/// Paths by their parts: what is in a folder itself comes before what is in folders of it.
pub fn compare_paths(a: &Path, b: &Path) -> Ordering {
    let (mut one, mut other) = (a.components().peekable(), b.components().peekable());
    loop {
        let (Some(x), Some(y)) = (one.next(), other.next()) else { return a.components().count().cmp(&b.components().count()) };
        let by_name = Case::Mixed.names(&x.as_os_str().to_string_lossy(), &y.as_os_str().to_string_lossy());
        match (one.peek().is_none(), other.peek().is_none()) {
            (true, true) => return by_name,
            (true, false) => return Ordering::Less,
            (false, true) => return Ordering::Greater,
            (false, false) if x != y => return by_name,
            _ => {}
        }
    }
}

/// Makes the rows of results.
pub struct Layout<'a> {
    pub found: &'a [Found],
    pub roots: &'a [PathBuf],
    pub tree: bool,
    pub order: &'a str,
    /// The setting for whether results begin closed.
    pub collapse: &'a str,
    /// Those opened or closed by hand.
    pub turned: &'a HashMap<PathBuf, bool>,
    pub groups: Vec<Group>,
    pub rows: Vec<SearchRow>,
}

impl Layout<'_> {
    fn count(&self, files: &[usize]) -> usize {
        files.iter().map(|f| self.found[*f].matches.len()).sum()
    }

    fn is_closed(&self, path: &Path, count: usize) -> bool {
        self.turned.get(path).copied().unwrap_or(match self.collapse {
            "alwaysCollapse" => true,
            // A single file always shows what is in it, unless that is much.
            "auto" if self.found.len() == 1 => count >= 50 && path == self.found[0].path,
            "auto" => count > 10,
            _ => false,
        })
    }

    fn by_order(&self, a: (&Path, usize, Option<&Found>), b: (&Path, usize, Option<&Found>)) -> Ordering {
        let name = |path: &Path| path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match self.order {
            "countDescending" => b.1.cmp(&a.1),
            "countAscending" => a.1.cmp(&b.1),
            "type" => Case::Mixed.extensions(&name(a.0), &name(b.0)),
            "fileNames" => Case::Mixed.names(&name(a.0), &name(b.0)),
            "modified" if a.2.is_some() && b.2.is_some() => b.2.and_then(|f| f.modified).cmp(&a.2.and_then(|f| f.modified)),
            _ => compare_paths(a.0, b.0),
        }
    }

    fn sort_files(&self, files: &mut [usize]) {
        files.sort_by(|a, b| {
            let of = |at: usize| (self.found[at].path.as_path(), self.found[at].matches.len(), Some(&self.found[at]));
            self.by_order(of(*a), of(*b))
        });
    }

    pub fn build(&mut self) {
        let mut own: Vec<(PathBuf, Vec<usize>)> = self.roots.iter().map(|r| (r.clone(), Vec::new())).collect();
        let mut elsewhere = Vec::new();
        for (at, found) in self.found.iter().enumerate() {
            let root = own.iter_mut().filter(|(r, _)| found.path.starts_with(r)).max_by_key(|(r, _)| r.as_os_str().len());
            root.map_or(&mut elsewhere, |(_, files)| files).push(at);
        }
        own.push((PathBuf::from(ELSEWHERE), elsewhere));
        own.retain(|(_, files)| !files.is_empty());
        let several = own.len() > 1;
        for (root, files) in own {
            let other = root == Path::new(ELSEWHERE);
            if several {
                let label = if other { "Other files".to_string() } else { super::editors::file_name(&root) };
                if !self.push_group(root.clone(), label, 0, &files) {
                    continue;
                }
            }
            self.walk(&root, files, usize::from(several), self.tree && !other);
        }
    }

    /// Adds the row of a folder; whether what is in it shows.
    fn push_group(&mut self, path: PathBuf, label: String, depth: usize, files: &[usize]) -> bool {
        let count = self.count(files);
        let open = !self.is_closed(&path, count);
        self.groups.push(Group { path, label, depth, files: files.to_vec(), count });
        self.rows.push(SearchRow::Folder(self.groups.len() - 1));
        open
    }

    fn walk(&mut self, folder: &Path, files: Vec<usize>, depth: usize, tree: bool) {
        let mut own = files;
        if tree {
            let mut inside: Vec<(PathBuf, Vec<usize>)> = Vec::new();
            own.retain(|at| match child(folder, &self.found[*at].path) {
                None => true,
                Some(child) => {
                    match inside.iter_mut().find(|(path, _)| *path == child) {
                        Some((_, files)) => files.push(*at),
                        None => inside.push((child, vec![*at])),
                    }
                    false
                }
            });
            inside.sort_by(|a, b| self.by_order((&a.0, self.count(&a.1), None), (&b.0, self.count(&b.1), None)));
            for (mut path, files) in inside {
                let mut label = super::editors::file_name(&path);
                // Folders that hold nothing but a folder share its row.
                while let Some(next) = child(&path, &self.found[files[0]].path).filter(|next| files.iter().all(|f| self.found[*f].path.starts_with(next) && self.found[*f].path != *next)) {
                    label = format!("{label}/{}", super::editors::file_name(&next));
                    path = next;
                }
                if self.push_group(path.clone(), label, depth, &files) {
                    self.walk(&path, files, depth + 1, true);
                }
            }
        }
        self.sort_files(&mut own);
        for at in own {
            self.rows.push(SearchRow::File(at, depth));
            let count = self.found[at].matches.len();
            if !self.is_closed(&self.found[at].path, count) {
                self.rows.extend((0..count).map(|m| SearchRow::Match(at, m, depth + 1)));
            }
        }
    }
}

/// The folder right below another one that a file is in.
fn child(folder: &Path, file: &Path) -> Option<PathBuf> {
    let mut rest = file.strip_prefix(folder).ok()?.components();
    let first = rest.next()?;
    rest.next().is_some().then(|| folder.join(first))
}

fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

impl Group {
    pub fn depth(&self) -> usize {
        self.depth
    }
}

impl App {
    /// Lays out the rows anew.
    pub fn search_rows(&mut self) {
        let search = &self.search;
        let mut layout = Layout {
            found: &search.found,
            roots: &self.folders,
            tree: search.tree,
            order: self.config.str("search.sortOrder"),
            collapse: self.config.str("search.collapseResults"),
            turned: &search.turned,
            groups: Vec::new(),
            rows: Vec::new(),
        };
        layout.build();
        (self.search.groups, self.search.rows) = (layout.groups, layout.rows);
    }

    /// Whether what is below a folder or file shows.
    fn result_open(&self, index: usize) -> Option<bool> {
        let below = match self.search.rows.get(index)? {
            SearchRow::Match(..) => return None,
            row => match (row, self.search.rows.get(index + 1)) {
                (SearchRow::Folder(at), Some(next)) => self.search.depth(*next) > self.search.groups[*at].depth,
                (_, Some(SearchRow::Match(..))) => true,
                _ => false,
            },
        };
        Some(below)
    }

    pub fn search_depth(&self, index: usize) -> (usize, bool) {
        let depth = self.search.rows.get(index).map_or(0, |row| self.search.depth(*row));
        (depth, self.result_open(index) == Some(true))
    }

    /// Whether a replacement was typed that results show and are changed to.
    pub fn replaces(&self) -> bool {
        self.search.replacing && !self.search.found.is_empty()
    }

    pub fn search_row(&self, index: usize) -> Option<Row> {
        let search = &self.search;
        let mut actions = vec![("close", "Dismiss", "remove")];
        Some(match *search.rows.get(index)? {
            SearchRow::Folder(at) => {
                let group = search.groups.get(at)?;
                if self.replaces() {
                    actions.insert(0, ("replace", "Replace All", "replace"));
                }
                let root = self.folders.contains(&group.path);
                let tooltip = if group.path == Path::new(ELSEWHERE) { String::new() } else { group.path.display().to_string() };
                Row { open: self.result_open(index), icon: RowIcon::Folder(group.path.clone(), root), count: Some(group.count), instead: true, actions, tooltip, ..Row::new(group.depth, group.label.clone()) }
            }
            SearchRow::File(at, depth) => {
                let found = search.found.get(at)?;
                let elsewhere = !self.folders.iter().any(|f| found.path.starts_with(f));
                let folder = found.path.parent().map(|p| self.relative(p)).filter(|f| f != "." && (!search.tree || elsewhere)).unwrap_or_default();
                let decoration = self.file_decoration(&found.path, false);
                let (colors, badges) = (self.config.bool("search.decorations.colors"), self.config.bool("search.decorations.badges"));
                if self.replaces() {
                    actions.insert(0, ("replace", "Replace All", "replace"));
                }
                Row {
                    open: self.result_open(index),
                    icon: RowIcon::File(found.path.clone()),
                    color: decoration.as_ref().map(|(_, c)| *c).filter(|_| colors),
                    letter: decoration.filter(|(l, _)| badges && !l.is_empty()),
                    description: folder,
                    count: Some(found.matches.len()),
                    instead: true,
                    actions,
                    tooltip: found.path.display().to_string(),
                    ..Row::new(depth, super::editors::file_name(&found.path))
                }
            }
            SearchRow::Match(at, number, depth) => {
                let one = search.found.get(at)?.matches.get(number)?;
                let with = (self.replaces() && !search.replacement.is_empty()).then(|| self.replacement_for(one));
                if self.replaces() {
                    actions.insert(0, ("replace", "Replace", "replace"));
                }
                let numbers = self.config.bool("search.showLineNumbers");
                let before = if numbers { format!("{}:", one.line + 1) } else { String::new() } + &if one.more > 0 { format!("+{}", one.more) } else { String::new() };
                let start = one.before.as_deref().unwrap_or(&one.text[..one.within.start]);
                let middle = with.as_deref().unwrap_or(&one.text[one.within.clone()]);
                let tooltip: String = format!("{start}{middle}{}", &one.text[one.within.end..]).trim().chars().take(999).collect();
                Row { found: Some((one.within.clone(), with)), before, actions, tooltip, ..Row::new(depth, one.text.clone()) }
            }
        })
    }

    /// What a match is replaced with.
    fn replacement_for(&self, one: &Match) -> String {
        match compile(&self.search_query()) {
            Ok(pattern) => self.replaced(&pattern, one.found()),
            Err(_) => self.search.replacement.text().to_string(),
        }
    }

    fn replaced(&self, pattern: &regex::Regex, found: &str) -> String {
        let search = &self.search;
        let with = search.replacement.text();
        let with = if search.options.regex { pattern.replace(found, super::find::template(with).as_str()).into_owned() } else { with.to_string() };
        if search.preserve_case { super::find::keep_case(found, &with) } else { with }
    }

    /// What tells a row from others.
    pub fn search_key(&self, index: usize) -> Option<(&Path, usize, usize, usize)> {
        let search = &self.search;
        Some(match *search.rows.get(index)? {
            SearchRow::Folder(at) => (&search.groups.get(at)?.path, 0, 0, 0),
            SearchRow::File(at, _) => (&search.found.get(at)?.path, 1, 0, 0),
            SearchRow::Match(at, number, _) => {
                let found = search.found.get(at)?;
                let one = found.matches.get(number)?;
                (&found.path, 2, one.line, one.column)
            }
        })
    }

    /// Closes all files with results, or opens them.
    pub fn close_results(&mut self, close: bool) {
        let groups = self.search.groups.iter().map(|g| g.path.clone());
        let all: Vec<PathBuf> = self.search.found.iter().map(|f| f.path.clone()).chain(groups).collect();
        // Files are closed first, and folders as soon as no file is open any more.
        let folders_only = close && self.search.tree && !self.search.rows.iter().any(|r| matches!(r, SearchRow::Match(..)));
        let files = self.search.found.len();
        self.search.turned.extend(all.into_iter().enumerate().filter(|(at, _)| !close || *at < files || folders_only || !self.search.tree).map(|(_, p)| (p, close)));
        self.search_rows();
        if !close {
            // Folders that were closed have only now shown what is in them.
            let groups: Vec<PathBuf> = self.search.groups.iter().map(|g| g.path.clone()).collect();
            self.search.turned.extend(groups.into_iter().map(|p| (p, false)));
            self.search_rows();
        }
    }

    pub fn toggle_search_row(&mut self, index: usize) {
        let Some(open) = self.result_open(index) else { return };
        let Some(path) = self.search_file(index) else { return };
        self.search.turned.insert(path, open);
        self.search_rows();
    }

    pub fn open_search_row(&mut self, index: usize, how: Opened) {
        let Some(SearchRow::Match(file, number, _)) = self.search.rows.get(index).copied() else { return };
        self.show_match(file, number, how.show());
    }

    /// Goes to a match, or shows what replacing would make of its file.
    pub fn show_match(&mut self, file: usize, number: usize, show: Show) {
        let found = &self.search.found[file];
        let one = &found.matches[number];
        let (path, line) = (found.path.clone(), one.line);
        if self.config.bool("search.useReplacePreview") && self.replaces() && !self.search.replacement.is_empty() {
            return self.open_replace_preview(&path, Some(line), &show);
        }
        let end = one.found().rsplit('\n').next().map_or(0, |last| last.chars().count());
        let until = if one.more > 0 { (one.line + one.more, end) } else { (one.line, one.column + one.length) };
        let show = Show { at: Some((one.line, one.column)), until: Some(until), ..show };
        self.open_from_list(&path, show);
    }

    /// A comparison of a file with what it would be after replacing.
    fn open_replace_preview(&mut self, path: &Path, line: Option<usize>, show: &Show) {
        let Some((old, new)) = self.preview_of(path) else { return };
        let name = super::editors::file_name(path);
        let title = format!("{name} ↔ {name} (Replace Preview)");
        let known = self.group().tabs.iter().position(|t| matches!(&t.content, Content::Diff(d) if d.title == title));
        match known.filter(|_| !show.beside) {
            Some(index) => {
                // The same comparison follows what is typed.
                if let Some(Content::Diff(diff)) = self.group().tabs.get(index).map(|t| &t.content) {
                    for (id, text) in [(diff.original, &old), (diff.view.document, &new)] {
                        if let Some(document) = self.documents.get_mut(&id).filter(|d| d.buffer.plain() != *text) {
                            document.reload(text);
                        }
                    }
                }
                self.group_mut().activate(index);
                if !show.keep_focus {
                    self.focus_editor();
                }
            }
            None => {
                let left = self.virtual_document(&name, path, &old);
                let right = self.virtual_document(&title, path, &new);
                self.open_content(Content::Diff(Box::new(DiffView::new(title, left, right))), show);
            }
        }
        let Some(line) = line else { return };
        let Some(Content::Diff(diff)) = self.group_mut().tab_mut().map(|t| &mut t.content) else { return };
        diff.stay();
        let id = diff.view.document;
        let Some(at) = self.documents.get(&id).map(|d| d.buffer.line_start(line.min(d.buffer.line_count().saturating_sub(1)))) else { return };
        if let Some(Content::Diff(diff)) = self.group_mut().tab_mut().map(|t| &mut t.content) {
            diff.view.select(crate::text::Selections::single(crate::text::Selection::caret(at)));
            diff.view.reveal = Some(crate::editor::view::Reveal::Center);
        }
    }

    /// The text of a file, and what replacing makes of it.
    fn preview_of(&self, path: &Path) -> Option<(String, String)> {
        let found = self.search.found.iter().find(|f| f.path == path)?;
        let old = match self.document_at(path).and_then(|id| self.documents.get(&id)) {
            Some(document) => document.buffer.plain(),
            None => String::from_utf8_lossy(&self.files.read(path).ok()?).into_owned(),
        };
        let pattern = compile(&self.search_query()).ok()?;
        let new = apply(&old, &self.changes(&old, &pattern, &found.matches));
        Some((old, new))
    }

    /// The changes replacing some matches makes to a text, in bytes. Places are taken anew: the
    /// text may be another one since the search.
    fn changes(&self, text: &str, pattern: &regex::Regex, chosen: &[Match]) -> Vec<(Range<usize>, String)> {
        let now = matches_in(text, pattern, usize::MAX);
        let places: std::collections::HashSet<(usize, usize)> = chosen.iter().map(|c| (c.line, c.column)).collect();
        now.iter().filter(|m| places.contains(&(m.line, m.column))).map(|m| (m.range.clone(), self.replaced(pattern, &text[m.range.clone()]))).collect()
    }

    pub fn search_action(&mut self, index: usize, action: &str) {
        let chosen = self.list(Area::Search).map_or(vec![index], |l| l.meant(index));
        let kinds = |row: &SearchRow| match row {
            SearchRow::Folder(_) => Kind::Folder,
            SearchRow::File(..) => Kind::File,
            SearchRow::Match(..) => Kind::Match,
        };
        // All files and matches meant, each once.
        let mut whole: Vec<usize> = Vec::new();
        let mut single: HashMap<usize, Vec<usize>> = HashMap::new();
        for row in chosen.iter().filter_map(|at| self.search.rows.get(*at)) {
            match row {
                SearchRow::Folder(at) => whole.extend(&self.search.groups[*at].files),
                SearchRow::File(at, _) => whole.push(*at),
                SearchRow::Match(at, number, _) => single.entry(*at).or_default().push(*number),
            }
        }
        // The keyboard goes to the next of the same kind that stays.
        let focus = self.list(Area::Search).and_then(|l| l.focus).filter(|f| chosen.contains(f)).unwrap_or(index);
        let gone = |row: &SearchRow| match row {
            SearchRow::Folder(at) => self.search.groups[*at].files.iter().all(|f| whole.contains(f)),
            SearchRow::File(at, _) => whole.contains(at),
            SearchRow::Match(at, number, _) => whole.contains(at) || single.get(at).is_some_and(|s| s.contains(number)),
        };
        let rows = &self.search.rows;
        let kind = rows.get(focus).map(kinds);
        let stays = |at: &usize| rows.get(*at).is_some_and(|r| Some(kinds(r)) == kind && !gone(r));
        let next = (focus..rows.len()).find(stays).or_else(|| (0..focus).rev().find(stays));
        let next = next.and_then(|at| self.search_key(at)).map(|(p, a, b, c)| (p.to_path_buf(), a, b, c));
        if action == "replace" {
            let files: Vec<(PathBuf, Vec<Match>)> = self.search.found.iter().enumerate().filter_map(|(at, found)| {
                let all = whole.contains(&at);
                let own = single.get(&at);
                let matches: Vec<Match> = found.matches.iter().enumerate().filter(|(n, _)| all || own.is_some_and(|o| o.contains(n))).map(|(_, m)| m.clone()).collect();
                (!matches.is_empty()).then(|| (found.path.clone(), matches))
            }).collect();
            self.replace_in(files, None);
        }
        for (at, numbers) in &single {
            let found = &mut self.search.found[*at];
            let mut number = 0;
            let mut left = Vec::new();
            for one in std::mem::take(&mut found.matches) {
                if numbers.contains(&number) {
                    self.search.dismissed.insert((found.path.clone(), one.line, one.column));
                } else {
                    left.push(one);
                }
                number += 1;
            }
            found.matches = left;
        }
        let mut at = 0;
        self.search.found.retain(|found| {
            at += 1;
            !whole.contains(&(at - 1)) && !found.matches.is_empty()
        });
        self.search_rows();
        let to = next.and_then(|(path, a, b, c)| (0..self.search.rows.len()).find(|at| self.search_key(*at) == Some((&path, a, b, c))));
        let list = self.list_mut(Area::Search);
        list.chosen.clear();
        list.focus = None;
        if let Some(to) = to {
            self.focus_row(Area::Search, to, false);
            self.list_mut(Area::Search).choose(to);
            if action == "replace" || self.focus == Focus::List(Area::Search) {
                self.open_search_row(to, Opened::Preview);
            }
        }
        if self.search.found.is_empty() {
            self.search.said = Said::Nothing;
        }
    }

    /// The file or folder a row is about.
    pub fn search_file(&self, index: usize) -> Option<PathBuf> {
        match self.search.rows.get(index)? {
            SearchRow::Folder(at) => self.search.groups.get(*at).map(|g| g.path.clone()),
            SearchRow::File(at, _) | SearchRow::Match(at, ..) => self.search.found.get(*at).map(|f| f.path.clone()),
        }
    }

    /// A row as it is copied: the lines that were found, or files with all of theirs.
    pub fn result_text(&self, index: usize) -> Option<String> {
        Some(match self.search.rows.get(index)? {
            SearchRow::Folder(at) => self.report_of(self.search.groups.get(*at)?.files.iter().copied()),
            SearchRow::File(at, _) => file_text(self.search.found.get(*at)?),
            SearchRow::Match(at, number, _) => match_text(self.search.found.get(*at)?.matches.get(*number)?, 0),
        })
    }

    fn report_of(&self, files: impl Iterator<Item = usize>) -> String {
        files.filter_map(|at| self.search.found.get(at)).map(file_text).collect::<Vec<_>>().join("\n\n")
    }

    /// All results as text, to be copied.
    pub fn all_results(&self) -> String {
        self.report_of(0..self.search.found.len())
    }

    /// What the row with the keyboard is.
    pub fn search_focus(&self) -> Option<Kind> {
        if self.focus != Focus::List(Area::Search) {
            return None;
        }
        Some(match self.search.rows.get(self.list(Area::Search)?.focus?)? {
            SearchRow::Folder(_) => Kind::Folder,
            SearchRow::File(..) => Kind::File,
            SearchRow::Match(..) => Kind::Match,
        })
    }

    pub fn search_menu(&mut self, index: usize) -> Vec<Entry> {
        let kind = match self.search.rows.get(index) {
            Some(SearchRow::Folder(_)) => Kind::Folder,
            Some(SearchRow::File(..)) => Kind::File,
            Some(SearchRow::Match(..)) => Kind::Match,
            None => return Vec::new(),
        };
        let mut out = Vec::new();
        if self.replaces() {
            out.push(Entry::action(if kind == Kind::Match { "Replace" } else { "Replace All" }, move |app: &mut App| app.search_action(index, "replace")).keys(&self.keymap.label("search.action.replace").unwrap_or_default()));
        }
        out.push(Entry::command(self, "Dismiss", "search.action.remove"));
        match kind {
            Kind::Folder => out.extend([Entry::command(self, "Restrict Search to Folder", "search.action.restrictSearchToFolder"), Entry::command(self, "Expand Recursively", "search.action.expandRecursively"), Entry::command(self, "Exclude Folder from Search", "search.action.excludeFromSearch")]),
            Kind::File => out.extend([Entry::command(self, "Exclude File Type from Search", "search.action.excludeFileTypeFromSearch"), Entry::command(self, "Include File Type from Search", "search.action.includeFileTypeInSearch")]),
            Kind::Match => {}
        }
        out.extend([Entry::Separator, Entry::command(self, "Copy", "search.action.copyMatch")]);
        if kind != Kind::Match {
            out.push(Entry::command(self, "Copy Path", "search.action.copyPath"));
        }
        out.push(Entry::command(self, "Copy All", "search.action.copyAll"));
        if kind == Kind::File {
            out.extend([Entry::Separator, Entry::command(self, "Reveal in Explorer View", "search.action.revealInSideBar")]);
        }
        out
    }

    // Replacing.

    /// Replaces matches in files. Those that are open are changed there and saved, the others on
    /// another thread. `done` is what the view says afterwards.
    fn replace_in(&mut self, files: Vec<(PathBuf, Vec<Match>)>, done: Option<String>) {
        let Ok(pattern) = compile(&self.search_query()) else { return };
        let (open, closed): (Vec<_>, Vec<_>) = files.into_iter().partition(|(path, _)| self.document_at(path).is_some());
        for (path, chosen) in open {
            let Some(id) = self.document_at(&path) else { continue };
            self.replace_in_document(id, &pattern, &chosen);
        }
        let (options, preserve_case, with) = (self.search.options, self.search.preserve_case, self.search.replacement.text().to_string());
        let files = self.files.clone();
        let fallback = crate::text::encoding::Encoding::from_setting(self.config.str("files.encoding"));
        let work = move || {
            let mut failed = Vec::new();
            for (path, chosen) in closed {
                let done = files.read(&path).and_then(|bytes| {
                    let (text, encoding) = crate::text::encoding::decode(&bytes, fallback);
                    let places: std::collections::HashSet<(usize, usize)> = chosen.iter().map(|c| (c.line, c.column)).collect();
                    let template = super::find::template(&with);
                    let changes: Vec<(Range<usize>, String)> = matches_in(&text, &pattern, usize::MAX)
                        .into_iter()
                        .filter(|m| places.contains(&(m.line, m.column)))
                        .map(|m| {
                            let found = &text[m.range.clone()];
                            let new = if options.regex { pattern.replace(found, template.as_str()).into_owned() } else { with.clone() };
                            (m.range.clone(), if preserve_case { super::find::keep_case(found, &new) } else { new })
                        })
                        .collect();
                    if changes.is_empty() { Ok(()) } else { files.write(&path, &encoding.encode(&apply(&text, &changes))) }
                });
                if let Err(error) = done {
                    failed.push(format!("Unable to write file '{}' ({error})", path.display()));
                }
            }
            failed
        };
        self.spawn(work, move |app, failed: Vec<String>| {
            failed.iter().for_each(|text| app.error(text));
            if let Some(done) = done {
                app.search.said = Said::Done(done);
            }
            app.refresh_git();
        });
    }

    fn replace_in_document(&mut self, id: DocumentId, pattern: &regex::Regex, chosen: &[Match]) {
        let Some(document) = self.documents.get(&id) else { return };
        let text = document.buffer.plain();
        let changes = self.changes(&text, pattern, chosen);
        let places = in_chars(&text, changes.iter().map(|(range, _)| range.clone()));
        let edits: Vec<Edit> = places.into_iter().zip(changes).map(|(place, (_, with))| Edit::new(place, with)).collect();
        if edits.is_empty() {
            return;
        }
        if let Some(document) = self.documents.get_mut(&id) {
            let before = crate::text::Selections::default();
            document.edit(edits, EditKind::Other, &before, |_| crate::text::Selections::default());
        }
        self.document_changed(id, None);
        self.save(id, false);
    }

    pub fn replace_everywhere(&mut self) {
        let (count, files) = (self.search.count(), self.search.found.len());
        if count == 0 {
            return;
        }
        let what = format!("{} across {}", plural(count, "occurrence"), plural(files, "file"));
        let with = self.search.replacement.text();
        let ending = |with: &str| if with.is_empty() { String::new() } else { format!(" with '{with}'") };
        // Long ones are cut in the question.
        let lines: Vec<&str> = with.split('\n').collect();
        let short = if lines.len() > 10 { lines[..10].join("\n") + "\n..." } else { with.to_string() };
        let message = format!("Replace {what}{}?", ending(&short));
        let done = format!("Replaced {what}{}.", ending(with));
        let go: Action = Rc::new(move |app: &mut App| {
            let files = std::mem::take(&mut app.search.found).into_iter().map(|f| (f.path, f.matches)).collect();
            app.replace_in(files, Some(done.clone()));
            app.search_rows();
        });
        self.ask("info", &message, "", vec![("Replace", go), ("Cancel", Rc::new(|_: &mut App| {}))]);
    }

    // Results of files that are open.

    /// The text of a document is another one: what was found in it is looked up again.
    pub fn result_changed(&mut self, id: DocumentId) {
        let known = self.documents.get(&id).and_then(Document::path).is_some_and(|p| self.search.found.iter().any(|f| f.path == p));
        if known && !self.search.edited.contains(&id) {
            self.search.edited.push(id);
            self.search.edited_at = Some(std::time::Instant::now());
            self.wake_in(super::searchview::SETTLES);
        }
    }

    pub fn follow_edits(&mut self) {
        let Ok(pattern) = compile(&self.search_query()) else { return };
        let edited = std::mem::take(&mut self.search.edited);
        self.search.edited_at = None;
        let dismissed = std::mem::take(&mut self.search.dismissed);
        self.keep_rows(Area::Search, |app| {
            for id in edited {
                let Some(document) = app.documents.get(&id) else { continue };
                let Some(path) = document.path().map(Path::to_path_buf) else { continue };
                let mut now = matches_in(&document.buffer.plain(), &pattern, 20_000);
                now.retain(|m| !dismissed.contains(&(path.clone(), m.line, m.column)));
                if let Some(found) = app.search.found.iter_mut().find(|f| f.path == path) {
                    found.matches = now;
                }
            }
            app.search.found.retain(|f| !f.matches.is_empty());
            app.search_rows();
        });
        self.search.dismissed = dismissed;
    }

    /// Matches of the search in an open document, to be marked in it.
    pub fn searched_in(&mut self, document: &Document) -> Rc<[Range<usize>]> {
        let shows = self.shows(super::Viewlet::Search) && !self.search.found.is_empty();
        let known = document.path().is_some_and(|p| self.search.found.iter().any(|f| f.path == p));
        if !shows || !known {
            return Rc::from([]);
        }
        let (id, version) = (document.id.0, document.buffer.version);
        if let Some((at, found)) = self.search.shown.get(&id)
            && *at == version
        {
            return found.clone();
        }
        let found = match compile(&self.search_query()) {
            Ok(pattern) => {
                let text = document.buffer.plain();
                in_chars(&text, pattern.find_iter(&text).map(|m| m.range()).take(5000)).into()
            }
            Err(_) => Rc::from([]),
        };
        self.search.shown.insert(id, (version, found));
        self.search.shown[&id].1.clone()
    }
}

/// Puts changes, which come one after another, into a text.
fn apply(text: &str, changes: &[(Range<usize>, String)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (range, with) in changes {
        out.push_str(&text[at..range.start]);
        out.push_str(with);
        at = range.end;
    }
    out + &text[at..]
}

/// A match with its place, over all of its lines.
fn match_text(one: &Match, indent: usize) -> String {
    let start = one.before.as_deref().unwrap_or(&one.text[..one.within.start]);
    let after = &one.text[one.within.end..];
    let whole = format!("{start}{}{}", one.found(), if one.more > 0 { "" } else { after });
    let first = format!("{},{}", one.line + 1, one.column + 1);
    let prefix = |at: usize| if at == 0 { first.clone() } else { (one.line + at + 1).to_string() };
    let widest = (0..=one.more).map(|at| prefix(at).len()).max().unwrap_or(0);
    whole.lines().enumerate().map(|(at, line)| format!("{}{}: {}{line}", " ".repeat(indent), prefix(at), " ".repeat(widest - prefix(at).len()))).collect::<Vec<_>>().join("\n")
}

fn file_text(found: &Found) -> String {
    std::iter::once(found.path.display().to_string()).chain(found.matches.iter().map(|m| match_text(m, 2))).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(path: &str, count: usize) -> Found {
        Found { path: path.into(), matches: vec![Match::default(); count], modified: None }
    }

    fn rows(found: &[Found], roots: &[&str], tree: bool, order: &str, collapse: &str) -> Vec<String> {
        let roots: Vec<PathBuf> = roots.iter().map(PathBuf::from).collect();
        let mut layout = Layout { found, roots: &roots, tree, order, collapse, turned: &HashMap::new(), groups: Vec::new(), rows: Vec::new() };
        layout.build();
        let name = |row: &SearchRow| match row {
            SearchRow::Folder(at) => format!("{}{} {}", " ".repeat(layout.groups[*at].depth), layout.groups[*at].label, layout.groups[*at].count),
            SearchRow::File(at, depth) => format!("{}{}", " ".repeat(*depth), super::super::editors::file_name(&found[*at].path)),
            SearchRow::Match(_, _, depth) => " ".repeat(*depth) + "*",
        };
        layout.rows.iter().map(name).collect()
    }

    #[test]
    fn results_are_a_list_or_a_tree_of_folders() {
        let all = [found("/w/src/util/deep/b.rs", 1), found("/w/z.rs", 1), found("/w/src/util/deep/a.rs", 2)];
        // What is in a folder itself comes before what is in its folders.
        assert_eq!(rows(&all, &["/w"], false, "default", "alwaysExpand"), ["z.rs", " *", "a.rs", " *", " *", "b.rs", " *"]);
        assert_eq!(rows(&all, &["/w"], true, "default", "alwaysCollapse"), ["src/util/deep 3", "z.rs"]);
        assert_eq!(rows(&all, &["/w"], true, "default", "alwaysExpand"), ["src/util/deep 3", " a.rs", "  *", "  *", " b.rs", "  *", "z.rs", " *"]);
        assert_eq!(rows(&all, &["/w"], false, "countDescending", "alwaysCollapse"), ["a.rs", "b.rs", "z.rs"]);
    }

    #[test]
    fn several_folders_each_have_a_row() {
        let all = [found("/w/a.rs", 11), found("/v/b.rs", 1), found("/elsewhere/c.rs", 1)];
        assert_eq!(rows(&all, &["/w", "/v"], false, "default", "auto"), ["w 11", "v 1", " b.rs", "  *", "Other files 1", " c.rs", "  *"]);
        // Only one with results needs none.
        assert_eq!(rows(&all[1..2], &["/w", "/v"], false, "default", "auto"), ["b.rs", " *"]);
    }

    #[test]
    fn matches_are_copied_with_their_places() {
        let pattern = regex::Regex::new(r"b\nc").unwrap();
        let matches = matches_in("x\na b\nc d\n", &pattern, 10);
        assert_eq!(match_text(&matches[0], 2), "  2,3: a b\n  3:   c");
        assert_eq!(apply("one two one", &[(0..3, "1".into()), (8..11, "".into())]), "1 two ");
    }
}
