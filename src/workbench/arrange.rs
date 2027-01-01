//! Commands that arrange editors: groups, tabs by their number, and the list of what is open.

use std::time::{Duration, Instant};

use super::documents::Show;
use super::groups::{Divider, Group, GroupId, Pane, Side, TabId, neighbor};
use super::quick::Item;
use super::{App, fuzzy};
use crate::gfx::Rect;

const OPEN_AT: [&str; 9] = [
    "workbench.action.openEditorAtIndex1",
    "workbench.action.openEditorAtIndex2",
    "workbench.action.openEditorAtIndex3",
    "workbench.action.openEditorAtIndex4",
    "workbench.action.openEditorAtIndex5",
    "workbench.action.openEditorAtIndex6",
    "workbench.action.openEditorAtIndex7",
    "workbench.action.openEditorAtIndex8",
    "workbench.action.openEditorAtIndex9",
];

const FOCUS_AT: [&str; 8] = [
    "workbench.action.focusFirstEditorGroup",
    "workbench.action.focusSecondEditorGroup",
    "workbench.action.focusThirdEditorGroup",
    "workbench.action.focusFourthEditorGroup",
    "workbench.action.focusFifthEditorGroup",
    "workbench.action.focusSixthEditorGroup",
    "workbench.action.focusSeventhEditorGroup",
    "workbench.action.focusEighthEditorGroup",
];

/// Going through tabs in the order they were last used, while the keys for it come one after the
/// other: the order stays what it was at the first of them.
pub struct Cycle {
    order: Vec<TabId>,
    at: usize,
    last: Instant,
}

/// How long after one press another still belongs to the same round.
const SAME_ROUND: Duration = Duration::from_millis(1200);

/// Where a command such as `moveEditorToNextGroup` points.
fn side_in(name: &str) -> Option<Side> {
    Some(match name {
        "Left" => Side::Left,
        "Right" => Side::Right,
        "Above" | "Up" => Side::Up,
        "Below" | "Down" => Side::Down,
        _ => return None,
    })
}

impl App {
    /// Where the groups are, and the lines between them.
    pub fn group_places(&self) -> (Vec<(GroupId, Rect)>, Vec<Divider>) {
        let (mut places, mut dividers) = (Vec::new(), Vec::new());
        match self.maximized.filter(|id| *id == self.active_group && self.groups.len() > 1) {
            Some(id) => places.push((id, self.layout.editors)),
            None => self.pane.layout(self.layout.editors, &mut places, &mut dividers),
        }
        (places, dividers)
    }

    /// The group that lies beside another in a direction.
    pub fn group_beside(&self, from: GroupId, side: Side) -> Option<GroupId> {
        let room = if self.layout.editors.w > 0.0 { self.layout.editors } else { Rect::new(0.0, 0.0, 1200.0, 800.0) };
        let mut places = Vec::new();
        self.pane.layout(room, &mut places, &mut Vec::new());
        neighbor(&places, from, side)
    }

    /// The group a command names by its place, made if it is where one could be.
    fn group_named(&mut self, place: &str) -> Option<GroupId> {
        let order = self.pane.groups();
        let own = self.active_group;
        let at = order.iter().position(|g| *g == own)?;
        match place {
            "First" => order.first().copied(),
            "Last" => order.last().copied(),
            "Next" => order.get(at + 1).copied().or_else(|| Some(self.split_group(own, Side::Right))),
            "Previous" if at > 0 => order.get(at - 1).copied(),
            "Previous" => Some(self.split_group(own, Side::Left)),
            _ => {
                let side = side_in(place)?;
                self.group_beside(own, side).or_else(|| Some(self.split_group(own, side)))
            }
        }
    }

