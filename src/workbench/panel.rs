//! The panel below the editors: problems, output and terminals.

mod output;
pub use output::Output;

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use super::documents::Show;
use super::field::{Field, Look};
use super::groups::{GroupId, Side};
use super::parts::{Container, Part};
use super::popups::Entry;
use super::terminal::{Launch, Spot};
use super::tree::{Opened, Row, RowIcon};
use super::{App, Area, FieldId, Focus, Hit};
use crate::editor::document::Severity;
use crate::gfx::{Ink, Painter, Pointer, Rect, icons::codicon};

/// The group code of the output is painted for: no editor group has this number.
pub const OUTPUT: GroupId = GroupId(u32::MAX);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PanelView {
    Problems,
    Output,
    Terminal,
}

impl PanelView {
    pub const ALL: [PanelView; 3] = [PanelView::Problems, PanelView::Output, PanelView::Terminal];

    pub fn title(self) -> &'static str {
        match self {
            PanelView::Problems => "PROBLEMS",
            PanelView::Output => "OUTPUT",
            PanelView::Terminal => "TERMINAL",
        }
    }

    pub fn command(self) -> &'static str {
        match self {
            PanelView::Problems => "workbench.actions.view.problems",
            PanelView::Output => "workbench.action.output.toggleOutput",
            PanelView::Terminal => "workbench.action.terminal.toggleTerminal",
        }
    }
}

pub struct Panel {
    pub visible: bool,
    pub height: f32,
    /// How wide it is where it stands beside the editors.
    pub width: f32,
    pub now: Option<super::parts::Container>,
    pub maximized: bool,
    /// Those that did not fit the last time it was painted.
    pub left_out: Vec<Container>,
}

impl Default for Panel {
    fn default() -> Panel {
        Panel { visible: false, height: 304.0, width: 420.0, now: Some(super::parts::Container::Panel(PanelView::Terminal)), maximized: false, left_out: Vec::new() }
    }
}

/// Something wrong in a file, whether it is open or not.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    /// Counted from zero, columns in characters.
    pub at: (usize, usize),
    pub until: (usize, usize),
    pub severity: Severity,
    pub message: String,
    pub source: String,
    pub code: String,
    /// Who found it, so that it can be taken back.
    pub owner: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProblemRow {
    File(usize),
    Problem(usize, usize),
}

#[derive(Default)]
pub struct Problems {
    pub files: BTreeMap<PathBuf, Vec<Problem>>,
    pub rows: Vec<ProblemRow>,
    /// The files with problems the filter lets through, in the order they are listed.
    listed: Vec<(PathBuf, Vec<Problem>)>,
    closed: HashSet<PathBuf>,
    pub filter: Field,
    /// Listed in a table instead of below their files; `None` leaves that to the settings.
    table: Option<bool>,
    /// Kinds that are left out, and whether only the active file counts.
    without: Vec<Severity>,
    active_only: bool,
    /// The fixes there are for the row in focus, once they were asked for.
    fixes: Option<(PathBuf, (usize, usize), bool)>,
}

impl Problems {
    /// How many there are of a severity.
    pub fn count(&self, severity: Severity) -> usize {
        self.files.values().flatten().filter(|p| p.severity == severity).count()
    }
}

/// A problem as VS Code copies it.
fn problem_text(path: &Path, problem: &Problem) -> String {
    let severity = match problem.severity {
        Severity::Error => 8,
        Severity::Warning => 4,
        Severity::Info => 2,
        Severity::Hint => 1,
    };
    let one = serde_json::json!([{
        "resource": path.display().to_string(),
        "owner": problem.owner.trim_end(),
        "code": problem.code,
        "severity": severity,
        "message": problem.message,
        "source": problem.source,
        "startLineNumber": problem.at.0 + 1,
        "startColumn": problem.at.1 + 1,
        "endLineNumber": problem.until.0 + 1,
        "endColumn": problem.until.1 + 1,
    }]);
    serde_json::to_string_pretty(&one).unwrap_or_default().replace("  ", "\t")
}

pub fn severity_look(severity: Severity) -> (&'static str, &'static str) {
    match severity {
        Severity::Error => ("error", "problemsErrorIcon.foreground"),
        Severity::Warning => ("warning", "problemsWarningIcon.foreground"),
        Severity::Info => ("info", "problemsInfoIcon.foreground"),
        Severity::Hint => ("lightbulb", "problemsInfoIcon.foreground"),
    }
}

