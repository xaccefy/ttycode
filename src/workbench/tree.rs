//! Rows of the lists and trees that most views are made of: how they look, and what keys and the
//! mouse do with them. A view says what its rows are, and what opening one means.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::path::{Path, PathBuf};

use super::documents::Show;
use super::list::{List, ROW};
use super::popups::Menu;
use super::{App, Area, Focus, Hit, paint_file_icon};
use crate::gfx::{Color, Ink, Painter, Pointer, Rect, icons::codicon};
use crate::term::input::Mods;

#[derive(Debug, Clone, Default, PartialEq)]
pub enum RowIcon {
    #[default]
    None,
    File(PathBuf),
    /// A folder, and whether it is one of the workspace.
    Folder(PathBuf, bool),
    /// A codicon in the color of a theme, or of icons.
    Codicon(&'static str, Option<Color>),
}

/// One row as it is painted.
#[derive(Debug, Clone, Default)]
pub struct Row {
    pub depth: usize,
    /// Whether what is below it shows; `None` when there is nothing below.
    pub open: Option<bool>,
    pub icon: RowIcon,
    pub label: String,
    pub color: Option<Color>,
    /// Characters of the label that matched what was typed.
    pub marks: Vec<usize>,
    /// Bytes of the label that were found, and what they are to be replaced with.
    pub found: Option<(Range<usize>, Option<String>)>,
    pub description: String,
    /// A letter at the right, such as that of a changed file.
    pub letter: Option<(String, Color)>,
    /// A dot at the right: something below it changed.
    pub dot: Option<Color>,
    pub count: Option<usize>,
    /// The buttons stand in the place of the count instead of beside it.
    pub instead: bool,
    /// Something small before the label.
    pub before: String,
    /// Buttons that show under the mouse: icon, tooltip and name.
    pub actions: Vec<(&'static str, &'static str, &'static str)>,
    pub tooltip: String,
    pub strike: bool,
    pub faded: bool,
}

impl Row {
    pub fn new(depth: usize, label: impl Into<String>) -> Row {
        Row { depth, label: label.into(), ..Row::default() }
    }
}

/// How a row was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    /// A click or the space bar: show it, but keep the keyboard in the list.
    Preview,
    /// The middle button: open it to stay, and keep the keyboard in the list as well.
    Kept,
    /// Enter or a double click: go there.
    Fully,
    /// With `Ctrl` or `Alt`: in a group at the side.
    Beside,
    /// The same with a double click, which goes there.
    BesideFully,
}

impl Opened {
    pub fn is_beside(self) -> bool {
        matches!(self, Opened::Beside | Opened::BesideFully)
    }

    pub fn show(self) -> Show {
        Show { preview: matches!(self, Opened::Preview | Opened::Beside), keep_focus: !matches!(self, Opened::Fully | Opened::BesideFully), beside: self.is_beside(), ..Show::default() }
    }
}

/// The dot that stands for changes somewhere below.
pub fn paint_dot(p: &mut Painter<Hit>, x: f32, line: Rect, color: Color) {
    p.rounded(Rect::new(x - 4.0, line.y + line.h / 2.0 - 4.0, 8.0, 8.0), 4.0, color.alpha(color.a * 0.4));
}

/// Where the chevron of a row begins. The closed one is the open one turned, around a point that is
/// not quite its middle.
pub fn twistie_x(open: bool) -> f32 {
    if open { 11.0 } else { 10.0 }
}

/// How a row is painted for the state it is in.
pub struct Ground {
    /// The color of its text.
    pub ink: Color,
    /// The color all its codicons have, or `None` where each has its own.
    pub icons: Option<Color>,
    /// It is chosen in the list that has the keyboard: all text has one color.
    pub active: bool,
    pub hovered: bool,
    /// Buttons show under the mouse and on the row with the keyboard.
    pub buttons: bool,
}

/// Where a row is in its tree.
#[derive(Default)]
pub struct Place {
    /// The levels above it, each with a line: how deep it is, and whether it belongs to what is chosen.
    lines: Vec<(usize, bool)>,
    /// It stays at the top of the tree, and whether it has the keyboard there.
    pub stuck: Option<bool>,
}

/// Text with a ground behind the characters that were looked for.
pub fn paint_matched(p: &mut Painter<Hit>, room: Rect, text: &str, marks: &[usize], ink: Ink, ground: Color) -> f32 {
    let mut from = 0;
    let bytes: Vec<usize> = text.char_indices().map(|(at, _)| at).chain([text.len()]).collect();
    while from < marks.len() {
        let mut to = from + 1;
        while to < marks.len() && marks[to] == marks[to - 1] + 1 {
            to += 1;
        }
        let (Some(start), Some(end)) = (bytes.get(marks[from]), bytes.get(marks[to - 1] + 1)) else { break };
        let x = room.x + p.measure(&text[..*start], ink.font);
        let width = p.measure(&text[*start..*end], ink.font);
        if x < room.right() {
            p.fill(Rect::new(x, room.y + 2.0, width.min(room.right() - x), 17.0), ground);
        }
        from = to;
    }
    p.text_fit(room, text, ink)
}

impl App {
    pub fn list_mut(&mut self, area: Area) -> &mut List {
        match area {
            Area::Explorer => &mut self.explorer.list,
            Area::Extensions(section) => self.extensions.list_mut(section),
            _ => self.lists.entry(area).or_default(),
        }
    }

    pub fn list(&self, area: Area) -> Option<&List> {
        match area {
            Area::Explorer => Some(&self.explorer.list),
            Area::Extensions(section) => Some(self.extensions.list(section)),
            _ => self.lists.get(&area),
        }
    }

    /// How many rows a list has.
    pub fn row_count(&self, area: Area) -> usize {
        match area {
            Area::Explorer => self.explorer.rows.len(),
            Area::Scm => self.scm.rows.len(),
            Area::Graph => self.scm.graph_rows.len(),
            Area::Search => self.search.rows.len(),
            Area::Problems => self.problems.rows.len(),
            Area::OpenEditors => self.open_editors.rows.len(),
            Area::Outline => self.outline.rows.len(),
            Area::Timeline => self.timeline.entries.len(),
            Area::References => self.references.rows.len(),
            _ => 0,
        }
    }