    pub fn arrange_command(&mut self, id: &str) -> bool {
        let order = self.pane.groups();
        let own = self.active_group;
        if let Some(index) = OPEN_AT.iter().position(|c| *c == id) {
            if index < self.group().tabs.len() {
                self.group_mut().activate(index);
                self.focus_editor();
                self.tab_shown();
            }
            return true;
        }
        if let Some(index) = FOCUS_AT.iter().position(|c| *c == id) {
            // The group after the last one is made; those further on are not.
            let target = match (order.get(index), order.last()) {
                (Some(group), _) => *group,
                (None, Some(last)) if index == order.len() => self.split_group(*last, Side::Right),
                _ => return true,
            };
            self.active_group = target;
            self.focus_editor();
            return true;
        }
        match id {
            "workbench.action.focusLastEditorGroup" => {
                self.active_group = order.last().copied().unwrap_or(own);
                self.focus_editor();
            }
            "workbench.action.focusNextGroup" | "workbench.action.focusPreviousGroup" => {
                let at = order.iter().position(|g| *g == own).unwrap_or(0);
                self.active_group = order[(at + if id.contains("Next") { 1 } else { order.len() - 1 }) % order.len()];
                self.focus_editor();
            }
            "workbench.action.moveEditorToNextGroup" | "workbench.action.moveEditorToPreviousGroup" | "workbench.action.moveEditorToFirstGroup" | "workbench.action.moveEditorToLastGroup"
            | "workbench.action.moveEditorToLeftGroup" | "workbench.action.moveEditorToRightGroup" | "workbench.action.moveEditorToAboveGroup" | "workbench.action.moveEditorToBelowGroup" => {
                if self.group().tabs.is_empty() {
                    return true;
                }
                let place = id.trim_start_matches("workbench.action.moveEditorTo").trim_end_matches("Group");
                let tabs = self.group().chosen();
                if let Some(to) = self.group_named(place).filter(|to| *to != own) {
                    self.bring_tabs(own, &tabs, to, None, false);
                }
            }
            "workbench.action.splitEditorToNextGroup" | "workbench.action.splitEditorToPreviousGroup" | "workbench.action.splitEditorToFirstGroup" | "workbench.action.splitEditorToLastGroup"
            | "workbench.action.splitEditorToLeftGroup" | "workbench.action.splitEditorToRightGroup" | "workbench.action.splitEditorToAboveGroup" | "workbench.action.splitEditorToBelowGroup" => {
                let place = id.trim_start_matches("workbench.action.splitEditorTo").trim_end_matches("Group");
                let tabs = self.group().chosen();
                if let Some(to) = self.group_named(place).filter(|to| *to != own && !tabs.is_empty()) {
                    self.bring_tabs(own, &tabs, to, None, true);
                }
            }
            "workbench.action.moveActiveEditorGroupLeft" | "workbench.action.moveActiveEditorGroupRight" | "workbench.action.moveActiveEditorGroupUp" | "workbench.action.moveActiveEditorGroupDown" => {
                let Some(side) = side_in(id.trim_start_matches("workbench.action.moveActiveEditorGroup")) else { return true };
                // With nobody that way, a neighbor in the other dimension will do.
                let others = if matches!(side, Side::Left | Side::Right) { [side, Side::Up, Side::Down] } else { [side, Side::Left, Side::Right] };
                if let Some(target) = others.into_iter().find_map(|s| self.group_beside(own, s)) {
                    self.move_group(own, target, side);
                }
            }
            "workbench.action.closeGroup" => {
                if self.group().tabs.is_empty() && order.len() > 1 {
                    self.remove_group(own);
                    self.focus_editor();
                }
            }
            "workbench.action.closeAllGroups" => {
                let tabs = self.groups.iter().flat_map(|g| &g.tabs).map(|t| t.id).collect();
                self.close_tabs(tabs);
                self.drop_empty_groups();
            }
            "workbench.action.closeEditorsInOtherGroups" => {
                let tabs = self.groups.iter().filter(|g| g.id != own).flat_map(|g| &g.tabs).filter(|t| !t.pinned).map(|t| t.id).collect();
                self.close_tabs(tabs);
            }
            "workbench.action.joinTwoGroups" => {
                let target = [Side::Right, Side::Down, Side::Left, Side::Up].into_iter().find_map(|s| self.group_beside(own, s));
                if let Some(target) = target {
                    self.merge_group(own, target);
                }
            }
            "workbench.action.joinAllGroups" => order.iter().filter(|g| **g != own).for_each(|g| self.merge_group(*g, own)),
            "workbench.action.toggleEditorGroupLayout" => self.pane.flip(),
            "workbench.action.evenEditorWidths" => {
                self.maximized = None;
                self.pane.even();
            }
            "workbench.action.toggleMaximizeEditorGroup" => self.maximized = if self.maximized.is_some() || order.len() < 2 { None } else { Some(own) },
            "workbench.action.minimizeOtherEditors" => {
                self.pane.expand(own, self.layout.editors);
            }
            "workbench.action.minimizeOtherEditorsHideSidebar" | "workbench.action.maximizeEditorHideSidebar" => {
                self.pane.expand(own, self.layout.editors);
                self.sidebar.visible = false;
                self.focus_editor();
            }
            "workbench.action.toggleEditorWidths" => {
                // Even if they were not, and the active one large if they were.
                let before = self.pane.clone();
                self.pane.even();
                if self.pane == before {
                    self.pane.expand(own, self.layout.editors);
                }
            }
            "workbench.action.editorLayoutSingle" => self.apply_layout(1, |g| Pane::Group(g[0])),
            "workbench.action.editorLayoutTwoColumns" => self.apply_layout(2, |g| Pane::row(false, g.iter().map(|g| Pane::Group(*g)).collect())),
            "workbench.action.editorLayoutThreeColumns" => self.apply_layout(3, |g| Pane::row(false, g.iter().map(|g| Pane::Group(*g)).collect())),
            "workbench.action.editorLayoutTwoRows" => self.apply_layout(2, |g| Pane::row(true, g.iter().map(|g| Pane::Group(*g)).collect())),
            "workbench.action.editorLayoutThreeRows" => self.apply_layout(3, |g| Pane::row(true, g.iter().map(|g| Pane::Group(*g)).collect())),
            "workbench.action.editorLayoutTwoByTwoGrid" => self.apply_layout(4, |g| Pane::row(false, g.chunks(2).map(|pair| Pane::row(true, pair.iter().map(|g| Pane::Group(*g)).collect())).collect())),
            "workbench.action.editorLayoutTwoRowsRight" => self.apply_layout(3, |g| Pane::row(false, vec![Pane::Group(g[0]), Pane::row(true, vec![Pane::Group(g[1]), Pane::Group(g[2])])])),
            "workbench.action.editorLayoutTwoColumnsBottom" => self.apply_layout(3, |g| Pane::row(true, vec![Pane::Group(g[0]), Pane::row(false, vec![Pane::Group(g[1]), Pane::Group(g[2])])])),
            "workbench.action.showAllEditors" => self.quick_open("edt "),
            "workbench.action.showAllEditorsByMostRecentlyUsed" => self.quick_open("edt mru "),
            "workbench.action.showEditorsInActiveGroup" => self.quick_open("edt active "),
            "workbench.action.quickOpenPreviousRecentlyUsedEditorInGroup" | "workbench.action.quickOpenPreviousRecentlyUsedEditor" | "workbench.action.openPreviousRecentlyUsedEditorInGroup"
            | "workbench.action.openPreviousRecentlyUsedEditor" => self.cycle(true),
            "workbench.action.quickOpenLeastRecentlyUsedEditorInGroup" | "workbench.action.quickOpenLeastRecentlyUsedEditor" | "workbench.action.openNextRecentlyUsedEditorInGroup"
            | "workbench.action.openNextRecentlyUsedEditor" => self.cycle(false),
            "workbench.action.navigateToLastEditLocation" => {
                if let Some((path, line, column)) = self.last_edit.clone() {
                    self.visited();
                    self.open(&path, Show { at: Some((line, column)), ..Show::default() });
                }
            }
            "workbench.action.focusNextPart" => self.focus_part(1),
            "workbench.action.focusPreviousPart" => self.focus_part(-1),
            _ => return false,
        }
        true
    }