impl App {
    /// Takes over what `owner` found wrong in a file.
    pub fn set_problems(&mut self, path: &Path, owner: &str, problems: Vec<Problem>) {
        let list = self.problems.files.entry(path.to_path_buf()).or_default();
        list.retain(|p| p.owner != owner);
        list.extend(problems);
        list.sort_by(|a, b| (a.severity, a.at).cmp(&(b.severity, b.at)));
        if list.is_empty() {
            self.problems.files.remove(path);
        }
        self.problems_changed();
    }

    /// Whether problems are listed in a table.
    fn problem_table(&self) -> bool {
        self.problems.table.unwrap_or_else(|| self.config.str("problems.defaultViewMode") == "table")
    }

    pub fn problems_changed(&mut self) {
        // Between commas stand texts to look for, and patterns of paths, those with `!` to leave out.
        let text = self.problems.filter.text().to_lowercase();
        let (mut words, mut only, mut not): (Vec<&str>, Vec<globset::GlobMatcher>, Vec<globset::GlobMatcher>) = Default::default();
        for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let pattern = part.trim_start_matches('!');
            let glob = globset::GlobBuilder::new(&if pattern.contains('/') { pattern.to_string() } else { format!("**/{pattern}") }).literal_separator(true).build().ok();
            match glob {
                Some(glob) if part.starts_with('!') => not.push(glob.compile_matcher()),
                Some(glob) if part.contains(['*', '?']) => only.push(glob.compile_matcher()),
                _ => words.push(part),
            }
        }
        let active = self.active_path().filter(|_| self.problems.active_only);
        let mut listed: Vec<(PathBuf, Vec<Problem>)> = Vec::new();
        for (path, problems) in &self.problems.files {
            let place = self.relative(path).to_lowercase();
            if (!only.is_empty() && !only.iter().any(|g| g.is_match(&place))) || not.iter().any(|g| g.is_match(&place)) || (self.problems.active_only && active.as_ref() != Some(path)) {
                continue;
            }
            let has = |p: &Problem| words.is_empty() || words.iter().any(|w| place.contains(w) || p.message.to_lowercase().contains(w) || p.source.to_lowercase().contains(w) || p.code.to_lowercase().contains(w));
            // Hints are for the editor alone.
            let problems: Vec<Problem> = problems.iter().filter(|p| p.severity != Severity::Hint && !self.problems.without.contains(&p.severity) && has(p)).cloned().collect();
            if !problems.is_empty() {
                listed.push((path.clone(), problems));
            }
        }
        let table = self.problem_table();
        let mut rows = Vec::new();
        for (index, (path, problems)) in listed.iter().enumerate() {
            if !table {
                rows.push(ProblemRow::File(index));
            }
            if table || !self.problems.closed.contains(path) {
                rows.extend((0..problems.len()).map(|p| ProblemRow::Problem(index, p)));
            }
        }
        self.problems.listed = listed;
        self.problems.rows = rows;
    }

    /// The menu of the button in the filter.
    fn problem_filters(&mut self) {
        let kind = |label: &'static str, severity: Severity, app: &App| {
            Entry::action(label, move |app: &mut App| {
                match app.problems.without.iter().position(|s| *s == severity) {
                    Some(at) => drop(app.problems.without.remove(at)),
                    None => app.problems.without.push(severity),
                }
                app.problems_changed();
            })
            .checked(!app.problems.without.contains(&severity))
        };
        let entries = vec![
            kind("Show Errors", Severity::Error, self),
            kind("Show Warnings", Severity::Warning, self),
            kind("Show Infos", Severity::Info, self),
            Entry::Separator,
            Entry::action("Show Active File Only", |app: &mut App| {
                app.problems.active_only ^= true;
                app.problems_changed();
            })
            .checked(self.problems.active_only),
        ];
        let (x, y) = self.mouse;
        self.open_menu(super::popups::Menu::at_mouse((x, y), entries));
    }

    /// Finds out whether something can be done about the problem in focus, for the bulb beside it.
    fn look_for_fixes(&mut self) {
        let focus = self.list(Area::Problems).and_then(|l| l.focus);
        let Some(ProblemRow::Problem(at, number)) = focus.and_then(|f| self.problems.rows.get(f)) else { return };
        let Some((path, problem)) = self.problems.listed.get(*at).and_then(|(path, all)| Some((path.clone(), all.get(*number)?.clone()))) else { return };
        if self.problems.fixes.as_ref().is_some_and(|(p, place, _)| *p == path && *place == problem.at) {
            return;
        }
        self.problems.fixes = Some((path.clone(), problem.at, false));
        let Some(id) = self.document_at(&path) else { return };
        let Some(range) = self.documents.get(&id).map(|d| d.buffer.offset(crate::text::Position::new(problem.at.0, problem.at.1))..d.buffer.offset(crate::text::Position::new(problem.until.0, problem.until.1))) else { return };
        self.ask_fixes(id, range, super::fixes::Wanted::kind("quickfix"), true, move |app, fixes| {
            if let Some((p, place, some)) = &mut app.problems.fixes
                && *p == path
                && *place == problem.at
            {
                *some = !fixes.is_empty();
            }
        });
    }

    fn fixable(&self, path: &Path, problem: &Problem) -> bool {
        self.problems.fixes.as_ref().is_some_and(|(p, place, some)| *some && p == path && *place == problem.at)
    }

    fn paint_problems(&mut self, p: &mut Painter<Hit>, body: Rect) {
        self.look_for_fixes();
        if self.problem_table() { self.paint_problem_table(p, body) } else { self.paint_problem_tree(p, body) }
    }

    /// The background and the color of a row of problems.
    fn problem_ink(&self, p: &mut Painter<Hit>, place: Rect, index: usize, odd: Option<&str>) -> Ink {
        let theme = &self.theme;
        let focused = self.focus == Focus::List(Area::Problems);
        let (on, chosen) = self.list(Area::Problems).map_or((false, false), |l| (l.focus == Some(index), l.chosen.contains(&index)));
        let mut ink = Ink::new(13.0, theme.color("foreground"));
        if on || chosen {
            let ground = match (chosen, focused) {
                (true, true) => "list.activeSelectionBackground",
                (true, false) => "list.inactiveSelectionBackground",
                (false, true) => "list.focusBackground",
                _ => "list.inactiveFocusBackground",
            };
            p.fill(place, theme.color(ground));
            if focused && chosen {
                ink = ink.color(theme.get("list.activeSelectionForeground").unwrap_or(ink.color));
            }
            if focused && on {
                let outline = theme.color("list.focusOutline");
                p.border(place, 0.0, p.hairline(), if chosen { theme.get("list.focusAndSelectionOutline").unwrap_or(outline) } else { outline });
            }
        } else if self.hovered(place) && self.menu.is_none() {
            p.fill(place, theme.color("list.hoverBackground"));
        } else if let Some(odd) = odd {
            p.fill(place, theme.color(odd));
        }
        ink
    }

    fn paint_problem_tree(&mut self, p: &mut Painter<Hit>, body: Rect) {
        const ROW: f32 = 22.0;
        let theme = self.theme.clone();
        let count = self.problems.rows.len();
        let list = self.list_mut(Area::Problems);
        list.tops.clear();
        list.row = Some(ROW);
        list.layout(count, body.h);
        let list = list.clone();
        p.region(body, Hit::Scroll(Area::Problems), Pointer::Default);
        let over = self.hovered(body);
        let rows = list.visible().map(|index| (index, list.rect(body, index), false));
        let above = self.sticky_rows(Area::Problems).into_iter().rev().map(|(index, top)| (index, Rect::new(body.x, body.y + top, body.w, ROW), true));
        p.clipped(body, |p| {
            for (index, place, sticky) in rows.chain(above) {
                if sticky {
                    self.paint_sticky_ground(p, Area::Problems, place);
                }
                let ink = self.problem_ink(p, place, index, None);
                let faint = ink.fade(0.7);
                match self.problems.rows[index] {
                    ProblemRow::File(at) => {
                        let (path, problems) = &self.problems.listed[at];
                        let hit = if sticky { Hit::Sticky(Area::Problems, index) } else { Hit::Row(Area::Problems, index) };
                        p.region_with(place, hit, Pointer::Hand, Some(path.display().to_string()));
                        let open = !self.problems.closed.contains(path);
                        let twistie = Rect::new(place.x + 11.0, place.y, 16.0, ROW);
                        p.icon(twistie, codicon(if open { "chevron-down" } else { "chevron-right" }), 16.0, theme.color("icon.foreground"));
                        p.region(twistie, Hit::Twistie(Area::Problems, index), Pointer::Hand);
                        if let Some(icon) = self.icons.file(path, &self.languages.detect(path, "")) {
                            super::paint_file_icon(p, Rect::new(place.x + 30.0, place.y, 16.0, ROW), &icon, 13.0, 1.0);
                        }
                        let mut x = place.x + 52.0;
                        let end = place.right() - 20.0 - badge_width(p, problems.len());
                        x += p.text_fit(Rect { x, w: (end - x).max(0.0), ..place }, &super::editors::file_name(path), ink);
                        let folder = path.parent().map(|f| self.relative(f)).filter(|f| f != ".").unwrap_or_default();
                        if !folder.is_empty() {
                            x += 5.9 + p.text_more(Rect { x: x + 5.9, w: (end - x - 5.9).max(0.0), ..place }, &folder, Ink::new(11.7, faint.color));
                        }
                        self.paint_badge_at(p, if place.w > 640.0 { x.min(end) } else { end } + 10.0, place, problems.len());
                    }
                    ProblemRow::Problem(at, number) => {
                        let (path, problems) = &self.problems.listed[at];
                        let problem = &problems[number];
                        p.region_with(place, Hit::Row(Area::Problems, index), Pointer::Hand, Some(problem.message.clone()));
                        if over {
                            p.vline(place.x + 16.0, place.y, ROW, theme.get("tree.inactiveIndentGuidesStroke").unwrap_or(theme.color("tree.indentGuidesStroke")));
                        }
                        let (mut icon, color) = severity_look(problem.severity);
                        let mut color = theme.color(color);
                        if self.fixable(path, problem) {
                            (icon, color) = ("lightbulb", ink.color);
                        }
                        p.icon(Rect::new(place.x + 48.0, place.y, 16.0, ROW), codicon(icon), 16.0, color);
                        let from = match (problem.source.is_empty(), problem.code.is_empty()) {
                            (_, true) => problem.source.clone(),
                            (_, false) => format!("{}({})", problem.source, problem.code),
                        };
                        let line = format!("[Ln {}, Col {}]", problem.at.0 + 1, problem.at.1 + 1);
                        let rest = p.measure(&line, faint.font) + 6.0 + if from.is_empty() { 0.0 } else { p.measure(&from, faint.font) + 6.0 };
                        let left = place.x + 70.0;
                        let room = (place.right() - 10.0 - left - rest).max(60.0);
                        let mut x = left + p.text_fit(Rect { x: left, w: room, ..place }, &problem.message.replace('\n', " "), ink);
                        for text in [&from, &line] {
                            if !text.is_empty() {
                                x += 6.0;
                                x += p.text_more(Rect { x, w: (place.right() - 9.0 - x).max(0.0), ..place }, text, faint);
                            }
                        }
                    }
                }
            }
        });
        let state = self.bar_state(body, &Area::Problems);
        list.paint_scrollbar(p, body, &theme, state, Hit::Scrollbar(Area::Problems));
        self.paint_tree_find(p, Area::Problems, body);
    }

    fn paint_problem_table(&mut self, p: &mut Painter<Hit>, body: Rect) {
        const ROW: f32 = 24.0;
        let theme = self.theme.clone();
        let count = self.problems.rows.len();
        // Weights of the columns, of which the first is as wide as an icon.
        let share = body.w / 8.0;
        let narrow = share.round().clamp(100.0, 300.0);
        let starts = [body.x, body.x + 36.0, body.x + 36.0 + narrow, body.x + 36.0 + narrow + (share * 4.0).round(), body.x + 36.0 + narrow + (share * 6.0).round()];
        let end = |at: usize| starts.get(at + 1).copied().unwrap_or(body.right());
        let head = Rect::new(body.x, body.y, body.w, ROW);
        let ink = Ink::new(13.0, theme.color("foreground"));
        for (at, name) in ["Code", "Message", "File", "Source"].into_iter().enumerate() {
            p.text_fit(Rect::new(starts[at + 1] + 10.0, head.y, end(at + 1) - starts[at + 1] - 10.0, ROW), name, ink);
        }
        let rows = Rect::new(body.x, head.bottom() + 1.0, body.w, (body.h - ROW - 1.0).max(0.0));
        let list = self.list_mut(Area::Problems);
        list.tops.clear();
        list.row = Some(ROW);
        list.layout(count, rows.h);
        let list = list.clone();
        p.region(rows, Hit::Scroll(Area::Problems), Pointer::Default);
        let over = self.hovered(rows);
        p.clipped(rows, |p| {
            for index in list.visible() {
                let ProblemRow::Problem(at, number) = self.problems.rows[index] else { continue };
                let place = list.rect(rows, index);
                let ink = self.problem_ink(p, place, index, (index % 2 == 1).then_some("tree.tableOddRowsBackground"));
                let (path, problems) = &self.problems.listed[at];
                let problem = &problems[number];
                p.region_with(place, Hit::Row(Area::Problems, index), Pointer::Hand, Some(problem.message.clone()));
                let (icon, color) = severity_look(problem.severity);
                p.icon(Rect::new(place.x + 10.0, place.y, 16.0, ROW), codicon(icon), 16.0, theme.color(color));
                let cell = |at: usize| Rect::new(starts[at] + 10.0, place.y, (end(at) - starts[at] - 14.0).max(0.0), ROW);
                let code = if problem.code.is_empty() { problem.source.clone() } else { format!("{}({})", problem.source, problem.code) };
                p.text_fit(cell(1), &code, ink);
                p.text_fit(cell(2), &problem.message.replace('\n', " "), ink);
                let file = cell(3);
                let width = p.text_fit(file, &self.relative(path), ink);
                p.text_fit(Rect { x: file.x + width + 6.0, w: (file.w - width - 6.0).max(0.0), ..file }, &format!("[Ln {}, Col {}]", problem.at.0 + 1, problem.at.1 + 1), ink.fade(0.7));
                p.text_fit(cell(4), &problem.source, ink);
            }
            if over && let Some(line) = theme.get("tree.tableColumnsBorder") {
                for x in &starts[1..] {
                    p.fill(Rect::new(*x, rows.y, 1.0, rows.h), line);
                }
            }
        });
        if over && let Some(line) = theme.get("tree.tableColumnsBorder") {
            p.hline(body.x, head.bottom(), body.w, line);
        }
        let state = self.bar_state(rows, &Area::Problems);
        list.paint_scrollbar(p, rows, &theme, state, Hit::Scrollbar(Area::Problems));
    }

    /// A number in a circle that begins at `x`.
    fn paint_badge_at(&self, p: &mut Painter<Hit>, x: f32, line: Rect, count: usize) {
        let ink = Ink::new(11.0, self.color("badge.foreground"));
        let text = count.to_string();
        let width = badge_width(p, count);
        let place = Rect::new(x, line.y + ((line.h - 18.0) / 2.0).round() + 1.0, width, 18.0);
        p.rounded(place, 9.0, self.color("badge.background"));
        p.text_center(place, &text, ink);
    }

    pub fn problem_depth(&self, index: usize) -> (usize, bool) {
        match self.problems.rows.get(index) {
            Some(ProblemRow::File(at)) => (0, self.problems.listed.get(*at).is_some_and(|(path, _)| !self.problems.closed.contains(path))),
            Some(ProblemRow::Problem(..)) => (usize::from(!self.problem_table()), false),
            None => (0, false),
        }
    }

    pub fn problem_row(&self, index: usize) -> Option<Row> {
        Some(match *self.problems.rows.get(index)? {
            ProblemRow::File(at) => {
                let (path, problems) = self.problems.listed.get(at)?;
                Row {
                    open: Some(!self.problems.closed.contains(path)),
                    icon: RowIcon::File(path.clone()),
                    description: path.parent().map(|p| self.relative(p)).filter(|f| f != ".").unwrap_or_default(),
                    count: Some(problems.len()),
                    tooltip: path.display().to_string(),
                    ..Row::new(0, super::editors::file_name(path))
                }
            }
            ProblemRow::Problem(at, number) => {
                let problem = self.problems.listed.get(at)?.1.get(number)?;
                let (icon, color) = severity_look(problem.severity);
                let code = if problem.code.is_empty() { String::new() } else { format!("({})", problem.code) };
                Row {
                    icon: RowIcon::Codicon(icon, Some(self.color(color))),
                    description: format!("{}{code} [Ln {}, Col {}]", problem.source, problem.at.0 + 1, problem.at.1 + 1),
                    tooltip: problem.message.clone(),
                    ..Row::new(1, problem.message.replace('\n', " "))
                }
            }
        })
    }

    /// What tells a row from others.
    pub fn problem_key(&self, index: usize) -> Option<(&Path, usize, (usize, usize), &str)> {
        let (at, number) = match *self.problems.rows.get(index)? {
            ProblemRow::File(at) => (at, None),
            ProblemRow::Problem(at, number) => (at, Some(number)),
        };
        let (path, problems) = self.problems.listed.get(at)?;
        let Some(number) = number else { return Some((path, 0, (0, 0), "")) };
        let problem = problems.get(number)?;
        // The same words can be said twice of one place.
        let twin = problems[..number].iter().filter(|p| p.at == problem.at && p.message == problem.message).count();
        Some((path, twin + 1, problem.at, &problem.message))
    }

    pub fn close_problems(&mut self) {
        self.problems.closed = self.problems.files.keys().cloned().collect();
        self.problems_changed();
    }

    pub fn toggle_problem(&mut self, index: usize) {
        if let Some(ProblemRow::File(at)) = self.problems.rows.get(index) {
            let path = self.problems.listed[*at].0.clone();
            if !self.problems.closed.remove(&path) {
                self.problems.closed.insert(path);
            }
            self.problems_changed();
        }
    }

    pub fn open_problem(&mut self, index: usize, how: Opened) {
        let Some(ProblemRow::Problem(at, number)) = self.problems.rows.get(index) else { return };
        let (path, problems) = &self.problems.listed[*at];
        let problem = &problems[*number];
        let show = Show { at: Some(problem.at), until: Some(problem.until), ..how.show() };
        let path = path.clone();
        self.open_from_list(&path, show);
    }

    pub fn problem_menu(&mut self, index: usize) -> Vec<Entry> {
        let Some(ProblemRow::Problem(at, number)) = self.problems.rows.get(index) else { return Vec::new() };
        let (path, problems) = &self.problems.listed[*at];
        let problem = problems[*number].clone();
        let message = problem.message.clone();
        let line = problem_text(path, &problem);
        self.problem_entries(line, message, Vec::new())
    }

    // The panel as a whole.

    pub fn show_panel(&mut self, view: PanelView, focus: bool) {
        if view == PanelView::Terminal {
            return self.show_terminal_panel(focus);
        }
        self.reveal_view(view);
        if focus {
            self.focus = match view {
                PanelView::Problems => Focus::List(Area::Problems),
                PanelView::Output => Focus::Output,
                PanelView::Terminal => Focus::Terminal,
            };
            if view == PanelView::Problems && self.list(Area::Problems).is_none_or(|l| l.focus.is_none()) {
                self.list_mut(Area::Problems).count = self.problems.rows.len();
                let first = self.problems.rows.iter().take(2).position(|r| matches!(r, ProblemRow::Problem(..))).unwrap_or(0);
                self.list_mut(Area::Problems).focus_on(first);
            }
        }
    }

    /// The panel comes into sight, as large as the settings want it then.
    pub fn open_panel(&mut self) {
        if !self.panel.visible {
            match self.config.str("workbench.panel.opensMaximized") {
                "always" if self.panel_maximizes() => self.panel.maximized = true,
                "never" => self.panel.maximized = false,
                _ => {}
            }
        }
        self.panel.visible = true;
    }

    /// Only where nothing else is beside the editors above it can it take their place.
    pub fn panel_maximizes(&self) -> bool {
        self.parts.alignment == "center" || matches!(self.panel_side(), Side::Left | Side::Right)
    }

    pub fn hide_panel(&mut self) {
        self.hide_part(Part::Panel);
    }

    /// Runs a command of the panel. False when `id` is not one.
    pub fn panel_command(&mut self, id: &str) -> bool {
        if self.output_command(id) {
            return true;
        }
        let toggle = |app: &mut App, view: PanelView| {
            match app.parts.part_of(view.into()).filter(|_| app.shows(view)) {
                Some(part) => app.hide_part(part),
                None => app.show_panel(view, true),
            }
        };
        match id {
            "workbench.action.togglePanel" => {
                if self.panel.visible { self.hide_panel() } else { self.show_part(Part::Panel, true) }
            }
            "workbench.action.closePanel" => self.hide_panel(),
            "workbench.action.focusPanel" => self.show_part(Part::Panel, true),
            "workbench.action.toggleMaximizedPanel" => {
                if !self.panel_maximizes() {
                    self.warn("Maximizing the panel is only supported when it is center aligned.");
                    return true;
                }
                self.panel.maximized = !(self.panel.maximized && self.panel.visible);
                self.panel.visible = true;
            }
            "workbench.action.positionPanelLeft" | "workbench.action.positionPanelRight" | "workbench.action.positionPanelBottom" | "workbench.action.positionPanelTop" => {
                let place = id.trim_start_matches("workbench.action.positionPanel").to_lowercase();
                self.write_setting("workbench.panel.defaultLocation", serde_json::json!(place));
                self.panel.visible = true;
            }
            "workbench.actions.view.problems" => toggle(self, PanelView::Problems),
            "workbench.action.problems.focus" | "workbench.panel.markers.view.focus" => self.show_panel(PanelView::Problems, true),
            "workbench.action.output.toggleOutput" => toggle(self, PanelView::Output),
            "ttycode.panel.more" => {
                let entries = self.panel.left_out.iter().map(|v| Entry::command(self, &v.title(), v.command())).collect();
                self.open_menu(super::popups::Menu::new((self.mouse.0, self.mouse.1 + 2.0), entries));
            }
            "problems.action.focusFilter" => self.focus = Focus::Field(FieldId::Problems),
            "ttycode.problems.filters" => self.problem_filters(),
            "ttycode.problems.table" | "workbench.actions.table.workbench.panel.markers.view.viewAsTree" | "workbench.actions.table.workbench.panel.markers.view.viewAsTable" => {
                self.problems.table = Some(!self.problem_table());
                self.problems_changed();
            }
            "problems.action.copy" | "problems.action.copyMessage" => {
                let focus = self.list(Area::Problems).and_then(|l| l.focus);
                let Some(ProblemRow::Problem(at, number)) = focus.and_then(|f| self.problems.rows.get(f)) else { return true };
                let (path, problems) = &self.problems.listed[*at];
                let text = if id.ends_with("Message") { problems[*number].message.clone() } else { problem_text(path, &problems[*number]) };
                self.clipboard.write_text(&text);
            }
            "problems.action.showQuickFixes" => {
                if let Some(focus) = self.list(Area::Problems).and_then(|l| l.focus) {
                    self.open_problem(focus, Opened::Fully);
                    self.run("editor.action.quickFix");
                }
            }
            "problems.action.open" | "problems.action.openToSide" => {
                if let Some(focus) = self.list(Area::Problems).and_then(|l| l.focus) {
                    self.open_problem(focus, if id.ends_with("Side") { Opened::Beside } else { Opened::Fully });
                }
            }
            "problems.action.focusProblemsFromFilter" => self.focus = Focus::List(Area::Problems),
            "problems.action.clearFilterText" => {
                self.problems.filter.set("");
                self.problems_changed();
            }
            "ttycode.problems.collapse" => self.list_command_of(Area::Problems, "list.collapseAll"),
            _ => return false,
        }
        true
    }

    /// Which side of the editors the panel is on.
    pub fn panel_side(&self) -> Side {
        match self.config.str("workbench.panel.defaultLocation") {
            "left" => Side::Left,
            "right" => Side::Right,
            "top" => Side::Up,
            _ => Side::Down,
        }
    }

    pub fn paint_panel(&mut self, p: &mut Painter<Hit>) {
        let rect = self.layout.panel;
        let theme = self.theme.clone();
        p.fill(rect, theme.color("panel.background"));
        p.region(rect, Hit::Nothing, Pointer::Default);
        if let Some(border) = theme.get("panel.border") {
            // On the side the editors are.
            match self.panel_side() {
                Side::Down => p.hline(rect.x, rect.y, rect.w, border),
                Side::Up => p.hline(rect.x, rect.bottom() - 1.0, rect.w, border),
                Side::Right => p.vline(rect.x, rect.y, rect.h, border),
                Side::Left => p.vline(rect.right() - 1.0, rect.y, rect.h, border),
            }
        }
        let head = Rect::new(rect.x, rect.y + 1.0, rect.w, 35.0);
        p.region(head, Hit::PanelTitle, Pointer::Default);
        let x = self.paint_view_names(p, head, Part::Panel);
        self.paint_panel_actions(p, head, x);
        // The line beside the editors stays.
        let (left, line) = match self.panel_side() {
            Side::Right => (1.0, 1.0),
            Side::Left => (0.0, 1.0),
            _ => (0.0, 0.0),
        };
        let body = Rect::new(rect.x + left, head.bottom() - 1.0, rect.w - line, (rect.bottom() - head.bottom() + 1.0).max(0.0));
        let now = self.view_now(Part::Panel);
        p.clipped(body, |p| self.paint_view(p, now, body));
    }

    /// What one of the views that are in the panel at first shows.
    pub fn paint_panel_view(&mut self, p: &mut Painter<Hit>, view: PanelView, mut body: Rect) {
        if view != PanelView::Terminal && self.filter_in_body() {
            let place = Rect::new(body.x + 20.0, body.y + 10.0, (body.w - 40.0).max(0.0), 24.0);
            if view == PanelView::Problems { self.paint_problem_filter(p, place) } else { self.paint_output_filter(p, place) }
            body = Rect::new(body.x, body.y + 44.0, body.w, body.h - 44.0);
        }
        match view {
            PanelView::Problems if self.problems.rows.is_empty() => {
                let filtered = !self.problems.filter.is_empty() && !self.problems.files.is_empty();
                let text = if filtered { "No results found with provided filter criteria." } else { "No problems have been detected in the workspace." };
                p.text_fit(Rect::new(body.x + 20.0, body.y, body.w - 40.0, 22.0), text, Ink::new(13.0, self.color("foreground")));
            }
            PanelView::Problems => self.paint_problems(p, body),
            PanelView::Output => self.paint_output(p, body),
            PanelView::Terminal => self.paint_terminals(p, body),
        }
    }

    fn paint_panel_actions(&mut self, p: &mut Painter<Hit>, head: Rect, from: f32) {
        let theme = self.theme.clone();
        let ink = theme.color("icon.foreground");
        let y = head.y + 6.0;
        let mut x = head.right() - 34.0;
        let maximized = self.panel.maximized;
        self.paint_action(p, Rect::new(x, y, 22.0, 22.0), "close", ink, &self.hint("Hide Panel", "workbench.action.togglePanel"), Hit::command("workbench.action.closePanel"));
        if self.panel_maximizes() {
            x -= 26.0;
            self.paint_action(p, Rect::new(x, y, 22.0, 22.0), if maximized { "screen-normal" } else { "screen-full" }, ink, if maximized { "Restore Panel Size" } else { "Maximize Panel Size" }, Hit::command("workbench.action.toggleMaximizedPanel"));
        }
        let Some(view) = self.view_now(Part::Panel) else { return };
        x -= 9.0;
        p.vline(x, y + 3.0, 16.0, theme.color("disabledForeground"));
        self.paint_view_actions(p, view, (x - 30.0, y), from);
    }

    /// A narrow panel has the filter of a view above what it shows, not in its title.
    pub(super) fn filter_in_body(&self) -> bool {
        self.layout.panel.w < 600.0 && self.layout.panel.h > 135.0
    }

    fn paint_problem_filter(&mut self, p: &mut Painter<Hit>, place: Rect) {
        let theme = self.theme.clone();
        let look = Look { placeholder: "Filter (e.g. text, **/*.ts, !**/node_modules/**)", focused: self.focus == Focus::Field(FieldId::Problems), size: 12.0, invalid: false, right: 18.0, letters: super::field::Letters::Own };
        self.problems.filter.paint(p, place, &theme, look, Hit::Field(FieldId::Problems));
        let filtered = !self.problems.without.is_empty() || self.problems.active_only;
        self.paint_action(p, Rect::new(place.right() - 24.0, place.y + 2.0, 20.0, 20.0), if filtered { "filter-filled" } else { "filter" }, theme.color("icon.foreground"), "More Filters...", Hit::command("ttycode.problems.filters"));
    }

    /// The buttons of a view, from the right one on to the left, not beyond `from`.
    pub fn paint_view_actions(&mut self, p: &mut Painter<Hit>, view: Container, (mut x, y): (f32, f32), from: f32) {
        let theme = self.theme.clone();
        let ink = theme.color("icon.foreground");
        let view = match view {
            Container::Panel(view) => view,
            other => return self.paint_viewlet_actions(p, other, (x, y)),
        };
        match view {
            PanelView::Terminal => self.paint_terminal_title(p, x, y, from),
            PanelView::Output => self.paint_output_title(p, x, y, from),
            PanelView::Problems => {
                let table = self.problem_table();
                self.paint_action(p, Rect::new(x, y, 22.0, 22.0), if table { "list-tree" } else { "list-flat" }, ink, if table { "View as Tree" } else { "View as Table" }, Hit::command("ttycode.problems.table"));
                if !table {
                    x -= 26.0;
                    self.paint_action(p, Rect::new(x, y, 22.0, 22.0), "collapse-all", ink, "Collapse All", Hit::command("ttycode.problems.collapse"));
                }
                let width = (x - from - 20.0).clamp(0.0, 200.0);
                if width > 60.0 && !self.filter_in_body() {
                    self.paint_problem_filter(p, Rect::new(x - width - 4.0, y, width, 24.0));
                }
            }
        }
    }

    /// Runs a command line in a terminal of its own that stays when it is done.
    pub fn run_task(&mut self, name: &str, line: &str, folder: PathBuf, then: impl FnOnce(&mut App, i32) + 'static) {
        self.terminals.all.iter().filter(|t| t.ended.is_some() && t.name.as_deref() == Some(name)).map(|t| t.id).collect::<Vec<_>>().into_iter().for_each(|id| self.kill_terminal(id));
        let launch = Launch {
            program: Some(("/bin/sh".into(), vec!["-c".into(), line.to_string()])),
            folder: Some(folder),
            name: Some(name.to_string()),
            keep: true,
            task: true,
            intro: format!("{}\r\n", super::terminal::note(&format!("Executing task: {line}")).trim_start_matches("\r\n")),
            outro: super::terminal::note("Terminal will be reused by tasks, press any key to close it."),
            then: Some(Box::new(then)),
            ..Launch::default()
        };
        self.new_terminal(launch, Spot::Panel);
        self.show_terminal_panel(false);
    }
}

/// How wide the circle around a number is.
fn badge_width(p: &Painter<Hit>, count: usize) -> f32 {
    (p.measure(&count.to_string(), crate::gfx::ui(11.0)) + 10.0).max(18.0)
}

pub fn capitalize(title: &str) -> String {
    let mut chars = title.chars();
    chars.next().map(|c| c.to_string() + &chars.as_str().to_lowercase()).unwrap_or_default()
}
