//! Paints the groups of editors: tabs, breadcrumbs and what the active tab shows.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::fileicons::Icon;
use super::groups::{Content, GroupId, Tab};
use super::{App, Area, Focus, Hit, code};
use crate::editor::Document;
use crate::editor::document::{Origin, Severity};
use crate::gfx::{Color, Ink, Painter, Pointer, Rect};

const CRUMBS: f32 = 22.0;

impl App {
    /// What a document is called: as its file, unless the settings have another name for that.
    pub fn document_name(&self, document: &crate::editor::Document) -> String {
        match &document.origin {
            Origin::File(path) | Origin::New(path) => self.path_name(path),
            Origin::Untitled(_) if self.config.str("workbench.editor.untitled.labelFormat") != "name" => {
                super::labels::from_first_line(&document.buffer.line(0)).unwrap_or_else(|| document.name())
            }
            _ => document.name(),
        }
    }

    /// The name of a file as tabs have it.
    fn path_name(&self, path: &Path) -> String {
        let patterns = self.config.get("workbench.editor.customLabels.patterns");
        let some = patterns.as_object().is_some_and(|p| !p.is_empty()) && self.config.bool("workbench.editor.customLabels.enabled");
        let custom = || {
            let around = self.folders.iter().find(|f| path.starts_with(f)).and_then(|f| f.parent());
            let relative = around.and_then(|f| path.strip_prefix(f).ok()).unwrap_or(path);
            super::labels::custom(patterns, path, &relative.to_string_lossy())
        };
        some.then(custom).flatten().unwrap_or_else(|| file_name(path))
    }

    /// What a tab is called.
    pub fn tab_name(&self, tab: &Tab) -> String {
        match &tab.content {
            Content::Code(view) => self.documents.get(&view.document).map(|d| self.document_name(d)).unwrap_or_default(),
            Content::Diff(diff) => diff.title.clone(),
            Content::Multi(multi) => multi.title(),
            Content::Image(view) => self.path_name(&view.path),
            Content::Binary(path) => self.path_name(path),
            Content::Terminal(id) => self.terminals.get(*id).map(|t| self.terminal_label(t)).unwrap_or_default(),
            Content::Settings(_) => "Settings".into(),
            Content::Keybindings(_) => "Keyboard Shortcuts".into(),
            Content::Extension(details) => format!("Extension: {}", details.entry.name),
            Content::Found(page) => App::search_page_name(page),
            Content::Markdown(preview) => format!("Preview {}", self.documents.get(&preview.document).map(|d| d.name()).unwrap_or_default()),
        }
    }

    /// The file a tab is about.
    pub fn tab_path(&self, tab: &Tab) -> Option<PathBuf> {
        match &tab.content {
            Content::Code(view) => self.documents.get(&view.document)?.path().map(Path::to_path_buf),
            // Texts made up for a comparison stand for no file.
            Content::Diff(diff) => self.documents.get(&diff.view.document).filter(|d| d.path().is_some() || self.scm.versions.contains_key(&d.id))?.place().map(Path::to_path_buf),
            Content::Image(view) => Some(view.path.clone()),
            Content::Binary(path) => Some(path.clone()),
            _ => None,
        }
    }

    pub fn tab_dirty(&self, tab: &Tab) -> bool {
        tab.documents().iter().any(|id| self.documents.get(id).is_some_and(|d| d.is_dirty()))
    }

    pub fn tab_icon(&self, tab: &Tab) -> Option<Icon> {
        let ink = self.color("icon.foreground");
        let named = |name: &str| super::fileicons::own(name, ink);
        match &tab.content {
            Content::Settings(_) => named("gear"),
            Content::Keybindings(_) => named("keyboard"),
            Content::Extension(_) => named("extensions"),
            Content::Markdown(_) => named("open-preview"),
            Content::Found(_) => named("search"),
            Content::Terminal(id) => self.terminals.get(*id).and_then(|t| super::fileicons::own(t.icon(), self.terminal_tint(t))),
            Content::Multi(_) => super::fileicons::own("diff-multiple", self.color("tab.activeForeground")),
            Content::Code(view) => {
                let document = self.documents.get(&view.document)?;
                let path = match &document.origin {
                    Origin::File(path) | Origin::New(path) | Origin::Virtual { path, .. } => path.clone(),
                    Origin::Untitled(_) => PathBuf::from(document.name()),
                };
                self.icons.file(&path, &document.language)
            }
            Content::Diff(diff) => self.documents.get(&diff.view.document)?.place().and_then(|p| self.icons.file(p, &self.languages.detect(p, ""))),
            _ => self.tab_path(tab).and_then(|p| self.icons.file(&p, &self.languages.detect(&p, ""))),
        }
    }

