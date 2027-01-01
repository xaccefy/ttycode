//! The "Open Editors" section of the explorer: all tabs, below the groups they are in.

use std::path::PathBuf;

use super::groups::{Content, GroupId, Tab, TabId};
use super::list::ROW;
use super::names;
use super::panes::Section;
use super::popups::Entry;
use super::tree::{Opened, Row};
use super::{App, Area, Hit, Viewlet, paint_file_icon};
use crate::editor::document::Origin;
use crate::gfx::{Ink, Painter, Pointer, Rect, icons::codicon};

/// Before the number of a text without a file, where a comparison wants a path.
pub const UNTITLED: &str = "untitled:";

/// The name of the section where the open and hidden ones are listed.
pub const NAME: &str = "openEditors";

#[derive(Debug, Clone, PartialEq)]
pub enum OpenRow {
    /// A group, with its number on the screen. Only named when there are several.
    Group(GroupId, usize),
    Tab(GroupId, TabId),
}

#[derive(Default)]
pub struct OpenEditors {
    pub rows: Vec<OpenRow>,
    /// The tab the list went to last.
    active: Option<TabId>,
}

/// What the commands of its menu do.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Deed {
    Beside,
    CopyPath,
    CopyRelative,
    Reopen,
    Save,
    Revert,
    CompareSaved,
    CompareWith,
    SelectForCompare,
    CompareBoth,
    Close,
    CloseOthers,
    CloseSaved,
    CloseAll,
}

impl App {
    fn open_tab_at(&self, index: usize) -> Option<(GroupId, usize, &Tab)> {
        let OpenRow::Tab(group, id) = self.open_editors.rows.get(index)? else { return None };
        let own = self.groups.iter().find(|g| g.id == *group)?;
        let at = own.find(*id)?;
        Some((*group, at, &own.tabs[at]))
    }

    /// How high the section is at least and at most: it grows with its rows up to a number of them.
    pub fn open_editors_section(&self, open: bool) -> Section {
        let count = self.groups.iter().map(|g| g.tabs.len()).sum::<usize>() + if self.groups.len() > 1 { self.groups.len() } else { 0 };
        let number = |key: &str| self.config.number(key).max(0.0) as usize;
        let least = number("explorer.openEditors.visible").max(1).min(count) as f32 * ROW;
        let most = number("explorer.openEditors.minVisible").max(count) as f32 * ROW;
        Section { least, most, ..Section::new(NAME, open) }
    }

    /// Lists the tabs anew. The list goes along when another tab becomes active.
    pub fn refresh_open_editors(&mut self) {
        let several = self.groups.len() > 1;
        let order = self.config.str("explorer.openEditors.sortOrder");
        let mut rows = Vec::new();
        for (number, id) in self.pane.groups().into_iter().enumerate() {
            let Some(group) = self.groups.iter().find(|g| g.id == id) else { continue };
            if several {
                rows.push(OpenRow::Group(id, number + 1));
            }
            let mut tabs: Vec<&Tab> = group.tabs.iter().collect();
            match order {
                "alphabetical" => tabs.sort_by(|a, b| names::compare(&self.tab_name(a), &self.tab_name(b))),
                // What is no file comes first.
                "fullPath" => tabs.sort_by_key(|t| (self.tab_path(t), self.tab_name(t))),
                _ => {}
            }
            rows.extend(tabs.into_iter().map(|t| OpenRow::Tab(id, t.id)));
        }
        let active = self.group().tab().map(|t| t.id);
        let others = rows != self.open_editors.rows;
        if !others && active == self.open_editors.active {
            return;
        }
        (self.open_editors.rows, self.open_editors.active) = (rows, active);
        let at = self.open_editors.rows.iter().position(|r| matches!(r, OpenRow::Tab(g, t) if *g == self.active_group && Some(*t) == active));
        let count = self.open_editors.rows.len();
        let list = self.list_mut(Area::OpenEditors);
        list.count = count;
        list.chosen.clear();
        list.focus = None;
        if let Some(at) = at {
            list.choose(at);
            self.focus_row(Area::OpenEditors, at, false);
        }
    }

