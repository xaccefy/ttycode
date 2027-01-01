//! Search results as text in a tab, with lines around what was found and a query of their own.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::documents::Show;
use super::field::{Field, Letters, Look};
use super::find::Options;
use super::groups::{Content, GroupId};
use super::search::{Found, Query};
use super::{App, Area, FieldId, Focus, Hit, code};
use crate::editor::View;
use crate::editor::document::Origin;
use crate::gfx::{Ink, Painter, Pointer, Rect, icons::codicon};
use crate::text::{Selection, Selections};

/// Which of the fields of the page: the query, what to include, what to leave out, and how many
/// lines around what was found.
pub const QUERY: usize = 0;
pub const INCLUDE: usize = 1;
pub const EXCLUDE: usize = 2;
pub const LINES: usize = 3;

pub struct SearchPage {
    pub view: View,
    pub fields: [Field; 4],
    pub options: Options,
    /// Lines around what was found show as well.
    pub around: bool,
    /// The fields for files to include and to leave out show.
    pub details: bool,
    pub ignore_off: bool,
    /// What each line of the text is about.
    places: Vec<Option<Place>>,
    marks: Rc<[Range<usize>]>,
    message: Option<String>,
    stop: Arc<AtomicBool>,
    round: u64,
    due: Option<Instant>,
    /// The cursor goes back to the text when the answer is there.
    running: bool,
}

/// A line of a file.
#[derive(Debug, Clone, PartialEq)]
struct Place {
    path: PathBuf,
    /// The line, unless it is the file as a whole.
    line: Option<usize>,
    /// How many characters come before the text of the line.
    shift: usize,
}

/// The text of a page, and what is where in it.
#[derive(Debug, Default)]
struct Report {
    text: String,
    places: Vec<Option<Place>>,
    /// What was found, in characters.
    marks: Vec<Range<usize>>,
}

/// Writes results down the way VS Code does.
fn report(found: &[Found], read: &dyn Fn(&Path) -> Option<String>, name: &dyn Fn(&Path) -> String, around: usize, limited: bool) -> Report {
    let mut out = Report::default();
    let mut chars = 0;
    let mut push = |out: &mut Report, line: &str, place: Option<Place>| {
        let from = chars;
        out.text.push_str(line);
        out.text.push('\n');
        chars += line.chars().count() + 1;
        out.places.push(place);
        from
    };
    let count: usize = found.iter().map(|f| f.matches.len()).sum();
    let many = |n: usize, one: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") };
    push(&mut out, &if count == 0 { "No Results".into() } else { format!("{} - {}", many(count, "result"), many(found.len(), "file")) }, None);
    if limited {
        push(&mut out, "The result set only contains a subset of all matches. Be more specific in your search to narrow down the results.", None);
    }
    push(&mut out, "", None);
    for one in found {
        push(&mut out, &format!("{}:", name(&one.path)), Some(Place { path: one.path.clone(), line: None, shift: 0 }));
        let text = read(&one.path).unwrap_or_default();
        let lines: Vec<&str> = text.split('\n').map(|l| l.trim_end_matches('\r')).collect();
        let mut shown: Vec<usize> = one.matches.iter().flat_map(|m| m.line.saturating_sub(around)..=(m.line + around).min(lines.len().saturating_sub(1)).max(m.line)).collect();
        shown.sort_unstable();
        shown.dedup();
        let digits = one.matches.iter().map(|m| (m.line + 1).to_string().len()).max().unwrap_or(1);
        let mut last = None;
        for line in shown {
            if last.is_some_and(|l| l + 1 != line) {
                push(&mut out, "", None);
            }
            last = Some(line);
            let hit = one.matches.iter().any(|m| m.line == line);
            let head = format!("  {:>digits$}{} ", line + 1, if hit { ':' } else { ' ' });
            let shift = head.chars().count();
            let from = push(&mut out, &format!("{head}{}", lines.get(line).copied().unwrap_or_default()), Some(Place { path: one.path.clone(), line: Some(line), shift }));
            out.marks.extend(one.matches.iter().filter(|m| m.line == line).map(|m| from + shift + m.column..from + shift + m.column + m.length));
        }
        push(&mut out, "", None);
    }
    out
}

impl App {
    pub fn search_page(&self) -> Option<&SearchPage> {
        match self.group().tab().map(|t| &t.content) {
            Some(Content::Found(page)) => Some(page),
            _ => None,
        }
    }

