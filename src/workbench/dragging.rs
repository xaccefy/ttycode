//! What is dragged over the editors, and where it ends up: tabs, whole groups, files from the tree,
//! and terminals from the panel.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::documents::Show;
use super::groups::{Content, GroupId, Side, Spot, TabId};
use super::{App, Hit};
use crate::gfx::{Ink, Painter, Rect};

/// What the mouse holds.
#[derive(Debug, Clone, PartialEq)]
pub enum Load {
    Tabs(GroupId, Vec<TabId>),
    Group(GroupId),
    Files(Vec<PathBuf>),
    Terminals(Vec<u32>),
}

/// Where it would go if the button were let go.
#[derive(Debug, Clone, PartialEq)]
pub enum Landing {
    /// Among the tabs of a group, before the one of this number; and the line that says so.
    Between { group: GroupId, at: usize, mark: Rect },
    /// Into a group, or beside it into one of its own; and what of it that covers.
    Onto { group: GroupId, side: Option<Side>, place: Rect },
    /// Into the text of a group, before this character.
    Text { group: GroupId, at: usize, mark: Rect },
}

/// How long the mouse has to stay on a tab with something in hand until that tab shows.
const OPENS_AFTER: Duration = Duration::from_millis(1500);

/// Which side of an area a point asks for a new group on, if any. Whole groups need less aim in the
/// direction new ones open in.
fn side_at((x, y): (f32, f32), (w, h): (f32, f32), group: bool, beside: bool) -> Option<Side> {
    let far = |along: bool| if group && along { 0.3 } else { 0.1 };
    let (edge_x, edge_y) = (w * far(beside), h * far(!beside));
    if x > edge_x && x < w - edge_x && y > edge_y && y < h - edge_y {
        return None;
    }
    Some(match beside {
        true if x < w / 3.0 => Side::Left,
        true if x > w / 3.0 * 2.0 => Side::Right,
        true if y < h / 2.0 => Side::Up,
        true => Side::Down,
        false if y < h / 3.0 => Side::Up,
        false if y > h / 3.0 * 2.0 => Side::Down,
        false if x < w / 2.0 => Side::Left,
        false => Side::Right,
    })
}

impl App {
    /// What is being dragged, if it is something for the editors.
    pub fn load(&self) -> Option<Load> {
        let press = self.pressed.as_ref().filter(|p| p.dragging)?;
        match &press.hit {
            Hit::Tab(id, index) => {
                let group = self.groups.iter().find(|g| g.id == *id)?;
                let own = group.tabs.get(*index)?.id;
                let chosen = group.chosen();
                Some(Load::Tabs(*id, if chosen.contains(&own) { chosen } else { vec![own] }))
            }
            Hit::Tabs(id) | Hit::SingleTab(id) => self.groups.iter().any(|g| g.id == *id && !g.tabs.is_empty()).then_some(Load::Group(*id)),
            Hit::ExplorerRow(_) | Hit::RowPart(..) => {
                let files: Vec<PathBuf> = self.explorer.dragged.iter().filter(|p| !self.explorer.rows.iter().any(|n| n.path == **p && n.is_dir)).cloned().collect();
                (!files.is_empty()).then_some(Load::Files(files))
            }
            Hit::Row(super::Area::OpenEditors, index) => self.dragged_editors(*index).map(|(group, tabs)| Load::Tabs(group, tabs)),
            Hit::TerminalTab(id) | Hit::TerminalAction(id, "title") => Some(Load::Terminals(self.terminals.held(*id))),
            _ => None,
        }
    }

