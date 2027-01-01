//! The view to search all files in: its fields, what it says about the results, and its commands.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::documents::Show;
use super::field::{Field, Look};
use super::find::Options;
use super::past::Past;
use super::popups::wrap_at;
use super::results::{Group, Kind, SearchRow, compare_paths};
use super::search::{Found, Query};
use super::tree::Opened;
use super::{App, Area, FieldId, Focus, Hit};
use crate::editor::DocumentId;
use crate::gfx::{Ink, Painter, Pointer, Rect, icons::codicon};

/// Results follow what is typed in a file once that pauses.
pub const SETTLES: Duration = Duration::from_millis(250);

/// What was searched for counts as said once it stands for so long.
const REMEMBERED: Duration = Duration::from_millis(2000);

/// A field grows with its lines no further than this.
const TALLEST: f32 = 134.0;

/// What the view says where there are no results, or besides them.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Said {
    #[default]
    Nothing,
    /// What was typed is no expression, or its patterns fit nothing.
    Wrong(String),
    /// Nothing was found of what these fields asked for.
    Empty { include: String, exclude: String, only_open: bool },
    /// It was stopped before anything was found.
    Stopped,
    /// What was replaced.
    Done(String),
}

#[derive(Default)]
pub struct Search {
    pub field: Field,
    pub replacement: Field,
    pub include: Field,
    pub exclude: Field,
    pub options: Options,
    pub preserve_case: bool,
    pub replacing: bool,
    /// Whether the fields for files to include and exclude show.
    pub details: bool,
    pub ignore_off: bool,
    /// Nothing but files open in tabs, or changed in git, is searched.
    pub only_open: bool,
    pub only_changed: bool,
    /// The search the results are of.
    pub query: Query,
    pub found: Vec<Found>,
    pub rows: Vec<SearchRow>,
    pub groups: Vec<Group>,
    /// Folders and files opened or closed by hand: whether they are closed.
    pub turned: HashMap<PathBuf, bool>,
    pub said: Said,
    /// A tree of folders instead of a list of files; `None` as the settings have it.
    pub tree: bool,
    pub tree_chosen: bool,
    pub running: Option<Instant>,
    /// When to search, after the last key.
    pub due: Option<Instant>,
    /// When what is in the fields goes to what was typed before.
    pub remember: Option<Instant>,
    stop: Arc<AtomicBool>,
    round: u64,
    limited: bool,
    /// Matches in open documents, by document and version.
    pub shown: HashMap<u32, (u64, Rc<[Range<usize>]>)>,
    /// What was typed in the fields before.
    pub pasts: [Past; 4],
    /// Matches taken out of the results by hand.
    pub dismissed: HashSet<(PathBuf, usize, usize)>,
    /// Documents changed since, and when the last one did.
    pub edited: Vec<DocumentId>,
    pub edited_at: Option<Instant>,
    /// The keyboard was in the results last, not in a field.
    pub in_results: bool,
}

const FIELDS: [FieldId; 4] = [FieldId::Search, FieldId::SearchReplace, FieldId::SearchInclude, FieldId::SearchExclude];

impl Search {
    pub fn count(&self) -> usize {
        self.found.iter().map(|f| f.matches.len()).sum()
    }

    pub fn depth(&self, row: SearchRow) -> usize {
        match row {
            SearchRow::Folder(at) => self.groups.get(at).map_or(0, |g| g.depth()),
            SearchRow::File(_, depth) | SearchRow::Match(_, _, depth) => depth,
        }
    }

    pub fn field_of(&mut self, id: FieldId) -> Option<&mut Field> {
        Some(match id {
            FieldId::Search => &mut self.field,
            FieldId::SearchReplace => &mut self.replacement,
            FieldId::SearchInclude => &mut self.include,
            FieldId::SearchExclude => &mut self.exclude,
            _ => return None,
        })
    }

    /// The fields that show, from the first to the last.
    fn fields(&self) -> Vec<FieldId> {
        let shows = |id: &FieldId| match id {
            FieldId::Search => true,
            FieldId::SearchReplace => self.replacing,
            _ => self.details,
        };
        FIELDS.into_iter().filter(shows).collect()
    }

    /// Notes what is in the fields as said before.
    fn remember(&mut self) {
        self.remember = None;
        for (at, id) in FIELDS.into_iter().enumerate() {
            let text = self.field_of(id).map(|f| f.text().to_string()).unwrap_or_default();
            self.pasts[at].add(&text);
        }
    }

    /// What a window with the same folder takes over.
    pub fn kept(&self) -> Value {
        let texts: Vec<&str> = [&self.field, &self.replacement, &self.include, &self.exclude].map(Field::text).to_vec();
        json!({
            "texts": texts,
            "options": [self.options.case, self.options.word, self.options.regex, self.preserve_case, self.replacing, self.details, self.ignore_off, self.only_open],
            "tree": self.tree_chosen.then_some(self.tree),
            "pasts": self.pasts.iter().map(|p| p.items().to_vec()).collect::<Vec<_>>(),
        })
    }