    pub fn search_page_mut(&mut self) -> Option<&mut SearchPage> {
        match self.group_mut().tab_mut().map(|t| &mut t.content) {
            Some(Content::Found(page)) => Some(page),
            _ => None,
        }
    }

    /// Opens a page. `from_view` takes over what the search view is set to.
    fn open_search_page(&mut self, from_view: bool, beside: bool, text: Option<String>) {
        let opened = crate::editor::document::Opened {
            origin: Origin::Virtual { title: "Search".into(), path: PathBuf::from("Search.code-search") },
            text: String::new(),
            encoding: crate::text::encoding::Encoding::Utf8,
            modified: None,
            language: Some("search-result".into()),
        };
        let id = self.add_document(opened);
        let lines = self.config.number("search.searchEditor.defaultNumberOfContextLines").max(0.0) as usize;
        let mut page = SearchPage {
            view: View::new(id),
            fields: [Field::default(), Field::default(), Field::default(), Field::new(&lines.to_string())],
            options: Options::default(),
            around: lines > 0,
            details: false,
            ignore_off: false,
            places: Vec::new(),
            marks: Rc::from([]),
            message: None,
            stop: Arc::default(),
            round: 0,
            due: None,
            running: false,
        };
        if from_view {
            page.fields[QUERY].set(self.search.field.text());
            page.fields[INCLUDE].set(self.search.include.text());
            page.fields[EXCLUDE].set(self.search.exclude.text());
            (page.options, page.ignore_off) = (self.search.options, self.search.ignore_off);
            page.details = !self.search.include.is_empty() || !self.search.exclude.is_empty();
        } else if let Some(text) = text {
            page.fields[QUERY].set(&text);
        }
        page.fields[QUERY].select_all();
        self.open_content(Content::Found(Box::new(page)), &Show { beside, ..Show::default() });
        self.focus = Focus::Field(FieldId::Results(QUERY));
        self.search_again();
    }

    /// Searches for what the active page is about.
    pub fn search_again(&mut self) {
        let Some(page) = self.search_page_mut() else { return };
        page.stop.store(true, Ordering::Relaxed);
        page.due = None;
        page.round += 1;
        let (round, id) = (page.round, page.view.document);
        let field = |at: usize| page.fields[at].text().to_string();
        let query = Query { text: field(QUERY), options: page.options, include: field(INCLUDE), exclude: field(EXCLUDE), ignore: !page.ignore_off, ..Query::default() };
        let around = if page.around { page.fields[LINES].text().trim().parse().unwrap_or(0) } else { 0 };
        page.message = None;
        if query.text.is_empty() {
            page.running = false;
            return self.show_report(id, round, Report::default());
        }
        let job = match self.search_job(query) {
            Ok(job) => job,
            Err(error) => return self.search_page_mut().into_iter().for_each(|p| p.message = Some(error.clone())),
        };
        let stop = Arc::new(AtomicBool::new(false));
        if let Some(page) = self.search_page_mut() {
            page.stop = stop.clone();
            page.running = true;
        }
        let work = move || {
            let (mut found, limited) = job.collect(&stop)?;
            found.sort_by(|a, b| super::results::compare_paths(&a.path, &b.path));
            let read = |path: &Path| job.texts.get(path).cloned().or_else(|| job.files.read(path).ok().map(|b| String::from_utf8_lossy(&b).into_owned()));
            let several = job.folders.len() > 1;
            let name = |path: &Path| {
                let folder = job.folders.iter().find(|f| path.starts_with(f));
                let rest = folder.and_then(|f| path.strip_prefix(f).ok()).unwrap_or(path).display().to_string();
                match folder.filter(|_| several) {
                    Some(folder) => format!("{} • {rest}", super::editors::file_name(folder)),
                    None => rest,
                }
            };
            Ok(report(&found, &read, &name, around, limited))
        };
        self.spawn(work, move |app, found: Result<Report, String>| match found {
            Ok(found) => app.show_report(id, round, found),
            Err(error) => {
                if let Some(page) = app.search_page_mut().filter(|p| p.view.document == id && p.round == round) {
                    (page.running, page.message) = (false, Some(error));
                }
            }
        });
    }