    pub fn open_editor_row(&self, index: usize) -> Option<Row> {
        Some(match self.open_editors.rows.get(index)? {
            OpenRow::Group(_, number) => Row::new(0, format!("Group {number}")),
            OpenRow::Tab(..) => {
                let (_, _, tab) = self.open_tab_at(index)?;
                let path = self.tab_path(tab);
                let mark = path.as_deref().and_then(|p| self.file_decoration(p, false));
                let mut folder = path.as_deref().and_then(|p| p.parent()).map(|p| self.relative(p)).unwrap_or_default();
                // One without a file that goes by its first line says which one it is.
                if let Some(own) = self.untitled_number(tab) {
                    folder = own;
                }
                let tooltip = path.map_or_else(|| self.tab_name(tab), |p| p.display().to_string());
                Row {
                    color: mark.as_ref().map(|(_, color)| *color).filter(|_| self.config.bool("explorer.decorations.colors")),
                    letter: mark.filter(|(letter, _)| !letter.is_empty() && self.config.bool("explorer.decorations.badges")),
                    description: folder,
                    tooltip,
                    ..Row::new(0, self.tab_name(tab))
                }
            }
        })
    }

    pub fn show_open_editor(&mut self, index: usize, how: Opened) {
        let group = match self.open_editors.rows.get(index) {
            Some(OpenRow::Group(group, _)) => *group,
            Some(OpenRow::Tab(group, _)) => *group,
            None => return,
        };
        let focus = self.focus;
        let Some((_, at, tab)) = self.open_tab_at(index) else {
            self.activate_group(group);
            if how == Opened::Fully { self.focus_editor() } else { self.focus = focus }
            return;
        };
        let path = self.tab_path(tab);
        if how == Opened::Kept {
            return self.close_tab(group, at);
        }
        if how.is_beside() {
            match path {
                Some(path) => self.open_from_list(&path, how.show()),
                // What is no file can only be shown twice.
                None => {
                    self.show_open_editor(index, Opened::Fully);
                    self.run("workbench.action.splitEditor");
                }
            }
            return;
        }
        self.active_group = group;
        if let Some(own) = self.group_by_id(group) {
            own.activate(at);
            if how == Opened::Fully && let Some(tab) = own.tabs.get_mut(at) {
                tab.preview = false;
            }
        }
        self.tab_shown();
        if how == Opened::Fully { self.focus_editor() } else { self.focus = focus }
        // It is already where the list is.
        self.open_editors.active = self.group().tab().map(|t| t.id);
    }

    pub fn open_editor_action(&mut self, index: usize, action: &str) {
        match (action, self.open_editors.rows.get(index)) {
            ("close", _) => {
                let Some((group, at, tab)) = self.open_tab_at(index) else { return };
                // One that is pinned is only let go of.
                if tab.pinned {
                    self.press_tab_button(group, at);
                } else {
                    self.close_tab(group, at);
                }
            }
            ("closeGroup", Some(OpenRow::Group(group, _))) => {
                let tabs = self.groups.iter().find(|g| g.id == *group).map(|g| g.tabs.iter().map(|t| t.id).collect()).unwrap_or_default();
                self.close_tabs(tabs);
            }
            ("saveGroup", Some(OpenRow::Group(group, _))) => self.save_group(*group),
            _ => {}
        }
    }

    fn save_group(&mut self, group: GroupId) {
        let documents: Vec<_> = self.groups.iter().filter(|g| g.id == group).flat_map(|g| &g.tabs).flat_map(|t| t.documents()).collect();
        for id in documents {
            if self.documents.get(&id).is_some_and(|d| d.is_dirty()) {
                self.save(id, true);
            }
        }
    }