    /// How deep a row is, and whether what is below it shows. Cheaper than all of the row.
    pub fn row_depth(&self, area: Area, index: usize) -> (usize, bool) {
        match area {
            Area::Explorer => self.explorer.rows.get(index).map_or((0, false), |n| (n.depth, n.open == Some(true))),
            Area::Scm => self.scm_depth(index),
            Area::Search => self.search_depth(index),
            Area::Problems => self.problem_depth(index),
            _ => self.row(area, index).map_or((0, false), |r| (r.depth, r.open == Some(true))),
        }
    }

    /// Whether what is below a row shows; `None` when nothing is.
    pub fn row_open(&self, area: Area, index: usize) -> Option<bool> {
        match area {
            Area::Explorer => self.explorer.rows.get(index)?.open,
            _ => self.row(area, index)?.open,
        }
    }

    /// What a row says where letters are typed to find it.
    pub fn row_label(&self, area: Area, index: usize) -> Option<String> {
        match area {
            Area::Explorer => self.explorer.rows.get(index).filter(|n| !n.naming).map(|n| n.label.clone()),
            _ => self.row(area, index).map(|r| r.label),
        }
    }

    /// The row another one is below.
    fn row_parent(&self, area: Area, index: usize) -> Option<usize> {
        let depth = self.row_depth(area, index).0;
        (0..index).rev().find(|i| self.row_depth(area, *i).0 < depth)
    }

    /// Where the rows below another one end.
    fn row_end(&self, area: Area, index: usize) -> usize {
        let depth = self.row_depth(area, index).0;
        let count = self.row_count(area);
        (index + 1..count).find(|i| self.row_depth(area, *i).0 <= depth).unwrap_or(count)
    }

    /// Whether several rows can be chosen.
    fn takes_many(area: Area) -> bool {
        matches!(area, Area::Explorer | Area::Scm | Area::Search | Area::Problems | Area::OpenEditors)
    }

    /// Whether what the keyboard goes to is shown at once.
    fn shows_at_once(area: Area) -> bool {
        matches!(area, Area::Search | Area::Problems | Area::References)
    }

    /// Whether only the chevron of a row opens and closes it, and a click elsewhere does not.
    fn opens_by_twistie(&self, area: Area, index: usize) -> bool {
        match area {
            Area::Graph | Area::Outline => true,
            // A file with others below it is opened itself.
            Area::Explorer if self.explorer.rows.get(index).is_some_and(|n| !n.is_dir) => true,
            _ => self.config.str("workbench.tree.expandMode") == "doubleClick",
        }
    }

    pub fn many_in_focus(&self) -> bool {
        self.tree_in_focus().is_some_and(Self::takes_many)
    }

    /// What the keyboard goes to for a list.
    pub fn focus_of(area: Area) -> Focus {
        match area {
            Area::Explorer => Focus::Explorer,
            Area::Extensions(_) => Focus::Extensions,
            area => Focus::List(area),
        }
    }

    /// Whether a list has the keyboard, and whether it will have it again after the open menu.
    pub fn list_focused(&self, area: Area) -> (bool, bool) {
        let own = Self::focus_of(area);
        (self.focus == own, self.focus == Focus::Menu && self.menu_from == own)
    }

    /// What a row looks like.
    pub fn row(&self, area: Area, index: usize) -> Option<Row> {
        match area {
            Area::Scm => self.scm_row(index),
            Area::Graph => self.graph_row(index),
            Area::Search => self.search_row(index),
            Area::Problems => self.problem_row(index),
            Area::OpenEditors => self.open_editor_row(index),
            Area::Outline => self.outline_row(index),
            Area::Timeline => self.timeline_row(index),
            Area::References => self.reference_row(index),
            _ => None,
        }
    }

    /// What tells a row from others wherever in the list it is.
    fn row_key(&self, area: Area, index: usize) -> Option<u64> {
        let mut hasher = DefaultHasher::new();
        match area {
            Area::Explorer => self.explorer.rows.get(index)?.path.hash(&mut hasher),
            Area::Search => self.search_key(index)?.hash(&mut hasher),
            Area::Problems => self.problem_key(index)?.hash(&mut hasher),
            Area::Outline => self.outline.key(index)?.hash(&mut hasher),
            _ => {
                let row = self.row(area, index)?;
                (row.depth, row.label, row.tooltip, row.description).hash(&mut hasher);
            }
        }
        Some(hasher.finish())
    }

    /// Changes the rows of a tree while the focus and what is chosen stay on the same ones.
    pub fn keep_rows(&mut self, area: Area, change: impl FnOnce(&mut App)) {
        let Some(list) = self.list(area) else {
            change(self);
            self.list_mut(area).count = self.row_count(area);
            return;
        };
        let (focus, anchor, chosen) = (list.focus, list.anchor, list.chosen.clone());
        if focus.is_none() && anchor.is_none() && chosen.is_empty() {
            change(self);
            self.list_mut(area).count = self.row_count(area);
            return;
        }
        let key = |app: &App, row: Option<usize>| row.and_then(|r| app.row_key(area, r));
        let (focus_key, anchor_key) = (key(self, focus), key(self, anchor));
        let chosen: Vec<u64> = chosen.into_iter().filter_map(|c| self.row_key(area, c)).collect();
        // The rows around the focused one, which stand in for it when they close over it.
        let mut around = Vec::new();
        let mut at = focus;
        while let Some(parent) = at.and_then(|a| self.row_parent(area, a)) {
            around.extend(self.row_key(area, parent));
            at = Some(parent);
        }
        change(self);
        let count = self.row_count(area);
        let wanted: HashSet<u64> = chosen.iter().chain(&focus_key).chain(&anchor_key).chain(&around).copied().collect();
        let mut places: HashMap<u64, usize> = HashMap::with_capacity(wanted.len());
        for index in 0..count {
            if let Some(key) = self.row_key(area, index).filter(|k| wanted.contains(k)) {
                places.entry(key).or_insert(index);
                if places.len() == wanted.len() {
                    break;
                }
            }
        }
        let place = |key: &Option<u64>| key.and_then(|k| places.get(&k)).copied();
        let closed = around.iter().find_map(|k| places.get(k)).copied().filter(|r| self.row_open(area, *r) == Some(false));
        let nearest = focus.filter(|_| count > 0).map(|f| f.min(count.saturating_sub(1)));
        let list = self.list_mut(area);
        list.count = count;
        list.focus = place(&focus_key).or(closed).or(nearest);
        list.anchor = place(&anchor_key);
        list.chosen = chosen.iter().filter_map(|k| places.get(k)).copied().collect();
    }