    /// The letter and color that tell the state of a file: what git says of it, and its problems.
    pub fn file_decoration(&self, path: &Path, is_dir: bool) -> Option<(String, Color)> {
        let mut worst: Option<Severity> = None;
        let mut count = 0;
        for (own, problems) in self.problems.files.range(path.to_path_buf()..) {
            if !own.starts_with(path) {
                break;
            }
            for problem in problems.iter().filter(|d| d.severity <= Severity::Warning) {
                if worst.is_none_or(|w| problem.severity < w) {
                    worst = Some(problem.severity);
                    count = 0;
                }
                count += usize::from(worst == Some(problem.severity));
            }
        }
        let git = self.git_decoration(path, is_dir);
        let Some(worst) = worst.filter(|_| self.config.bool("problems.decorations.enabled")) else { return git };
        let color = self.color(if worst == Severity::Error { "list.errorForeground" } else { "list.warningForeground" });
        let mut letters = if count > 9 { "9+".to_string() } else { count.to_string() };
        if let Some((letter, _)) = git.filter(|(l, _)| !l.is_empty() && !is_dir) {
            letters = format!("{letters}, {letter}");
        }
        Some((letters, color))
    }

    /// The same in words: its problems first, then what git says.
    pub fn file_states(&self, path: &Path) -> Vec<String> {
        let mut out = Vec::new();
        let problems = self.problems.files.get(path).map_or(0, |all| all.iter().filter(|p| p.severity <= Severity::Warning).count());
        match problems {
            _ if !self.config.bool("problems.decorations.enabled") => {}
            0 => {}
            1 => out.push("1 problem in this file".to_string()),
            many => out.push(format!("{many} problems in this file")),
        }
        if self.config.bool("git.decorations.enabled")
            && let Some((group, status)) = self.scm.of(path).and_then(|r| self.scm.repositories.get(r)).and_then(|r| r.state.files.get(path))
        {
            out.push(status.describe(*group == crate::git::Group::Index));
        }
        out
    }

    /// What git has to say of a file or folder.
    fn git_decoration(&self, path: &Path, is_dir: bool) -> Option<(String, Color)> {
        if !self.config.bool("git.decorations.enabled") {
            return None;
        }
        let repository = &self.scm.repositories.get(self.scm.of(path)?)?.state;
        let known = if is_dir { repository.folders.get(path) } else { repository.files.get(path) };
        if let Some((group, status)) = known {
            let color = self.color(status.color(*group == crate::git::Group::Index));
            return Some((status.letter().to_string(), color));
        }
        repository.is_ignored(path).then(|| (String::new(), self.color("gitDecoration.ignoredResourceForeground")))
    }

    pub fn paint_editors(&mut self, p: &mut Painter<Hit>) {
        if self.maximized.is_some_and(|id| id != self.active_group) {
            // Going to another group brings all of them back.
            self.maximized = None;
        }
        self.follow_group();
        let (places, dividers) = self.group_places();
        for (id, rect) in places {
            if let Some(group) = self.group_by_id(id) {
                group.rect = rect;
            }
            p.clipped(rect, |p| self.paint_group(p, id, rect));
        }
        for divider in dividers {
            let r = divider.rect;
            let color = self.color("editorGroup.border");
            if divider.stacked { p.hline(r.x, r.y, r.w, color) } else { p.vline(r.x, r.y, r.h, color) }
        }
    }