    /// Where what is dragged would go.
    pub fn landing(&self) -> Option<Landing> {
        let load = self.load()?;
        // The list of open editors takes tabs between its rows.
        if matches!(load, Load::Tabs(..)) && let Some((group, at, mark)) = self.open_editors_landing() {
            return Some(Landing::Between { group, at, mark });
        }
        let (x, y) = self.mouse;
        let (id, rect) = self.group_places().0.into_iter().find(|(_, r)| r.contains(x, y))?;
        let group = self.groups.iter().find(|g| g.id == id)?;
        let multiple = self.tabs_shown() == "multiple" && !group.tabs.is_empty();
        if multiple && y < rect.y + group.bars {
            return self.landing_between(&load, id, rect);
        }
        if self.mods.shift && !matches!(load, Load::Terminals(_)) && let Some(landing) = self.landing_in_text(id) {
            return Some(landing);
        }
        let own = match &load {
            Load::Tabs(from, tabs) => *from == id && (group.tabs.len() < 2 || tabs.len() == group.tabs.len()),
            Load::Group(from) => *from == id,
            Load::Files(_) | Load::Terminals(_) => false,
        };
        if own && (!self.mods.ctrl || matches!(load, Load::Group(_))) {
            // It is all there is in the group: nothing would change.
            return None;
        }
        let top = if multiple { group.bars } else { 0.0 };
        let area = Rect::new(rect.x, rect.y + top, rect.w, rect.h - top);
        let splits = self.config.bool("workbench.editor.splitOnDragAndDrop") != self.mods.alt;
        let beside = self.config.str("workbench.editor.openSideBySideDirection") != "down";
        let side = if splits { side_at((x - area.x, y - area.y), (area.w, area.h), matches!(load, Load::Group(_)), beside) } else { None };
        let place = match side {
            None => area,
            Some(Side::Up) => Rect { h: area.h / 2.0, ..area },
            Some(Side::Down) => Rect::new(area.x, area.y + area.h / 2.0, area.w, area.h / 2.0),
            Some(Side::Left) => Rect { w: area.w / 2.0, ..area },
            Some(Side::Right) => Rect::new(area.x + area.w / 2.0, area.y, area.w / 2.0, area.h),
        };
        Some(Landing::Onto { group: id, side, place })
    }

    fn landing_between(&self, load: &Load, id: GroupId, rect: Rect) -> Option<Landing> {
        if *load == Load::Group(id) {
            return None;
        }
        let (x, y) = self.mouse;
        let tabs: Vec<(usize, Rect)> = self.regions.iter().filter_map(|r| if let Hit::Tab(g, index) = r.hit { (g == id).then_some((index, r.rect)) } else { None }).collect();
        let found = tabs.iter().rev().find(|(_, place)| place.contains(x, y)).copied();
        let Some((index, place)) = found else {
            // Beside the tabs it comes after the last.
            let (last, place) = tabs.iter().copied().max_by_key(|(index, _)| *index).unwrap_or((0, Rect::new(rect.x, rect.y, 0.0, self.tab_height())));
            return Some(Landing::Between { group: id, at: last + 1, mark: Rect::new(place.right() - 1.0, place.y, 2.0, place.h) });
        };
        let after = x > place.x + place.w / 2.0;
        let beside = |other: usize| tabs.iter().any(|(at, r)| *at == other && r.y == place.y);
        // The line lies over that between two tabs, and before the first it has none to cover.
        let mark = match after {
            false if index > 0 && beside(index - 1) => Rect::new(place.x - 1.0, place.y, 3.0, place.h),
            false => Rect::new(place.x, place.y, 2.0, place.h),
            true if beside(index + 1) => Rect::new(place.right() - 1.0, place.y, 3.0, place.h),
            true if tabs.iter().any(|(at, _)| *at == index + 1) => Rect::new(place.right() - 2.0, place.y, 2.0, place.h),
            true => Rect::new(place.right() - 1.0, place.y, 2.0, place.h),
        };
        Some(Landing::Between { group: id, at: index + usize::from(after), mark })
    }

