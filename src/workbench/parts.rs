//! Which views there are, in which part of the window each of them lives, and how they are moved
//! from one to another.

use serde_json::{Value, json};

use super::panel::{PanelView, capitalize};
use super::popups::Entry;
use super::quick::{Item, Quick};
use super::{App, Area, FieldId, Focus, Hit, Viewlet};
use crate::gfx::{Color, Ink, Painter, Pointer, Rect, icons::codicon};

/// The parts beside the editors that hold views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part {
    Side,
    Panel,
    Second,
}

impl Part {
    pub const ALL: [Part; 3] = [Part::Side, Part::Panel, Part::Second];

    fn title(self) -> &'static str {
        match self {
            Part::Side => "Side Bar",
            Part::Panel => "Panel",
            Part::Second => "Secondary Side Bar",
        }
    }
}

/// A view with an icon of its own. The outline and the timeline are in the explorer until they are
/// moved out of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Container {
    View(Viewlet),
    Panel(PanelView),
    Outline,
    Timeline,
}

impl From<Viewlet> for Container {
    fn from(view: Viewlet) -> Container {
        Container::View(view)
    }
}

impl From<PanelView> for Container {
    fn from(view: PanelView) -> Container {
        Container::Panel(view)
    }
}

impl Container {
    fn all() -> impl Iterator<Item = Container> {
        Viewlet::ALL.into_iter().map(Container::View).chain(PanelView::ALL.into_iter().map(Container::Panel)).chain([Container::Outline, Container::Timeline])
    }

    pub fn title(self) -> String {
        match self {
            Container::View(view) => view.title().to_string(),
            Container::Panel(view) => capitalize(view.title()),
            Container::Outline => "Outline".into(),
            Container::Timeline => "Timeline".into(),
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Container::View(view) => view.icon(),
            Container::Panel(PanelView::Problems) => "warning",
            Container::Panel(PanelView::Output) => "output",
            Container::Panel(PanelView::Terminal) => "terminal",
            Container::Outline => "symbol-class",
            Container::Timeline => "history",
        }
    }

    pub fn command(self) -> &'static str {
        match self {
            Container::View(view) => view.command(),
            Container::Panel(view) => view.command(),
            Container::Outline => "outline.focus",
            Container::Timeline => "timeline.focus",
        }
    }

    fn home(self) -> Option<Part> {
        match self {
            Container::View(_) => Some(Part::Side),
            Container::Panel(_) => Some(Part::Panel),
            _ => None,
        }
    }
}

/// The side bar on the other side.
pub struct Second {
    pub visible: bool,
    pub width: f32,
    pub now: Option<Container>,
    pub maximized: bool,
}

pub struct Parts {
    /// What is in each part, in order.
    order: [Vec<Container>; 3],
    pub second: Second,
    /// How far the panel goes to the sides below the side bars: `center`, `left`, `right` or
    /// `justify`.
    pub alignment: &'static str,
}

impl Default for Parts {
    fn default() -> Parts {
        let of = |part| Container::all().filter(|c| c.home() == Some(part)).collect();
        Parts { order: Part::ALL.map(of), second: Second { visible: false, width: 300.0, now: None, maximized: false }, alignment: "center" }
    }
}

/// The room of a view that is only its icon.
pub const ICON_TAB: f32 = 26.0;
const ALIGNMENTS: [&str; 4] = ["center", "left", "right", "justify"];

impl Parts {
    /// All views of a part, also those whose icons were put away.
    pub fn all_in(&self, part: Part) -> Vec<Container> {
        self.order[part as usize].clone()
    }

    pub fn part_of(&self, view: Container) -> Option<Part> {
        Part::ALL.into_iter().find(|part| self.order[*part as usize].contains(&view))
    }

    /// Puts a view into a part, before the one at `at` or at the end.
    fn place(&mut self, view: Container, part: Part, at: Option<usize>) {
        let before = at.and_then(|at| self.order[part as usize].get(at).copied());
        if before == Some(view) {
            return;
        }
        self.order.iter_mut().for_each(|views| views.retain(|v| *v != view));
        let views = &mut self.order[part as usize];
        let at = before.and_then(|b| views.iter().position(|v| *v == b)).unwrap_or(views.len());
        views.insert(at, view);
    }