    /// A row was chosen.
    fn open_row(&mut self, area: Area, index: usize, how: Opened) {
        match area {
            Area::Explorer => self.open_file_row(index, how),
            Area::Scm => self.open_scm_row(index, how),
            Area::Graph => self.open_graph_row(index, how),
            Area::Search => self.open_search_row(index, how),
            Area::Problems => self.open_problem(index, how),
            Area::OpenEditors => self.show_open_editor(index, how),
            Area::Outline => self.open_outline_row(index, how),
            Area::Timeline => self.open_timeline_row(index, how),
            Area::References => self.open_reference(index, how),
            _ => {}
        }
    }

    /// Opens a file for a list. Beside the active group it does not take that ones place: the next
    /// one that is opened so goes to the same group.
    pub fn open_from_list(&mut self, path: &Path, show: Show) {
        let (group, focus) = (self.active_group, self.focus);
        let stays = show.beside && show.keep_focus;
        self.open(path, show);
        if stays && self.groups.iter().any(|g| g.id == group) {
            (self.active_group, self.focus) = (group, focus);
        }
    }

    /// Opens or closes what is below a row; `None` turns it over. `deep` goes for all that is in
    /// it, too.
    pub fn toggle_row(&mut self, area: Area, index: usize, open: Option<bool>, deep: bool) {
        let Some(now) = self.row_open(area, index) else { return };
        let to = open.unwrap_or(!now);
        if to == now && !deep {
            return;
        }
        self.keep_rows(area, |app| {
            if deep && !to {
                // From the last to the first, so that the rows before stay where they are.
                for row in (index + 1..app.row_end(area, index)).rev() {
                    if app.row_open(area, row) == Some(true) {
                        app.turn_row(area, row);
                    }
                }
            }
            if to != now {
                app.turn_row(area, index);
            }
            if deep && to {
                let mut row = index + 1;
                while row < app.row_end(area, index) {
                    if app.row_open(area, row) == Some(false) && app.opens_deep(area, row) {
                        app.turn_row(area, row);
                    }
                    row += 1;
                }
            }
        });
    }

    fn turn_row(&mut self, area: Area, index: usize) {
        match area {
            Area::Explorer => self.toggle_file_row(index),
            Area::Scm => self.toggle_scm_row(index),
            Area::Graph => self.toggle_graph_row(index),
            Area::Search => self.toggle_search_row(index),
            Area::Problems => self.toggle_problem(index),
            Area::Outline => self.toggle_outline_row(index),
            Area::References => self.toggle_reference(index),
            _ => {}
        }
    }

    /// Whether a row opens along with the one it is in. Folders that were never looked into do
    /// not: that could take long.
    fn opens_deep(&self, area: Area, index: usize) -> bool {
        area != Area::Explorer || self.explorer.rows.get(index).is_some_and(|n| !n.is_dir || self.explorer.knows(&n.path))
    }

    /// Closes everything in a tree.
    fn close_all(&mut self, area: Area) {
        self.keep_rows(area, |app| match area {
            Area::Explorer => {
                app.explorer.expanded.clear();
                app.explorer.close_nests();
                app.refresh_explorer();
            }
            Area::Scm => app.close_scm_folders(),
            Area::Search => app.close_results(true),
            Area::Problems => app.close_problems(),
            Area::Outline => app.close_outline(),
            Area::References => app.close_references(),
            _ => {}
        });
    }

    /// A button of a row was pressed.
    pub fn row_action(&mut self, area: Area, index: usize, action: &str) {
        match area {
            Area::Scm => self.scm_action(index, action),
            Area::Search => self.search_action(index, action),
            Area::OpenEditors => self.open_editor_action(index, action),
            Area::References => self.reference_action(index, action),
            _ => {}
        }
    }

    fn row_menu(&mut self, area: Area, index: usize) {
        let entries = match area {
            Area::Explorer => return self.explorer_menu(),
            Area::Scm => self.scm_menu(index),
            Area::Graph => self.graph_menu(index),
            Area::Search => self.search_menu(index),
            Area::OpenEditors => self.open_editor_menu(index),
            Area::Problems => self.problem_menu(index),
            Area::Timeline => self.timeline_menu(index),
            _ => Vec::new(),
        };
        if !entries.is_empty() {
            let at = self.mouse;
            self.open_menu(Menu::new(at, entries));
        }
    }

    // The keyboard.

    /// How many rows can stick to the top of a tree.
    pub fn sticky_most(&self, area: Area) -> usize {
        if !self.config.bool("workbench.tree.enableStickyScroll") || matches!(area, Area::Timeline | Area::Graph) {
            return 0;
        }
        self.config.number("workbench.tree.stickyScrollMaxItemCount").max(1.0) as usize
    }

    /// Puts the focus on a row and brings it into view.
    pub fn focus_row(&mut self, area: Area, index: usize, center: bool) {
        let above = self.row_depth(area, index).0.min(self.sticky_most(area));
        self.list_mut(area).bring(index, above, center);
    }