    /// The place in the text below the mouse, where something can be put into it.
    fn landing_in_text(&self, id: GroupId) -> Option<Landing> {
        let geometry = self.geometries.get(&id).filter(|g| g.rect.contains(self.mouse.0, self.mouse.1))?;
        let Content::Code(view) = &self.groups.iter().find(|g| g.id == id)?.tab()?.content else { return None };
        let document = self.documents.get(&view.document).filter(|d| !d.read_only && self.config.bool("editor.dropIntoEditor.enabled"))?;
        let at = geometry.offset_at(view, document, self.mouse.0, self.mouse.1);
        let (row, cell) = view.cell_of(&document.buffer, document.buffer.position(at), document.indent.tab);
        let cell = cell + super::code::hints_before(document, &self.config, at);
        let mark = Rect::new(geometry.text_x + cell as f32 * geometry.cell - view.scroll_x, geometry.row_y(view, row), 2.0, geometry.line_height);
        Some(Landing::Text { group: id, at, mark })
    }

    /// Something in hand over a tab for a while shows that tab.
    pub fn drag_over_tab(&mut self) {
        let over = match self.hit_at(self.mouse.0, self.mouse.1) {
            Some(Hit::Tab(group, index)) if self.load().is_some() => Some((group, index)),
            _ => None,
        };
        let Some(over) = over else {
            self.dwell = None;
            return;
        };
        match self.dwell {
            Some((tab, since)) if tab == over => {
                if since.elapsed() >= OPENS_AFTER {
                    self.dwell = None;
                    if let Some(group) = self.group_by_id(over.0).filter(|g| g.active != over.1) {
                        group.go_to(over.1);
                    }
                }
            }
            _ => self.dwell = Some((over, Instant::now())),
        }
    }

    /// The view that is being dragged.
    pub fn view_in_hand(&self) -> Option<super::parts::Container> {
        self.view_of_hit(&self.pressed.as_ref().filter(|p| p.dragging)?.hit)
    }

    /// Shows where what is dragged would go, and what it is.
    pub fn paint_landing(&mut self, p: &mut Painter<Hit>) {
        if let Some(view) = self.view_in_hand() {
            if let Some((_, _, mark, line)) = self.view_landing(view) {
                p.fill(mark, self.color(if line { "activityBar.dropBorder" } else { "sideBar.dropBackground" }));
            }
            return self.paint_drag_image(p, &view.title());
        }
        if let Some((_, since)) = self.dwell {
            self.wake_in(OPENS_AFTER.saturating_sub(since.elapsed()) + Duration::from_millis(5));
        }
        let Some(load) = self.load() else { return };
        let landing = self.landing();
        if let Some(Landing::Text { mark, .. }) = &landing {
            let color = crate::gfx::Color::hex(if self.theme.kind.is_dark() { 0xaeafad } else { 0x000000 });
            (0..(mark.h / 4.0) as usize).for_each(|n| p.fill(Rect::new(mark.x, mark.y + 1.0 + n as f32 * 4.0, 2.0, 2.0), color));
        }
        if let Some(Landing::Onto { group, side, place }) = &landing {
            p.fill(*place, self.color("editorGroup.dropBackground"));
            if let Some(color) = self.theme.get("contrastActiveBorder") {
                p.dashed_border(place.inset(2.0, 2.0), color);
            }
            let text = self.groups.iter().find(|g| g.id == *group).and_then(|g| g.tab()).is_some_and(|t| matches!(t.content, Content::Code(_)));
            if side.is_none() && text && self.config.bool("editor.dropIntoEditor.enabled") {
                self.paint_drop_hint(p, *place);
            }
        }
        // Over the tree it is the tree's to show.
        if matches!(load, Load::Files(_)) && landing.is_none() {
            return;
        }
        let label = match &load {
            Load::Tabs(group, tabs) => {
                let first = self.pressed.as_ref().and_then(|press| if let Hit::Tab(_, index) = press.hit { Some(index) } else { None });
                let name = self.groups.iter().find(|g| g.id == *group).and_then(|g| g.tabs.get(first?)).map(|t| self.tab_name(t)).unwrap_or_default();
                if tabs.len() > 1 { format!("{name} + {}", tabs.len() - 1) } else { name }
            }
            Load::Group(group) => {
                let Some(group) = self.groups.iter().find(|g| g.id == *group) else { return };
                let name = group.tab().map(|t| self.tab_name(t)).unwrap_or_default();
                if group.tabs.len() > 1 && self.tabs_shown() == "multiple" { format!("{name} (+{})", group.tabs.len() - 1) } else { name }
            }
            Load::Files(files) => match files.as_slice() {
                [one] => super::editors::file_name(one),
                many => many.len().to_string(),
            },
            Load::Terminals(ids) => match ids.as_slice() {
                [one] => self.terminals.get(*one).map(|t| self.terminal_label(t)).unwrap_or_default(),
                many => many.len().to_string(),
            },
        };
        self.paint_drag_image(p, &label);
    }