    pub fn open_editor_menu(&mut self, index: usize) -> Vec<Entry> {
        let entry = |label: &str, command: &str, deed: Deed| {
            let keys = self.keymap.lookup(command, Some(self)).map(|b| crate::keys::chord_label(&b.chord)).unwrap_or_default();
            Entry::action(label, move |app: &mut App| app.do_with_editors(index, deed)).keys(&keys)
        };
        let mut out = Vec::new();
        if let Some(OpenRow::Group(group, _)) = self.open_editors.rows.get(index).cloned() {
            out.push(Entry::action("Save All", move |app: &mut App| app.save_group(group)));
            out.push(Entry::Separator);
            out.push(entry("Close Saved", "workbench.action.closeUnmodifiedEditors", Deed::CloseSaved));
            out.push(entry("Close All", "workbench.action.closeEditorsInGroup", Deed::CloseAll));
            return out;
        }
        let Some((_, _, tab)) = self.open_tab_at(index) else { return out };
        let (file, dirty) = (self.tab_path(tab).is_some(), self.tab_dirty(tab));
        let chosen = self.list(Area::OpenEditors).map_or(1, |l| l.meant(index).len());
        let text = matches!(tab.content, Content::Code(_));
        if file || text {
            out.extend([entry("Open to the Side", "explorer.openToSide", Deed::Beside), Entry::Separator]);
        }
        if file {
            out.extend([entry("Copy Path", "copyFilePath", Deed::CopyPath), entry("Copy Relative Path", "copyRelativeFilePath", Deed::CopyRelative), Entry::Separator]);
        }
        if file || text {
            out.extend([entry("Reopen Editor With...", "workbench.action.reopenWithEditor", Deed::Reopen), Entry::Separator]);
        }
        if dirty {
            out.push(entry("Save", "workbench.action.files.save", Deed::Save));
            if file {
                out.push(entry("Revert File", "workbench.action.files.revert", Deed::Revert));
            }
            out.push(Entry::Separator);
        }
        if self.to_compare(tab).is_some() {
            if file && dirty {
                out.push(entry("Compare with Saved", "workbench.files.action.compareWithSaved", Deed::CompareSaved));
            }
            if self.for_compare.is_some() && chosen == 1 {
                out.push(entry("Compare with Selected", "compareFiles", Deed::CompareWith));
            }
            out.push(if chosen == 2 { entry("Compare Selected", "compareSelected", Deed::CompareBoth) } else { entry("Select for Compare", "selectForCompare", Deed::SelectForCompare) });
            out.push(Entry::Separator);
        }
        out.extend([
            entry("Close", "workbench.action.closeActiveEditor", Deed::Close),
            entry("Close Others", "workbench.action.closeOtherEditors", Deed::CloseOthers),
            entry("Close Saved", "workbench.action.closeUnmodifiedEditors", Deed::CloseSaved),
            entry("Close All", "workbench.action.closeEditorsInGroup", Deed::CloseAll),
        ]);
        out
    }

    /// What a tab is known by to a comparison: its file, or else the number of its text.
    fn to_compare(&self, tab: &Tab) -> Option<PathBuf> {
        if let Some(path) = self.tab_path(tab) {
            return Some(path);
        }
        let Content::Code(view) = &tab.content else { return None };
        let document = self.documents.get(&view.document).filter(|d| matches!(d.origin, Origin::Untitled(_)))?;
        Some(format!("{UNTITLED}{}", document.name()).into())
    }

