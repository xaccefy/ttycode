//! What opens between the lines of an editor: a look at other places in the code, a problem, or
//! what changed since the last commit.

use std::ops::Range;
use std::rc::Rc;

use super::groups::GroupId;
use super::panel::severity_look;
use super::{App, Area, Focus, Hit, code};
use crate::editor::document::{Diagnostic, Severity};
use crate::editor::lines::{Gap, Spacer};
use crate::editor::view::Reveal;
use crate::editor::{DocumentId, View};
use crate::gfx::{Color, Ink, Painter, Pointer, Rect, editor_font, icons::codicon};
use crate::text::diff::Hunk;
use crate::text::{Selection, Selections};

pub enum What {
    /// The list of `references`, with a preview of the one in focus.
    Peek { view: Option<View>, shown: Option<usize>, range: Range<usize> },
    Problem(Box<Diagnostic>),
    /// A change against what git has: its number among all of them, the text before, and where the
    /// text is scrolled to in the box.
    Change { index: usize, count: usize, hunk: Hunk, old: DocumentId, view: Box<View>, found: super::diff::Compared },
}

pub struct Zone {
    pub group: GroupId,
    pub document: DocumentId,
    /// A place in the line it opens below.
    pub at: usize,
    pub rows: usize,
    pub what: What,
}

impl App {
    pub fn close_zone(&mut self) {
        let Some(zone) = self.zone.take() else { return };
        match zone.what {
            What::Peek { view: Some(view), .. } => self.release_document(view.document),
            What::Change { old, .. } => self.release_document(old),
            _ => {}
        }
        if self.focus == Focus::List(Area::References) {
            self.focus_editor();
        }
    }

    /// Lets go of a document that was opened to be looked at.
    pub fn release_document(&mut self, id: DocumentId) {
        if self.documents.get(&id).is_some_and(|d| d.viewers == 0 && !d.is_dirty()) {
            self.forget_document(id);
            self.documents.remove(&id);
        }
    }

    /// Opens the list of references below the cursor.
    pub fn open_peek(&mut self) {
        self.close_zone();
        let Some((view, document)) = self.active() else { return };
        let (id, at) = (document.id, view.head());
        let zone = Zone { group: self.active_group, document: id, at, rows: 18, what: What::Peek { view: None, shown: None, range: 0..0 } };
        self.zone = Some(zone);
        self.focus = Focus::List(Area::References);
        self.reveal_zone();
    }

    /// Scrolls so that the zone is in sight.
    fn reveal_zone(&mut self) {
        let Some(zone) = &self.zone else { return };
        let (rows, at) = (zone.rows as f32, zone.at);
        if let Some((view, document)) = self.active_mut() {
            let row = view.map.row_of(document.buffer.position(at)) as f32;
            let line = view.metrics.line_height;
            let need = (row + rows + 2.0) * line - view.metrics.height;
            view.scroll_y = view.scroll_y.max(need).min(row * line).max(0.0);
        }
    }

    pub fn show_problem(&mut self, problem: Diagnostic) {
        self.close_zone();
        let Some((_, document)) = self.active() else { return };
        let id = document.id;
        let rows = 3 + problem.message.lines().count().clamp(1, 12);
        self.zone = Some(Zone { group: self.active_group, document: id, at: problem.range.start, rows, what: What::Problem(Box::new(problem)) });
        self.reveal_zone();
    }

    /// Shows the change at the cursor, or the one after it.
    pub fn show_change(&mut self, line: Option<usize>, step: isize) {
        let showing = match &self.zone {
            Some(Zone { what: What::Change { index, .. }, .. }) => Some(*index),
            _ => None,
        };
        let Some((view, document)) = self.active_mut() else { return };
        let hunks = document.changed_lines();
        if hunks.is_empty() {
            return;
        }
        let here = line.unwrap_or_else(|| document.buffer.line_of(view.head()));
        let count = hunks.len();
        let index = match showing {
            Some(index) if line.is_none() => (index as isize + step).rem_euclid(count as isize) as usize,
            _ => hunks.iter().position(|h| h.new.start <= here && here < h.new.end.max(h.new.start + 1)).or_else(|| if step < 0 { hunks.iter().rposition(|h| h.new.start < here) } else { hunks.iter().position(|h| h.new.start >= here) }).unwrap_or(0),
        };
        let hunk = hunks[index].clone();
        let last = hunk.new.end.max(hunk.new.start + 1) - 1;
        let at = document.buffer.line_start(last.min(document.buffer.line_count() - 1));
        let id = document.id;
        let base = document.base.clone().unwrap_or_else(|| Rc::from(""));
        let path = document.path().map(std::path::Path::to_path_buf).unwrap_or_else(|| document.name().into());
        // A third of the editor at most.
        let rows = (hunk.old.len() + hunk.new.len() + 8).min((view.page() / 3).max(6));
        view.select(Selections::single(Selection::caret(at)));
        view.reveal = Some(Reveal::CenterIfOutside);
        self.close_zone();
        let old = self.virtual_document("Working Tree", &path, &base);
        self.zone = Some(Zone { group: self.active_group, document: id, at, rows, what: What::Change { index, count, hunk, old, view: Box::new(View::new(id)), found: Default::default() } });
        self.focus_editor();
    }