    /// A small label that follows the mouse.
    pub fn paint_drag_image(&self, p: &mut Painter<Hit>, label: &str) {
        let ink = Ink::new(12.0, self.color("list.activeSelectionForeground"));
        let text = p.shorten(label, ink.font, 106.0).into_owned();
        let place = Rect::new(self.mouse.0 + 10.0, self.mouse.1 + 10.0, p.measure(&text, ink.font) + 14.0, 18.8);
        p.rounded(place, 9.4, self.color("list.activeSelectionBackground"));
        p.border(place, 9.4, p.hairline(), self.color("list.focusOutline"));
        p.text(Rect { x: place.x + 7.0, ..place }, &text, ink);
    }

    /// Says how to put something into the text instead of opening it.
    fn paint_drop_hint(&self, p: &mut Painter<Hit>, area: Rect) {
        let ink = Ink::new(13.0, self.color("editorGroup.dropIntoPromptForeground"));
        let parts = ["Hold ", if cfg!(target_os = "macos") { "⇧" } else { "Shift" }, " to drop into editor"];
        let widths = parts.map(|part| p.measure(part, ink.font));
        let (key, edge) = (widths[1] + 18.0, 7.8);
        let width = widths[0] + key + 2.0 + widths[2] + 2.0 * edge;
        let height = 17.0 + 2.0 * edge;
        let place = Rect::new((area.x + (area.w - width) / 2.0).round(), (area.y + (area.h - height) / 2.0).round(), width, height);
        p.fill(place, self.color("editorGroup.dropIntoPromptBackground"));
        if let Some(border) = self.theme.get("editorGroup.dropIntoPromptBorder") {
            p.border(place, 0.0, p.hairline(), border);
        }
        let mut x = place.x + edge;
        x += p.text(Rect { x, ..place }, parts[0], ink) + 1.0;
        let cap = Rect::new(x, place.y + edge - 1.0, key, 19.0);
        p.rounded(cap, 5.0, crate::gfx::Color::hex(0xffffff).alpha(0.05));
        p.border(cap, 5.0, p.hairline(), crate::gfx::Color::hex(0xcccccc).alpha(0.4));
        p.text_center(cap, parts[1], ink);
        p.text(Rect { x: x + key + 1.0, ..place }, parts[2], ink);
    }

