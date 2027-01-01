//! Paints the explorer: its sections, and in one of them the tree of files.

use std::path::Path;
use std::time::Duration;

use super::field::{Letters, Look};
use super::panes::Section;
use super::explorer::Node;
use super::tree::{Place, paint_dot, paint_matched, twistie_x};
use super::{App, Area, Focus, Hit, Viewlet, paint_file_icon};
use crate::editor::document::Severity;
use crate::gfx::{Color, Ink, Painter, Pointer, Rect, icons::codicon};

/// What takes shorter than this shows no sign of being worked on.
const SLOW: Duration = Duration::from_millis(800);

/// What the view of files marks a file with: letters, the color of its name, and what they mean.
#[derive(Default)]
struct Mark {
    letters: Vec<String>,
    color: Option<Color>,
    words: Vec<String>,
    /// Something in the folder is marked.
    dot: bool,
}

impl App {
    /// The sections of the explorer that are not put away, from top to bottom.
    fn explorer_sections(&self) -> Vec<Section> {
        let open = |name: &'static str| Section::new(name, self.sidebar.open.contains(&name));
        let shown = |name: &str| !self.sidebar.hidden.iter().any(|h| h == name);
        let others: Vec<Section> = ["outline", "timeline"].into_iter().filter(|n| shown(n) && !self.moved_out(n)).map(open).collect();
        let mut out = Vec::new();
        if shown(super::openeditors::NAME) {
            out.push(self.open_editors_section(self.sidebar.open.contains(&super::openeditors::NAME)));
        }
        out.push(open("folders"));
        out.extend(others);
        out
    }