    /// The row a command moves the focus to; `None` when `id` is no such command, and the row it
    /// is on when there is nowhere to go. While something is looked for in the tree, the arrow
    /// keys go from one that was found to the next.
    fn next_row(&mut self, area: Area, id: &str) -> Option<Option<usize>> {
        let plain = id.replacen("focusAny", "focus", 1);
        let any = plain != id;
        let count = self.row_count(area);
        self.list_mut(area).count = count;
        let at = self.list(area).and_then(|l| l.focus);
        let stops = |app: &App, index: &usize| any || app.stops_at(area, *index);
        Some(match plain.as_str() {
            "list.focusDown" | "list.expandSelectionDown" => (at.map_or(0, |a| a + 1)..count).find(|i| stops(self, i)).or(at),
            "list.focusUp" | "list.expandSelectionUp" => (0..at.unwrap_or(1).min(count)).rev().find(|i| stops(self, i)).or(at),
            "list.focusFirst" => (0..count).find(|i| stops(self, i)).or(at),
            "list.focusLast" => (0..count).rev().find(|i| stops(self, i)).or(at),
            "list.focusPageDown" | "list.focusPageUp" => {
                let down = plain.ends_with("Down");
                let most = self.sticky_most(area);
                let mut list = std::mem::take(self.list_mut(area));
                let to = list.page(down, &|list| list.sticky(most, &|index| self.row_depth(area, index)).last().map_or(0.0, |(index, top)| top + list.span(*index).1));
                *self.list_mut(area) = list;
                // Not one between those that were found.
                to.and_then(|to| if down { (0..=to).rev().find(|i| stops(self, i)) } else { (to..count).find(|i| stops(self, i)) }).or(to)
            }
            _ => return None,
        })
    }

    /// Something only the list with the keyboard does. True when `id` was one of its commands.
    pub fn list_command(&mut self, area: Area, id: &str) -> bool {
        if self.list(area).is_some_and(|l| l.stuck.is_some()) && self.sticky_command(area, id) {
            return true;
        }
        let before = self.list(area).and_then(|l| l.focus);
        if let Some(to) = self.next_row(area, id) {
            if let Some(to) = to {
                self.focus_row(area, to, false);
            }
            let list = self.list_mut(area);
            if !id.starts_with("list.expandSelection") {
                list.anchor = to;
                self.follow_focus(area, before);
            } else if Self::takes_many(area) {
                list.extend(before);
            }
            return true;
        }
        match id {
            "list.scrollDown" => self.list_mut(area).scroll_by(10.0),
            "list.scrollUp" => self.list_mut(area).scroll_by(-10.0),
            "list.scrollLeft" | "list.scrollRight" => {}
            "list.collapseAll" => self.close_all(area),
            "list.triggerTypeNavigation" | "list.toggleKeyboardNavigation" => self.typed_row.asked ^= true,
            "list.clear" => {
                let several = self.list(area).is_some_and(|l| l.chosen.len() > 1);
                let list = self.list_mut(area);
                list.chosen.clear();
                list.anchor = None;
                match several {
                    false => list.focus = None,
                    true if Self::shows_at_once(area) => list.chosen.extend(list.focus),
                    true => {}
                }
            }
            "list.selectAll" => self.choose_all(area),
            _ => {
                let Some(at) = before.filter(|b| *b < self.row_count(area)) else { return matches!(id, "list.select" | "list.toggleExpand" | "list.expand" | "list.collapse") };
                return self.row_command(area, at, id);
            }
        }
        true
    }

    /// The same for a list that may not have the keyboard.
    pub fn list_command_of(&mut self, area: Area, id: &str) {
        self.list_command(area, id);
    }

    /// What a command does with the row in focus.
    fn row_command(&mut self, area: Area, at: usize, id: &str) -> bool {
        match id {
            "list.toggleSelection" => {
                let list = self.list_mut(area);
                if !list.chosen.remove(&at) {
                    list.chosen.insert(at);
                }
            }
            "list.select" | "list.selectAndPreserveFocus" => {
                if !self.opens_by_twistie(area, at) {
                    self.toggle_row(area, at, None, false);
                }
                let at = self.list(area).and_then(|l| l.focus).unwrap_or(at);
                self.list_mut(area).choose(at);
                self.open_row(area, at, if id == "list.select" { Opened::Fully } else { Opened::Preview });
            }
            "list.toggleExpand" => match self.row_open(area, at) {
                Some(_) => self.toggle_row(area, at, None, false),
                None => return self.row_command(area, at, "list.selectAndPreserveFocus"),
            },
            "list.expand" => match self.row_open(area, at) {
                Some(false) => self.toggle_row(area, at, Some(true), false),
                Some(true) if self.row_end(area, at) > at + 1 => self.go_to_row(area, at + 1),
                _ => {}
            },
            "list.collapse" => match self.row_open(area, at) {
                Some(true) => self.toggle_row(area, at, Some(false), false),
                _ => return self.row_command(area, at, "list.focusParent"),
            },
            "list.focusParent" => {
                if let Some(parent) = self.row_parent(area, at) {
                    self.go_to_row(area, parent);
                }
            }
            "list.collapseAllToFocus" => {
                self.toggle_row(area, at, Some(false), true);
                self.list_mut(area).choose(at);
            }
            _ => return false,
        }
        true
    }

    /// Moves the focus to a row as the arrow keys do.
    fn go_to_row(&mut self, area: Area, to: usize) {
        let before = self.list(area).and_then(|l| l.focus);
        self.focus_row(area, to, false);
        self.list_mut(area).anchor = Some(to);
        self.follow_focus(area, before);
    }

    /// In lists of places what is chosen goes along with the focus, and shows.
    fn follow_focus(&mut self, area: Area, before: Option<usize>) {
        let list = self.list_mut(area);
        let Some(focus) = list.focus.filter(|f| Self::shows_at_once(area) && Some(*f) != before) else { return };
        if list.chosen.len() <= 1 && list.chosen.iter().next().copied() == before {
            list.chosen = [focus].into();
            self.open_row(area, focus, Opened::Preview);
        }
    }

    /// Chooses all rows beside the one in focus with what is below them, and with each time more
    /// all that is around those.
    fn choose_all(&mut self, area: Area) {
        let count = self.row_count(area);
        let Some(list) = self.list(area).filter(|_| Self::takes_many(area)) else { return };
        let first = list.chosen.first().copied();
        let start = match list.focus {
            Some(focus) if !list.chosen.contains(&focus) => Some(focus),
            _ => first,
        };
        let scope = start.and_then(|s| self.row_parent(area, s));
        let range = scope.map_or(0..count, |s| s + 1..self.row_end(area, s));
        let list = self.list_mut(area);
        let same = list.chosen.len() == range.len();
        list.chosen = range.collect();
        list.chosen.extend(scope.filter(|_| same));
    }