    /// The button was let go: what is dragged goes where the mouse is.
    pub fn drop_load(&mut self, load: Load, landing: Landing) {
        let copy = self.mods.ctrl;
        match (load, landing) {
            (load, Landing::Text { group, at, .. }) => {
                let files = match load {
                    Load::Terminals(_) => return,
                    Load::Files(files) => files,
                    Load::Tabs(from, tabs) => self.paths_of(from, &tabs),
                    Load::Group(from) => self.paths_of(from, &self.tabs_of(from)),
                };
                self.activate_group(group);
                self.focus_editor();
                self.drop_into_text(&files, at);
            }
            (Load::Tabs(from, tabs), Landing::Between { group, at, .. }) => self.bring_tabs(from, &tabs, group, Some(at), copy && from != group),
            (Load::Tabs(from, tabs), Landing::Onto { group, side, .. }) => {
                let all = self.groups.iter().find(|g| g.id == from).is_some_and(|g| g.tabs.len() == tabs.len());
                match side {
                    // The group goes as it is, instead of leaving an empty one behind.
                    Some(side) if all && !copy && self.config.bool("workbench.editor.closeEmptyGroups") => self.move_group(from, group, side),
                    Some(side) => {
                        let to = self.split_group(group, side);
                        self.bring_tabs(from, &tabs, to, None, copy);
                    }
                    None if from != group => self.bring_tabs(from, &tabs, group, None, copy),
                    None => {}
                }
            }
            (Load::Group(from), Landing::Between { group, at, .. }) => {
                let tabs = self.tabs_of(from);
                self.bring_tabs(from, &tabs, group, Some(at), copy);
                self.leave_if_empty(from);
            }
            (Load::Group(from), Landing::Onto { group, side, .. }) => match side {
                Some(side) if copy => {
                    let tabs = self.tabs_of(from);
                    let to = self.split_group(group, side);
                    self.bring_tabs(from, &tabs, to, None, true);
                }
                Some(side) => self.move_group(from, group, side),
                None if from != group => {
                    let tabs = self.tabs_of(from);
                    self.bring_tabs(from, &tabs, group, None, copy);
                    self.leave_if_empty(from);
                }
                None => {}
            },
            (Load::Files(files), Landing::Onto { group, side, .. }) => {
                self.active_group = match side {
                    Some(side) => self.split_group(group, side),
                    None => group,
                };
                self.open_dropped(&files, None);
            }
            (Load::Files(files), Landing::Between { group, at, .. }) => {
                self.active_group = group;
                self.open_dropped(&files, Some(at));
            }
            (Load::Terminals(ids), Landing::Onto { group, side, .. }) => {
                self.active_group = match side {
                    Some(side) => self.split_group(group, side),
                    None => group,
                };
                return ids.into_iter().for_each(|id| self.move_to_editor(id, Show { here: true, ..Show::default() }));
            }
            (Load::Terminals(ids), Landing::Between { group, at, .. }) => {
                self.active_group = group;
                return ids.into_iter().enumerate().for_each(|(n, id)| self.move_to_editor(id, Show { here: true, place: Some(at + n), ..Show::default() }));
            }
        }
        self.focus_editor();
    }

    /// The first file shows, and the others open behind it.
    fn open_dropped(&mut self, files: &[PathBuf], at: Option<usize>) {
        let mut first = at;
        for (n, file) in files.iter().enumerate() {
            self.open(file, Show { place: first.map(|at| at + n), here: true, background: n > 0, ..Show::default() });
            first = first.or(Some(self.group().active));
        }
    }

    /// Writes where files are into the text: as links where the language has some.
    fn drop_into_text(&mut self, files: &[PathBuf], at: usize) {
        let Some((_, document)) = self.active() else { return };
        let (markdown, own) = (document.language == "markdown", document.path().and_then(|p| p.parent()).map(PathBuf::from));
        let mut stops = 0;
        let parts: Vec<String> = files
            .iter()
            .map(|file| {
                if !markdown {
                    return escape(&self.relative(file));
                }
                stops += 1;
                let target = own.as_deref().map(|own| from_folder(own, file)).unwrap_or_else(|| file.display().to_string());
                let target = escape(&target.replace(' ', "%20"));
                if super::documents::is_image(file) { format!("![${{{stops}:alt text}}]({target})") } else { format!("[${{{stops}:text}}]({target})") }
            })
            .collect();
        if parts.is_empty() {
            return;
        }
        let body = parts.join(" ") + if markdown { "$0" } else { "" };
        self.edit(|editor| {
            editor.view.select(crate::text::Selections::single(crate::text::Selection::caret(at)));
            editor.insert_snippet(&body, 0, &|_| None);
        });
    }

    fn paths_of(&self, group: GroupId, tabs: &[TabId]) -> Vec<PathBuf> {
        let group = self.groups.iter().find(|g| g.id == group);
        tabs.iter().filter_map(|id| group.and_then(|g| self.tab_path(&g.tabs[g.find(*id)?]))).collect()
    }