    fn show_report(&mut self, id: crate::editor::DocumentId, round: u64, report: Report) {
        let page = self.groups.iter_mut().flat_map(|g| &mut g.tabs).find_map(|t| match &mut t.content {
            Content::Found(page) if page.view.document == id => Some(page),
            _ => None,
        });
        let Some(page) = page.filter(|p| p.round == round) else { return };
        page.running = false;
        page.places = report.places;
        page.marks = report.marks.into();
        let head = page.view.head();
        if let Some(document) = self.documents.get_mut(&id) {
            let at = Selections::single(Selection::caret(head.min(report.text.trim_end_matches('\n').chars().count())));
            document.reload(report.text.trim_end_matches('\n'));
            page.view.select(at);
        }
    }

    /// What is typed in a field of the page took effect.
    pub fn search_page_changed(&mut self) {
        let wait = self.config.bool("search.searchOnType");
        if let Some(page) = self.search_page_mut().filter(|_| wait) {
            page.due = Some(Instant::now() + Duration::from_millis(300));
        }
    }

    pub fn search_page_tick(&mut self) {
        if self.search_page().is_some_and(|p| p.due.is_some_and(|at| at <= Instant::now())) {
            self.search_again();
        }
    }

    /// Goes to what the line with the cursor is about. False when that is nothing.
    pub fn follow_result(&mut self, beside: bool) -> bool {
        let Some(page) = self.search_page() else { return false };
        let Some(document) = self.documents.get(&page.view.document) else { return false };
        let at = document.buffer.position(page.view.head());
        let Some(place) = page.places.get(at.line).cloned().flatten() else { return true };
        let at = place.line.map(|line| (line, at.column.saturating_sub(place.shift)));
        self.open(&place.path, Show { at, beside, ..Show::default() });
        true
    }

    fn next_result(&mut self, back: bool) {
        let Some(page) = self.search_page_mut() else { return };
        let marks = page.marks.clone();
        let head = page.view.selections.primary().start();
        let next = if back { marks.iter().rev().find(|m| m.start < head).or(marks.last()) } else { marks.iter().find(|m| m.start > head).or(marks.first()) };
        if let Some(mark) = next {
            page.view.select(Selections::single(Selection::new(mark.start, mark.end)));
            page.view.reveal = Some(crate::editor::view::Reveal::Center);
            self.focus = Focus::Editor;
        }
    }