    /// Stages the change that shows, or takes it back.
    pub fn change_command(&mut self, revert: bool) {
        let Some(Zone { document, what: What::Change { hunk, .. }, .. }) = &self.zone else { return };
        let (id, hunk) = (*document, hunk.clone());
        let Some(document) = self.documents.get(&id) else { return };
        let (Some(base), Some(path)) = (document.base.clone(), document.path().map(Into::into)) else { return };
        let now = document.buffer.plain();
        self.close_zone();
        let path: std::path::PathBuf = path;
        self.apply_hunks(&path, id, &base, &now, &[hunk], revert);
    }

    /// The rows kept free above a line of a view for a zone.
    pub fn spacers(&self, group: GroupId, view: &View, document: &crate::editor::Document) -> Option<Rc<[Spacer]>> {
        let mut out: Vec<Spacer> = Vec::new();
        if let Some(zone) = self.zone.as_ref().filter(|z| z.group == group && z.document == document.id) {
            let line = document.buffer.line_of(zone.at.min(document.buffer.len())) + 1;
            let at = out.partition_point(|s| s.line < line);
            out.insert(at, Spacer { line, rows: zone.rows });
        }
        match (&view.map.spacers, out.is_empty()) {
            (_, true) => None,
            (Some(old), false) if **old == *out => Some(old.clone()),
            _ => Some(out.into()),
        }
    }

    /// The lines with links above them, and what those say and do.
    fn lenses_of(&self, group: GroupId, document: &crate::editor::Document) -> Vec<(usize, String, Hit)> {
        if !self.config.bool("editor.codeLens") {
            return Vec::new();
        }
        let line = |at: usize| document.buffer.line_of(at.min(document.buffer.len()));
        let known = self.services.lenses.get(&document.id).into_iter().flatten().enumerate().filter(|(_, l)| !l.title.is_empty());
        let mut out: Vec<(usize, String, Hit)> = known.map(|(index, lens)| (line(lens.at), lens.title.replace("$(play)", "▶").replace("$(debug)", "").trim().to_string(), Hit::Lens(document.id, index))).collect();
        if self.conflict_links(document) {
            for (index, conflict) in document.conflicts().iter().enumerate() {
                out.extend(super::conflicts::LINKS.iter().map(|(says, how)| (conflict.start, says.to_string(), Hit::Conflict(group, index, *how))));
            }
        }
        out.sort_by_key(|(line, ..)| *line);
        out
    }

    /// The room for them, lower than a line as their letters are smaller.
    pub fn lens_room(&self, view: &View, document: &crate::editor::Document) -> Option<Rc<[Gap]>> {
        let mut lines: Vec<usize> = self.lenses_of(GroupId(0), document).into_iter().map(|(line, ..)| line).collect();
        lines.dedup();
        let height = lens_height(&self.config).1;
        let gaps: Vec<Gap> = lines.into_iter().map(|line| Gap { line, height, close: true }).collect();
        match &view.map.gaps {
            Some(old) if **old == *gaps => Some(old.clone()),
            _ => Some(gaps.into()),
        }
    }