    pub fn bring_back(&mut self, kept: &Value) {
        for (at, id) in FIELDS.into_iter().enumerate() {
            let text = kept["texts"][at].as_str().unwrap_or_default().to_string();
            if let Some(field) = self.field_of(id) {
                field.set_lines(&text);
            }
            self.pasts[at] = Past::new(kept["pasts"][at].as_array().into_iter().flatten().filter_map(|t| t.as_str().map(str::to_string)));
        }
        let on = |at: usize| kept["options"][at] == true;
        self.options = Options { case: on(0), word: on(1), regex: on(2) };
        (self.preserve_case, self.replacing, self.details, self.ignore_off, self.only_open) = (on(3), on(4), on(5), on(6), on(7));
        if let Some(tree) = kept["tree"].as_bool() {
            (self.tree, self.tree_chosen) = (tree, true);
        }
    }
}

/// A part of what the view says; some can be clicked.
struct Piece {
    text: String,
    link: Option<(&'static str, &'static str)>,
}

fn says(text: impl Into<String>) -> Piece {
    Piece { text: text.into(), link: None }
}

fn link(text: &str, command: &'static str, tooltip: &'static str) -> Piece {
    Piece { text: text.into(), link: Some((command, tooltip)) }
}

/// How long to wait after a key: an expression that fits nearly anything is likely not finished.
fn patience(text: &str, options: Options, usual: u64) -> Duration {
    const KEYS: &str = "\n~!@#$%^&*()_+\n`1234567890-=\nqwertyuiop[]\\\nQWERTYUIOP{}|\nasdfghjkl;'\nASDFGHJKL:\"\nzxcvbnm,./\nZXCVBNM<>? ";
    let times = if options.regex { super::find::pattern(text, Options { case: true, ..options }).map_or(1, |p| p.find_iter(KEYS).count()) } else { 0 };
    Duration::from_millis(usual * if times < 50 { 1 } else if times < 100 { 5 } else { 10 })
}

impl App {
    pub fn search_query(&self) -> Query {
        let search = &self.search;
        let mut options = search.options;
        if self.config.bool("search.smartCase") {
            options.case |= super::search::smart_case(search.field.text(), options.regex);
        }
        let changed = || self.scm.repositories.iter().flat_map(|r| r.state.files.keys().cloned()).collect();
        Query {
            text: search.field.text().to_string(),
            options,
            include: search.include.text().trim().to_string(),
            exclude: search.exclude.text().trim().to_string(),
            ignore: !search.ignore_off,
            only: if search.only_open { Some(self.files_in_tabs()) } else { search.only_changed.then(changed) },
            also: Vec::new(),
        }
    }

    /// The text changed: search soon.
    pub fn search_changed(&mut self) {
        if self.config.bool("search.searchOnType") {
            let usual = self.config.number("search.searchOnTypeDebouncePeriod").max(0.0) as u64;
            self.search.due = Some(Instant::now() + patience(self.search.field.text(), self.search.options, usual));
        }
        if matches!(self.search.said, Said::Wrong(..)) {
            self.search.said = Said::Nothing;
        }
    }

    /// Does what was put off until now, and says when it is to look again.
    pub fn search_tick(&mut self) {
        let now = Instant::now();
        if self.search.due.is_some_and(|at| at <= now) {
            self.start_search();
        }
        if self.search.remember.is_some_and(|at| at <= now) {
            self.search.remember();
        }
        if self.search.edited_at.is_some_and(|at| at + SETTLES <= now) {
            self.follow_edits();
        }
    }

    pub fn search_wake(&self) -> Option<Instant> {
        let search = &self.search;
        [search.due, search.remember, search.edited_at.map(|at| at + SETTLES)].into_iter().flatten().min()
    }

    pub fn start_search(&mut self) {
        self.search.due = None;
        self.search.stop.store(true, Ordering::Relaxed);
        self.search.shown.clear();
        self.search.dismissed.clear();
        self.search.edited.clear();
        if !self.search.tree_chosen {
            self.search.tree = self.config.str("search.defaultViewMode") == "tree";
        }
        let query = self.search_query();
        self.search.round += 1;
        let round = self.search.round;
        if query.text.is_empty() {
            return self.clear_results();
        }
        let job = match self.search_job(query.clone()) {
            Ok(job) => job,
            Err(error) => {
                self.clear_results();
                self.search.said = Said::Wrong(error);
                return;
            }
        };
        self.search.query = query;
        self.search.remember = Some(Instant::now() + REMEMBERED);
        let stop = Arc::new(AtomicBool::new(false));
        self.search.stop = stop.clone();
        self.search.running = Some(Instant::now());
        self.search.limited = false;
        let jobs = self.jobs.clone();
        // What was found before stays until the first new results are there.
        let first = Arc::new(AtomicBool::new(true));
        std::thread::spawn(move || {
            let waiting = std::sync::Mutex::new((Vec::new(), Instant::now()));
            let send = |found: Vec<Found>, end: Option<Result<bool, String>>| {
                let fresh = first.swap(false, Ordering::Relaxed);
                let _ = jobs.send(super::Message::Finish(Box::new(move |app| app.search_found(round, found, fresh, end))));
            };
            let end = job.run(&stop, &|found| {
                let Ok(mut waiting) = waiting.lock() else { return };
                waiting.0.push(found);
                if waiting.1.elapsed() > Duration::from_millis(80) {
                    waiting.1 = Instant::now();
                    send(std::mem::take(&mut waiting.0), None);
                }
            });
            if !stop.load(Ordering::Relaxed) {
                send(waiting.into_inner().map(|w| w.0).unwrap_or_default(), Some(end));
            }
        });
    }