    fn tabs_of(&self, group: GroupId) -> Vec<TabId> {
        self.groups.iter().find(|g| g.id == group).map(|g| g.tabs.iter().map(|t| t.id).collect()).unwrap_or_default()
    }

    fn leave_if_empty(&mut self, group: GroupId) {
        if self.groups.len() > 1 && self.groups.iter().any(|g| g.id == group && g.tabs.is_empty()) {
            self.remove_group(group);
        }
    }

    /// Puts a group to one side of another.
    pub fn move_group(&mut self, group: GroupId, target: GroupId, side: Side) {
        if group == target {
            return;
        }
        let sizing = self.config.str("workbench.editor.splitSizing").to_string();
        self.pane.remove(group, &sizing);
        self.pane.split(target, group, side, &sizing);
        self.active_group = group;
        self.focus_editor();
    }

    /// Brings tabs into a group, before the tab of this number, or where new ones open.
    pub fn bring_tabs(&mut self, from: GroupId, tabs: &[TabId], to: GroupId, at: Option<usize>, copy: bool) {
        let mut at = at;
        let active = self.groups.iter().find(|g| g.id == from).and_then(|g| g.tab()).map(|t| t.id);
        let mut shown = None;
        for id in tabs {
            let Some(index) = self.groups.iter().find(|g| g.id == from).and_then(|g| g.find(*id)) else { continue };
            if from == to {
                // Those to the left leave a place behind.
                let Some(target) = at else { continue };
                let target = if index < target { target - 1 } else { target };
                if let Some(group) = self.group_by_id(to) {
                    group.shift(index, target);
                }
                at = Some(target + 1);
                continue;
            }
            let brought = if copy { self.copy_tab(from, index, to, at) } else { self.carry_tab(from, index, to, at) };
            if Some(*id) == active || shown.is_none() {
                shown = brought;
            }
            at = at.map(|at| at + 1);
        }
        self.active_group = to;
        if from != to {
            let group = self.group_mut();
            if let Some(index) = shown.and_then(|id| group.find(id)) {
                group.activate(index);
            }
            if self.config.bool("workbench.editor.closeEmptyGroups") {
                self.leave_if_empty(from);
            }
        }
        self.focus_editor();
        self.tab_shown();
    }

    /// Takes a tab from one group to another, and returns which tab shows it there.
    fn carry_tab(&mut self, from: GroupId, index: usize, to: GroupId, at: Option<usize>) -> Option<TabId> {
        let recent = self.config.bool("workbench.editor.focusRecentEditorAfterClose");
        let mut tab = self.group_by_id(from)?.remove(index, recent)?;
        tab.preview = false;
        // What is open there already does not get a second tab.
        let twin = self.twin(&tab.content, to);
        if let Some(twin) = twin {
            self.tab_gone(tab);
            return Some(twin);
        }
        let id = tab.id;
        self.put_tab(tab, to, at);
        Some(id)
    }

    fn copy_tab(&mut self, from: GroupId, index: usize, to: GroupId, at: Option<usize>) -> Option<TabId> {
        let content = {
            let tab = self.groups.iter().find(|g| g.id == from)?.tabs.get(index)?;
            if let Some(twin) = self.twin(&tab.content, to) {
                return Some(twin);
            }
            self.copy_of(tab)
        };
        // Settings and the like exist only once.
        let Some(content) = content else { return self.carry_tab(from, index, to, at) };
        let id = TabId(self.next_id());
        let tab = super::groups::Tab { id, content, preview: false, pinned: false };
        self.tab_came(&tab);
        self.put_tab(tab, to, at);
        Some(id)
    }

    fn put_tab(&mut self, tab: super::groups::Tab, to: GroupId, at: Option<usize>) {
        let position = self.config.str("workbench.editor.openPositioning").to_string();
        let spot = at.map_or(Spot::By(&position), Spot::Before);
        let old = self.group_by_id(to).and_then(|g| g.insert(tab, spot));
        if let Some(old) = old {
            self.tab_gone(old);
        }
    }