    /// Paints links above their lines.
    pub fn paint_lenses(&self, p: &mut Painter<Hit>, group: GroupId, view: &View, document: &crate::editor::Document, geometry: &code::Geometry) {
        let (size, height) = lens_height(&self.config);
        let ink = Ink { font: editor_font(size), color: self.color("editorCodeLens.foreground") };
        let mut last: Option<(usize, f32)> = None;
        for (at, title, hit) in self.lenses_of(group, document) {
            if view.map.rows_of(at) == 0 {
                continue;
            }
            let y = geometry.row_y(view, view.map.row_of(crate::text::Position::new(at, 0))) - height;
            if y + height < geometry.rect.y || y > geometry.rect.bottom() {
                continue;
            }
            let line = document.buffer.line(at);
            let indent = crate::text::visual_column(&line, line.chars().take_while(|c| c.is_whitespace()).count(), document.indent.tab);
            let mut x = geometry.text_x + indent as f32 * geometry.cell - view.scroll_x;
            if let Some((_, end)) = last.filter(|(l, _)| *l == at) {
                x = end + p.text(Rect::new(end, y, 40.0, height), "\u{a0}|\u{a0}", ink);
            }
            let width = p.measure(&title, ink.font);
            let place = Rect::new(x, y, width, height);
            let bright = if self.hovered(place) { ink.color(self.color("editorLink.activeForeground")) } else { ink };
            p.text(place, &title, bright);
            p.region(place, hit, Pointer::Hand);
            last = Some((at, x + width));
        }
    }

    pub fn paint_zone(&mut self, p: &mut Painter<Hit>, id: GroupId, view: &View, document: &mut crate::editor::Document, geometry: &code::Geometry) {
        let Some(mut zone) = self.zone.take() else { return };
        if zone.group != id || zone.document != document.id {
            self.zone = Some(zone);
            return;
        }
        let row = view.map.row_of(document.buffer.position(zone.at.min(document.buffer.len())));
        let end = document.buffer.line_of(zone.at.min(document.buffer.len()));
        // Below the last row of the line, if that is wrapped.
        let row = view.map.row_of(crate::text::Position::new(end, document.buffer.line_len(end))).max(row);
        let top = geometry.row_y(view, row) + geometry.line_height;
        let place = Rect::new(geometry.rect.x, top, geometry.rect.w - 14.0, zone.rows as f32 * geometry.line_height);
        if place.bottom() < geometry.rect.y || place.y > geometry.rect.bottom() {
            self.zone = Some(zone);
            return;
        }
        let theme = self.theme.clone();
        // The tip of the box points at the cursor.
        let at = if matches!(zone.what, What::Change { .. }) { document.buffer.line_start(end) } else { zone.at.min(document.buffer.len()) };
        let (_, cell) = view.cell_of(&document.buffer, document.buffer.position(at), document.indent.tab);
        let tip = geometry.text_x + (cell as f32 + if matches!(zone.what, What::Change { .. }) { 1.0 } else { 0.0 }) * geometry.cell - view.scroll_x;
        p.clipped(geometry.rect, |p| match &mut zone.what {
            What::Peek { view: preview, shown, range } => {
                let (head, body) = frame(p, place, geometry, tip, theme.color("peekView.border"), theme.color("peekViewTitle.background"));
                self.paint_peek(p, head, body, document, preview, shown, range);
            }
            What::Problem(problem) => {
                let accent = match problem.severity {
                    Severity::Error => "editorMarkerNavigationError",
                    Severity::Warning => "editorMarkerNavigationWarning",
                    _ => "editorMarkerNavigationInfo",
                };
                let back = theme.color("editorMarkerNavigation.background");
                p.fill(Rect::new(place.x, place.y + arrow(geometry), place.w, place.h - 2.0 * arrow(geometry)), back);
                let (head, body) = frame(p, place, geometry, tip, theme.color(&format!("{accent}.background")), theme.color(&format!("{accent}.headerBackground")));
                let (icon, tint) = severity_look(problem.severity);
                p.icon(Rect::new(head.x + 20.0, head.y, 16.0, head.h), codicon(icon), 16.0, theme.color(tint));
                let all: Vec<usize> = document.diagnostics.iter().filter(|d| d.severity < Severity::Hint).map(|d| d.range.start).collect();
                let number = document.diagnostics.iter().filter(|d| d.severity < Severity::Hint).position(|d| d.range == problem.range && d.message == problem.message).unwrap_or(0) + 1;
                let count = format!("{number} of {} problem{}", all.len().max(1), if all.len() > 1 { "s" } else { "" });
                self.paint_zone_title(p, Rect { x: head.x + 40.0, w: head.w - 116.0, ..head }, &document.name(), &count, "");
                self.paint_zone_actions(p, head, &[
                    ("chevron-down", "Go to Next Problem (Error, Warning, Info)", "editor.action.marker.next"),
                    ("chevron-up", "Go to Previous Problem (Error, Warning, Info)", "editor.action.marker.prev"),
                    ("close", "Close", "closeMarkersNavigation"),
                ]);
                let ink = Ink { font: editor_font(geometry.font_size), color: theme.color("editor.foreground") };
                let mut y = body.y + 8.0;
                let from = match (problem.source.is_empty(), problem.code.is_empty()) {
                    (_, true) => problem.source.clone(),
                    (_, false) => format!("{}({})", problem.source, problem.code),
                };
                let lines: Vec<&str> = problem.message.lines().take(12).collect();
                for (index, line) in lines.iter().enumerate() {
                    let row = Rect::new(body.x + 20.0, y, body.w - 32.0, geometry.line_height);
                    let width = p.text_fit(row, line, ink);
                    if index + 1 == lines.len() {
                        p.text_fit(Rect { x: row.x + width + 6.0, w: (row.w - width - 6.0).max(0.0), ..row }, &from, ink.fade(0.6));
                    }
                    y += geometry.line_height;
                }
            }
            What::Change { index, count, hunk, old, view: inside, found } => {
                let (head, body) = frame(p, place, geometry, tip, theme.color("peekView.border"), theme.color("peekViewTitle.background"));
                let detail = format!("Git Local Changes (Working Tree) - {} of {count} change{}", *index + 1, if *count == 1 { "" } else { "s" });
                self.paint_zone_title(p, Rect { x: head.x + 20.0, w: head.w - 140.0, ..head }, &document.name(), &detail, "");
                self.paint_zone_actions(p, head, &[
                    ("add", "Stage Change", "git.stageChange"),
                    ("discard", "Revert Change", "git.revertChange"),
                    ("arrow-down", "Show Next Change", "editor.action.dirtydiff.next"),
                    ("arrow-up", "Show Previous Change", "editor.action.dirtydiff.previous"),
                    ("close", "Close", "closeDirtyDiff"),
                ]);
                if let Some(mut before) = self.documents.remove(old) {
                    self.paint_change(p, body, document, &mut before, hunk, inside, found);
                    self.documents.insert(before.id, before);
                }
            }
        });
        self.zone = Some(zone);
    }