    fn clear_results(&mut self) {
        self.search.found.clear();
        self.search.running = None;
        self.search.said = Said::Nothing;
        self.search_rows();
        let list = self.list_mut(Area::Search);
        list.chosen.clear();
        (list.focus, list.anchor, list.scroll) = (None, None, 0.0);
    }

    fn search_found(&mut self, round: u64, found: Vec<Found>, first: bool, end: Option<Result<bool, String>>) {
        if round != self.search.round {
            return;
        }
        if first {
            let running = self.search.running;
            self.clear_results();
            self.search.running = running;
        }
        if first || !found.is_empty() {
            self.search.found.extend(found);
            self.search.found.sort_by(|a, b| compare_paths(&a.path, &b.path));
            self.keep_rows(Area::Search, |app| app.search_rows());
        }
        let Some(end) = end else { return };
        self.search.running = None;
        match end {
            Err(error) => self.search.said = Said::Wrong(error),
            Ok(limited) => {
                self.search.limited = limited;
                if self.search.found.is_empty() {
                    let query = &self.search.query;
                    self.search.said = Said::Empty { include: query.include.clone(), exclude: query.exclude.clone(), only_open: self.search.only_open };
                }
            }
        }
    }

    /// Stops a search that runs. False when none does.
    pub fn stop_search(&mut self) -> bool {
        if self.search.running.take().is_none() {
            return false;
        }
        self.search.stop.store(true, Ordering::Relaxed);
        self.search.round += 1;
        if self.search.found.is_empty() {
            self.search.said = Said::Stopped;
        }
        true
    }

    /// Takes the text for a search from what has the keyboard: a selection, or the find box.
    fn seed_search(&mut self, word: bool) -> bool {
        if self.config.str("editor.find.seedSearchStringFromSelection") == "never" {
            return false;
        }
        let nearest = word && self.config.bool("search.seedWithNearestWord");
        if self.focus == Focus::Find && !self.find.field.is_empty() && (nearest || !self.find.field.selected().is_empty()) {
            let text = self.find.field.text().to_string();
            self.search.options = self.find.options;
            self.set_search(&text);
            return true;
        }
        let Some(mut text) = self.active().map(|(view, document)| document.buffer.slice(view.selections.primary().range())) else { return false };
        if text.is_empty() && nearest {
            text = self.active().map(|(view, document)| crate::text::words::word_at(&document.buffer, view.head(), crate::text::words::SEPARATORS).map(|w| document.buffer.slice(w)).unwrap_or_default()).unwrap_or_default();
        }
        if text.is_empty() {
            return false;
        }
        if self.search.options.regex {
            text = regex::escape(&text);
        }
        self.set_search(&text);
        true
    }

    fn set_search(&mut self, text: &str) {
        if self.search.field.text() != text {
            self.search.field.set_lines(text);
            self.search_changed();
        }
    }

    /// Opens the view with what is selected to be searched for.
    pub fn open_search(&mut self, replace: bool) {
        let inside = self.search_has_keyboard();
        let seeded = !inside && self.seed_search(true);
        self.show_viewlet(super::Viewlet::Search, true);
        self.search.replacing |= replace;
        self.search.field.select_all();
        self.search.replacement.select_all();
        let to_replace = replace && (seeded || !self.search.field.is_empty()) && !inside;
        self.focus = Focus::Field(if to_replace { FieldId::SearchReplace } else { FieldId::Search });
    }

    fn search_has_keyboard(&self) -> bool {
        matches!(self.focus, Focus::List(Area::Search)) || matches!(self.focus, Focus::Field(id) if FIELDS.contains(&id))
    }

    /// Opens the view where the keyboard was in it last.
    pub fn focus_search(&mut self) {
        if self.search.in_results && !self.search.rows.is_empty() {
            self.show_viewlet(super::Viewlet::Search, true);
            self.focus = Focus::List(Area::Search);
            return;
        }
        if self.config.bool("search.seedOnFocus") && !self.search_has_keyboard() {
            self.seed_search(true);
        }
        self.show_viewlet(super::Viewlet::Search, true);
        self.search.field.select_all();
    }

    pub fn find_in_folder(&mut self, folder: &str) {
        self.find_in_folders(&[folder.to_string()]);
    }

    /// Opens the view to search in some folders alone.
    pub fn find_in_folders(&mut self, folders: &[String]) {
        self.show_viewlet(super::Viewlet::Search, true);
        let places: Vec<String> = folders.iter().filter(|f| !f.is_empty() && *f != ".").map(|f| format!("./{f}")).collect();
        let all = places.len() < folders.len();
        self.search.details |= !all;
        self.search.include.set(&if all { String::new() } else { places.join(", ") });
        self.focus = Focus::Field(FieldId::Search);
        self.search.field.select_all();
        self.search_changed();
    }

    /// Adds a pattern to one of the fields for files, and searches again.
    fn add_pattern(&mut self, exclude: bool, pattern: &str) {
        self.search.details = true;
        let field = if exclude { &mut self.search.exclude } else { &mut self.search.include };
        let text = if field.is_empty() { pattern.to_string() } else { format!("{}, {pattern}", field.text()) };
        field.set(&text);
        self.start_search();
    }