    fn do_with_editors(&mut self, index: usize, deed: Deed) {
        let rows = self.list(Area::OpenEditors).map(|l| l.meant(index)).unwrap_or_default();
        let tabs: Vec<(GroupId, TabId)> = rows.iter().filter_map(|r| self.open_editors.rows.get(*r)).filter_map(|r| if let OpenRow::Tab(g, t) = r { Some((*g, *t)) } else { None }).collect();
        let group = match self.open_editors.rows.get(index) {
            Some(OpenRow::Group(group, _) | OpenRow::Tab(group, _)) => *group,
            None => return,
        };
        let paths: Vec<PathBuf> = rows.iter().filter_map(|r| self.tab_path(self.open_tab_at(*r)?.2)).collect();
        let compared: Vec<PathBuf> = rows.iter().filter_map(|r| self.to_compare(self.open_tab_at(*r)?.2)).collect();
        let documents: Vec<_> = rows.iter().filter_map(|r| self.open_tab_at(*r)).flat_map(|(_, _, t)| t.documents()).collect();
        let in_group = |keep: &dyn Fn(&App, &Tab) -> bool| -> Vec<TabId> { self.groups.iter().filter(|g| g.id == group).flat_map(|g| &g.tabs).filter(|t| keep(self, t)).map(|t| t.id).collect() };
        match deed {
            Deed::Beside => self.show_open_editor(index, Opened::BesideFully),
            Deed::CopyPath | Deed::CopyRelative => {
                let one = |p: &PathBuf| if deed == Deed::CopyPath { p.display().to_string() } else { self.relative(p) };
                let text = paths.iter().map(one).collect::<Vec<_>>().join("\n");
                self.clipboard.write_text(&text);
            }
            Deed::Reopen | Deed::Revert => {
                self.show_open_editor(index, Opened::Preview);
                self.focus_editor();
                self.run(if deed == Deed::Revert { "workbench.action.files.revert" } else { "workbench.action.reopenWithEditor" });
            }
            Deed::Save => documents.into_iter().for_each(|id| self.save(id, true)),
            Deed::CompareSaved => paths.first().into_iter().for_each(|p| self.compare_with_saved(p)),
            Deed::SelectForCompare => self.for_compare = compared.into_iter().next(),
            Deed::CompareWith => {
                if let (Some(left), Some(right)) = (self.for_compare.clone(), compared.first()) {
                    self.compare(&left, right);
                }
            }
            Deed::CompareBoth => {
                if let [left, right] = compared.as_slice() {
                    self.compare(left, right);
                }
            }
            Deed::Close => self.close_tabs(tabs.into_iter().map(|(_, t)| t).collect()),
            Deed::CloseOthers => {
                let others = in_group(&|_, t| !t.pinned && !tabs.iter().any(|(_, own)| *own == t.id));
                self.close_tabs(others);
            }
            Deed::CloseSaved => {
                let saved = in_group(&|app, t| !t.pinned && !app.tab_dirty(t));
                self.close_tabs(saved);
            }
            Deed::CloseAll => {
                let all = in_group(&|_, t| !t.pinned);
                self.close_tabs(all);
            }
        }
    }

    /// The tabs that are dragged by a row.
    pub fn dragged_editors(&self, index: usize) -> Option<(GroupId, Vec<TabId>)> {
        let (group, _, tab) = self.open_tab_at(index)?;
        Some((group, vec![tab.id]))
    }

    /// Between which tabs one that is dragged over this list would go, and the line that shows it.
    pub fn open_editors_landing(&self) -> Option<(GroupId, usize, Rect)> {
        if self.config.str("explorer.openEditors.sortOrder") != "editorOrder" {
            return None;
        }
        let (x, y) = self.mouse;
        let found = self.regions.iter().rev().filter(|r| r.rect.contains(x, y)).find_map(|r| if let Hit::Row(Area::OpenEditors, index) = r.hit { Some((index, r.rect)) } else { None });
        let (index, place) = found?;
        let after = y > place.y + place.h / 2.0;
        let line = Rect::new(place.x, if after { place.bottom() - 1.0 } else { place.y }, place.w, 1.0);
        match self.open_editors.rows.get(index)? {
            OpenRow::Tab(..) => {
                let (group, at, _) = self.open_tab_at(index)?;
                Some((group, at + usize::from(after), line))
            }
            OpenRow::Group(group, _) if after || index == 0 => Some((*group, 0, Rect { y: place.bottom() - 1.0, ..line })),
            // Before a group it goes to the end of the one above.
            OpenRow::Group(..) => {
                let above = self.open_editors.rows[..index].iter().rev().find_map(|r| if let OpenRow::Group(g, _) = r { Some(*g) } else { None })?;
                let count = self.groups.iter().find(|g| g.id == above)?.tabs.len();
                Some((above, count, line))
            }
        }
    }

    /// Shows a section of the explorer and gives it the keyboard.
    pub fn focus_section(&mut self, name: &'static str) {
        self.sidebar.hidden.retain(|h| h != name);
        if !self.sidebar.open.contains(&name) {
            self.sidebar.open.push(name);
        }
        self.show_viewlet(Viewlet::Explorer, name == "folders");
        let area = match name {
            NAME => Area::OpenEditors,
            "outline" => Area::Outline,
            "timeline" => Area::Timeline,
            _ => return,
        };
        if area == Area::OpenEditors {
            self.refresh_open_editors();
        }
        self.focus = Self::focus_of(area);
    }