    // Rows that stick to the top can have the keyboard, too.

    /// Tab goes to the rows at the top of a tree, or back.
    pub fn tab_in_tree(&mut self, area: Area) {
        let last = self.sticky_rows(area).len().checked_sub(1);
        let list = self.list_mut(area);
        match list.stuck.take() {
            Some(at) => list.stood = at,
            None => list.stuck = last.map(|last| list.stood.min(last)),
        }
    }

    pub fn arrow_in_sticky(&mut self, area: Area, id: &str) {
        if self.list(area).is_some_and(|l| l.stuck.is_some()) {
            self.sticky_command(area, id);
        }
    }

    fn sticky_command(&mut self, area: Area, id: &str) -> bool {
        let sticky = self.sticky_rows(area);
        let Some((at, row)) = self.list(area).and_then(|l| l.stuck).and_then(|s| Some((s, sticky.get(s)?.0))) else {
            self.list_mut(area).stuck = None;
            return false;
        };
        match id {
            "list.focusUp" => self.list_mut(area).stuck = Some(at.saturating_sub(1)),
            "list.focusDown" | "list.expand" if at + 1 < sticky.len() => self.list_mut(area).stuck = Some(at + 1),
            // Past the last one the first of what is in it is next.
            "list.focusDown" | "list.expand" => {
                self.list_mut(area).stood = at;
                self.list_mut(area).stuck = None;
                self.focus_row(area, row + 1, false);
            }
            "list.stickyScroll.collapse" | "list.stickyScrollselect" | "list.stickyScrolltoggleExpand" => {
                self.list_mut(area).stuck = None;
                self.focus_row(area, row, false);
                match id {
                    "list.stickyScroll.collapse" => self.toggle_row(area, row, Some(false), false),
                    "list.stickyScrollselect" => self.list_mut(area).choose(row),
                    _ => {}
                }
            }
            _ => return false,
        }
        true
    }

    // The mouse.

    /// A click on a row, or on the chevron before it.
    pub fn click_row(&mut self, area: Area, index: usize, count: u32, mods: Mods, twistie: bool) {
        self.focus = Self::focus_of(area);
        if index >= self.row_count(area) {
            return;
        }
        self.list_mut(area).stuck = None;
        let by_alt = self.config.str("workbench.list.multiSelectModifier") == "alt";
        let one_more = if by_alt { mods.alt } else { mods.ctrl || mods.meta };
        if Self::takes_many(area) && (one_more || mods.shift) {
            let list = self.list_mut(area);
            return if mods.shift { list.choose_to(index) } else { list.turn(index) };
        }
        let twice = count == 2 && !matches!(area, Area::Outline | Area::Graph);
        if self.row_open(area, index).is_some() && (twistie || twice || !self.opens_by_twistie(area, index)) {
            self.list_mut(area).focus = Some(index);
            self.toggle_row(area, index, None, mods.alt);
            if twistie {
                return;
            }
        }
        let index = self.list(area).and_then(|l| l.focus).filter(|_| self.row_open(area, index).is_some()).unwrap_or(index);
        self.list_mut(area).choose(index);
        let beside = mods.ctrl || mods.meta || mods.alt;
        if count == 2 {
            self.open_row(area, index, if beside { Opened::BesideFully } else { Opened::Fully });
        } else if self.config.str("workbench.list.openMode") != "doubleClick" {
            self.open_row(area, index, if beside { Opened::Beside } else { Opened::Preview });
        }
    }

    /// The middle button opens a row to stay.
    pub fn middle_click_row(&mut self, area: Area, index: usize) {
        self.focus = Self::focus_of(area);
        self.list_mut(area).choose(index);
        self.open_row(area, index, Opened::Kept);
    }

    /// The menu of a row, which gets the focus, but is not chosen.
    pub fn context_row(&mut self, area: Area, index: usize) {
        self.focus = Self::focus_of(area);
        self.list_mut(area).focus = Some(index);
        self.row_menu(area, index);
    }

    /// The menu of the row that has the keyboard, beside it.
    pub fn context_focused_row(&mut self) -> bool {
        let Some(area) = self.tree_in_focus() else { return false };
        let at = self.list(area).and_then(|l| l.focus);
        let own = |hit: &Hit| match (hit, at) {
            (Hit::ExplorerRow(row), Some(at)) => area == Area::Explorer && *row == at,
            (Hit::Row(of, row), Some(at)) => *of == area && *row == at,
            (Hit::Scroll(of), None) => *of == area,
            _ => false,
        };
        let Some(place) = self.regions.iter().rev().find(|r| own(&r.hit)).map(|r| r.rect) else { return true };
        self.mouse = (place.x, if at.is_some() { place.bottom() } else { place.y });
        match at {
            Some(at) => self.row_menu(area, at),
            None if area == Area::Explorer => self.explorer_menu(),
            None => {}
        }
        true
    }

    /// Paints the rows of a list with their scrollbar.
    pub fn paint_rows(&mut self, p: &mut Painter<Hit>, area: Area, rect: Rect) {
        let count = self.row_count(area);
        let list = self.list_mut(area);
        list.tops.clear();
        list.layout(count, rect.h);
        self.paint_laid_out(p, area, rect, &|_| true);
    }

    /// Paints rows after `List::layout_rows`; `plain` says which of them are ordinary.
    pub fn paint_laid_out(&mut self, p: &mut Painter<Hit>, area: Area, rect: Rect, plain: &dyn Fn(usize) -> bool) {
        p.region(rect, Hit::Scroll(area), Pointer::Default);
        self.paint_with(p, area, rect, &mut |app, p, index, place, at| {
            if plain(index) && let Some(row) = app.row(area, index) {
                app.paint_row(p, area, index, place, &row, at);
            }
        });
        self.paint_end(p, area, rect);
    }