    /// Keys that mean something else in these fields than in others. False when it is none.
    pub fn search_field_key(&mut self, event: &crate::term::input::KeyEvent) -> bool {
        use crate::term::input::Key;
        let Focus::Field(id) = self.focus else { return false };
        if !FIELDS.contains(&id) {
            return false;
        }
        let lines = matches!(id, FieldId::Search | FieldId::SearchReplace);
        match event.key {
            Key::Enter if lines && (event.mods.ctrl || event.mods.meta) => {
                if let Some(field) = self.search.field_of(id) {
                    field.multiline = true;
                    field.insert("\n");
                }
                self.field_changed();
            }
            Key::Enter => {
                self.search.remember();
                self.start_search();
            }
            Key::Escape => return self.stop_search(),
            Key::Tab => {
                let fields = self.search.fields();
                let at = fields.iter().position(|f| *f == id).unwrap_or(0);
                let to = if event.mods.shift { at.checked_sub(1) } else { Some(at + 1) };
                match to.map(|to| fields.get(to).copied()) {
                    Some(Some(to)) => self.enter_field(to),
                    Some(None) => self.focus_results(),
                    None => {}
                }
            }
            Key::PageUp | Key::PageDown if lines => {
                let up = event.key == Key::PageUp;
                if let Some(field) = self.search.field_of(id) {
                    let to = if up { 0 } else { field.text().len() };
                    field.select(to..to);
                }
            }
            _ => return false,
        }
        true
    }

    fn enter_field(&mut self, id: FieldId) {
        self.focus = Focus::Field(id);
        if let Some(field) = self.search.field_of(id) {
            field.select_all();
        }
    }

    /// The keyboard goes to the results; the first shows if none was chosen.
    fn focus_results(&mut self) {
        if self.search.rows.is_empty() {
            return;
        }
        self.focus = Focus::List(Area::Search);
        if self.list(Area::Search).is_none_or(|l| l.chosen.is_empty()) {
            let at = self.list(Area::Search).and_then(|l| l.focus).unwrap_or(0);
            self.focus_row(Area::Search, at, false);
            self.list_mut(Area::Search).choose(at);
            self.open_search_row(at, Opened::Preview);
        }
    }

    /// Goes to the next match after what is chosen, over the end to the first, and opens what it
    /// is in.
    fn next_found(&mut self, back: bool) {
        let count = self.search.found.iter().map(|f| f.matches.len()).sum::<usize>();
        if count == 0 {
            return;
        }
        // All matches in the order they are listed in, whatever is closed.
        let turned = std::mem::take(&mut self.search.turned);
        let now = self.list(Area::Search).and_then(|l| l.chosen.first().copied()).and_then(|at| self.search.rows.get(at)).copied();
        let all_open = self.search.found.iter().map(|f| f.path.clone()).chain(self.search.groups.iter().map(|g| g.path.clone())).chain(self.folders.iter().cloned()).map(|p| (p, false)).collect();
        self.search.turned = all_open;
        self.search_rows();
        self.search.turned.extend(self.search.groups.iter().map(|g| (g.path.clone(), false)).collect::<Vec<_>>());
        self.search_rows();
        let rows = self.search.rows.clone();
        let same = |row: &SearchRow| match (row, now) {
            (SearchRow::Match(a, b, _), Some(SearchRow::Match(c, d, _))) => (*a, *b) == (c, d),
            (SearchRow::File(a, _), Some(SearchRow::File(b, _))) => *a == b,
            _ => false,
        };
        let at = now.and_then(|_| rows.iter().position(same));
        let places: Vec<usize> = (0..rows.len()).filter(|i| matches!(rows[*i], SearchRow::Match(..))).collect();
        let to = match (back, at) {
            (false, Some(at)) => places.iter().find(|p| **p > at).or(places.first()),
            (true, Some(at)) => places.iter().rev().find(|p| **p < at).or(places.last()),
            (false, None) => places.first(),
            (true, None) => places.last(),
        };
        let target = to.map(|to| rows[*to]);
        self.search.turned = turned;
        let Some(SearchRow::Match(file, number, _)) = target else { return self.search_rows() };
        // Only what it is in opens for it.
        let path = self.search.found[file].path.clone();
        let around: Vec<PathBuf> = path.ancestors().map(PathBuf::from).collect();
        self.search.turned.extend(around.into_iter().map(|p| (p, false)));
        self.search_rows();
        let row = self.search.rows.iter().position(|r| matches!(r, SearchRow::Match(f, n, _) if (*f, *n) == (file, number)));
        if let Some(row) = row {
            self.list_mut(Area::Search).choose(row);
            self.focus_row(Area::Search, row, false);
            self.show_match(file, number, Show { preview: true, ..Show::default() });
        }
    }