    /// Goes to the tab used before the one it is on, and with another press to the one before that.
    fn cycle(&mut self, back: bool) {
        let last = self.cycle.take();
        let group = self.group();
        let going = last.filter(|c| c.last.elapsed() < SAME_ROUND && c.order.len() == group.tabs.len() && c.order.iter().all(|id| group.find(*id).is_some()));
        let mut cycle = going.unwrap_or_else(|| {
            let mut order: Vec<TabId> = group.recent.iter().rev().copied().collect();
            order.extend(group.tabs.iter().map(|t| t.id).filter(|id| !group.recent.contains(id)));
            Cycle { order, at: 0, last: Instant::now() }
        });
        let count = cycle.order.len();
        if count < 2 {
            return;
        }
        cycle.at = (cycle.at + if back { 1 } else { count - 1 }) % count;
        cycle.last = Instant::now();
        let target = cycle.order[cycle.at];
        let group = self.group_mut();
        if let Some(index) = group.find(target) {
            group.activate(index);
            self.focus_editor();
            self.tab_shown();
        }
        self.cycle = Some(cycle);
    }

    /// Moves the keyboard on to the next part of the window.
    fn focus_part(&mut self, step: isize) {
        let mut parts = vec!["workbench.action.focusActiveEditorGroup"];
        if self.panel.visible {
            parts.push("workbench.action.focusPanel");
        }
        if self.config.bool("workbench.statusBar.visible") {
            parts.push("workbench.action.focusStatusBar");
        }
        if self.sidebar.visible {
            parts.push("workbench.action.focusSideBar");
        }
        if self.parts.second.visible {
            parts.push("workbench.action.focusAuxiliaryBar");
        }
        let now = if self.focus == super::Focus::StatusBar {
            "workbench.action.focusStatusBar"
        } else if self.in_sidebar() {
            "workbench.action.focusSideBar"
        } else if self.focused_part() == Some(super::parts::Part::Second) {
            "workbench.action.focusAuxiliaryBar"
        } else if self.in_panel() {
            "workbench.action.focusPanel"
        } else {
            "workbench.action.focusActiveEditorGroup"
        };
        let at = parts.iter().position(|p| *p == now).unwrap_or(0) as isize;
        let next = parts[(at + step).rem_euclid(parts.len() as isize) as usize];
        self.run(next);
    }