    /// Goes through the rows that show, and then those that stay above them, with the place and the
    /// lines of each.
    pub fn paint_with(&mut self, p: &mut Painter<Hit>, area: Area, rect: Rect, paint: &mut dyn FnMut(&mut App, &mut Painter<Hit>, usize, Rect, &Place)) {
        let Some(visible) = self.list(area).map(|l| l.visible()) else { return };
        let marked = self.marked_parents(area);
        // The rows around the one at hand, the outermost first.
        let mut around: Vec<(usize, usize)> = Vec::new();
        let mut at = visible.start;
        while let Some(parent) = self.row_parent(area, at) {
            around.insert(0, (parent, self.row_depth(area, parent).0));
            at = parent;
        }
        let lines = |around: &[(usize, usize)]| around.iter().map(|(row, depth)| (*depth, marked.contains(row))).collect();
        p.clipped(rect, |p| {
            for index in visible {
                let depth = self.row_depth(area, index).0;
                around.retain(|(_, d)| *d < depth);
                let Some(place) = self.list(area).map(|l| l.rect(rect, index)) else { continue };
                paint(self, p, index, place, &Place { lines: lines(&around), stuck: None });
                around.push((index, depth));
            }
            // What the rows are in stays above them, the outermost over the others.
            let sticky = self.sticky_rows(area);
            let bottom = sticky.last().and_then(|(index, top)| Some(top + self.list(area)?.span(*index).1));
            for at in (0..sticky.len()).rev() {
                let (index, top) = sticky[at];
                let Some(height) = self.list(area).map(|l| l.span(index).1) else { continue };
                let place = Rect::new(rect.x, rect.y + top, rect.w, height);
                self.paint_sticky_ground(p, area, place);
                let around: Vec<(usize, usize)> = sticky[..at].iter().map(|(i, _)| (*i, self.row_depth(area, *i).0)).collect();
                let (focused, behind_menu) = self.list_focused(area);
                let on = self.list(area).is_some_and(|l| focused && l.stuck == Some(at) || behind_menu && l.focus == Some(index));
                paint(self, p, index, place, &Place { lines: lines(&around), stuck: Some(on) });
                p.region_with(place, Hit::Sticky(area, index), Pointer::Hand, None);
                if let Some(open) = self.row_open(area, index) {
                    let left = place.x + self.row_depth(area, index).0 as f32 * self.config.number("workbench.tree.indent") as f32;
                    p.region(Rect::new(left + twistie_x(open), place.y, 16.0, place.h), Hit::Twistie(area, index), Pointer::Hand);
                }
            }
            if let Some(bottom) = bottom {
                self.paint_sticky_edge(p, area, Rect::new(rect.x, rect.y + bottom, rect.w, 3.0));
            }
        });
    }

    /// The scrollbar of a list, and the box to find something in it.
    pub fn paint_end(&mut self, p: &mut Painter<Hit>, area: Area, rect: Rect) {
        let state = self.bar_state(rect, &area);
        let theme = self.theme.clone();
        if let Some(list) = self.list(area) {
            list.paint_scrollbar(p, rect, &theme, state, Hit::Scrollbar(area));
        }
        self.paint_tree_find(p, area, rect);
    }

    /// The rows whose inside is marked by a line: those chosen or in focus that are open, and the
    /// ones the others of them are in.
    fn marked_parents(&self, area: Area) -> HashSet<usize> {
        const MOST: usize = 200;
        let Some(list) = self.list(area) else { return HashSet::new() };
        let own = list.chosen.iter().take(MOST).chain(&list.focus).filter(|r| **r < list.count);
        own.filter_map(|row| if self.row_open(area, *row) == Some(true) && self.row_depth(area, row + 1).0 > self.row_depth(area, *row).0 { Some(*row) } else { self.row_parent(area, *row) }).collect()
    }

    fn sticky_color(&self, area: Area, name: &str) -> Option<Color> {
        self.theme.get(&format!("{}StickyScroll.{name}", if matches!(area, Area::Problems) { "panel" } else { "sideBar" }))
    }

    /// What is behind a row that stays at the top of a tree.
    pub fn paint_sticky_ground(&self, p: &mut Painter<Hit>, area: Area, place: Rect) {
        let plain = self.color(if matches!(area, Area::Problems) { "panel.background" } else { "sideBar.background" });
        p.fill(place, self.sticky_color(area, "background").unwrap_or(plain));
        if self.hovered(place) && self.menu.is_none() && self.dialog.is_none() {
            p.fill(place, self.color("list.hoverBackground"));
        }
    }

    /// The line or shadow below the rows at the top.
    fn paint_sticky_edge(&self, p: &mut Painter<Hit>, area: Area, place: Rect) {
        if let Some(color) = self.sticky_color(area, "border") {
            p.hline(place.x, place.y, place.w, color);
        }
        if let Some(color) = self.sticky_color(area, "shadow").filter(|c| c.a > 0.0) {
            for row in 0..3 {
                p.fill(Rect::new(place.x, place.y + row as f32, place.w, 1.0), color.alpha(color.a * (3 - row) as f32 / 6.0));
            }
        }
    }