    pub fn search_command(&mut self, id: &str) -> bool {
        // A tab with results has the same commands for itself.
        let own = matches!(self.focus, Focus::Editor | Focus::Field(FieldId::Results(_)));
        if (own || id.contains("Editor")) && self.search_page_command(id) {
            return true;
        }
        let focused = self.list(Area::Search).and_then(|l| l.focus);
        match id {
            "workbench.view.search" | "workbench.view.search.focus" => self.focus_search(),
            "workbench.action.findInFiles" => self.open_search(false),
            "workbench.action.replaceInFiles" => self.open_search(true),
            "toggleSearchCaseSensitive" => self.search.options.case ^= true,
            "toggleSearchWholeWord" => self.search.options.word ^= true,
            "toggleSearchRegex" => self.search.options.regex ^= true,
            "toggleSearchPreserveCase" => self.search.preserve_case ^= true,
            "ttycode.search.toggleReplace" => self.search.replacing ^= true,
            "closeReplaceInFilesWidget" => {
                self.search.replacing = false;
                self.focus = Focus::Field(FieldId::Search);
            }
            "workbench.action.search.toggleQueryDetails" => {
                self.search.details ^= true;
                self.enter_field(if self.search.details { FieldId::SearchInclude } else { FieldId::Search });
            }
            "ttycode.search.toggleIgnore" => {
                self.search.ignore_off ^= true;
                self.focus = Focus::Field(FieldId::SearchExclude);
            }
            "ttycode.search.onlyOpen" => {
                self.search.only_open ^= true;
                self.search.only_changed = false;
                self.focus = Focus::Field(FieldId::SearchInclude);
            }
            "ttycode.search.onlyChanged" => {
                self.search.only_changed ^= true;
                self.search.only_open = false;
                self.focus = Focus::Field(FieldId::SearchInclude);
            }
            "ttycode.search.useExcludes" => (self.search.ignore_off, self.search.details) = (false, true),
            "ttycode.search.notOnlyOpen" => (self.search.only_open, self.search.details) = (false, true),
            "ttycode.search.everywhere" => {
                self.search.include.set("");
                self.search.exclude.set("");
                (self.search.only_open, self.search.only_changed) = (false, false);
                self.focus = Focus::Field(FieldId::Search);
            }
            "ttycode.search.settings" => self.open_settings("@id:files.exclude,search.exclude,search.useParentIgnoreFiles,search.useGlobalIgnoreFiles,search.useIgnoreFiles"),
            "search.action.refreshSearchResults" | "search.action.search" => self.start_search(),
            "search.action.clearSearchResults" => {
                // Once the text is gone the patterns go as well.
                if self.search.field.is_empty() && self.search.replacement.is_empty() {
                    self.search.include.set("");
                    self.search.exclude.set("");
                }
                self.search.field.set("");
                self.search.replacement.set("");
                self.start_search();
            }
            "search.action.collapseSearchResults" | "search.action.expandSearchResults" => {
                self.keep_rows(Area::Search, |app| app.close_results(id.contains("collapse")));
            }
            "search.action.viewAsTree" | "search.action.viewAsList" => {
                let tree = id.ends_with("Tree");
                self.keep_rows(Area::Search, |app| {
                    (app.search.tree, app.search.tree_chosen) = (tree, true);
                    app.search_rows();
                });
            }
            "search.action.replaceAll" => self.replace_everywhere(),
            "search.action.focusNextSearchResult" => self.next_found(false),
            "search.action.focusPreviousSearchResult" => self.next_found(true),
            "search.focus.nextInputBox" | "search.focus.previousInputBox" => {
                let fields = self.search.fields();
                let at = fields.iter().position(|f| self.focus == Focus::Field(*f));
                match (id.contains("next"), at) {
                    (true, Some(at)) if at + 1 < fields.len() => self.enter_field(fields[at + 1]),
                    (true, _) => self.focus_results(),
                    (false, Some(at)) if at > 0 => self.enter_field(fields[at - 1]),
                    (false, None) => self.enter_field(*fields.last().unwrap_or(&FieldId::Search)),
                    _ => {}
                }
            }
            "search.action.focusSearchList" => {
                self.show_viewlet(super::Viewlet::Search, true);
                self.focus_results();
            }
            "search.action.focusSearchFromResults" => self.enter_field(*self.search.fields().last().unwrap_or(&FieldId::Search)),
            "search.action.clearHistory" => self.search.pasts = Default::default(),
            "workbench.action.toggleSearchOnType" => {
                let on = !self.config.bool("search.searchOnType");
                self.write_setting("search.searchOnType", json!(on));
            }
            "search.action.cancel" => {
                self.stop_search();
            }
            "search.action.openResult" | "search.action.openResultToSide" => {
                if let Some(at) = focused {
                    self.open_search_row(at, if id.ends_with("Side") { Opened::BesideFully } else { Opened::Fully });
                }
            }
            "search.action.copyMatch" | "search.action.copyPath" | "search.action.copyAll" => {
                let text = match id {
                    "search.action.copyAll" => Some(self.all_results()),
                    "search.action.copyPath" => focused.and_then(|at| self.search_file(at)).map(|p| p.display().to_string()),
                    _ => focused.and_then(|at| self.result_text(at)),
                };
                if let Some(text) = text.filter(|t| !t.is_empty()) {
                    self.clipboard.write_text(&text);
                }
            }
            "search.action.replace" | "search.action.replaceAllInFile" | "search.action.replaceAllInFolder" => {
                if let Some(at) = focused {
                    self.search_action(at, "replace");
                }
            }
            "search.action.restrictSearchToFolder" | "search.action.expandRecursively" => {
                let Some(at) = focused.filter(|_| self.search_focus() == Some(Kind::Folder) || matches!(focused.and_then(|at| self.search.rows.get(at)), Some(SearchRow::Folder(_)))) else { return true };
                if id.ends_with("Folder") {
                    let folders: Vec<String> = self.list(Area::Search).map(|l| l.meant(at)).unwrap_or_default().into_iter().filter_map(|at| self.search_file(at)).map(|f| self.relative(&f)).collect();
                    self.find_in_folders(&folders);
                    self.start_search();
                } else {
                    self.toggle_row(Area::Search, at, Some(true), true);
                }
            }
            "search.action.revealInSideBar" => {
                if let Some(path) = focused.and_then(|at| self.search_file(at)) {
                    self.show_viewlet(super::Viewlet::Explorer, true);
                    self.reveal_in_explorer(&path);
                }
            }
            "search.action.excludeFromSearch" => {
                if let Some(path) = focused.and_then(|at| self.search_file(at)) {
                    let place = format!("./{}", self.relative(&path));
                    self.add_pattern(true, &place);
                }
            }
            "search.action.excludeFileTypeFromSearch" | "search.action.includeFileTypeInSearch" => {
                let kind = focused.and_then(|at| self.search_file(at)).and_then(|p| p.extension().map(|e| format!("*.{}", e.to_string_lossy())));
                if let Some(kind) = kind {
                    self.add_pattern(id.contains("exclude"), &kind);
                }
            }
            "addCursorsAtSearchResults" => self.edit_results(focused),
            "search.action.remove" => {
                if let Some(at) = focused {
                    self.search_action(at, "remove");
                }
            }
            _ => return false,
        }
        if id.starts_with("toggleSearch") && !id.ends_with("PreserveCase") || matches!(id, "ttycode.search.toggleIgnore" | "ttycode.search.onlyOpen" | "ttycode.search.onlyChanged" | "ttycode.search.useExcludes" | "ttycode.search.notOnlyOpen" | "ttycode.search.everywhere") {
            self.start_search();
        }
        true
    }