    fn put_home(&mut self, view: Container) {
        match view.home() {
            Some(part) => {
                let rank = |v: &Container| Container::all().position(|c| c == *v);
                let at = self.order[part as usize].iter().position(|v| *v != view && rank(v) > rank(&view));
                self.place(view, part, at);
            }
            None => self.order.iter_mut().for_each(|views| views.retain(|v| *v != view)),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "order": Part::ALL.map(|part| self.order[part as usize].iter().map(|v| v.title()).collect::<Vec<_>>()),
            "width": self.second.width,
            "visible": self.second.visible,
            "alignment": self.alignment,
        })
    }

    pub fn from_json(value: &Value) -> Parts {
        let mut parts = Parts::default();
        for (part, names) in Part::ALL.into_iter().zip(value["order"].as_array().into_iter().flatten()) {
            for name in names.as_array().into_iter().flatten().filter_map(Value::as_str) {
                if let Some(view) = Container::all().find(|c| c.title() == name) {
                    parts.place(view, part, None);
                }
            }
        }
        parts.second.width = value["width"].as_f64().map_or(300.0, |w| w as f32);
        parts.second.visible = value["visible"] == true;
        parts.alignment = ALIGNMENTS.into_iter().find(|a| value["alignment"] == *a).unwrap_or("center");
        parts
    }
}

impl App {
    /// The views of a part whose icons were not put away.
    pub fn views_in(&self, part: Part) -> Vec<Container> {
        self.parts.order[part as usize].iter().copied().filter(|v| !self.view_hidden(*v)).collect()
    }

    pub fn view_hidden(&self, view: Container) -> bool {
        let title = view.title();
        self.sidebar.hidden.contains(&title)
    }

    /// The view a part shows, or would show.
    pub fn view_now(&self, part: Part) -> Option<Container> {
        let now = match part {
            Part::Side => self.sidebar.now,
            Part::Panel => self.panel.now,
            Part::Second => self.parts.second.now,
        };
        now.filter(|v| self.parts.order[part as usize].contains(v)).or_else(|| self.views_in(part).first().copied())
    }

    pub fn part_visible(&self, part: Part) -> bool {
        match part {
            Part::Side => self.sidebar.visible,
            Part::Panel => self.panel.visible,
            Part::Second => self.parts.second.visible,
        }
    }

    /// Whether a section of the explorer has a place of its own now.
    pub fn moved_out(&self, name: &str) -> bool {
        let view = if name == "outline" { Container::Outline } else { Container::Timeline };
        self.parts.part_of(view).is_some()
    }

    /// What stands above a view.
    pub fn view_title(&self, view: Container) -> String {
        if view == Viewlet::Extensions.into() { self.extensions_title() } else { view.title() }
    }

    /// Whether a view is to be seen.
    pub fn shows(&self, view: impl Into<Container>) -> bool {
        let view = view.into();
        self.parts.part_of(view).is_some_and(|part| self.part_visible(part) && self.view_now(part) == Some(view))
    }

    /// Makes a view the one its part shows, and shows that part.
    pub fn reveal_view(&mut self, view: impl Into<Container>) {
        let view = view.into();
        match self.parts.part_of(view) {
            Some(Part::Side) => (self.sidebar.visible, self.sidebar.now) = (true, Some(view)),
            Some(Part::Panel) => {
                self.open_panel();
                self.panel.now = Some(view);
            }
            Some(Part::Second) => (self.parts.second.visible, self.parts.second.now) = (true, Some(view)),
            None => {
                let name = if view == Container::Outline { "outline" } else { "timeline" };
                self.reveal_view(Viewlet::Explorer);
                if !self.sidebar.open.contains(&name) {
                    self.sidebar.open.push(name);
                }
            }
        }
    }

    pub fn show_container(&mut self, view: Container, focus: bool) {
        match view {
            Container::View(view) => self.show_viewlet(view, focus),
            Container::Panel(view) => self.show_panel(view, focus),
            _ => {
                self.reveal_view(view);
                if focus {
                    self.focus = Focus::List(if view == Container::Outline { Area::Outline } else { Area::Timeline });
                }
            }
        }
    }