    /// How many files have changes that are not saved, beside the name of the section.
    /// How many files are not saved, beside the title if that leaves room for it before `end`.
    pub fn paint_unsaved(&self, p: &mut Painter<Hit>, head: Rect, end: f32) {
        let count = self.documents.values().filter(|d| d.is_dirty()).count();
        if count == 0 {
            return;
        }
        let title = p.measure("OPEN EDITORS", crate::gfx::ui(11.0));
        let ink = Ink::new(11.0, self.color("badge.foreground"));
        let text = format!("{count} unsaved");
        let place = Rect::new((head.x + 20.0 + title + 6.0).round(), head.y + 2.0, p.measure(&text, ink.font) + 8.0, 18.0);
        if place.right() > end {
            return;
        }
        p.rounded(place, 2.0, self.color("badge.background"));
        p.text_center(place, &text, ink);
    }

    pub fn paint_open_editors(&mut self, p: &mut Painter<Hit>, rect: Rect) {
        self.refresh_open_editors();
        let count = self.open_editors.rows.len();
        self.list_mut(Area::OpenEditors).layout(count, rect.h);
        p.region(rect, Hit::Scroll(Area::OpenEditors), Pointer::Default);
        let landing = if self.load().is_some() { self.open_editors_landing() } else { None };
        self.paint_with(p, Area::OpenEditors, rect, &mut |app, p, index, place, at| {
            let ground = app.paint_ground(p, Area::OpenEditors, index, place, at);
            let Some(row) = app.open_editor_row(index) else { return };
            p.region_with(place, Hit::Row(Area::OpenEditors, index), Pointer::Hand, (!row.tooltip.is_empty()).then(|| row.tooltip.clone()));
            let Some((_, _, tab)) = app.open_tab_at(index) else {
                p.text(Rect::new(place.x + 8.0, place.y, place.w, place.h), &row.label.to_uppercase(), Ink::new(11.0, ground.ink).bold());
                if ground.buttons {
                    for (at, (icon, tooltip, action)) in [("close-all", "Close Group", "closeGroup"), ("save-all", "Save All in Group", "saveGroup")].into_iter().enumerate() {
                        app.paint_action(p, Rect::new(place.right() - 20.0 - at as f32 * 20.0, place.y + 1.0, 20.0, 20.0), icon, ground.ink, tooltip, Hit::RowAction(Area::OpenEditors, index, action));
                    }
                }
                return;
            };
            // Before the name is the button to close it, or a sign that it is not saved.
            let button = Rect::new(place.x + 8.0, place.y + 1.0, 20.0, 20.0);
            let (dirty, shows) = (app.tab_dirty(tab), app.hovered(button) || ground.buttons || app.list(Area::OpenEditors).is_some_and(|l| l.focus == Some(index) || l.chosen.contains(&index)));
            if tab.pinned {
                app.paint_action(p, button, if dirty { "pinned-dirty" } else { "pinned" }, ground.ink, "Unpin Editor", Hit::RowAction(Area::OpenEditors, index, "close"));
            } else if dirty && !ground.hovered {
                p.icon(button, codicon("circle-filled"), 16.0, ground.ink);
            } else if shows {
                app.paint_action(p, button, "close", ground.ink, "Close Editor", Hit::RowAction(Area::OpenEditors, index, "close"));
            }
            let mut x = place.x + 28.0;
            if let Some(icon) = app.tab_icon(tab) {
                paint_file_icon(p, Rect::new(x, place.y, 16.0, place.h), &icon, 13.0, 1.0);
            }
            x += 22.0;
            let mut right = place.right() - 16.0;
            if let Some((letter, color)) = &row.letter {
                let ink = Ink::new(11.7, if ground.active { ground.ink } else { *color }).fade(0.75);
                let width = p.measure(letter, ink.font);
                p.text(Rect::new(right - width, place.y, width, place.h), letter, ink);
                right -= width + 5.0;
            }
            let color = row.color.filter(|_| !ground.active).unwrap_or(ground.ink);
            let mut ink = Ink::new(13.0, color);
            if tab.preview {
                ink = ink.italic();
            }
            x += p.text_fit(Rect::new(x, place.y, (right - x).max(0.0), place.h), &row.label, ink) + 6.0;
            if !row.description.is_empty() {
                p.text_more(Rect::new(x, place.y, (right - x).max(0.0), place.h), &row.description, Ink::new(11.7, color).fade(0.7));
            }
        });
        if let Some((_, _, line)) = landing {
            p.fill(line, self.color("list.dropBetweenBackground"));
        }
        self.paint_end(p, Area::OpenEditors, rect);
    }
}
