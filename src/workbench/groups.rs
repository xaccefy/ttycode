//! The editor area: groups of tabs, side by side.

use std::path::PathBuf;

use crate::editor::DocumentId;
use crate::editor::view::View;
use crate::gfx::Rect;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GroupId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TabId(pub u32);

/// What a tab shows.
pub enum Content {
    Code(Box<View>),
    Diff(Box<super::diff::DiffView>),
    /// Several comparisons below one another.
    Multi(Box<super::multidiff::MultiDiff>),
    Image(Box<super::image::ImageView>),
    Settings(Box<super::settings::SettingsView>),
    Keybindings(Box<super::keybindings::KeybindingsView>),
    Extension(Box<super::extensionpage::Details>),
    Markdown(Box<super::markdown::Preview>),
    /// The results of a search, as text.
    Found(Box<super::searcheditor::SearchPage>),
    /// A terminal, by its number.
    Terminal(u32),
    /// A file that is neither text nor a picture.
    Binary(PathBuf),
}

pub struct Tab {
    pub id: TabId,
    pub content: Content,
    /// Replaced by the next file looked at, unless it is edited or double clicked.
    pub preview: bool,
    pub pinned: bool,
}

impl Tab {
    pub fn view(&self) -> Option<&View> {
        match &self.content {
            Content::Code(view) => Some(view),
            Content::Found(page) => Some(&page.view),
            _ => None,
        }
    }

    pub fn view_mut(&mut self) -> Option<&mut View> {
        match &mut self.content {
            Content::Code(view) => Some(view),
            Content::Diff(diff) => Some(diff.side_mut()),
            Content::Multi(multi) => multi.side_mut(),
            Content::Found(page) => Some(&mut page.view),
            _ => None,
        }
    }

    /// Every view of a text in it.
    pub fn views_mut(&mut self) -> Vec<&mut View> {
        match &mut self.content {
            Content::Diff(diff) => vec![&mut diff.view, &mut diff.old],
            Content::Multi(multi) => multi.diffs().flat_map(|d| [&mut d.view, &mut d.old]).collect(),
            Content::Code(view) => vec![view],
            Content::Found(page) => vec![&mut page.view],
            _ => Vec::new(),
        }
    }

    /// The documents shown, the one that is edited first.
    pub fn documents(&self) -> Vec<DocumentId> {
        match &self.content {
            Content::Code(view) => vec![view.document],
            Content::Diff(diff) => vec![diff.view.document, diff.original],
            Content::Multi(multi) => multi.documents(),
            Content::Found(page) => vec![page.view.document],
            _ => Vec::new(),
        }
    }
}

pub struct Group {
    pub id: GroupId,
    /// Those that are pinned come first.
    pub tabs: Vec<Tab>,
    pub active: usize,
    /// Tabs in the order they were last used, the current one last.
    pub recent: Vec<TabId>,
    /// Tabs that were chosen beside the active one, and the one a range of them begins at.
    pub selected: Vec<TabId>,
    pub anchor: Option<TabId>,
    /// How far the tabs are scrolled sideways.
    pub scroll: f32,
    pub reveal_tab: bool,
    pub rect: Rect,
    /// How high the tabs were when they were last drawn.
    pub bars: f32,
    /// The room for tabs and what they took of it, when they were last drawn.
    pub extent: (f32, f32),
    /// The width all tabs keep while they are closed one after the other with the mouse.
    pub held_width: Option<f32>,
    /// A tab was closed with the mouse: the others stay where they are.
    pub closing: bool,
    /// Files open somewhere else, unless they are here already.
    pub locked: bool,
    /// Grows whenever the group comes into use, so that the one used before can be found.
    pub used: u32,
}

/// Where a tab goes in a group: as `workbench.editor.openPositioning` has it, or before a tab.
#[derive(Debug, Clone, Copy)]
pub enum Spot<'a> {
    By(&'a str),
    Before(usize),
}