    pub fn hide_part(&mut self, part: Part) {
        let inside = self.focused_part() == Some(part);
        match part {
            Part::Side => self.sidebar.visible = false,
            Part::Panel => self.panel.visible = false,
            Part::Second => self.parts.second.visible = false,
        }
        if inside {
            self.focus_editor();
        }
    }

    /// Shows a part with what it showed last.
    pub fn show_part(&mut self, part: Part, focus: bool) {
        if let Some(view) = self.view_now(part) {
            return self.show_container(view, focus);
        }
        match part {
            Part::Side => self.sidebar.visible = true,
            Part::Panel => self.open_panel(),
            Part::Second => self.parts.second.visible = true,
        }
        if focus {
            self.focus = Focus::Nowhere;
        }
    }

    /// The view the keyboard is in.
    pub fn focused_view(&self) -> Option<Container> {
        let of_area = |area: Area| {
            let moved = |view: Container| if self.parts.part_of(view).is_some() { view } else { Viewlet::Explorer.into() };
            Some(match area {
                Area::Explorer | Area::OpenEditors => Viewlet::Explorer.into(),
                Area::Scm | Area::Graph => Viewlet::Scm.into(),
                Area::Search => Viewlet::Search.into(),
                Area::Problems => PanelView::Problems.into(),
                Area::Outline => moved(Container::Outline),
                Area::Timeline => moved(Container::Timeline),
                _ => return None,
            })
        };
        match self.focus {
            Focus::Explorer | Focus::Naming => Some(Viewlet::Explorer.into()),
            Focus::Extensions | Focus::ExtensionsField => Some(Viewlet::Extensions.into()),
            Focus::Terminal if self.terminals.active.is_some_and(|id| self.terminals.in_editor(id)) => None,
            Focus::Terminal | Focus::TerminalTabs | Focus::Field(FieldId::Terminal | FieldId::TerminalName) => Some(PanelView::Terminal.into()),
            Focus::Output | Focus::Field(FieldId::Output) => Some(PanelView::Output.into()),
            Focus::Field(FieldId::Problems) => Some(PanelView::Problems.into()),
            Focus::Field(FieldId::Message(_)) => Some(Viewlet::Scm.into()),
            Focus::Field(FieldId::Search | FieldId::SearchReplace | FieldId::SearchInclude | FieldId::SearchExclude) => Some(Viewlet::Search.into()),
            Focus::Field(FieldId::Tree(area)) => of_area(area),
            Focus::List(area) => of_area(area),
            _ => None,
        }
    }

    pub fn focused_part(&self) -> Option<Part> {
        self.focused_view().and_then(|view| self.parts.part_of(view))
    }

    /// Takes the icon of a view away, or puts it back.
    pub fn toggle_view_icon(&mut self, view: Container) {
        self.toggle_hidden(&view.title());
        // One that is gone cannot be the one that shows.
        if self.view_hidden(view)
            && self.shows(view)
            && let Some(part) = self.parts.part_of(view)
        {
            match self.views_in(part).first() {
                Some(other) => self.reveal_view(*other),
                None => self.hide_part(part),
            }
        }
    }

    /// Moves a view to another part, where it shows then.
    pub fn move_view(&mut self, view: Container, part: Part, at: Option<usize>) {
        let from = self.parts.part_of(view);
        self.parts.place(view, part, at);
        if from != Some(part) {
            if let Some(from) = from.filter(|from| self.views_in(*from).is_empty() && self.part_visible(*from)) {
                self.hide_part(from);
            }
            self.show_container(view, true);
        }
        self.note();
    }

    /// Puts all views where they were at first.
    fn reset_views(&mut self) {
        let width = self.parts.second.width;
        let shown = self.parts.second.visible;
        self.parts = Parts { alignment: self.parts.alignment, ..Parts::default() };
        self.parts.second.width = width;
        self.parts.second.visible = shown;
        self.note();
    }

    fn move_all(&mut self, from: Part, to: Part) {
        for view in self.views_in(from) {
            self.parts.place(view, to, None);
        }
        self.hide_part(from);
        self.show_part(to, true);
        self.note();
    }