    /// Commands of these pages. False when `id` is not one.
    pub fn search_page_command(&mut self, id: &str) -> bool {
        match id {
            "search.action.openInEditor" | "search.action.openNewEditorFromView" => {
                self.open_search_page(true, false, None);
                return true;
            }
            "search.action.openNewEditor" | "search.action.openNewEditorToSide" | "search.action.openEditor" => {
                if id.ends_with("openEditor") && let Some((group, tab)) = self.groups.iter().find_map(|g| g.tabs.iter().position(|t| matches!(t.content, Content::Found(_))).map(|t| (g.id, t))) {
                    if let Some(group) = self.group_by_id(group) {
                        group.activate(tab);
                    }
                    self.activate_group(group);
                    self.focus = Focus::Field(FieldId::Results(QUERY));
                    return true;
                }
                let selected = self.active().map(|(view, document)| document.buffer.slice(view.selections.primary().range())).filter(|t| !t.is_empty() && !t.contains('\n'));
                self.open_search_page(false, id.ends_with("ToSide"), selected);
                return true;
            }
            _ => {}
        }
        let Some(page) = self.search_page_mut() else { return false };
        let mut again = true;
        match id {
            "rerunSearchEditorSearch" | "search.action.refreshSearchResults" => {}
            "toggleSearchEditorCaseSensitive" | "toggleSearchCaseSensitive" => page.options.case ^= true,
            "toggleSearchEditorWholeWord" | "toggleSearchWholeWord" => page.options.word ^= true,
            "toggleSearchEditorRegex" | "toggleSearchRegex" => page.options.regex ^= true,
            "toggleSearchEditorContextLines" => page.around ^= true,
            "ttycode.searchEditor.toggleIgnore" => page.ignore_off ^= true,
            "increaseSearchEditorContextLines" | "decreaseSearchEditorContextLines" => {
                let now: usize = if page.around { page.fields[LINES].text().trim().parse().unwrap_or(0) } else { 0 };
                let next = if id.starts_with("increase") { now + 1 } else { now.saturating_sub(1) };
                page.fields[LINES].set(&next.to_string());
                page.around = next > 0;
            }
            "search.action.focusQueryEditorWidget" => {
                page.fields[QUERY].select_all();
                self.focus = Focus::Field(FieldId::Results(QUERY));
                again = false;
            }
            "search.action.focusFilesToInclude" | "search.action.focusFilesToExclude" => {
                page.details = true;
                self.focus = Focus::Field(FieldId::Results(if id.ends_with("Include") { INCLUDE } else { EXCLUDE }));
                again = false;
            }
            "ttycode.searchEditor.toggleDetails" | "workbench.action.search.toggleQueryDetails" => {
                page.details ^= true;
                self.focus = Focus::Field(FieldId::Results(if page.details { INCLUDE } else { QUERY }));
                again = false;
            }
            "selectAllSearchEditorMatches" => {
                let marks = page.marks.clone();
                if let Some(first) = marks.first() {
                    let mut all = Selections::single(Selection::new(first.start, first.end));
                    for mark in marks.iter().skip(1) {
                        all = all.with(Selection::new(mark.start, mark.end));
                    }
                    page.view.select(all);
                    self.focus = Focus::Editor;
                }
                again = false;
            }
            "search.searchEditor.action.deleteFileResults" => {
                self.drop_file_results();
                again = false;
            }
            "search.action.focusNextSearchResult" | "search.action.focusPreviousSearchResult" => {
                self.next_result(id.contains("Previous"));
                again = false;
            }
            "search.focus.nextInputBox" | "search.focus.previousInputBox" => {
                let fields: &[usize] = if page.details { &[QUERY, INCLUDE, EXCLUDE] } else { &[QUERY] };
                let at = fields.iter().position(|f| self.focus == Focus::Field(FieldId::Results(*f)));
                self.focus = match (id.contains("next"), at) {
                    (true, Some(at)) if at + 1 < fields.len() => Focus::Field(FieldId::Results(fields[at + 1])),
                    (true, _) => Focus::Editor,
                    (false, Some(at)) => Focus::Field(FieldId::Results(fields[at.saturating_sub(1)])),
                    (false, None) => Focus::Field(FieldId::Results(QUERY)),
                };
                again = false;
            }
            "editor.action.revealDefinition" | "editor.action.goToDeclaration" => return self.follow_result(false),
            "editor.action.revealDefinitionAside" => return self.follow_result(true),
            _ => return false,
        }
        if again {
            self.search_again();
        }
        true
    }

    /// Takes the results of the file the cursor is in out of the text.
    fn drop_file_results(&mut self) {
        let Some(page) = self.search_page() else { return };
        let id = page.view.document;
        let Some(document) = self.documents.get(&id) else { return };
        let line = document.buffer.position(page.view.head()).line;
        let Some(path) = (0..=line).rev().find_map(|l| page.places.get(l).cloned().flatten()).map(|p| p.path) else { return };
        let of: Vec<usize> = page.places.iter().enumerate().filter(|(_, p)| p.as_ref().is_some_and(|p| p.path == path)).map(|(at, _)| at).collect();
        let (Some(first), Some(last)) = (of.first().copied(), of.last().copied()) else { return };
        let end = (last + 2).min(document.buffer.line_count());
        let range = document.buffer.line_start(first)..if end >= document.buffer.line_count() { document.buffer.len() } else { document.buffer.line_start(end) };
        let text = document.buffer.slice(0..range.start) + &document.buffer.slice(range.end..document.buffer.len());
        let gone = range.len();
        let Some(page) = self.search_page_mut() else { return };
        page.places.drain(first..end.min(page.places.len()));
        page.marks = page.marks.iter().filter(|m| !range.contains(&m.start)).map(|m| if m.start >= range.end { m.start - gone..m.end - gone } else { m.clone() }).collect();
        page.view.select(Selections::single(Selection::caret(range.start.min(text.chars().count()))));
        if let Some(document) = self.documents.get_mut(&id) {
            document.reload(&text);
        }
    }

    /// The name of the page: what it looks for.
    pub fn search_page_name(page: &SearchPage) -> String {
        let text = page.fields[QUERY].text().trim();
        if text.is_empty() {
            return "Search".into();
        }
        let short = if text.chars().count() < 12 { text.to_string() } else { format!("{}...", text.chars().take(9).collect::<String>()) };
        format!("Search: {short}")
    }