    /// Both states of a change in one column, with a few lines around it.
    #[allow(clippy::too_many_arguments)]
    fn paint_change(&self, p: &mut Painter<Hit>, body: Rect, document: &mut crate::editor::Document, old: &mut crate::editor::Document, hunk: &Hunk, view: &mut View, found: &mut super::diff::Compared) {
        let theme = &self.theme;
        found.renew(&old.buffer, &document.buffer, false);
        let (hunks, removed, added) = (found.hunks.clone(), found.removed.clone(), found.added.clone());
        let back = theme.color("editor.background");
        let (gone, new) = (theme.color("diffEditor.removedTextBackground"), theme.color("diffEditor.insertedTextBackground"));
        let line = theme.color("diffEditor.insertedLineBackground");
        let new_lines = |at: usize| hunks.iter().any(|h| h.new.contains(&at)).then_some(line);
        let new_text = |at: usize| added.get(&at).into_iter().flatten().map(|r| (r.clone(), new)).collect::<Vec<_>>();
        let old_text = |at: usize| removed.get(&at).into_iter().flatten().map(|r| (r.clone(), gone)).collect::<Vec<_>>();
        let mut context = code::Context {
            theme,
            config: &self.config,
            focused: false,
            caret: false,
            mouse: (-1.0, -1.0),
            scrollbar: super::list::BarState::Hidden,
            matches: &[],
            current_match: None,
            references: &[],
            about: None,
            alike: (false, false),
            plain: false,
            line_colors: &new_lines,
            text_colors: &new_text,
            numbers: None,
            hatched: false,
            among: false,
            conflicts: &[],
            tight: true,
            back: Some((back, back)),
            marks: None,
            results: None,
        };
        view.wrap = Some(false);
        let numbers = super::sides::numbers_width(p, old, &self.config, false);
        let place = Rect::new(body.x + numbers, body.y, body.w - numbers, body.h);
        let spacers: Vec<Spacer> = hunks.iter().map(|h| Spacer { line: h.new.start, rows: h.old.len() }).filter(|s| s.rows > 0).collect();
        let first = view.map.spacers.is_none();
        view.map.spacers = Some(spacers.into());
        if first {
            // Laid out once to know its rows, then the change goes to the middle.
            let height = code::line_height(&self.config, self.config.number("editor.fontSize") as f32);
            view.metrics = crate::editor::view::Metrics { line_height: height, cell: 8.0, width: place.w, height: place.h };
            view.layout(document, &self.config);
            let from = view.map.row_of(crate::text::Position::new(hunk.new.start.min(document.buffer.line_count() - 1), 0)).saturating_sub(hunk.old.len());
            let around = ((body.h / height).round() - (hunk.old.len() + hunk.new.len()) as f32).max(0.0) / 2.0;
            view.scroll_y = (from as f32 - around.floor()).max(0.0) * height;
        }
        let geometry = code::paint(p, place, view, document, &context, |_| Hit::Scroll(Area::Editor(PEEK)));
        context.text_colors = &old_text;
        super::sides::paint_gone(p, place, &geometry, view, old, document, &hunks, &context, false);
        super::sides::paint_old_numbers(p, Rect::new(body.x, body.y, numbers, body.h), &geometry, view, old, document, &hunks, theme, back);
    }