    /// The tab of a group that shows the same.
    fn twin(&self, content: &Content, group: GroupId) -> Option<TabId> {
        let group = self.groups.iter().find(|g| g.id == group)?;
        group.tabs.iter().find(|t| self.shows_same(&t.content, content)).map(|t| t.id)
    }
}

/// Text as a snippet that stands for itself.
fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('$', "\\$").replace('}', "\\}")
}

/// The way from a folder to a file.
fn from_folder(folder: &std::path::Path, file: &std::path::Path) -> String {
    let shared = folder.components().zip(file.components()).take_while(|(a, b)| a == b).count();
    let up = folder.components().count() - shared;
    let down: PathBuf = file.components().skip(shared).collect();
    "../".repeat(up) + &down.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::term::input::Mods;
    use crate::workbench::tests::{Stage, app};

    /// Tabs called by their numbers.
    fn stage(count: usize) -> Stage {
        let mut app = app();
        (1..=count).for_each(|n| {
            app.new_untitled(&n.to_string(), None);
        });
        Stage::new(app)
    }

    fn tab(stage: &Stage, group: usize, index: usize) -> Hit {
        Hit::Tab(stage.app.pane.groups()[group], index)
    }

    #[test]
    fn tabs_are_dragged_within_and_between_groups() {
        let mut stage = stage(4);
        let to = stage.place(&tab(&stage, 0, 2));
        stage.drag(&tab(&stage, 0, 0), (to.x + 3.0, to.y + 10.0), Mods::NONE);
        assert_eq!(stage.tabs(), [["2", "1", "3", "4"]]);
        // To the side of the text it gets a group of its own.
        stage.drag(&tab(&stage, 0, 1), (1430.0, 500.0), Mods::NONE);
        assert_eq!(stage.tabs(), [vec!["2", "3", "4"], vec!["1"]]);
        assert_eq!(stage.app.active_group, stage.app.pane.groups()[1]);
        // Before the first tab of the other group, and with Ctrl it stays where it was, too.
        let first = stage.place(&tab(&stage, 1, 0));
        stage.drag(&tab(&stage, 0, 0), (first.x + 2.0, first.y + 5.0), Mods { ctrl: true, ..Mods::NONE });
        assert_eq!(stage.tabs(), [vec!["2", "3", "4"], vec!["2", "1"]]);
        stage.drag(&tab(&stage, 0, 1), (first.x + 2.0, first.y + 5.0), Mods::NONE);
        assert_eq!(stage.tabs(), [vec!["2", "4"], vec!["3", "2", "1"]]);
        // Into the middle of a group it opens beside the active tab.
        let text = stage.place(&Hit::Code(stage.app.pane.groups()[0], super::super::code::Spot::Text));
        stage.drag(&tab(&stage, 1, 2), (text.x + text.w / 2.0, text.y + text.h / 2.0), Mods::NONE);
        assert_eq!(stage.tabs(), [vec!["2", "1", "4"], vec!["3", "2"]]);
        // What is there already is not opened twice, and an emptied group is gone.
        stage.drag(&tab(&stage, 1, 0), (text.x + text.w / 2.0, text.y + text.h / 2.0), Mods::NONE);
        stage.drag(&tab(&stage, 1, 0), (text.x + text.w / 2.0, text.y + text.h / 2.0), Mods::NONE);
        assert_eq!(stage.tabs().len(), 1);
        assert_eq!(stage.app.tab_name(stage.app.group().tab().unwrap()), "2");
    }

    #[test]
    fn several_tabs_are_dragged_at_once() {
        let mut stage = stage(4);
        let ctrl = Mods { ctrl: true, ..Mods::NONE };
        stage.click(&tab(&stage, 0, 0));
        stage.click_with(&tab(&stage, 0, 2), ctrl);
        assert_eq!(stage.app.group().chosen().len(), 2);
        stage.drag(&tab(&stage, 0, 0), (1430.0, 500.0), Mods::NONE);
        assert_eq!(stage.tabs(), [["2", "4"], ["1", "3"]]);
        // A click on one of several leaves only that chosen.
        let shift = Mods { shift: true, ..Mods::NONE };
        stage.click(&tab(&stage, 1, 0));
        stage.click_with(&tab(&stage, 1, 1), shift);
        assert_eq!(stage.app.group().chosen().len(), 2);
        stage.click(&tab(&stage, 1, 0));
        assert_eq!(stage.app.group().chosen().len(), 1);
    }

    #[test]
    fn whole_groups_are_dragged_by_the_room_beside_their_tabs() {
        let mut stage = stage(2);
        // Without the side bar there is room beside the tabs in the middle of their bar.
        stage.app.run("workbench.action.toggleSidebarVisibility");
        stage.draw();
        stage.drag(&tab(&stage, 0, 1), (1430.0, 500.0), Mods::NONE);
        stage.app.new_untitled("3", None);
        stage.draw();
        let groups = stage.app.pane.groups();
        let left = stage.place(&Hit::Code(groups[0], super::super::code::Spot::Text));
        // To the left of the other group.
        stage.drag(&Hit::Tabs(groups[1]), (left.x + 5.0, left.y + 200.0), Mods::NONE);
        assert_eq!(stage.tabs(), [vec!["2", "3"], vec!["1"]]);
        // Among its tabs they become one.
        let one = stage.place(&Hit::Tab(groups[0], 0));
        stage.drag(&Hit::Tabs(groups[1]), (one.right() - 4.0, one.y + 5.0), Mods::NONE);
        assert_eq!(stage.tabs(), [["1", "2", "3"]]);
    }

    #[test]
    fn a_tab_that_something_is_held_over_shows() {
        let mut stage = stage(3);
        stage.hold(&tab(&stage, 0, 2), stage.at(&tab(&stage, 0, 0)), Mods::NONE);
        assert_eq!(stage.app.group().active, 2);
        if let Some((_, since)) = &mut stage.app.dwell {
            *since -= OPENS_AFTER;
        }
        let place = stage.at(&tab(&stage, 0, 0));
        stage.mouse(crate::term::input::MouseKind::Drag(crate::term::input::Button::Left), place, Mods::NONE);
        assert_eq!(stage.app.group().active, 0);
    }

    #[test]
    fn links_lead_from_one_file_to_another() {
        let way = |folder: &str, file: &str| from_folder(std::path::Path::new(folder), std::path::Path::new(file));
        assert_eq!(way("/p", "/p/src/a.rs"), "src/a.rs");
        assert_eq!(way("/p/docs/guide", "/p/src/a.rs"), "../../src/a.rs");
        assert_eq!(way("/p/docs", "/p/docs/b.md"), "b.md");
    }

    #[test]
    fn the_edges_ask_for_a_new_group() {
        let at = |x: f32, y: f32| side_at((x, y), (1000.0, 600.0), false, true);
        assert_eq!(at(500.0, 300.0), None);
        assert_eq!(at(150.0, 300.0), None, "a tenth is enough of an edge");
        assert_eq!(at(50.0, 300.0), Some(Side::Left));
        assert_eq!(at(950.0, 20.0), Some(Side::Right), "in the corners the sides win");
        assert_eq!(at(500.0, 20.0), Some(Side::Up));
        assert_eq!(at(500.0, 580.0), Some(Side::Down));
        assert_eq!(side_at((250.0, 300.0), (1000.0, 600.0), true, true), Some(Side::Left), "a group needs less aim");
        assert_eq!(side_at((50.0, 20.0), (1000.0, 600.0), false, false), Some(Side::Up));
        assert_eq!(side_at((50.0, 300.0), (1000.0, 600.0), false, false), Some(Side::Left));
    }
}