    fn paint_group(&mut self, p: &mut Painter<Hit>, id: GroupId, rect: Rect) {
        let empty = self.groups.iter().find(|g| g.id == id).is_none_or(|g| g.tabs.is_empty());
        if empty {
            if let Some(color) = self.theme.get("editorGroup.emptyBackground").or(self.theme.get("editor.background")) {
                p.fill(rect, color);
            }
            p.region(rect, Hit::Group(id), Pointer::Default);
            return;
        }
        let shown = self.tabs_shown().to_string();
        let bars = match shown.as_str() {
            "none" => 0.0,
            "single" => self.paint_single_tab(p, id, rect),
            _ => self.paint_tabs(p, id, rect),
        };
        let Some(at) = self.groups.iter().position(|g| g.id == id) else { return };
        self.groups[at].bars = bars;
        let mut top = rect.y + bars;
        if shown != "single" && self.config.bool("breadcrumbs.enabled") && self.has_crumbs(id) {
            // In light themes a line below it takes a pixel more.
            let height = CRUMBS + if self.theme.kind == crate::theme::Kind::Light { 1.0 } else { 0.0 };
            self.paint_crumbs(p, id, Rect::new(rect.x, top, rect.w, height));
            top += height;
        }
        let body = Rect::new(rect.x, top, rect.w, rect.bottom() - top);
        let index = self.groups[at].active;
        // The tab is taken out while it is painted, so that painting can use the application.
        let Some(tab) = self.groups[at].tabs.get_mut(index) else { return };
        let content = std::mem::replace(&mut tab.content, Content::Binary(PathBuf::new()));
        let content = match content {
            Content::Code(mut view) => {
                self.paint_code(p, id, body, &mut view);
                Content::Code(view)
            }
            Content::Diff(mut diff) => {
                self.paint_diff(p, id, body, &mut diff);
                Content::Diff(diff)
            }
            Content::Multi(mut multi) => {
                self.paint_multi(p, id, body, &mut multi);
                Content::Multi(multi)
            }
            Content::Image(mut view) => {
                self.paint_image(p, id, body, &mut view);
                Content::Image(view)
            }
            Content::Settings(mut view) => {
                self.paint_settings(p, id, body, &mut view);
                Content::Settings(view)
            }
            Content::Keybindings(mut view) => {
                self.paint_keybindings(p, id, body, &mut view);
                Content::Keybindings(view)
            }
            Content::Extension(mut details) => {
                self.paint_extension(p, id, body, &mut details);
                Content::Extension(details)
            }
            Content::Markdown(mut preview) => {
                self.paint_markdown(p, id, body, &mut preview);
                Content::Markdown(preview)
            }
            Content::Found(mut page) => {
                self.paint_search_page(p, id, body, &mut page);
                Content::Found(page)
            }
            Content::Terminal(id) => {
                p.region(body, Hit::Group(self.groups[at].id), Pointer::Default);
                p.clipped(body, |p| self.paint_terminal_tab(p, id, body));
                Content::Terminal(id)
            }
            Content::Binary(path) => {
                p.fill(body, self.color("editor.background"));
                p.region(body, Hit::Group(id), Pointer::Default);
                let ink = Ink::new(13.0, self.color("editor.foreground"));
                p.text_center(
                    Rect::new(body.x + 20.0, body.y + body.h * 0.4, body.w - 40.0, 20.0),
                    "The file is not displayed in the text editor because it is either binary or uses an unsupported text encoding.",
                    ink,
                );
                Content::Binary(path)
            }
        };
        if let Some(tab) = self.groups[at].tabs.get_mut(index) {
            tab.content = content;
        }
    }

    /// The places of the name at the cursor. They are there as long as the keyboard is in the editor,
    /// or in a box that belongs to it.
    pub fn occurrences_in(&self, document: &Document, active: bool) -> Rc<[(Range<usize>, code::Mention)]> {
        let here = active && matches!(self.focus, Focus::Editor | Focus::Find | Focus::Replace | Focus::Hover | Focus::Field(super::FieldId::Rename));
        let known = self.services.occurrences.as_ref().filter(|(of, version, _)| here && *of == document.id && *version == document.buffer.version);
        known.map_or_else(|| Rc::from([]), |(.., places)| places.clone())
    }

    fn paint_code(&mut self, p: &mut Painter<Hit>, id: GroupId, body: Rect, view: &mut crate::editor::View) {
        let Some(mut document) = self.documents.remove(&view.document) else { return };
        let active = self.active_group == id;
        let theme = self.theme.clone();
        let find = active && self.find.open;
        let matches = if find { self.find.matches(&document) } else { self.searched_in(&document) };
        let scrollbar = self.bar_state(body, &Area::Editor(id));
        let caret = self.caret_shows();
        view.map.spacers = self.spacers(id, view, &document);
        let occurrences = self.occurrences_in(&document, active);
        let conflicts = self.conflicts_in(&document);
        view.map.gaps = self.lens_room(view, &document);
        // What is in sight stays put when the find box opens or closes; at the very top the text moves down.
        let room = if find && self.config.bool("editor.find.addExtraSpaceOnTop") { self.find.height() } else { 0.0 };
        if room != view.room {
            if view.scroll_y > 0.0 {
                view.scroll_y = (view.scroll_y + room - view.room).max(0.0);
            }
            view.room = room;
        }
        let context = code::Context {
            theme: &theme,
            config: &self.config,
            focused: active && self.focus == Focus::Editor && self.window_focused,
            caret,
            mouse: if self.menu.is_some() || self.dialog.is_some() { (-1.0, -1.0) } else { self.mouse },
            scrollbar,
            matches: &matches,
            current_match: if find { self.find.current } else { None },
            references: &occurrences,
            about: self.hover_range(document.id),
            alike: (self.find.options.case, self.find.options.word),
            plain: false,
            line_colors: &|line| super::conflicts::line_color(&conflicts, &theme, line),
            text_colors: &code::no_text_colors,
            numbers: None,
            hatched: false,
            among: false,
            conflicts: &conflicts,
            tight: false,
            back: None,
            marks: None,
            results: None,
        };
        // Looking for colors in long texts waits until nobody types.
        if document.buffer.len() < 200_000 || self.last_key.elapsed().as_millis() > 600 && document.buffer.len() < 4 << 20 {
            document.find_colors(self.config.bool("editor.colorDecorators"));
        }
        let geometry = code::paint(p, body, view, &mut document, &context, |spot| Hit::Code(id, spot));
        self.paint_lenses(p, id, view, &document, &geometry);
        self.paint_bulb(p, view, &document, &geometry);
        self.paint_zone(p, id, view, &mut document, &geometry);
        self.coloring |= !document.highlighter.done();
        if document.buffer.is_empty() && matches!(document.origin, Origin::Untitled(_)) && document.language == "plaintext" {
            self.paint_empty_hint(p, view, &geometry);
        }
        self.documents.insert(view.document, document);
        self.geometries.insert(id, geometry);
        if active {
            if self.find.open {
                self.paint_find(p, body);
            }
        }
    }