impl Group {
    pub fn new(id: GroupId) -> Group {
        Group {
            id,
            tabs: Vec::new(),
            active: 0,
            recent: Vec::new(),
            selected: Vec::new(),
            anchor: None,
            scroll: 0.0,
            reveal_tab: false,
            rect: Rect::default(),
            bars: 0.0,
            extent: (0.0, 0.0),
            held_width: None,
            closing: false,
            locked: false,
            used: 0,
        }
    }

    pub fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    pub fn tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active)
    }

    pub fn pinned(&self) -> usize {
        self.tabs.iter().take_while(|t| t.pinned).count()
    }

    pub fn activate(&mut self, index: usize) {
        self.selected.clear();
        self.go_to(index);
    }

    /// Makes a tab the active one and leaves alone which others are chosen.
    pub fn go_to(&mut self, index: usize) {
        if let Some(tab) = self.tabs.get(index) {
            let id = tab.id;
            self.active = index;
            self.recent.retain(|r| *r != id);
            self.recent.push(id);
            self.selected.retain(|s| *s != id);
            self.reveal_tab = true;
        }
    }

    /// The tabs a command is about: the active one and those chosen with it, from left to right.
    pub fn chosen(&self) -> Vec<TabId> {
        self.tabs.iter().enumerate().filter(|(at, t)| *at == self.active || self.selected.contains(&t.id)).map(|(_, t)| t.id).collect()
    }

    /// Puts a tab in. There is one preview at most: the one before is given back.
    pub fn insert(&mut self, mut tab: Tab, spot: Spot<'_>) -> Option<Tab> {
        let pinned = self.pinned();
        let count = self.tabs.len();
        tab.pinned |= matches!(spot, Spot::Before(at) if at < pinned);
        let mut to = match spot {
            Spot::Before(at) => at.min(count),
            Spot::By("last") => count,
            Spot::By("first") => 0,
            Spot::By("left") => self.active,
            Spot::By(_) => self.active + 1,
        }
        .min(count);
        if tab.pinned {
            // It is the last of the pinned ones, unless it was put among them.
            to = to.min(pinned);
            tab.preview = false;
        } else if to < pinned {
            to = pinned;
        }
        let mut old = None;
        if tab.preview && let Some(before) = self.tabs.iter().position(|t| t.preview) {
            let gone = self.tabs.remove(before);
            self.recent.retain(|r| *r != gone.id);
            self.selected.retain(|s| *s != gone.id);
            to -= usize::from(to > before);
            old = Some(gone);
        }
        self.tabs.insert(to, tab);
        self.activate(to);
        old
    }

    /// Takes a tab out. The one used before it becomes active, or the one beside it if `recent`
    /// says no.
    pub fn remove(&mut self, index: usize, recent: bool) -> Option<Tab> {
        if index >= self.tabs.len() {
            return None;
        }
        let active = self.tab().map(|t| t.id);
        let tab = self.tabs.remove(index);
        self.recent.retain(|r| *r != tab.id);
        self.selected.retain(|s| *s != tab.id);
        let next = match active == Some(tab.id) {
            true if recent => self.recent.last().copied(),
            true => None,
            false => active,
        };
        let index = next.and_then(|id| self.find(id)).unwrap_or_else(|| index.min(self.tabs.len().saturating_sub(1)));
        self.active = index;
        if active == Some(tab.id) {
            self.go_to(index);
        }
        Some(tab)
    }

    /// Moves a tab to another place. Among pinned tabs it is pinned, and beyond them it is not.
    pub fn shift(&mut self, from: usize, to: usize) {
        let to = to.min(self.tabs.len().saturating_sub(1));
        if from == to || from >= self.tabs.len() {
            return;
        }
        let active = self.tab().map(|t| t.id);
        let pinned = self.pinned();
        let mut tab = self.tabs.remove(from);
        tab.pinned = to < pinned;
        tab.preview = false;
        self.tabs.insert(to, tab);
        self.active = active.and_then(|id| self.find(id)).unwrap_or(0);
        self.reveal_tab = true;
    }

    /// Pins a tab after the last that is pinned, or lets it go again.
    pub fn pin(&mut self, index: usize, on: bool) {
        if self.tabs.get(index).is_none_or(|t| t.pinned == on) {
            return;
        }
        let active = self.tab().map(|t| t.id);
        let mut tab = self.tabs.remove(index);
        tab.pinned = on;
        tab.preview = false;
        let to = self.pinned();
        self.tabs.insert(to, tab);
        self.active = active.and_then(|id| self.find(id)).unwrap_or(0);
        self.reveal_tab = true;
    }

    pub fn find(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }
}