    /// Asks where a view is to go.
    fn pick_destination(&mut self, view: Container) {
        let now = self.parts.part_of(view);
        let mut items = Vec::new();
        for (part, name) in [(Part::Panel, "New Panel Entry"), (Part::Side, "New Side Bar Entry"), (Part::Second, "New Secondary Side Bar Entry")] {
            if now != Some(part) {
                items.push(Item::new(name, move |app: &mut App| app.move_view(view, part, None)));
            }
        }
        if view.home().is_none() && now.is_some() {
            items.push(Item::new("Explorer", move |app: &mut App| app.reset_view(view)).heading("Side Bar"));
        }
        let mut quick = Quick::pick("Select a Destination for the View", items);
        quick.title = Some(format!("View: Move {}", view.title()));
        self.open_quick(quick);
    }

    fn reset_view(&mut self, view: Container) {
        let from = self.parts.part_of(view);
        self.parts.put_home(view);
        if let Some(from) = from.filter(|f| self.views_in(*f).is_empty() && self.part_visible(*f)) {
            self.hide_part(from);
        }
        self.show_container(view, true);
        self.note();
    }

    fn pick_view_to_move(&mut self) {
        let mut items = Vec::new();
        for part in Part::ALL {
            let mut first = Some(part.title());
            for view in self.views_in(part) {
                let mut views = vec![view];
                if view == Viewlet::Explorer.into() {
                    views.extend([Container::Outline, Container::Timeline].into_iter().filter(|v| self.parts.part_of(*v).is_none()));
                }
                for view in views {
                    let item = Item::new(view.title(), move |app: &mut App| app.pick_destination(view));
                    items.push(match first.take() {
                        Some(title) => item.heading(title),
                        None => item,
                    });
                }
            }
        }
        self.pick("Select a View to Move", items);
    }

    /// Runs a command about parts and where views are. False when `id` is not one.
    pub fn parts_command(&mut self, id: &str) -> bool {
        let second = Part::Second;
        match id {
            "workbench.action.toggleAuxiliaryBar" => if self.parts.second.visible { self.hide_part(second) } else { self.show_part(second, true) },
            "workbench.action.closeAuxiliaryBar" => self.hide_part(second),
            "workbench.action.focusAuxiliaryBar" => self.show_part(second, true),
            "workbench.action.maximizeAuxiliaryBar" => {
                self.show_part(second, true);
                self.parts.second.maximized = true;
            }
            "workbench.action.restoreAuxiliaryBar" => self.parts.second.maximized = false,
            "workbench.action.toggleMaximizedAuxiliaryBar" => {
                let on = !self.parts.second.maximized;
                self.show_part(second, true);
                self.parts.second.maximized = on;
            }
            "workbench.action.nextAuxiliaryBarView" => self.next_view(second, 1),
            "workbench.action.previousAuxiliaryBarView" => self.next_view(second, -1),
            "workbench.action.nextPanelView" => self.next_view(Part::Panel, 1),
            "workbench.action.previousPanelView" => self.next_view(Part::Panel, -1),
            "workbench.action.nextSideBarView" => self.next_view(Part::Side, 1),
            "workbench.action.previousSideBarView" => self.next_view(Part::Side, -1),
            "workbench.action.movePanelToSecondarySideBar" => self.move_all(Part::Panel, second),
            "workbench.action.moveSecondarySideBarToPanel" => self.move_all(second, Part::Panel),
            "workbench.action.moveView" => self.pick_view_to_move(),
            "workbench.action.moveFocusedView" => match self.focused_view() {
                Some(view) => self.pick_destination(view),
                None => self.error("There is no view currently focused."),
            },
            "workbench.action.resetFocusedViewLocation" => match self.focused_view() {
                Some(view) => self.reset_view(view),
                None => self.error("There is no view currently focused."),
            },
            "workbench.action.resetViewLocations" => self.reset_views(),
            "views.moveViewLeft" | "views.moveViewUp" | "views.moveViewRight" | "views.moveViewDown" => {
                // In a part the views stand in a row; a step goes to the next place in it.
                let Some((view, part)) = self.focused_view().and_then(|v| Some((v, self.parts.part_of(v)?))) else { return true };
                let views = &mut self.parts.order[part as usize];
                let Some(at) = views.iter().position(|v| *v == view) else { return true };
                let to = if id.ends_with("Left") || id.ends_with("Up") { at.checked_sub(1) } else { Some(at + 1).filter(|to| *to < views.len()) };
                if let Some(to) = to {
                    views.swap(at, to);
                }
            }
            "workbench.action.alignPanelLeft" | "workbench.action.alignPanelRight" | "workbench.action.alignPanelCenter" | "workbench.action.alignPanelJustify" => {
                let name = id.trim_start_matches("workbench.action.alignPanel").to_lowercase();
                self.parts.alignment = ALIGNMENTS.into_iter().find(|a| *a == name).unwrap_or("center");
                self.panel.maximized &= self.panel_maximizes();
                self.open_panel();
                self.note();
            }
            _ => return false,
        }
        true
    }