    /// What a box is about: a name, faintly where that is, and more.
    fn paint_zone_title(&self, p: &mut Painter<Hit>, place: Rect, name: &str, detail: &str, more: &str) {
        let title = Ink::new(13.0, self.color("peekViewTitleLabel.foreground"));
        let small = Ink::new(11.7, self.color("peekViewTitleDescription.foreground"));
        let mut x = place.x + p.text_fit(place, name, title);
        if !detail.is_empty() {
            x += 6.0 + p.text_more(Rect { x: x + 6.0, w: (place.right() - x - 6.0).max(0.0), ..place }, detail, small);
        }
        if !more.is_empty() {
            let ink = Ink::new(13.0, self.color("foreground"));
            x += 3.9 + p.text(Rect { x: x + 3.9, ..place }, "-", ink) + 3.9;
            p.text_fit(Rect { x, w: (place.right() - x).max(0.0), ..place }, more, ink);
        }
    }

    /// The buttons at the right end of the title of a box, in the order they stand.
    fn paint_zone_actions(&self, p: &mut Painter<Hit>, head: Rect, actions: &[(&str, &str, &'static str)]) {
        let mut x = head.right() - 2.0 - actions.len() as f32 * 22.0;
        for (icon, tooltip, command) in actions {
            self.paint_action(p, Rect::new(x, head.y, 22.0, 22.0), icon, self.color("icon.foreground"), &self.hint(tooltip, command), Hit::command(command));
            x += 22.0;
        }
    }

    /// `around` is the text the box is in, which the preview may well be of.
    #[allow(clippy::too_many_arguments)]
    fn paint_peek(&mut self, p: &mut Painter<Hit>, head: Rect, body: Rect, around: &mut crate::editor::Document, preview: &mut Option<View>, shown: &mut Option<usize>, range: &mut Range<usize>) {
        let theme = self.theme.clone();
        // The place in focus decides what the preview shows.
        let focus = self.list(Area::References).and_then(|l| l.focus);
        let current = focus.and_then(|f| self.references.shows(f)).cloned();
        if *shown != focus {
            *shown = focus;
            if let Some(location) = &current {
                let old = preview.take();
                let own = (around.path() == Some(&location.path)).then_some(around.id);
                if let Some(id) = own.or_else(|| self.document_for(&location.path)) {
                    let mut view = match &old {
                        // In the same text it only scrolls as far as it has to.
                        Some(old) if old.document == id => View { scroll_y: old.scroll_y, ..View::new(id) },
                        _ => View::new(id),
                    };
                    if let Some(document) = if own.is_some() { Some(&*around) } else { self.documents.get(&id) } {
                        let start = document.buffer.offset_utf16(location.start.0, location.start.1);
                        let end = document.buffer.offset_utf16(location.end.0, location.end.1);
                        *range = start..end.max(start);
                        view.selections = Selections::single(Selection::caret(start));
                        view.reveal = Some(if old.as_ref().is_some_and(|o| o.document == id) { Reveal::CenterIfOutside } else { Reveal::Center });
                    }
                    *preview = Some(view);
                }
                if let Some(old) = old.filter(|o| preview.as_ref().is_none_or(|p| p.document != o.document)) {
                    self.release_document(old.document);
                }
            }
        }
        let mut actions = vec![("close", "Close", "closeReferenceSearch")];
        let mut message = None;
        if let Some(hierarchy) = &self.references.hierarchy {
            actions.insert(0, hierarchy.turn());
            actions[1].2 = if hierarchy.types { "editor.closeTypeHierarchy" } else { "editor.closeCallHierarchy" };
            message = hierarchy.message.clone();
            self.paint_zone_title(p, Rect { x: head.x + 20.0, w: head.w - 72.0, ..head }, &hierarchy.title(), "", "");
        } else if let Some(location) = &current {
            let folder = location.path.parent().map(crate::paths::tildify).unwrap_or_default();
            let more = format!("{} ({})", self.references.title, self.references.count());
            self.paint_zone_title(p, Rect { x: head.x + 20.0, w: head.w - 50.0, ..head }, &super::editors::file_name(&location.path), &folder, &more);
        }
        self.paint_zone_actions(p, head, &actions);
        if let Some(message) = message {
            p.fill(body, theme.color("editor.background"));
            let ink = Ink::new(13.0, theme.color("foreground"));
            let width = p.measure(&message, ink.font);
            p.text(Rect::new(body.x + (body.w - width) / 2.0, body.y, width + 1.0, body.h), &message, ink);
            return;
        }
        let side = (body.w * 0.3).round();
        let left = Rect::new(body.x, body.y, body.w - side, body.h);
        if let Some(view) = preview {
            let mut other = if view.document == around.id { None } else { self.documents.remove(&view.document) };
            let document = other.as_mut().unwrap_or(around);
            // Every place in the file stands out, not only the one in focus.
            let marks: Vec<Range<usize>> = match &current {
                Some(location) => self.references.marked(&location.path, focus).into_iter().map(|l| document.buffer.offset_utf16(l.start.0, l.start.1)..document.buffer.offset_utf16(l.end.0, l.end.1)).collect(),
                None => vec![range.clone()],
            };
            let context = code::Context {
                theme: &theme,
                config: &self.config,
                focused: false,
                caret: false,
                mouse: (-1.0, -1.0),
                scrollbar: self.bar_state(left, &Area::Editor(PEEK)),
                matches: &marks,
                current_match: None,
                references: &[],
                about: None,
                alike: (false, false),
                plain: false,
                line_colors: &code::no_line_color,
                text_colors: &code::no_text_colors,
                numbers: None,
                hatched: false,
            among: false,
            conflicts: &[],
                tight: false,
                back: Some((theme.color("peekViewEditor.background"), theme.color("peekViewEditorGutter.background"))),
                marks: Some(theme.color("peekViewEditor.matchHighlightBackground")),
                results: None,
            };
            p.clipped(left, |p| code::paint(p, left, view, document, &context, |_| Hit::PeekCode));
            if let Some(document) = other {
                self.documents.insert(document.id, document);
            }
        }
        self.paint_peek_list(p, Rect::new(left.right(), body.y, side, body.h));
    }

    /// The places beside the preview: under their files, unless there is only one.
    fn paint_peek_list(&mut self, p: &mut Painter<Hit>, place: Rect) {
        const ROW: f32 = 23.0;
        let theme = self.theme.clone();
        p.fill(place, theme.color("peekViewResult.background"));
        p.region(place, Hit::Scroll(Area::References), Pointer::Default);
        let count = self.references.rows.len();
        let list = self.list_mut(Area::References);
        list.tops.clear();
        list.row = Some(ROW);
        list.layout(count, place.h);
        let list = list.clone();
        let focused = self.focus == Focus::List(Area::References);
        p.clipped(place, |p| {
            for index in list.visible() {
                let Some(row) = self.reference_row(index) else { continue };
                let line = list.rect(place, index);
                let on = list.focus == Some(index);
                let front = if row.open.is_some() { "peekViewResult.fileForeground" } else { "peekViewResult.lineForeground" };
                let mut ink = Ink::new(13.0, theme.color(front));
                if on {
                    p.fill(line, theme.color("peekViewResult.selectionBackground"));
                    ink = ink.color(theme.color("peekViewResult.selectionForeground"));
                    if focused {
                        p.border(line, 0.0, p.hairline(), theme.get("list.focusAndSelectionOutline").unwrap_or(theme.color("list.focusOutline")));
                    }
                } else if self.hovered(line) {
                    p.fill(line, theme.color("list.hoverBackground"));
                }
                p.region_with(line, Hit::Row(Area::References, index), Pointer::Hand, (!row.tooltip.is_empty()).then(|| row.tooltip.clone()));
                if let super::tree::RowIcon::Codicon(icon, color) = row.icon {
                    let left = line.x + 22.0 + row.depth as f32 * 8.0;
                    if let Some(open) = row.open {
                        let twistie = Rect::new(left - 18.0, line.y, 16.0, line.h);
                        p.icon(twistie, codicon(if open { "chevron-down" } else { "chevron-right" }), 16.0, theme.color("icon.foreground"));
                        p.region(twistie, Hit::Twistie(Area::References, index), Pointer::Hand);
                    }
                    p.icon(Rect::new(left, line.y, 16.0, line.h), codicon(icon), 16.0, color.unwrap_or(ink.color));
                    let x = left + 22.0;
                    let x = x + p.text_fit(Rect::new(x, line.y, (line.right() - x).max(0.0), line.h), &row.label, ink);
                    p.text_more(Rect::new(x + 6.0, line.y, (line.right() - x - 6.0).max(0.0), line.h), &row.description, Ink::new(11.7, ink.color).fade(0.7));
                    continue;
                }
                let left = line.x + 30.0 + row.depth as f32 * 8.0;
                match row.open {
                    Some(open) => {
                        let twistie = Rect::new(left - 22.0, line.y, 16.0, line.h);
                        p.icon(twistie, codicon(if open { "chevron-down" } else { "chevron-right" }), 16.0, theme.color("icon.foreground"));
                        p.region(twistie, Hit::Twistie(Area::References, index), Pointer::Hand);
                        let x = left + p.text_fit(Rect { x: left, w: (line.right() - left - 44.0).max(0.0), ..line }, &row.label, ink);
                        p.text_more(Rect::new(x + 6.0, line.y, (line.right() - x - 50.0).max(0.0), line.h), &row.description, Ink::new(11.7, ink.color).fade(0.7));
                        if let Some(count) = row.count {
                            self.paint_count(p, line.right() - 12.0, line, count);
                        }
                    }
                    None => {
                        let (range, _) = row.found.clone().unwrap_or((0..0, None));
                        let (before, found) = (&row.label[..range.start], &row.label[range.clone()]);
                        let x = left + p.measure(before, ink.font);
                        p.fill(Rect::new(x, line.y + 3.0, p.measure(found, ink.font), line.h - 6.0), theme.color("peekViewResult.matchHighlightBackground"));
                        p.text_fit(Rect::new(left, line.y, line.right() - left - 4.0, line.h), &row.label, ink);
                    }
                }
            }
        });
        let state = self.bar_state(place, &Area::References);
        list.paint_scrollbar(p, place, &theme, state, Hit::Scrollbar(Area::References));
    }
}

/// How large the letters of links above lines are, and the room for them.
fn lens_height(config: &crate::config::Config) -> (f32, f32) {
    let size = config.number("editor.fontSize") as f32;
    let small = (size * 0.9).floor();
    (small, (small * (code::line_height(config, size) / size).max(1.3)).floor())
}

/// Stands for the group of an editor inside a box.
const PEEK: GroupId = GroupId(u32::MAX - 2);

/// How high the tip of a box is, and as much room there is below the box.
fn arrow(geometry: &code::Geometry) -> f32 {
    (geometry.line_height / 3.0).round()
}

/// Draws the lines around a box and its title, with a tip that points up at `tip`. Returns the
/// places of the title and of what is below it.
fn frame(p: &mut Painter<Hit>, place: Rect, geometry: &code::Geometry, tip: f32, border: Color, title: Color) -> (Rect, Rect) {
    let high = arrow(geometry);
    let outer = Rect::new(place.x, place.y + high, place.w, place.h - 2.0 * high);
    p.region(place, Hit::Nothing, Pointer::Default);
    let head = Rect::new(outer.x, outer.y + 1.0, outer.w, 22.0);
    p.fill(head, title);
    p.fill(Rect::new(outer.x, outer.y, outer.w, 1.0), border);
    p.fill(Rect::new(outer.x, head.bottom(), outer.w, 1.0), border);
    p.fill(Rect::new(outer.x, outer.bottom() - 1.0, outer.w, 1.0), border);
    p.polygon(&[(tip - high, outer.y), (tip, outer.y - high), (tip + high, outer.y)], None, border);
    (head, Rect::new(outer.x, head.bottom() + 1.0, outer.w, (outer.bottom() - head.bottom() - 2.0).max(0.0)))
}