/// How the groups divide the editor area.
#[derive(Debug, Clone, PartialEq)]
pub enum Pane {
    Group(GroupId),
    /// Panes side by side, or on top of each other, with the share of the room each takes.
    Split { stacked: bool, panes: Vec<(f32, Pane)> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Up,
    Down,
}

impl Side {
    fn stacked(self) -> bool {
        matches!(self, Side::Up | Side::Down)
    }

    fn after(self) -> bool {
        matches!(self, Side::Right | Side::Down)
    }
}

/// A line between two panes that can be dragged: the path to the split, and which line in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Divider {
    pub path: Vec<usize>,
    pub index: usize,
    pub stacked: bool,
    pub rect: Rect,
    /// The length the shares of the split divide.
    pub length: f32,
}

impl Pane {
    pub fn groups(&self) -> Vec<GroupId> {
        match self {
            Pane::Group(id) => vec![*id],
            Pane::Split { panes, .. } => panes.iter().flat_map(|(_, p)| p.groups()).collect(),
        }
    }

    /// Splits the pane of `at`, putting `new` to one side of it. `sizing` is
    /// `workbench.editor.splitSizing`.
    pub fn split(&mut self, at: GroupId, new: GroupId, side: Side, sizing: &str) -> bool {
        match self {
            Pane::Group(id) if *id == at => {
                let (old, new) = ((0.5, Pane::Group(at)), (0.5, Pane::Group(new)));
                let panes = if side.after() { vec![old, new] } else { vec![new, old] };
                *self = Pane::Split { stacked: side.stacked(), panes };
                true
            }
            Pane::Group(_) => false,
            Pane::Split { stacked, panes } => {
                if *stacked == side.stacked()
                    && let Some(index) = panes.iter().position(|(_, p)| *p == Pane::Group(at))
                {
                    let even = sizing == "distribute" || sizing != "split" && is_even(panes);
                    let half = panes[index].0 / 2.0;
                    panes[index].0 = half;
                    panes.insert(index + usize::from(side.after()), (half, Pane::Group(new)));
                    if even {
                        // Everyone gets the same room again.
                        let share = 1.0 / panes.len() as f32;
                        panes.iter_mut().for_each(|(s, _)| *s = share);
                    }
                    return true;
                }
                panes.iter_mut().any(|(_, p)| p.split(at, new, side, sizing))
            }
        }
    }

    /// Takes a group out. Its room goes to all others where they had the same before, and to the
    /// one beside it otherwise.
    pub fn remove(&mut self, id: GroupId, sizing: &str) {
        let Pane::Split { stacked, panes } = self else { return };
        if let Some(at) = panes.iter().position(|(_, p)| *p == Pane::Group(id)) {
            let even = sizing == "distribute" || sizing != "split" && is_even(panes);
            let beside = if at == 0 { 1 } else { at - 1 };
            let gone = panes[at].0;
            if let Some((share, _)) = panes.get_mut(beside) {
                *share += gone;
            }
            panes.remove(at);
            if even {
                let share = 1.0 / panes.len().max(1) as f32;
                panes.iter_mut().for_each(|(s, _)| *s = share);
            }
        } else {
            panes.iter_mut().for_each(|(_, p)| p.remove(id, sizing));
        }
        if panes.len() == 1 {
            *self = panes.remove(0).1;
            return;
        }
        // What is divided the same way within becomes part of this.
        while let Some(at) = panes.iter().position(|(_, p)| matches!(p, Pane::Split { stacked: inner, .. } if inner == stacked)) {
            let (share, Pane::Split { panes: inner, .. }) = panes.remove(at) else { break };
            for (n, (part, pane)) in inner.into_iter().enumerate() {
                panes.insert(at + n, (part * share, pane));
            }
        }
    }