    /// Moves the tabs of a group into another and takes the group away.
    fn merge_group(&mut self, from: GroupId, to: GroupId) {
        // What is looked at stays in sight.
        let seen = if self.active_group == from { from } else { to };
        let active = self.group_by_id(seen).and_then(|g| g.tab().map(|t| t.id));
        let tabs: Vec<TabId> = self.group_by_id(from).map(|g| g.tabs.iter().map(|t| t.id).collect()).unwrap_or_default();
        let end = self.group_by_id(to).map_or(0, |g| g.tabs.len());
        self.bring_tabs(from, &tabs, to, Some(end), false);
        if self.groups.iter().any(|g| g.id == from) {
            self.remove_group(from);
        }
        self.active_group = to;
        let group = self.group_mut();
        if let Some(index) = active.and_then(|id| group.find(id)) {
            group.activate(index);
        }
        self.focus_editor();
    }

    /// Arranges the groups anew; those there is no place for join the last.
    fn apply_layout(&mut self, count: usize, build: impl Fn(&[GroupId]) -> Pane) {
        let own = self.active_group;
        let mut order = self.pane.groups();
        while order.len() > count {
            let Some(gone) = order.pop() else { break };
            if let Some(last) = order.last() {
                self.merge_group(gone, *last);
            }
        }
        while order.len() < count {
            let id = GroupId(self.next_id());
            self.groups.push(Group::new(id));
            order.push(id);
        }
        self.maximized = None;
        self.pane = build(&order);
        self.active_group = if order.contains(&own) { own } else { order[order.len() - 1] };
        self.focus_editor();
    }

    /// Takes away all groups without tabs, but for one.
    fn drop_empty_groups(&mut self) {
        let empty: Vec<GroupId> = self.groups.iter().filter(|g| g.tabs.is_empty()).map(|g| g.id).collect();
        for id in empty {
            if self.groups.len() > 1 {
                self.remove_group(id);
            }
        }
        self.focus_editor();
    }