    /// What is saved of a page: the query, and what was found.
    pub fn search_page_text(&self, page: &SearchPage) -> String {
        let mut out = format!("# Query: {}\n", page.fields[QUERY].text().replace('\\', "\\\\").replace('\n', "\\n"));
        let flags: Vec<&str> = [(page.options.case, "CaseSensitive"), (page.options.word, "WordMatch"), (page.options.regex, "RegExp"), (page.ignore_off, "IgnoreExcludeSettings")].into_iter().filter(|(on, _)| *on).map(|(_, n)| n).collect();
        if !flags.is_empty() {
            out.push_str(&format!("# Flags: {}\n", flags.join(" ")));
        }
        for (at, name) in [(INCLUDE, "Including"), (EXCLUDE, "Excluding")] {
            if !page.fields[at].is_empty() {
                out.push_str(&format!("# {name}: {}\n", page.fields[at].text()));
            }
        }
        if page.around {
            out.push_str(&format!("# ContextLines: {}\n", page.fields[LINES].text()));
        }
        out.push('\n');
        out + &self.documents.get(&page.view.document).map(|d| d.buffer.plain()).unwrap_or_default()
    }

    /// Writes the active page to a file that is asked for.
    pub fn save_search_page(&mut self) {
        let Some(page) = self.search_page() else { return };
        let text = self.search_page_text(page);
        let name: String = page.fields[QUERY].text().chars().map(|c| if c.is_alphanumeric() || " .-_".contains(c) { c } else { '_' }).collect();
        let name = if name.trim().is_empty() { "Search".to_string() } else { name.trim().to_string() };
        let start = self.root().join(format!("{name}.code-search"));
        self.ask_file(super::filedialog::Wanted { title: "Save As", ok: "OK", files: true, folders: true, save: true, start }, move |app, path| match app.files.write(&path, text.as_bytes()) {
            Ok(()) => app.open(&path, Show::default()),
            Err(error) => app.error(&format!("Failed to save '{}': {error}", app.relative(&path))),
        });
    }