    fn next_view(&mut self, part: Part, step: isize) {
        let views = self.views_in(part);
        let at = self.view_now(part).and_then(|now| views.iter().position(|v| *v == now)).unwrap_or(0) as isize;
        if !views.is_empty() {
            self.show_container(views[(at + step).rem_euclid(views.len() as isize) as usize], true);
        }
    }

    /// Where a view can be moved to by menu.
    pub fn move_to_entries(&self, view: Container) -> Vec<Entry> {
        let now = self.parts.part_of(view);
        [(Part::Side, "Primary Side Bar"), (Part::Second, "Secondary Side Bar"), (Part::Panel, "Panel")]
            .into_iter()
            .filter(|(part, _)| now != Some(*part))
            .map(|(part, name)| Entry::action(name, move |app: &mut App| app.move_view(view, part, None)))
            .collect()
    }

    // Dragging.

    /// The view whose icon or heading a press was on.
    pub fn view_of_hit(&self, hit: &Hit) -> Option<Container> {
        match hit {
            Hit::View(view) => Some(*view),
            Hit::Pane("outline") => Some(Container::Outline),
            Hit::Pane("timeline") => Some(Container::Timeline),
            _ => None,
        }
    }

    /// The part a view in hand would go to, before which of the views there, and the mark for that.
    pub fn view_landing(&self, view: Container) -> Option<(Part, Option<usize>, Rect, bool)> {
        let (x, y) = self.mouse;
        let layout = &self.layout;
        let part = if layout.sidebar.contains(x, y) || layout.activity.contains(x, y) {
            Part::Side
        } else if layout.panel.contains(x, y) {
            Part::Panel
        } else if layout.second.contains(x, y) {
            Part::Second
        } else {
            return None;
        };
        let order = &self.parts.order[part as usize];
        for region in &self.regions {
            let Hit::View(other) = region.hit else { continue };
            let Some(at) = order.iter().position(|v| *v == other).filter(|_| region.rect.contains(x, y)) else { continue };
            let r = region.rect;
            let tall = part == Part::Side && layout.activity.w > 0.0;
            let after = if tall { y > r.y + r.h / 2.0 } else { x > r.x + r.w / 2.0 };
            let mark = if tall { Rect::new(r.x, if after { r.bottom() - 1.0 } else { r.y - 1.0 }, r.w, 2.0) } else { Rect::new(if after { r.right() - 1.0 } else { r.x - 1.0 }, r.y, 2.0, r.h) };
            return Some((part, Some(at + usize::from(after)), mark, true));
        }
        if self.parts.part_of(view) == Some(part) {
            return None;
        }
        let place = match part {
            Part::Side => layout.sidebar,
            Part::Panel => layout.panel,
            Part::Second => layout.second,
        };
        Some((part, None, place, false))
    }

    // Painting.

    /// The number on the icon of a view.
    pub fn view_badge(&self, view: Container) -> Option<String> {
        use crate::editor::document::Severity;
        let count = match view {
            Container::View(Viewlet::Scm) => self.scm_count(),
            Container::View(Viewlet::Extensions) => self.extensions.outdated(),
            Container::View(Viewlet::Explorer) => self.unsaved_badge(),
            Container::Panel(PanelView::Problems) => self.problems.count(Severity::Error) + self.problems.count(Severity::Warning),
            _ => 0,
        };
        (count > 0).then(|| if count > 99 && matches!(view, Container::View(_)) { "99+".into() } else { count.to_string() })
    }