    /// What is open, for the box at the top: `edt`, `edt active` and `edt mru` before a name.
    pub fn editor_items(&self, text: &str) -> Vec<Item> {
        let (only, recent, query) = match text.trim_start() {
            t if t.starts_with("active ") || t == "active" => (true, true, t[6..].trim()),
            t if t.starts_with("mru ") || t == "mru" => (false, true, t[3..].trim()),
            t => (false, false, t.trim()),
        };
        let order = self.pane.groups();
        let mut out = Vec::new();
        for (number, id) in order.iter().enumerate() {
            let Some(group) = self.groups.iter().find(|g| g.id == *id) else { continue };
            if only && group.id != self.active_group {
                continue;
            }
            let mut tabs: Vec<_> = group.tabs.iter().collect();
            if recent {
                tabs.sort_by_key(|t| std::cmp::Reverse(group.recent.iter().position(|r| *r == t.id)));
            }
            let mut first = true;
            for tab in tabs {
                let name = self.tab_name(tab);
                let folder = self.tab_path(tab).and_then(|p| p.parent().map(|p| self.relative(p))).unwrap_or_default();
                let marks = if query.is_empty() { Some(Vec::new()) } else { fuzzy::words(query, &name).or_else(|| fuzzy::score(query, &name).map(|(_, m)| m)) };
                let Some(in_label) = marks else { continue };
                let (group, tab_id) = (group.id, tab.id);
                let mut item = Item::new(name, move |app| {
                    app.active_group = group;
                    let own = app.group_mut();
                    if let Some(index) = own.find(tab_id) {
                        own.activate(index);
                    }
                    app.focus_editor();
                    app.tab_shown();
                })
                .describe(folder);
                item.in_label = in_label;
                match self.tab_icon(tab) {
                    Some(super::fileicons::Icon::Own(icon, color)) => item.icon = Some((icon, Some(color))),
                    other => item.file_icon = other,
                }
                if self.tab_dirty(tab) {
                    item.keys.clear();
                    item.label.push_str(" ●");
                }
                if std::mem::take(&mut first) && !only && order.len() > 1 {
                    item.heading = Some(format!("Group {}", number + 1));
                }
                out.push(item);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workbench::tests::app;

    fn names(app: &App) -> Vec<Vec<String>> {
        app.pane.groups().into_iter().map(|id| app.groups.iter().find(|g| g.id == id).unwrap().tabs.iter().map(|t| app.tab_name(t)).collect()).collect()
    }

    fn open(app: &mut App, count: usize) {
        (0..count).for_each(|_| {
            app.new_untitled("", None);
        });
    }

    #[test]
    fn tabs_are_reached_by_number_and_by_when_they_were_used() {
        let mut app = app();
        open(&mut app, 4);
        assert!(app.arrange_command("workbench.action.openEditorAtIndex2"));
        assert_eq!(app.group().active, 1);
        assert!(app.arrange_command("workbench.action.openEditorAtIndex9"), "there is no ninth, and nothing happens");
        assert_eq!(app.group().active, 1);
        // Twice in a row goes two back, not to and fro.
        app.arrange_command("workbench.action.quickOpenPreviousRecentlyUsedEditorInGroup");
        assert_eq!(app.group().active, 3);
        app.arrange_command("workbench.action.quickOpenPreviousRecentlyUsedEditorInGroup");
        assert_eq!(app.group().active, 2);
        // Later it starts over from the one that is shown.
        app.cycle.as_mut().unwrap().last -= SAME_ROUND;
        app.arrange_command("workbench.action.quickOpenPreviousRecentlyUsedEditorInGroup");
        assert_eq!(app.group().active, 3);
    }

    #[test]
    fn editors_move_between_groups() {
        let mut app = app();
        open(&mut app, 3);
        app.arrange_command("workbench.action.moveEditorToNextGroup");
        assert_eq!(names(&app), [vec!["Untitled-1", "Untitled-2"], vec!["Untitled-3"]]);
        // At the last group the next one is made; an emptied one goes away.
        app.arrange_command("workbench.action.moveEditorToNextGroup");
        assert_eq!(names(&app), [vec!["Untitled-1", "Untitled-2"], vec!["Untitled-3"]]);
        app.arrange_command("workbench.action.focusFirstEditorGroup");
        app.arrange_command("workbench.action.moveEditorToBelowGroup");
        assert_eq!(names(&app), [vec!["Untitled-1"], vec!["Untitled-2"], vec!["Untitled-3"]]);
        app.arrange_command("workbench.action.joinAllGroups");
        assert_eq!(app.groups.len(), 1);
        assert_eq!(app.group().tabs.len(), 3);
        assert_eq!(app.tab_name(app.group().tab().unwrap()), "Untitled-2", "what was looked at stays in sight");
    }

    #[test]
    fn layouts_make_and_join_groups() {
        let mut app = app();
        open(&mut app, 2);
        app.arrange_command("workbench.action.editorLayoutTwoByTwoGrid");
        assert_eq!(app.groups.len(), 4);
        app.arrange_command("workbench.action.focusFourthEditorGroup");
        app.arrange_command("workbench.action.closeGroup");
        assert_eq!(app.groups.len(), 3);
        app.arrange_command("workbench.action.editorLayoutSingle");
        assert_eq!(names(&app), [vec!["Untitled-1", "Untitled-2"]]);
    }

    #[test]
    fn open_editors_are_listed() {
        let mut app = app();
        open(&mut app, 3);
        app.arrange_command("workbench.action.openEditorAtIndex1");
        let labels = |app: &App, text: &str| -> Vec<String> { app.editor_items(text).into_iter().map(|i| i.label.trim_end_matches(" ●").to_string()).collect() };
        assert_eq!(labels(&app, ""), ["Untitled-1", "Untitled-2", "Untitled-3"]);
        assert_eq!(labels(&app, "mru "), ["Untitled-1", "Untitled-3", "Untitled-2"]);
        assert_eq!(labels(&app, "active 2"), ["Untitled-2"]);
    }
}