    pub fn layout(&self, rect: Rect, out: &mut Vec<(GroupId, Rect)>, dividers: &mut Vec<Divider>) {
        self.place(rect, &mut Vec::new(), out, dividers);
    }

    fn place(&self, rect: Rect, path: &mut Vec<usize>, out: &mut Vec<(GroupId, Rect)>, dividers: &mut Vec<Divider>) {
        match self {
            Pane::Group(id) => out.push((*id, rect)),
            Pane::Split { stacked, panes } => {
                let length = if *stacked { rect.h } else { rect.w };
                let mut from = 0.0;
                for (index, (share, pane)) in panes.iter().enumerate() {
                    let last = index + 1 == panes.len();
                    let size = if last { length - from } else { (share * length).round() };
                    let place = if *stacked { Rect::new(rect.x, rect.y + from, rect.w, size) } else { Rect::new(rect.x + from, rect.y, size, rect.h) };
                    path.push(index);
                    pane.place(place, path, out, dividers);
                    path.pop();
                    from += size;
                    if !last {
                        let line = if *stacked { Rect::new(rect.x, rect.y + from, rect.w, 1.0) } else { Rect::new(rect.x + from, rect.y, 1.0, rect.h) };
                        dividers.push(Divider { path: path.clone(), index, stacked: *stacked, rect: line, length });
                    }
                }
            }
        }
    }

    /// Moves the line after pane `index` of the split at `path` by `delta` pixels.
    pub fn resize(&mut self, path: &[usize], index: usize, delta: f32, length: f32) {
        let Pane::Split { panes, .. } = self else { return };
        if let Some((first, rest)) = path.split_first() {
            if let Some((_, pane)) = panes.get_mut(*first) {
                pane.resize(rest, index, delta, length);
            }
            return;
        }
        let least = (120.0 / length).min(0.4);
        if index + 1 < panes.len() {
            let both = panes[index].0 + panes[index + 1].0;
            let share = (panes[index].0 + delta / length).clamp(least, (both - least).max(least));
            panes[index].0 = share;
            panes[index + 1].0 = both - share;
        }
    }

    /// Turns what is side by side into what is on top of each other, and back.
    pub fn flip(&mut self) {
        if let Pane::Split { stacked, panes } = self {
            *stacked = !*stacked;
            panes.iter_mut().for_each(|(_, pane)| pane.flip());
        }
    }

    /// Gives a group all the room but the least the others need. Returns whether it is in here.
    pub fn expand(&mut self, id: GroupId, rect: Rect) -> bool {
        match self {
            Pane::Group(own) => *own == id,
            Pane::Split { stacked, panes } => {
                let (length, least) = if *stacked { (rect.h, 70.0) } else { (rect.w, 220.0) };
                let others = (panes.len() - 1).max(1) as f32;
                let small = (least / length.max(1.0)).min(0.5 / others);
                let Some(at) = panes.iter_mut().position(|(_, pane)| pane.expand(id, rect)) else { return false };
                for (index, (share, _)) in panes.iter_mut().enumerate() {
                    *share = if index == at { 1.0 - small * others } else { small };
                }
                true
            }
        }
    }

    /// Panes next to each other with the same room for all.
    pub fn row(stacked: bool, panes: Vec<Pane>) -> Pane {
        let share = 1.0 / panes.len() as f32;
        Pane::Split { stacked, panes: panes.into_iter().map(|p| (share, p)).collect() }
    }

    /// Gives every pane the same room.
    pub fn even(&mut self) {
        if let Pane::Split { panes, .. } = self {
            let share = 1.0 / panes.len() as f32;
            for (s, pane) in panes {
                *s = share;
                pane.even();
            }
        }
    }
}