    /// Paints what is behind a row, by whether it is chosen, has the focus, or is below the mouse.
    pub fn paint_ground(&self, p: &mut Painter<Hit>, area: Area, index: usize, place: Rect, at: &Place) -> Ground {
        let theme = &self.theme;
        if let Some(on) = at.stuck {
            // Those at the top do not show whether they are chosen.
            let ink = theme.color(if matches!(area, Area::Problems) { "foreground" } else { "sideBar.foreground" });
            if on {
                p.border(place, 0.0, p.hairline(), theme.color("list.focusOutline"));
            }
            let hovered = self.hovered(place) && self.menu.is_none() && self.dialog.is_none();
            return Ground { ink, icons: on.then_some(ink), active: false, hovered, buttons: hovered };
        }
        let (focused, behind_menu) = self.list_focused(area);
        let (on, chosen, alone) = self.list(area).map_or((false, false, true), |l| (l.focus == Some(index), l.chosen.contains(&index), l.stuck.is_none()));
        let hovered = self.hovered(place) && self.menu.is_none() && self.dialog.is_none();
        let mut ink = theme.color(if matches!(area, Area::Problems) { "foreground" } else { "sideBar.foreground" });
        let ground = match (chosen, on) {
            (true, _) if focused => Some("list.activeSelectionBackground"),
            (true, _) => Some("list.inactiveSelectionBackground"),
            (_, true) if focused => Some("list.focusBackground"),
            (_, true) => Some("list.inactiveFocusBackground"),
            _ if hovered => Some("list.hoverBackground"),
            _ => None,
        };
        if let Some(color) = ground.and_then(|name| theme.get(name)) {
            p.fill(place, color);
        }
        let text = match (chosen, on) {
            (true, _) if focused => "list.activeSelectionForeground",
            (true, _) => "list.inactiveSelectionForeground",
            (_, true) if focused => "list.focusForeground",
            _ if hovered => "list.hoverForeground",
            _ => "",
        };
        if let Some(color) = theme.get(text) {
            ink = color;
        }
        // Themes with a high contrast draw a line around what others give a ground.
        let line = theme.get("contrastActiveBorder").filter(|_| chosen || hovered);
        if on && alone && (focused || behind_menu) {
            let outline = theme.color("list.focusOutline");
            p.border(place, 0.0, p.hairline(), if chosen && focused { theme.get("list.focusAndSelectionOutline").or(line).unwrap_or(outline) } else { outline });
        } else if let Some(color) = line {
            p.dashed_border(place, color);
        }
        let icons = match (chosen, on) {
            (true, _) if focused => Some(theme.get("list.activeSelectionIconForeground").unwrap_or(ink)),
            (_, true) => Some(theme.get("list.inactiveSelectionIconForeground").unwrap_or(ink)),
            _ => None,
        };
        Ground { ink, icons, active: chosen && focused, hovered, buttons: hovered || on && focused }
    }

    /// Lines stand in for the levels above a row: those of what is chosen always, and all of them
    /// while the mouse is over the list.
    pub fn paint_lines(&self, p: &mut Painter<Hit>, area: Area, place: Rect, at: &Place) {
        let guides = self.config.str("workbench.tree.renderIndentGuides");
        if guides == "none" || at.lines.is_empty() {
            return;
        }
        let over = guides == "always" || self.list_hovered(area);
        let indent = self.config.number("workbench.tree.indent") as f32;
        let bright = self.color("tree.indentGuidesStroke");
        let faint = self.theme.get("tree.inactiveIndentGuidesStroke").unwrap_or(bright.alpha(bright.a * 0.4));
        let start = if area == Area::Explorer && self.icons.hides_arrows { 12.0 } else { 16.0 };
        for (depth, marked) in at.lines.iter().filter(|(_, marked)| *marked || over) {
            p.vline(place.x + start + *depth as f32 * indent, place.y, place.h, if *marked { bright } else { faint });
        }
    }

    fn paint_row(&self, p: &mut Painter<Hit>, area: Area, index: usize, place: Rect, row: &Row, at: &Place) {
        let theme = &self.theme;
        let ground = self.paint_ground(p, area, index, place, at);
        let ink = ground.ink;
        let marks = self.finding_in(area).and_then(|f| f.marks(&row.label));
        let indent = self.config.number("workbench.tree.indent") as f32;
        self.paint_lines(p, area, place, at);
        let left = place.x + row.depth as f32 * indent;
        p.region_with(place, Hit::Row(area, index), Pointer::Hand, (!row.tooltip.is_empty()).then(|| row.tooltip.clone()));
        if let Some(open) = row.open {
            let twistie = Rect::new(left + twistie_x(open), place.y, 16.0, place.h);
            p.icon(twistie, codicon(if open { "chevron-down" } else { "chevron-right" }), 16.0, ground.icons.unwrap_or(theme.color("icon.foreground")));
            p.region(twistie, Hit::Twistie(area, index), Pointer::Hand);
        }
        // Without children the icon takes the place of the chevron.
        let mut x = left + if row.open.is_some() { 30.0 } else { 10.0 };
        let fade = if row.faded { 0.6 } else { 1.0 };
        match &row.icon {
            RowIcon::None => x = left + 30.0,
            RowIcon::File(path) => {
                if let Some(icon) = self.icons.file(path, &self.languages.detect(path, "")) {
                    let shift = if row.open.is_some() { 0.0 } else { -2.0 };
                    paint_file_icon(p, Rect::new(x + shift, place.y, 16.0, place.h), &icon, 13.0, fade);
                }
                x += if row.open.is_some() { 22.0 } else { 20.0 };
            }
            RowIcon::Folder(path, root) => {
                x = left + 30.0;
                if let Some(icon) = self.icons.folder(path, row.open == Some(true), *root) {
                    paint_file_icon(p, Rect::new(x, place.y, 16.0, place.h), &icon, 13.0, fade);
                    x += 22.0;
                }
            }
            RowIcon::Codicon(name, color) => {
                let color = ground.icons.or(*color).unwrap_or(theme.color("icon.foreground"));
                p.icon(Rect::new(x, place.y, 16.0, place.h), codicon(name), 16.0, color.alpha(color.a * fade));
                x += 20.0;
            }
        }
        let mut right = place.right() - 12.0;
        let (on, chosen) = self.list(area).map_or((false, false), |l| (l.focus == Some(index), l.chosen.contains(&index)));
        let buttons = ground.buttons || row.instead && at.stuck.is_none() && (on || chosen);
        let paint_buttons = |p: &mut Painter<Hit>, right: &mut f32| {
            for (icon, tooltip, action) in row.actions.iter().rev().filter(|_| buttons) {
                let spot = Rect::new(*right - 20.0, place.y + (place.h - 20.0) / 2.0, 20.0, 20.0);
                self.paint_action(p, spot, icon, ink, tooltip, Hit::RowAction(area, index, action));
                *right -= if row.instead { 23.0 } else { 20.0 };
            }
        };
        if row.instead {
            paint_buttons(p, &mut right);
            right -= if buttons && !row.actions.is_empty() { 16.0 } else { 0.0 };
        }
        if let Some(count) = row.count.filter(|_| !row.instead || !(ground.hovered || on && at.stuck.is_none())) {
            right -= self.paint_count(p, right, place, count) + 13.0;
        }
        if let Some((letter, color)) = &row.letter {
            let ink = Ink::new(11.7, if ground.active { ink } else { *color }).fade(0.75);
            let width = p.measure(letter, ink.font);
            p.text(Rect::new(right - 3.0 - width, place.y, width, place.h), letter, ink);
            right -= width + 8.0;
        } else if let Some(color) = row.dot {
            paint_dot(p, right - 10.25, place, color);
            right -= 20.0;
        }
        if !row.instead {
            paint_buttons(p, &mut right);
        }
        let color = row.color.filter(|_| !ground.active).unwrap_or(ink);
        let text = Ink::new(13.0, color.alpha(color.a * fade));
        if !row.before.is_empty() {
            let small = Ink::new(11.7, text.color).fade(0.7);
            x += 7.0 + p.text(Rect::new(x + 7.0, place.y, right - x, place.h), &row.before, small) + 4.0;
        }
        // Without anything at the right, text runs nearly to the edge.
        let free = right == place.right() - 12.0;
        let room = Rect::new(x, place.y, (right - x - if free { -5.0 } else { 4.0 }).max(0.0), place.h);
        let width = match &row.found {
            _ if marks.is_some() => paint_matched(p, room, &row.label, &marks.unwrap_or_default(), text, theme.color("list.filterMatchBackground")),
            Some((range, with)) => self.paint_found(p, room, &row.label, range, with.as_deref(), text),
            None if row.marks.is_empty() => p.text_fit(room, &row.label, text),
            None => super::text_marked(p, room, &row.label, &row.marks, text, theme.color("list.highlightForeground")),
        };
        if row.strike {
            p.hline(x, (place.y + place.h / 2.0).round(), width, text.color);
        }
        if !row.description.is_empty() {
            let from = x + width + 6.0;
            let ink = Ink::new(11.7, color.alpha(color.a * 0.7 * fade));
            p.text_fit(Rect::new(from, place.y, (right - from - 4.0).max(0.0), place.h), &row.description, ink);
        }
    }