    /// Opens the file of a row with a cursor at everything that was found in it.
    fn edit_results(&mut self, row: Option<usize>) {
        use crate::text::{Position, Selection, Selections};
        let Some(SearchRow::Match(file, _, _) | SearchRow::File(file, _)) = row.and_then(|at| self.search.rows.get(at)).copied() else { return };
        let found = self.search.found[file].clone();
        self.open(&found.path, Show::default());
        let Some((view, document)) = self.active_mut() else { return };
        let buffer = &document.buffer;
        let part = |one: &super::search::Match| {
            let from = buffer.offset(Position::new(one.line, one.column));
            Selection::new(from, (from + one.length).min(buffer.len()))
        };
        let mut all = found.matches.iter().map(part);
        let Some(first) = all.next() else { return };
        view.select(all.fold(Selections::single(first), |a, one| a.with(one)));
    }

    /// Goes through what was typed in a field before: searches, and messages of commits.
    pub fn field_history(&mut self, back: bool) -> bool {
        if let Focus::Field(id) = self.focus
            && let Some(at) = FIELDS.iter().position(|f| *f == id)
        {
            let now = self.search.field_of(id).map(|f| f.text().to_string()).unwrap_or_default();
            let past = &mut self.search.pasts[at];
            if let Some(text) = if back { past.back(&now) } else { past.forward(&now) } {
                if let Some(field) = self.search.field_of(id) {
                    field.set_lines(&text);
                }
                self.field_changed();
            }
            return true;
        }
        let (field, said) = match self.focus {
            Focus::Field(FieldId::Message(at)) => match self.scm.repositories.get_mut(at) {
                // Within a message of several lines the arrows move the cursor.
                Some(repository) if !repository.message.text().contains('\n') || repository.said.iter().any(|s| s == repository.message.text()) => (&mut repository.message, &repository.said),
                _ => return false,
            },
            _ => return false,
        };
        let at = said.iter().position(|s| s == field.text());
        let to = match (back, at) {
            (true, Some(at)) => at.checked_sub(1),
            (true, None) => said.len().checked_sub(1),
            (false, Some(at)) if at + 1 < said.len() => Some(at + 1),
            _ => return true,
        };
        if let Some(text) = to.map(|to| said[to].clone()) {
            field.set(&text);
            self.field_changed();
        }
        true
    }

    // Painting.

    fn paint_search_field(&mut self, p: &mut Painter<Hit>, id: FieldId, place: Rect, placeholder: &'static str, right: f32) {
        let theme = self.theme.clone();
        let focused = self.focus == Focus::Field(id);
        let past = FIELDS.iter().position(|f| *f == id).is_some_and(|at| !self.search.pasts[at].items().is_empty());
        let hint = if focused && past { format!("{placeholder} (⇅ for history)") } else { placeholder.to_string() };
        let invalid = id == FieldId::Search && matches!(self.search.said, Said::Wrong(_));
        let look = Look { placeholder: &hint, focused, size: 13.0, invalid, right, letters: super::field::Letters::Own };
        if let Some(field) = self.search.field_of(id) {
            field.paint(p, place, &theme, look, Hit::Field(id));
        }
    }