    /// How many are not saved, once one of them is not about to be saved by itself.
    fn unsaved_badge(&self) -> usize {
        let soon = self.config.str("files.autoSave") == "afterDelay" && self.config.number("files.autoSaveDelay") <= 1000.0;
        let dirty = || self.documents.values().filter(|d| d.is_dirty());
        if dirty().any(|d| !soon || d.path().is_none()) { dirty().count() } else { 0 }
    }

    /// What a view shows below its heading.
    pub fn paint_view(&mut self, p: &mut Painter<Hit>, view: Option<Container>, body: Rect) {
        match view {
            Some(Container::View(Viewlet::Explorer)) => self.paint_explorer(p, body),
            Some(Container::View(Viewlet::Search)) => self.paint_search(p, body),
            Some(Container::View(Viewlet::Scm)) => self.paint_scm(p, body),
            Some(Container::View(Viewlet::Extensions)) => self.paint_extensions(p, body),
            Some(Container::Panel(view)) => self.paint_panel_view(p, view, body),
            Some(Container::Outline) => self.paint_outline(p, body),
            Some(Container::Timeline) => self.paint_timeline(p, body),
            None => p.text_center(Rect { h: body.h.min(60.0), ..body }, "Drag a view here to display.", Ink::new(13.0, self.color("foreground"))),
        }
    }

    /// The names of the views of a part side by side, as the panel has them. Returns where they stop.
    pub fn paint_view_names(&mut self, p: &mut Painter<Hit>, head: Rect, part: Part) -> f32 {
        let theme = self.theme.clone();
        let mut x = head.x + 8.0;
        let now = self.view_now(part);
        // The panel has its own buttons to leave room for, and may show icons instead of names.
        let panel = part == Part::Panel;
        let labels = !panel || self.config.bool("workbench.panel.showLabels");
        let room = match part {
            Part::Panel => head.right() - match now {
                Some(Container::Panel(PanelView::Terminal)) => 210.0,
                Some(Container::Panel(PanelView::Problems)) if self.filter_in_body() => 130.0,
                // The channel and the buttons keep their size.
                Some(Container::Panel(PanelView::Output)) if self.filter_in_body() => 366.0,
                _ => 250.0,
            },
            _ => f32::MAX,
        };
        let views = self.views_in(part);
        // Names that do not fit are behind a button, that of the view in sight last of all. The
        // button needs room as well.
        let all: f32 = views.iter().map(|v| self.view_tab_width(p, *v, labels)).sum();
        let room = if x + all > room { room - 26.0 } else { room };
        let own = now.map_or(0.0, |v| self.view_tab_width(p, v, labels));
        let none = x + own > room;
        let (mut passed, mut left_out) = (false, Vec::new());
        for view in views {
            passed |= now == Some(view);
            if (none || now != Some(view)) && x + self.view_tab_width(p, view, labels) + if passed || none { 0.0 } else { own } > room {
                left_out.push(view);
                continue;
            }
            if !labels {
                self.paint_view_tab(p, Rect::new(x, head.y, ICON_TAB, head.h), view, now == Some(view), ["panelTitle.activeForeground", "panelTitle.inactiveForeground", "panelTitle.activeBorder"], head.y + 33.0);
                x += ICON_TAB;
                continue;
            }
            let title = view.title().to_uppercase();
            let font = Ink::new(11.0, theme.color("panelTitle.activeForeground"));
            let text = p.measure(&title, font.font);
            let small = Ink::new(10.0, theme.color("activityBarBadge.foreground"));
            let count = self.view_badge(view);
            let badge = count.as_ref().map_or(0.0, |c| (p.measure(c, small.font) + 10.0).max(16.0));
            let width = if count.is_some() { text + badge + 2.0 } else { text };
            let place = Rect::new(x, head.y, width + 24.0, head.h);
            let active = now == Some(view);
            let ink = if active || self.hovered(place) { font } else { font.color(theme.color("panelTitle.inactiveForeground")) };
            p.text(Rect::new(x + 12.0, head.y, width, head.h), &title, ink);
            if let Some(count) = count {
                let spot = Rect::new(x + 16.0 + text, head.y + 9.0, badge, 16.0);
                p.rounded(spot, 8.0, theme.color("activityBarBadge.background"));
                p.text_center(spot, &count, small);
            }
            if active {
                p.fill(Rect::new(x + 10.0, head.y + 28.0, width + 4.0, 1.0), theme.color("panelTitle.activeBorder"));
            }
            p.region_with(place, Hit::View(view), Pointer::Hand, Some(self.hint(&view.title(), view.command())));
            x += width + 24.0;
        }
        if panel {
            if !left_out.is_empty() {
                // Alone it stands where the first name would.
                let place = Rect::new(x + if x > head.x + 8.0 { 2.0 } else { 0.0 } + 2.0, head.y + 6.0, 22.0, 22.0);
                self.paint_action(p, place, "ellipsis", theme.color("panelTitle.activeForeground"), "Additional Views", Hit::command("ttycode.panel.more"));
                x += 26.0;
            }
            self.panel.left_out = left_out;
        }
        x
    }