    pub fn paint_explorer(&mut self, p: &mut Painter<Hit>, rect: Rect) {
        let sections = self.explorer_sections();
        self.sidebar.panes.arrange(&sections, rect.h);
        let places = self.sidebar.panes.places(rect);
        for (index, (name, open, head, body)) in places.iter().copied().enumerate() {
            let title = match name {
                "outline" => "Outline".to_string(),
                "timeline" => "Timeline".into(),
                super::openeditors::NAME => "Open Editors".into(),
                _ => match self.folders.as_slice() {
                    [] => "No Folder Opened".into(),
                    [one] => one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| one.display().to_string()),
                    _ => "Untitled (Workspace)".into(),
                },
            };
            let area = match name {
                "outline" => Area::Outline,
                "timeline" => Area::Timeline,
                super::openeditors::NAME => Area::OpenEditors,
                _ => Area::Explorer,
            };
            let over = self.hovered(Rect::new(head.x, head.y, head.w, head.h + body.h)) && self.menu.is_none() && self.dialog.is_none();
            let near = open && (over || self.list_focused(area).0 || area == Area::Explorer && self.focus == Focus::Naming);
            let actions = if near { self.head_actions(area) } else { Vec::new() };
            self.paint_section(p, head, (name, &title), open, index == 0, if near { 24.0 * actions.len() as f32 + 8.0 } else { 0.0 });
            let mut x = head.right() - 32.0;
            for (icon, tooltip, command) in &actions {
                self.paint_action(p, Rect::new(x, head.y + 1.0, 20.0, 20.0), icon, self.color("icon.foreground"), tooltip, Hit::command(command));
                x -= 24.0;
            }
            if name == super::openeditors::NAME {
                self.paint_unsaved(p, head, x + 20.0);
            }
            if !open {
                continue;
            }
            match area {
                Area::OpenEditors => self.paint_open_editors(p, body),
                Area::Outline => self.paint_outline(p, body),
                Area::Timeline => self.paint_timeline(p, body),
                _ if self.folders.is_empty() => self.paint_no_folder(p, body),
                _ => self.paint_tree(p, body),
            }
        }
        for (index, (_, _, head, _)) in places.iter().enumerate() {
            if self.sidebar.panes.moves(index) {
                self.paint_sash(p, Rect::new(head.x, head.y - 2.0, head.w, 4.0), Hit::PaneSash(index), Pointer::RowResize);
            }
        }
    }

    /// The buttons in the heading of a section, from the right one on.
    fn head_actions(&self, area: Area) -> Vec<(&'static str, &'static str, &'static str)> {
        let actions: &[(&'static str, &'static str, &'static str)] = match area {
            Area::Explorer if !self.folders.is_empty() => &[
                ("collapse-all", "Collapse Folders in Explorer", "workbench.files.action.collapseExplorerFolders"),
                ("refresh", "Refresh Explorer", "workbench.files.action.refreshFilesExplorer"),
                ("new-folder", "New Folder...", "explorer.newFolder"),
                ("new-file", "New File...", "explorer.newFile"),
            ],
            Area::OpenEditors => &[
                ("close-all", "Close All Editors", "workbench.action.closeAllEditors"),
                ("save-all", "Save All", "workbench.action.files.saveAll"),
                ("new-file", "New Untitled Text File", "workbench.action.files.newUntitledFile"),
            ],
            _ => &[],
        };
        // Two groups or more can be turned from beside to below one another.
        let mut actions = actions.to_vec();
        if area == Area::OpenEditors && self.groups.len() > 1 {
            actions.insert(2, ("editor-layout", "Toggle Vertical/Horizontal Editor Layout", "workbench.action.toggleEditorGroupLayout"));
        }
        actions
    }

    fn paint_no_folder(&mut self, p: &mut Painter<Hit>, rect: Rect) {
        let ink = Ink::new(13.0, self.color("sideBar.foreground"));
        let mut y = rect.y + 10.0;
        let say = |p: &mut Painter<Hit>, y: &mut f32, text: &str| {
            for line in super::popups::wrap(p, text, ink, rect.w - 40.0) {
                p.text(Rect::new(rect.x + 20.0, *y, rect.w - 40.0, 20.0), &line, ink);
                *y += 20.0;
            }
        };
        say(p, &mut y, "You have not yet opened a folder.");
        self.paint_button(p, Rect::new(rect.x + 20.0, y + 12.0, rect.w - 40.0, 26.0), "Open Folder", true, Hit::command("workbench.action.files.openFolder"));
        if self.group().tab().is_some() {
            y += 50.0;
            say(p, &mut y, "Opening a folder will close all currently open editors. To keep them open, add a folder instead.");
            p.region(Rect::new(rect.x + 20.0, y - 20.0, rect.w - 40.0, 20.0), Hit::command("workbench.action.addRootFolder"), Pointer::Hand);
        }
    }

    fn paint_tree(&mut self, p: &mut Painter<Hit>, rect: Rect) {
        let count = self.explorer.rows.len();
        // A row's height stays free at the end, for a click into the empty.
        self.explorer.list.end = super::list::ROW;
        self.explorer.list.layout(count, rect.h);
        p.region(rect, Hit::Scroll(Area::Explorer), Pointer::Default);
        let whole = self.explorer.drop.as_ref().filter(|d| self.folders.len() == 1 && self.folders[0] == d.folder);
        if whole.is_some() {
            p.fill(rect, self.color("list.dropBackground"));
        }
        self.paint_with(p, Area::Explorer, rect, &mut |app, p, index, place, at| {
            if app.explorer.rows.get(index).is_some_and(|n| n.naming) {
                app.paint_ground(p, Area::Explorer, index, place, at);
                app.paint_lines(p, Area::Explorer, place, at);
                app.paint_naming(p, index, place);
            } else {
                app.paint_file_row(p, place, index, at);
            }
        });
        // What is said about a name covers the rows below it.
        let naming = self.explorer.rows.iter().position(|n| n.naming).zip(self.explorer.naming.as_ref().and_then(|n| n.said.clone()));
        if let Some((row, (said, warning))) = naming {
            let field = self.naming_field(self.explorer.list.rect(rect, row), row);
            self.paint_said_below(p, field, &said, if warning { "warning" } else { "error" });
        }
        self.paint_end(p, Area::Explorer, rect);
        if let Some(since) = self.explorer.busy_since() {
            let waited = since.elapsed();
            if waited > Duration::from_millis(500) {
                super::frame::paint_progress(p, Rect::new(rect.x, self.layout.sidebar.y + super::frame::HEADER * 2.0 - 2.0, rect.w, 2.0), self.started, self.color("progressBar.background"));
                self.wake_in(Duration::from_millis(33));
            } else {
                self.wake_in(Duration::from_millis(500) - waited + Duration::from_millis(5));
            }
        }
    }

    /// What there is to say about a file, by what is wrong in it, by git, and by what it is.
    fn file_mark(&self, node: &Node) -> Mark {
        let mut out = Mark::default();
        let path = &node.path;
        if self.config.bool("problems.decorations.enabled") {
            let mut counts = [0, 0];
            for (_, problems) in self.problems.files.range(path.clone()..).take_while(|(p, _)| p.starts_with(path)) {
                counts[0] += problems.iter().filter(|p| p.severity == Severity::Error).count();
                counts[1] += problems.iter().filter(|p| p.severity == Severity::Warning).count();
            }
            let count = counts[0] + counts[1];
            if count > 0 {
                out.color = Some(self.color(if counts[0] > 0 { "list.errorForeground" } else { "list.warningForeground" }));
                out.dot = node.is_dir;
                if !node.is_dir {
                    out.letters.push(if count > 9 { "9+".into() } else { count.to_string() });
                    out.words.push(if count == 1 { "1 problem in this file".into() } else { format!("{count} problems in this file") });
                }
            }
        }
        let state = self.scm.of(path).and_then(|at| self.scm.repositories.get(at)).map(|r| &r.state).filter(|_| self.config.bool("git.decorations.enabled"));
        if let Some(state) = state {
            use crate::git::Group;
            // To git a link is a file, wherever it leads.
            let own = state.files.get(path);
            match own.or_else(|| state.folders.get(path).filter(|_| node.is_dir)) {
                Some((group, status)) => {
                    let staged = *group == Group::Index;
                    out.color = out.color.or_else(|| Some(self.color(status.color(staged))));
                    out.dot |= own.is_none();
                    if own.is_some() {
                        out.letters.push(status.letter().to_string());
                        out.words.push(status.describe(staged));
                    }
                }
                None if state.is_ignored(path) => out.color = out.color.or_else(|| Some(self.color("gitDecoration.ignoredResourceForeground"))),
                None => {}
            }
        }
        if node.is_link {
            out.letters.push("⤷".into());
            out.words.push("Symbolic Link".into());
        } else if node.is_other {
            out.letters.push("?".into());
            out.words.push("Unknown File Type".into());
        } else if node.excluded {
            out.color = out.color.or_else(|| Some(self.color("list.deemphasizedForeground")));
        }
        if out.dot && out.letters.is_empty() {
            out.words.push("Contains emphasized items".into());
        }
        out
    }

    /// One file or folder of the tree.
    fn paint_file_row(&self, p: &mut Painter<Hit>, place: Rect, index: usize, at: &Place) {
        let Some(node) = self.explorer.rows.get(index) else { return };
        let theme = &self.theme;
        let indent = self.config.number("workbench.tree.indent") as f32;
        let ground = self.paint_ground(p, Area::Explorer, index, place, at);
        if let Some(drop) = &self.explorer.drop {
            match drop.before {
                None if self.folders.len() > 1 || drop.folder != self.folders[0] => {
                    if node.path.starts_with(&drop.folder) {
                        p.fill(place, theme.color("list.dropBackground"));
                    }
                }
                Some(before) => {
                    let line = theme.color("list.dropBetweenBackground");
                    if self.folders.get(before) == Some(&node.path) {
                        p.hline(place.x, place.y, place.w, line);
                    } else if before == self.folders.len() && index + 1 == self.explorer.rows.len() {
                        p.hline(place.x, place.bottom() - 1.0, place.w, line);
                    }
                }
                _ => {}
            }
        }
        self.paint_lines(p, Area::Explorer, place, at);
        let left = place.x + node.depth as f32 * indent;
        let mark = self.file_mark(node);
        let hint = [node.path.display().to_string()].into_iter().chain(mark.words.iter().cloned()).collect::<Vec<_>>().join(" • ");
        p.region_with(place, Hit::ExplorerRow(index), Pointer::Hand, Some(hint.clone()));
        let nests = !node.is_dir && node.open.is_some();
        if let Some(open) = node.open.filter(|_| nests || !self.icons.hides_arrows) {
            let twistie = Rect::new(left + twistie_x(open), place.y, 16.0, place.h);
            let slow = node.busy.is_some_and(|since| since.elapsed() > SLOW);
            let icon = if slow { "loading" } else if open { "chevron-down" } else { "chevron-right" };
            p.icon(twistie, codicon(icon), 16.0, ground.icons.unwrap_or(theme.color("icon.foreground")));
            p.region(twistie, Hit::Twistie(Area::Explorer, index), Pointer::Hand);
        }
        let mut x = place.x + self.name_start(node);
        if let Some(icon) = self.node_icon(node, &node.path) {
            paint_file_icon(p, Rect::new(x, place.y, 16.0, place.h), &icon, 13.0, 1.0);
            x += 22.0;
        }
        let colors = self.config.bool("explorer.decorations.colors");
        let badges = self.config.bool("explorer.decorations.badges");
        let mut text = Ink::new(13.0, ground.ink);
        // What is selected has one color for all.
        if let Some(color) = mark.color.filter(|_| colors && !ground.active) {
            text.color = color;
        }
        if self.explorer.clipboard.as_ref().is_some_and(|(paths, cut)| *cut && paths.contains(&node.path)) {
            text = text.fade(0.5);
        }
        let mut right = place.right() - 16.0;
        let sign = if ground.active { ground.ink } else { mark.color.filter(|_| colors).unwrap_or(ground.ink) };
        if badges && !mark.letters.is_empty() {
            let ink = Ink::new(11.7, sign).fade(0.75);
            let letters = mark.letters.join(", ");
            let width = p.measure(&letters, ink.font);
            p.text(Rect::new(right - width, place.y, width, place.h), &letters, ink);
            right -= width + 5.0;
        } else if badges && mark.dot {
            paint_dot(p, place.right() - 21.0, place, sign);
            right -= 19.0;
        }
        let mut room = Rect::new(x, place.y, right - x, place.h);
        let find = self.finding_in(Area::Explorer).filter(|f| !f.text().is_empty());
        let marks = find.and_then(|f| f.marks(node.label.rsplit('/').next().unwrap_or(&node.label)));
        // Folders that share a row are kept apart.
        let parts: Vec<&str> = if node.is_dir { node.label.split('/').collect() } else { vec![&node.label] };
        let on = at.stuck.unwrap_or(self.explorer.list.focus == Some(index) && self.list_focused(Area::Explorer) != (false, false));
        for (at, part) in parts.iter().enumerate() {
            if at > 0 {
                let width = p.text_fit(Rect { x: room.x + 2.0, ..room }, "/", text.fade(0.5)) + 4.0;
                room = Rect { x: room.x + width, w: (room.w - width).max(0.0), ..room };
            }
            let last = at + 1 == parts.len();
            let from = room.x;
            let width = match marks.as_deref().filter(|_| last) {
                Some(marks) => paint_matched(p, room, part, marks, text, theme.color("list.filterMatchBackground")),
                None => p.text_fit(room, part, text),
            };
            if parts.len() > 1 {
                let (number, spot) = (parts.len() - 1 - at, Rect::new(from, place.y, width, place.h));
                if on && number == self.explorer.part() || self.hovered(spot) {
                    p.fill(Rect::new(from, place.y + 18.0, width, p.hairline()), text.color);
                }
                p.region_with(spot, Hit::RowPart(Area::Explorer, index, number), Pointer::Hand, Some(hint.clone()));
            }
            room = Rect { x: room.x + width, w: (room.w - width).max(0.0), ..room };
        }
        // How much was found in a folder that is closed.
        if let Some(count) = find.filter(|f| !f.filter && node.open == Some(false)).and_then(|f| f.findings.around.get(&node.path)) {
            let ink = Ink::new(11.0, theme.color("badge.foreground"));
            let label = count.to_string();
            let width = (p.measure(&label, ink.font) + 10.0).max(18.0);
            let spot = Rect::new(room.x + 5.0, place.y + 2.0, width, 18.0);
            p.rounded(spot, 9.0, theme.color("list.filterMatchBackground"));
            p.text_center(spot, &label, ink);
        }
    }

    /// How far into its row the icon of a file begins, or its name where it has none.
    fn name_start(&self, node: &Node) -> f32 {
        let indent = self.config.number("workbench.tree.indent") as f32;
        let nests = !node.is_dir && node.open.is_some();
        let start = if nests { 30.0 } else { self.icons.start(node.is_dir) };
        // Files without a chevron have their icon where it would be. Those below another file are
        // set in as far as that is by its chevron.
        let below = if node.nested && self.icons.start(false) < 30.0 { (22.0 - indent).max(0.0) } else { 0.0 };
        node.depth as f32 * indent + start + below
    }

    /// How far into its row the name of a file begins.
    pub fn label_of_file(&self, node: &Node) -> f32 {
        self.name_start(node) + if self.node_icon(node, &node.path).is_some() { 22.0 } else { 0.0 }
    }

    fn node_icon(&self, node: &Node, path: &Path) -> Option<super::fileicons::Icon> {
        if node.is_dir {
            self.icons.folder(path, node.open == Some(true), self.folders.iter().any(|f| f == path))
        } else {
            self.icons.file(path, &self.languages.detect(path, ""))
        }
    }

    /// The icon of what is being named goes along with what is typed.
    fn naming_icon(&self, node: &Node) -> Option<super::fileicons::Icon> {
        let typed = self.explorer.naming.as_ref().map_or("", |n| n.field.text());
        self.node_icon(node, Path::new(if typed.is_empty() { "file" } else { typed }))
    }

    /// Where the box for a name is in its row.
    fn naming_field(&self, place: Rect, row: usize) -> Rect {
        let Some(node) = self.explorer.rows.get(row) else { return place };
        let left = place.x + self.name_start(node) + if self.naming_icon(node).is_some() { 22.0 } else { 0.0 };
        Rect::new(left, place.y, (place.right() - left).max(20.0), place.h)
    }

    fn paint_naming(&mut self, p: &mut Painter<Hit>, row: usize, place: Rect) {
        let theme = self.theme.clone();
        let field = self.naming_field(place, row);
        let focused = self.focus == Focus::Naming;
        if let Some(node) = self.explorer.rows.get(row) {
            let open = node.open.or(node.is_dir.then_some(false));
            if let Some(open) = open.filter(|_| !node.is_dir || !self.icons.hides_arrows) {
                let left = place.x + node.depth as f32 * self.config.number("workbench.tree.indent") as f32;
                p.icon(Rect::new(left + twistie_x(open), place.y, 16.0, place.h), codicon(if open { "chevron-down" } else { "chevron-right" }), 16.0, theme.color("icon.foreground"));
            }
            if let Some(icon) = self.naming_icon(node) {
                paint_file_icon(p, Rect::new(field.x - 22.0, place.y, 16.0, place.h), &icon, 13.0, 1.0);
            }
        }
        let Some(naming) = &mut self.explorer.naming else { return };
        let edge = match &naming.said {
            Some((_, false)) => "inputValidation.errorBorder",
            Some((_, true)) => "inputValidation.warningBorder",
            None => "focusBorder",
        };
        p.rounded(field, 4.0, theme.color("input.background"));
        p.border(field, 4.0, p.hairline(), theme.color(edge));
        p.region(field, Hit::ExplorerField, Pointer::Text);
        let look = Look { placeholder: "", focused, size: 13.0, invalid: false, right: 0.0, letters: Letters::Own };
        naming.field.paint_text(p, Rect { y: field.y + 1.0, ..field.inset(1.0, 0.0) }, &theme, look);
    }

    /// What is dragged goes along with the mouse. Over the editors that is done by them.
    pub fn paint_drag(&mut self, p: &mut Painter<Hit>) {
        let label = match self.explorer.dragged.as_slice() {
            [] => return,
            [one] => super::editors::file_name(one),
            several => several.len().to_string(),
        };
        if self.landing().is_none() {
            self.paint_drag_image(p, &label);
        }
    }

    /// Whether the tree of files shows.
    pub fn explorer_shows(&self) -> bool {
        self.shows(Viewlet::Explorer) && self.sidebar.open.contains(&"folders")
    }
}