    /// What there is to say about the results.
    fn search_pieces(&self) -> Vec<Piece> {
        let search = &self.search;
        let count = search.count();
        if count > 0 {
            let plural = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
            let mut out = vec![says(format!("{} in {}", plural(count, "result"), plural(search.found.len(), "file")))];
            if search.ignore_off {
                out.extend([says(" - exclude settings and ignore files are disabled ("), link("enable", "ttycode.search.useExcludes", "Use Exclude Settings and Ignore Files"), says(")")]);
            }
            if search.only_open {
                out.extend([says(" - searching only in open files ("), link("disable", "ttycode.search.notOnlyOpen", "Search in entire workspace"), says(")")]);
            }
            out.extend([says(" - "), link("Open in editor", "search.action.openInEditor", "Copy current search results to an editor")]);
            return out;
        }
        if self.folders.is_empty() && (search.said == Said::Nothing && search.query.text.is_empty() || matches!(search.said, Said::Empty { .. })) {
            return vec![says("You have not opened or specified a folder. Only open files are currently searched - "), link("Open Folder", "workbench.action.files.openFolder", "")];
        }
        match &search.said {
            Said::Nothing | Said::Wrong(..) => Vec::new(),
            Said::Done(text) => vec![says(text.clone())],
            Said::Stopped => vec![says("Search was canceled before any results could be found - "), link("Search again", "search.action.refreshSearchResults", "")],
            Said::Empty { include, exclude, only_open } => {
                let text = match (only_open, include.as_str(), exclude.as_str()) {
                    (true, "", "") => "No results found in open editors. Review your configured exclusions and check your gitignore files - ".into(),
                    (true, "", exclude) => format!("No results found in open editors excluding '{exclude}' - "),
                    (true, include, "") => format!("No results found in open editors matching '{include}' - "),
                    (true, include, exclude) => format!("No results found in open editors matching '{include}' excluding '{exclude}' - "),
                    (false, "", "") => "No results found. Review your configured exclusions and check your gitignore files - ".into(),
                    (false, "", exclude) => format!("No results found excluding '{exclude}' - "),
                    (false, include, "") => format!("No results found in '{include}' - "),
                    (false, include, exclude) => format!("No results found in '{include}' excluding '{exclude}' - "),
                };
                let all = include.is_empty() && exclude.is_empty();
                vec![says(text), if all { link("Open Settings", "ttycode.search.settings", "") } else { link("Search again in all files", "ttycode.search.everywhere", "") }]
            }
        }
    }

    /// Writes text that flows over lines, with parts that can be clicked. Returns how high it is.
    fn paint_pieces(&self, p: &mut Painter<Hit>, room: Rect, pieces: &[Piece]) -> f32 {
        const LINE: f32 = 18.2;
        let ink = Ink::new(13.0, self.color("search.resultsInfoForeground"));
        let linked = Ink::new(13.0, self.color("textLink.foreground"));
        let whole: String = pieces.iter().map(|p| p.text.as_str()).collect();
        let lines = wrap_at(p, &whole, ink, room.w);
        for (row, line) in lines.iter().enumerate() {
            let (mut x, y) = (room.x, room.y + row as f32 * LINE);
            let mut from = 0;
            for piece in pieces {
                let to = from + piece.text.len();
                let (start, end) = (line.start.max(from), line.end.min(to));
                from = to;
                if start >= end {
                    continue;
                }
                let text = &whole[start..end];
                let place = Rect::new(x, y, p.measure(text, ink.font), LINE);
                p.text(place, text, if piece.link.is_some() { linked } else { ink });
                if let Some((command, tooltip)) = piece.link {
                    if self.hovered(place) {
                        p.hline(place.x, place.bottom() - 2.0, place.w, linked.color);
                    }
                    p.region_with(place, Hit::command(command), Pointer::Hand, (!tooltip.is_empty()).then(|| self.hint(tooltip, command)));
                }
                x += place.w;
            }
        }
        lines.len() as f32 * LINE
    }