    /// A view among others that are told apart by their icons.
    pub fn paint_view_tab(&mut self, p: &mut Painter<Hit>, place: Rect, view: Container, active: bool, [on, off, line]: [&str; 3], underline: f32) {
        let color = self.color(if active || self.hovered(place) { on } else { off });
        p.icon(Rect::new(place.x + 5.0, place.y + 9.0, 16.0, 16.0), codicon(view.icon()), 16.0, color);
        if active {
            p.fill(Rect::new(place.x + 2.0, underline, 22.0, 1.0), self.color(line));
        }
        if let Some(count) = self.view_badge(view) {
            self.paint_badge(p, (place.x + 19.0, place.y + 23.0), &count);
        }
        p.region_with(place, Hit::View(view), Pointer::Hand, Some(self.hint(&view.title(), view.command())));
    }

    /// The room the name of a view takes in the title of a part.
    fn view_tab_width(&self, p: &Painter<Hit>, view: Container, labels: bool) -> f32 {
        if !labels {
            return ICON_TAB;
        }
        let name = p.measure(&view.title().to_uppercase(), crate::gfx::ui(11.0));
        24.0 + name + if self.view_badge(view).is_some() { 24.0 } else { 0.0 }
    }

    pub fn paint_second(&mut self, p: &mut Painter<Hit>) {
        let rect = self.layout.second;
        p.fill(rect, self.color("sideBar.background"));
        p.region(rect, Hit::Nothing, Pointer::Default);
        let at_left = self.config.str("workbench.sideBar.location") == "right";
        if let Some(border) = self.theme.get("sideBar.border") {
            p.vline(if at_left { rect.right() - p.hairline() } else { rect.x }, rect.y, rect.h, border);
        }
        let inner = Rect::new(rect.x + if at_left { 0.0 } else { 1.0 }, rect.y, rect.w - 1.0, rect.h);
        let now = self.view_now(Part::Second);
        p.clipped(inner, |p| {
            let head = Rect { h: super::frame::HEADER, ..inner };
            let icons = matches!(self.config.str("workbench.activityBar.location"), "top" | "bottom");
            let top = if icons {
                self.paint_switcher(p, head, false, Part::Second);
                Rect { y: head.bottom(), ..head }
            } else {
                head
            };
            let from = if icons {
                let title = now.map(|v| self.view_title(v).to_uppercase()).unwrap_or_default();
                let ink = Ink::new(11.0, self.color("sideBarTitle.foreground"));
                let buttons = now.map_or(0.0, |v| self.view_actions_width(v) + 9.0) + 34.0;
                top.x + 20.0 + p.text_more(Rect::new(top.x + 20.0, top.y, (top.w - 24.0 - buttons).max(0.0), top.h), &title, ink)
            } else {
                self.paint_view_names(p, top, Part::Second)
            };
            let ink = self.color("icon.foreground");
            let big = self.parts.second.maximized;
            let spot = Rect::new(top.right() - 30.0, top.y + 6.5, 22.0, 22.0);
            let (icon, text) = if big { ("screen-normal", "Restore Secondary Side Bar Size") } else { ("screen-full", "Maximize Secondary Side Bar Size") };
            self.paint_action(p, spot, icon, ink, text, Hit::command("workbench.action.toggleMaximizedAuxiliaryBar"));
            if let Some(view) = now {
                self.paint_line_before(p, spot.x - 9.0, top.y + 6.5);
                self.paint_view_actions(p, view, (top.right() - 69.0, top.y + 6.5), from);
            }
            let body = Rect::new(inner.x, top.bottom(), inner.w, (inner.bottom() - top.bottom()).max(0.0));
            p.clipped(body, |p| self.paint_view(p, now, body));
        });
    }