/// Whether panes have the same room, give or take a pixel.
fn is_even(panes: &[(f32, Pane)]) -> bool {
    panes.iter().all(|(share, _)| (share - panes[0].0).abs() < 0.003)
}

/// The group that lies beside `from` in a direction.
pub fn neighbor(places: &[(GroupId, Rect)], from: GroupId, side: Side) -> Option<GroupId> {
    let own = places.iter().find(|(id, _)| *id == from)?.1;
    let (cx, cy) = (own.x + own.w / 2.0, own.y + own.h / 2.0);
    places
        .iter()
        .filter(|(id, r)| {
            *id != from
                && match side {
                    Side::Left => r.right() <= own.x + 1.0,
                    Side::Right => r.x >= own.right() - 1.0,
                    Side::Up => r.bottom() <= own.y + 1.0,
                    Side::Down => r.y >= own.bottom() - 1.0,
                }
        })
        .min_by(|(_, a), (_, b)| {
            let far = |r: &Rect| (r.x + r.w / 2.0 - cx).hypot(r.y + r.h / 2.0 - cy);
            far(a).total_cmp(&far(b))
        })
        .map(|(id, _)| *id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(id: u32, preview: bool) -> Tab {
        Tab { id: TabId(id), content: Content::Binary(PathBuf::new()), preview, pinned: false }
    }

    fn ids(group: &Group) -> Vec<u32> {
        group.tabs.iter().map(|t| t.id.0).collect()
    }

    #[test]
    fn closing_goes_back_to_the_tab_used_before() {
        let mut group = Group::new(GroupId(1));
        (1..=5).for_each(|id| {
            group.insert(tab(id, false), Spot::By("right"));
        });
        group.activate(0);
        group.activate(3);
        group.remove(3, true);
        assert_eq!(group.tab().unwrap().id, TabId(1));
        group.remove(1, true);
        assert_eq!(group.tab().unwrap().id, TabId(1), "closing another tab stays on this one");
        group.remove(0, false);
        assert_eq!(group.tab().unwrap().id, TabId(3), "or on to the one beside it");
        group.activate(1);
        group.remove(1, false);
        assert_eq!(group.tab().unwrap().id, TabId(3), "at the end it is the one before");
    }

    #[test]
    fn pinned_tabs_stay_together() {
        let mut group = Group::new(GroupId(1));
        (1..=4).for_each(|id| {
            group.insert(tab(id, false), Spot::By("right"));
        });
        group.pin(2, true);
        group.pin(3, true);
        assert_eq!((ids(&group), group.pinned()), (vec![3, 4, 1, 2], 2));
        assert_eq!(group.tab().unwrap().id, TabId(4), "the active one stays active");
        group.activate(0);
        group.insert(tab(5, false), Spot::By("right"));
        assert_eq!(ids(&group), [3, 4, 5, 1, 2], "others open behind them");
        group.shift(4, 1);
        assert_eq!((ids(&group), group.pinned()), (vec![3, 2, 4, 5, 1], 3), "moved among them it is one of them");
        group.shift(0, 4);
        assert_eq!((ids(&group), group.pinned()), (vec![2, 4, 5, 1, 3], 2));
        group.pin(0, false);
        assert_eq!((ids(&group), group.pinned()), (vec![4, 2, 5, 1, 3], 1));
        group.insert(tab(6, true), Spot::Before(0));
        assert_eq!((ids(&group)[0], group.pinned(), group.tabs[0].preview), (6, 2, false));
    }

    #[test]
    fn a_preview_gives_way_to_the_next() {
        let mut group = Group::new(GroupId(1));
        group.insert(tab(1, false), Spot::By("right"));
        group.insert(tab(2, true), Spot::By("right"));
        let old = group.insert(tab(3, true), Spot::By("right")).unwrap();
        assert_eq!((old.id, group.tabs.len()), (TabId(2), 2));
        group.insert(tab(4, false), Spot::By("last"));
        group.activate(0);
        // It opens beside the active tab, wherever the one before was.
        group.shift(1, 2);
        group.tabs[2].preview = true;
        group.insert(tab(5, true), Spot::By("right"));
        assert_eq!(ids(&group), [1, 5, 4]);
    }

    #[test]
    fn panes_split_and_join_again() {
        let (a, b, c) = (GroupId(1), GroupId(2), GroupId(3));
        let mut pane = Pane::Group(a);
        assert!(pane.split(a, b, Side::Right, "auto"));
        assert!(pane.split(b, c, Side::Down, "auto"));
        let mut places = Vec::new();
        let mut dividers = Vec::new();
        pane.layout(Rect::new(0.0, 0.0, 100.0, 100.0), &mut places, &mut dividers);
        assert_eq!(places, [(a, Rect::new(0.0, 0.0, 50.0, 100.0)), (b, Rect::new(50.0, 0.0, 50.0, 50.0)), (c, Rect::new(50.0, 50.0, 50.0, 50.0))]);
        assert_eq!(dividers.len(), 2);
        assert_eq!(neighbor(&places, a, Side::Right), Some(b));
        assert_eq!(neighbor(&places, c, Side::Up), Some(b));
        assert_eq!(neighbor(&places, a, Side::Left), None);
        pane.remove(b, "auto");
        assert_eq!(pane.groups(), [a, c]);
        pane.remove(a, "auto");
        assert_eq!(pane, Pane::Group(c));
    }

    #[test]
    fn room_is_divided_as_it_was_before() {
        let (a, b, c, d) = (GroupId(1), GroupId(2), GroupId(3), GroupId(4));
        let shares = |pane: &Pane| match pane {
            Pane::Split { panes, .. } => panes.iter().map(|(s, _)| (s * 100.0).round()).collect::<Vec<_>>(),
            Pane::Group(_) => vec![100.0],
        };
        let mut pane = Pane::row(false, vec![Pane::Group(a), Pane::Group(b)]);
        pane.split(b, c, Side::Right, "auto");
        assert_eq!(shares(&pane), [33.0, 33.0, 33.0], "all were even");
        pane.resize(&[], 0, 100.0, 1000.0);
        pane.split(a, d, Side::Left, "auto");
        assert_eq!(shares(&pane), [22.0, 22.0, 23.0, 33.0], "only the one that is split gives something up");
        pane.remove(d, "auto");
        assert_eq!(shares(&pane), [43.0, 23.0, 33.0]);
        pane.split(a, d, Side::Left, "distribute");
        assert_eq!(shares(&pane), [25.0; 4]);
        pane.split(a, GroupId(5), Side::Left, "split");
        assert_eq!(shares(&pane), [25.0, 13.0, 13.0, 25.0, 25.0]);
    }

    #[test]
    fn a_group_can_take_most_of_the_room() {
        let (a, b, c) = (GroupId(1), GroupId(2), GroupId(3));
        let mut pane = Pane::row(false, vec![Pane::Group(a), Pane::row(true, vec![Pane::Group(b), Pane::Group(c)])]);
        let room = Rect::new(0.0, 0.0, 1000.0, 700.0);
        assert!(pane.expand(c, room));
        let mut places = Vec::new();
        pane.layout(room, &mut places, &mut Vec::new());
        assert_eq!(places, [(a, Rect::new(0.0, 0.0, 220.0, 700.0)), (b, Rect::new(220.0, 0.0, 780.0, 70.0)), (c, Rect::new(220.0, 70.0, 780.0, 630.0))]);
        pane.even();
        pane.flip();
        places.clear();
        pane.layout(room, &mut places, &mut Vec::new());
        assert_eq!(places, [(a, Rect::new(0.0, 0.0, 1000.0, 350.0)), (b, Rect::new(0.0, 350.0, 500.0, 350.0)), (c, Rect::new(500.0, 350.0, 500.0, 350.0))]);
    }
}