    /// How far in the text of the row in focus begins.
    pub fn label_start(&self) -> f32 {
        let Some(area) = self.tree_in_focus() else { return 0.0 };
        let index = self.list(area).and_then(|l| l.focus).unwrap_or(0);
        if area == Area::Explorer {
            return self.explorer.rows.get(index).map_or(0.0, |node| self.label_of_file(node));
        }
        let Some(row) = self.row(area, index) else { return 0.0 };
        let left = row.depth as f32 * self.config.number("workbench.tree.indent") as f32;
        left + match (&row.icon, row.open) {
            (RowIcon::None, _) => 30.0,
            (_, None) => 30.0,
            _ => 50.0,
        }
    }

    /// Whether the mouse is over the list, as it was last painted.
    pub fn list_hovered(&self, area: Area) -> bool {
        let (x, y) = self.mouse;
        self.regions.iter().any(|r| r.hit == Hit::Scroll(area) && r.rect.contains(x, y))
    }

    /// A number in a circle, ending at `right`. Returns how wide it is.
    pub fn paint_count(&self, p: &mut Painter<Hit>, right: f32, line: Rect, count: usize) -> f32 {
        let ink = Ink::new(11.0, self.color("badge.foreground"));
        let text = count.to_string();
        let width = (p.measure(&text, ink.font) + 11.0).round().max(18.0);
        let place = Rect::new((right - width).round(), (line.y + (line.h - 18.0) / 2.0).round(), width, 18.0);
        p.rounded(place, 9.0, self.color("badge.background"));
        p.text_center(place, &text, ink);
        width
    }

    /// Text with a part that was found, and maybe what it will be replaced with.
    fn paint_found(&self, p: &mut Painter<Hit>, room: Rect, text: &str, range: &Range<usize>, with: Option<&str>, ink: Ink) -> f32 {
        let theme = &self.theme;
        let (before, rest) = text.split_at(range.start.min(text.len()));
        let (found, after) = rest.split_at(range.len().min(rest.len()));
        p.clipped(Rect::new(room.x, room.y, room.w + 7.0, room.h), |p| {
            let mut x = room.x;
            x += p.text(Rect::new(x, room.y, room.w, room.h), before, ink);
            // What is replaced, and what with, have a line around them.
            let edge = if with.is_some() { 1.0 } else { 0.0 };
            let width = p.measure(found, ink.font) + 2.0 * edge;
            let place = Rect::new(x, room.y + 2.0, width, room.h - 4.0);
            let back = theme.color(if with.is_some() { "diffEditor.removedTextBackground" } else { "editor.findMatchHighlightBackground" });
            p.fill(place, back);
            p.text_fit(Rect::new(x + edge, room.y, (room.right() - x).max(0.0), room.h), found, ink);
            if with.is_some() {
                p.border(place, 0.0, p.hairline(), back);
                p.hline(x, (room.y + room.h / 2.0).round(), width, ink.color);
            }
            x += width;
            if let Some(with) = with {
                let width = if with.is_empty() { 0.0 } else { p.measure(with, ink.font) + 2.0 };
                let place = Rect::new(x, room.y + 2.0, width, room.h - 4.0);
                p.fill(place, theme.color("diffEditor.insertedTextBackground"));
                p.border(place, 0.0, p.hairline(), theme.color("diffEditor.insertedLineBackground"));
                p.text(Rect::new(x + 1.0, room.y, room.w, room.h), with, ink);
                x += width;
            }
            x += p.text_fit(Rect::new(x, room.y, (room.right() - x).max(0.0), room.h), after, ink);
            (x - room.x).min(room.w)
        })
    }

    /// The height of rows of a tree, for views that stack several.
    pub fn rows_height(&self, area: Area) -> f32 {
        self.row_count(area) as f32 * ROW
    }
}