    fn paint_line_before(&self, p: &mut Painter<Hit>, x: f32, y: f32) {
        let color: Color = self.color("disabledForeground");
        p.vline(x, y + 3.0, 16.0, color);
    }

    /// The picture of a view while it is dragged.
    pub fn paint_view_icon(&self, p: &mut Painter<Hit>, view: Container, place: Rect, size: f32, color: Color) {
        p.icon(place, codicon(view.icon()), size, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::input::Mods;
    use crate::workbench::tests::{Stage, app};

    #[test]
    fn views_are_moved_and_put_back() {
        let mut parts = Parts::default();
        let search = Container::View(Viewlet::Search);
        parts.place(search, Part::Second, None);
        assert_eq!(parts.part_of(search), Some(Part::Second));
        parts.place(Container::Outline, Part::Panel, Some(1));
        assert_eq!(parts.order[Part::Panel as usize][1], Container::Outline);
        let again = Parts::from_json(&parts.to_json());
        assert_eq!(again.order, parts.order);
        parts.put_home(search);
        parts.put_home(Container::Outline);
        assert_eq!(parts.order, Parts::default().order);
    }

    #[test]
    fn a_view_shows_in_the_part_it_was_moved_to() {
        let mut stage = Stage::new(app());
        assert!(!stage.app.part_visible(Part::Second));
        stage.app.move_view(Viewlet::Search.into(), Part::Second, None);
        stage.draw();
        assert!(stage.app.shows(Viewlet::Search) && stage.app.layout.second.w > 0.0);
        assert_eq!(stage.app.focused_part(), Some(Part::Second));
        // The last one that leaves takes the part with it.
        stage.app.move_view(Viewlet::Search.into(), Part::Side, None);
        assert!(!stage.app.part_visible(Part::Second));
    }

    #[test]
    fn an_icon_is_dragged_to_the_other_side_bar_and_back_into_its_row() {
        let mut stage = Stage::new(app());
        stage.app.run("workbench.action.toggleAuxiliaryBar");
        stage.draw();
        let place = stage.app.layout.second;
        stage.drag(&Hit::View(Viewlet::Extensions.into()), (place.x + 50.0, place.y + 300.0), Mods::NONE);
        assert!(stage.app.shows(Viewlet::Extensions));
        assert_eq!(stage.app.views_in(Part::Second), vec![Viewlet::Extensions.into()]);
        let first = stage.place(&Hit::View(Viewlet::Explorer.into()));
        stage.drag(&Hit::View(Viewlet::Extensions.into()), (first.x + 3.0, first.y + 10.0), Mods::NONE);
        assert_eq!(stage.app.views_in(Part::Side)[0], Viewlet::Extensions.into());
    }

    #[test]
    fn the_outline_leaves_the_explorer() {
        let mut stage = Stage::new(app());
        stage.app.move_view(Container::Outline, Part::Panel, None);
        stage.draw();
        assert!(stage.app.shows(Container::Outline));
        assert!(!stage.app.regions.iter().any(|r| r.hit == Hit::Pane("outline")));
    }

    #[test]
    fn the_panel_goes_below_the_side_bars_it_is_aligned_to() {
        let mut stage = Stage::new(app());
        stage.app.show_panel(PanelView::Problems, true);
        stage.app.run("workbench.action.toggleAuxiliaryBar");
        for (name, x, right) in [("Center", 300.0, 1140.0), ("Left", 0.0, 1140.0), ("Right", 300.0, 1440.0), ("Justify", 0.0, 1440.0)] {
            stage.app.run(&format!("workbench.action.alignPanel{name}"));
            stage.draw();
            let panel = stage.app.layout.panel;
            assert_eq!((panel.x, panel.right()), (x, right), "{name}");
            assert_eq!(stage.app.layout.sidebar.bottom() < 800.0, x == 0.0);
        }
    }
}