    pub fn paint_search(&mut self, p: &mut Painter<Hit>, rect: Rect) {
        let theme = self.theme.clone();
        let ink = theme.color("icon.foreground");
        let left = rect.x + 20.0;
        let width = rect.w - 32.0;
        let tall = |field: &Field| (field.text().split('\n').count() as f32 * 18.0 + 8.0).min(TALLEST);
        let first = Rect::new(left, rect.y + 6.0, width, tall(&self.search.field));
        let replacing = self.search.replacing;
        let second = Rect::new(left, first.bottom() + 6.0, width - 24.0, tall(&self.search.replacement));
        let toggle = Rect::new(rect.x + 2.0, first.y, 16.0, if replacing { second.bottom() - first.y } else { first.h });
        if self.hovered(toggle) {
            p.rounded(toggle, 4.0, theme.color("toolbar.hoverBackground"));
        }
        p.icon(toggle, codicon(if replacing { "chevron-down" } else { "chevron-right" }), 16.0, theme.color("sideBar.foreground"));
        p.region_with(toggle, Hit::command("ttycode.search.toggleReplace"), Pointer::Hand, Some("Toggle Replace".into()));
        self.paint_search_field(p, FieldId::Search, first, "Search", 66.0);
        let options = self.search.options;
        let toggles = [("case-sensitive", "Match Case", options.case, "toggleSearchCaseSensitive"), ("whole-word", "Match Whole Word", options.word, "toggleSearchWholeWord"), ("regex", "Use Regular Expression", options.regex, "toggleSearchRegex")];
        for (index, (icon, tooltip, on, command)) in toggles.into_iter().enumerate() {
            self.paint_toggle(p, Rect::new(first.right() - 66.0 + index as f32 * 22.0, first.y + 3.0, 20.0, 20.0), icon, tooltip, on, command);
        }
        let mut y = first.bottom();
        if replacing {
            self.paint_search_field(p, FieldId::SearchReplace, second, "Replace", 24.0);
            let on = self.search.preserve_case;
            self.paint_toggle(p, Rect::new(second.right() - 22.0, second.y + 3.0, 20.0, 20.0), "preserve-case", "Preserve Case", on, "toggleSearchPreserveCase");
            let button = Rect::new(second.right() + 4.0, second.y + 1.5, 22.0, 22.0);
            if self.search.found.is_empty() {
                p.icon(button, codicon("replace-all"), 16.0, ink.alpha(ink.a * 0.4));
                p.region_with(button, Hit::Nothing, Pointer::Default, Some("Replace All (Submit Search to Enable)".into()));
            } else {
                self.paint_action(p, button, "replace-all", ink, "Replace All", Hit::command("search.action.replaceAll"));
            }
            y = second.bottom();
        }
        let more = Rect::new(rect.right() - 35.0, y, 25.0, 16.0);
        self.paint_action(p, more, "ellipsis", theme.color("sideBar.foreground"), "Toggle Search Details", Hit::command("workbench.action.search.toggleQueryDetails"));
        if self.search.details {
            for (id, label, placeholder) in [(FieldId::SearchInclude, "files to include", "e.g. *.ts, src/**/include"), (FieldId::SearchExclude, "files to exclude", "e.g. *.ts, src/**/exclude")] {
                p.text(Rect::new(left, y + 4.0, width - 28.0, 18.0), label, Ink::new(11.0, theme.color("sideBar.foreground")));
                let place = Rect::new(left, (y + 22.2).round(), width, 27.0);
                let exclude = id == FieldId::SearchExclude;
                let hint = if self.focus == Focus::Field(id) { placeholder } else { "" };
                self.paint_search_field(p, id, place, hint, if exclude { 24.0 } else { 46.0 });
                let spot = |at: f32| Rect::new(place.right() - 22.0 - at * 22.0, place.y + 3.0, 20.0, 20.0);
                if exclude {
                    self.paint_toggle(p, spot(0.0), "exclude", "Use Exclude Settings and Ignore Files", !self.search.ignore_off, "ttycode.search.toggleIgnore");
                } else {
                    self.paint_toggle(p, spot(0.0), "book", "Search only in Open Editors", self.search.only_open, "ttycode.search.onlyOpen");
                    self.paint_toggle(p, spot(1.0), "edit-code", "Search only in Changed Files (Source Control)", self.search.only_changed, "ttycode.search.onlyChanged");
                }
                y += 49.2;
            }
            y += 9.0;
        } else {
            y += 18.0;
        }
        y = (y - 5.0).round();
        let pieces = self.search_pieces();
        let room = Rect::new(rect.x + 22.0, y + 1.0, rect.w - 44.0, 0.0);
        let mut high = if pieces.is_empty() { 0.0 } else { self.paint_pieces(p, room, &pieces) };
        if self.search.limited && self.search.count() > 0 {
            let warning = "The result set only contains a subset of all matches. Be more specific in your search to narrow down the results.";
            p.icon(Rect::new(room.x, y + 5.0 + high, 16.0, 18.0), codicon("warning"), 16.0, theme.color("list.warningForeground"));
            high += 4.0 + self.paint_pieces(p, Rect { x: room.x + 20.0, y: y + 5.0 + high, w: room.w - 20.0, h: 0.0 }, &[says(warning)]);
        }
        y += high + 8.0;
        self.paint_rows(p, Area::Search, Rect::new(rect.x, y, rect.w, (rect.bottom() - y).max(0.0)));
        if let Said::Wrong(text) = &self.search.said {
            self.paint_said_below(p, first, text, "error");
        }
        if let Some(since) = self.search.running {
            // What takes no time shows no sign of it.
            const SLOW: Duration = Duration::from_millis(300);
            if since.elapsed() >= SLOW {
                super::frame::paint_progress(p, Rect::new(rect.x, rect.y - 1.0, rect.w, 2.0), self.started, theme.color("progressBar.background"));
                self.wake_in(Duration::from_millis(33));
            } else {
                self.wake_in(SLOW - since.elapsed());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expressions_that_fit_all_are_waited_for() {
        let regex = Options { regex: true, ..Options::default() };
        assert_eq!(patience("fn", regex, 300), Duration::from_millis(300));
        assert_eq!(patience("[a-z]|[A-Z]", regex, 300), Duration::from_millis(1500));
        assert_eq!(patience("a*", regex, 300), Duration::from_millis(3000));
        assert_eq!(patience("a*", Options::default(), 300), Duration::from_millis(300));
    }

    #[test]
    fn a_window_takes_over_what_the_last_one_searched() {
        let mut search = Search::default();
        search.field.set_lines("one\ntwo");
        search.include.set("*.rs");
        search.options.regex = true;
        (search.only_open, search.details) = (true, true);
        search.remember();
        let mut other = Search::default();
        other.bring_back(&search.kept());
        assert_eq!((other.field.text(), other.include.text()), ("one\ntwo", "*.rs"));
        assert!(other.options.regex && other.only_open && other.details && !other.replacing && !other.tree_chosen);
        assert_eq!(other.pasts[0].items(), ["one\ntwo"]);
        other.bring_back(&Value::Null);
        assert_eq!(other.field.text(), "");
    }
}