    pub fn paint_search_page(&mut self, p: &mut Painter<Hit>, id: GroupId, body: Rect, page: &mut SearchPage) {
        let theme = self.theme.clone();
        if let Some(due) = page.due {
            self.wake_in(due.saturating_duration_since(Instant::now()));
        }
        p.fill(body, theme.color("editor.background"));
        p.region(body, Hit::Group(id), Pointer::Default);
        let active = self.active_group == id;
        let focused = |at: usize| active && self.focus == Focus::Field(FieldId::Results(at));
        let look = |at: usize, right: f32, invalid: bool| Look { placeholder: if at == QUERY { "Search" } else { "" }, focused: focused(at), size: 13.0, invalid, right, letters: Letters::Own };
        let (left, right) = (body.x + 19.0, body.right() - 12.0);
        let query = Rect::new(left, body.y + 6.0, (right - 78.0 - left).max(60.0), 26.0);
        page.fields[QUERY].paint(p, query, &theme, look(QUERY, 68.0, page.message.is_some()), Hit::Field(FieldId::Results(QUERY)));
        for (at, (icon, tooltip, on, command)) in [
            ("case-sensitive", "Match Case", page.options.case, "toggleSearchEditorCaseSensitive"),
            ("whole-word", "Match Whole Word", page.options.word, "toggleSearchEditorWholeWord"),
            ("regex", "Use Regular Expression", page.options.regex, "toggleSearchEditorRegex"),
        ]
        .into_iter()
        .enumerate()
        {
            self.paint_toggle(p, Rect::new(query.right() - 66.0 + at as f32 * 22.0, query.y + 3.0, 20.0, 20.0), icon, tooltip, on, command);
        }
        let lines = Rect::new(query.right() + 5.0, body.y + 6.0, 50.0, 27.0);
        page.fields[LINES].paint(p, lines, &theme, look(LINES, 0.0, false), Hit::Field(FieldId::Results(LINES)));
        self.paint_toggle(p, Rect::new(lines.right() + 4.0, body.y + 9.5, 19.0, 20.0), "list-selection", "Toggle Context Lines", page.around, "toggleSearchEditorContextLines");
        let more = Rect::new(right - 23.0, body.y + 33.0, 25.0, 16.0);
        p.icon(more, codicon("ellipsis"), 16.0, theme.color("icon.foreground"));
        p.region_with(more, Hit::command("ttycode.searchEditor.toggleDetails"), Pointer::Hand, Some("Toggle Search Details".into()));
        let mut top = body.y + 53.0;
        if page.details {
            let small = Ink::new(11.0, theme.color("foreground"));
            for (at, name, y) in [(INCLUDE, "files to include", 38.0), (EXCLUDE, "files to exclude", 87.0)] {
                p.text(Rect::new(left, body.y + y, 300.0, 16.0), name, small);
                let place = Rect::new(left, body.y + y + 17.0, right - left, 27.0);
                page.fields[at].paint(p, place, &theme, look(at, if at == EXCLUDE { 26.0 } else { 0.0 }, false), Hit::Field(FieldId::Results(at)));
                if at == EXCLUDE {
                    self.paint_toggle(p, Rect::new(place.right() - 23.0, place.y + 3.5, 20.0, 20.0), "exclude", "Use Exclude Settings and Ignore Files", !page.ignore_off, "ttycode.searchEditor.toggleIgnore");
                }
            }
            top = body.y + 148.0;
        }
        if let Some(message) = &page.message {
            let ink = Ink::new(12.0, theme.color("errorForeground"));
            p.text_fit(Rect::new(left, top - 14.0, right - left - 40.0, 18.0), message, ink);
            top += 8.0;
        }
        let rest = Rect::new(body.x, top, body.w, (body.bottom() - top).max(0.0));
        if page.running {
            super::frame::paint_progress(p, Rect::new(body.x, body.y, body.w, 2.0), self.started, theme.color("progressBar.background"));
            self.wake_in(Duration::from_millis(50));
        }
        let Some(mut document) = self.documents.remove(&page.view.document) else { return };
        let mut view = std::mem::replace(&mut page.view, View::new(document.id));
        let scrollbar = self.bar_state(rest, &Area::Editor(id));
        let find = active && self.find.open;
        let matches: Rc<[Range<usize>]> = if find { self.find.matches(&document) } else { page.marks.clone() };
        let caret = self.caret_shows();
        let context = code::Context {
            theme: &theme,
            config: &self.config,
            focused: active && self.focus == Focus::Editor && self.window_focused,
            caret,
            mouse: if self.menu.is_some() || self.dialog.is_some() { (-1.0, -1.0) } else { self.mouse },
            scrollbar,
            matches: &matches,
            current_match: if find { self.find.current } else { None },
            references: &[],
            about: None,
            alike: (false, false),
            plain: true,
            line_colors: &code::no_line_color,
            text_colors: &code::no_text_colors,
            numbers: None,
            hatched: false,
            among: false,
            conflicts: &[],
            tight: true,
            back: None,
            marks: None,
            results: Some(&|line| page.places.get(line).is_some_and(|p| p.as_ref().is_some_and(|p| p.line.is_none()))),
        };
        // The text begins as far in as it does beside the numbers of other editors.
        let inner = Rect::new(rest.x + 24.0, rest.y, rest.w - 24.0, rest.h);
        let geometry = code::paint(p, inner, &mut view, &mut document, &context, |spot| Hit::Code(id, spot));
        page.view = view;
        self.documents.insert(page.view.document, document);
        self.geometries.insert(id, geometry);
        if find {
            self.paint_find(p, rest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_are_written_with_the_lines_around_them() {
        let text = "a\nfox one\nb\nc\nd\ne\nf fox fox\n";
        let pattern = regex::Regex::new("fox").unwrap();
        let found = [Found { path: "/w/src/a.txt".into(), matches: super::super::search::matches_in(text, &pattern, 100), modified: None }];
        let read = |_: &Path| Some(text.to_string());
        let name = |p: &Path| p.strip_prefix("/w").unwrap().display().to_string();
        let out = report(&found, &read, &name, 1, false);
        assert_eq!(out.text, "3 results - 1 file\n\nsrc/a.txt:\n  1  a\n  2: fox one\n  3  b\n\n  6  e\n  7: f fox fox\n  8  \n\n");
        let chars: Vec<char> = out.text.chars().collect();
        assert_eq!(out.marks.len(), 3);
        assert!(out.marks.iter().all(|m| chars[m.clone()].iter().collect::<String>() == "fox"));
        assert_eq!(out.places[4], Some(Place { path: "/w/src/a.txt".into(), line: Some(1), shift: 5 }));
        assert_eq!(out.places[2].as_ref().unwrap().line, None);
        assert_eq!(report(&[], &read, &name, 1, false).text, "No Results\n\n");
    }
}