    /// Says in an empty text what can be done with it.
    fn paint_empty_hint(&self, p: &mut Painter<Hit>, view: &crate::editor::View, geometry: &code::Geometry) {
        if self.config.str("workbench.editor.empty.hint") == "hidden" {
            return;
        }
        let size = self.config.number("editor.fontSize") as f32;
        let font = crate::gfx::editor_font(size).italic();
        let (faint, link) = (Ink { font, color: self.color("input.placeholderForeground") }, Ink { font, color: self.color("textLink.foreground") });
        let keys = self.keymap.label("workbench.action.editor.changeLanguageMode").map(|k| format!(" ({k})")).unwrap_or_default();
        let parts = [
            ("Select a language".to_string(), Some("workbench.action.editor.changeLanguageMode")),
            (format!("{keys} to get started. Start typing to dismiss or "), None),
            ("don't show".into(), Some("ttycode.hideEmptyHint")),
            (" this again.".into(), None),
        ];
        let y = geometry.row_y(view, 0);
        let mut x = geometry.text_x + 4.0;
        p.clipped(geometry.rect, |p| {
            for (text, command) in parts {
                let place = Rect::new(x, y, p.measure(&text, font), geometry.line_height);
                p.text(place, &text, if command.is_some() { link } else { faint });
                if let Some(command) = command {
                    p.region(place, Hit::command(command), Pointer::Hand);
                }
                x += place.w;
            }
        });
    }

    /// Where the text cursor was painted.
    pub fn caret_place(&self) -> Option<Rect> {
        let geometry = self.geometries.get(&self.active_group)?;
        let (view, document) = self.active()?;
        let (row, cell) = view.cell_of(&document.buffer, document.buffer.position(view.head()), document.indent.tab);
        let cell = cell + code::hints_before(document, &self.config, view.head());
        Some(Rect::new(geometry.text_x + cell as f32 * geometry.cell - view.scroll_x, geometry.row_y(view, row), 2.0, geometry.line_height))
    }

    /// Whether the text cursor is in the visible half of its blinking.
    pub fn caret_shows(&mut self) -> bool {
        if self.config.str("editor.cursorBlinking") == "solid" || !self.window_focused {
            return true;
        }
        let since = self.last_key.elapsed().as_millis() as u64;
        let half = 530;
        self.wake_in(std::time::Duration::from_millis(half - since % half));
        (since / half).is_multiple_of(2)
    }

    /// The path of a file for a tooltip.
    pub fn files_label(&self, path: &Path) -> String {
        if self.files.is_remote() { path.display().to_string() } else { crate::paths::tildify(path) }
    }

    /// Whether git lists a file among what changed.
    pub fn known_to_git(&self, path: &Path) -> bool {
        self.scm.of(path).and_then(|r| self.scm.repositories.get(r)).is_some_and(|r| r.state.files.contains_key(path))
    }

    /// Whether git has something to say of a file that could be shown as a difference.
    pub fn changed_in_git(&self, path: &Path) -> bool {
        self.scm.of(path).and_then(|r| self.scm.repositories.get(r)).is_some_and(|r| r.state.files.get(path).is_some_and(|(group, _)| *group != crate::git::Group::Untracked))
    }
}

pub fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}
