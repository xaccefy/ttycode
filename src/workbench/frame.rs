//! Lays out the window and paints what surrounds the editors: the title, the side bar and the
//! status bar.

use std::time::{Duration, Instant};

use super::groups::Side;
use super::parts::{Container, ICON_TAB, Part};
use super::{App, Focus, Hit, Viewlet, text_marked};
use crate::gfx::{Color, Ink, Painter, Pointer, Rect, icons::codicon};

pub const TITLE: f32 = 30.0;
pub const STATUS: f32 = 22.0;
/// The height of tabs, and of the heading of the side bar.
pub const HEADER: f32 = 35.0;
/// The width of the bar at the side, and the height of an icon in it.
const ACTIVITY: f32 = 48.0;

/// How dark the editors are along their edges in light themes, as if the parts around them stood
/// above them: 255ths of black, from the edge in.
const DEEP: [u8; 8] = [8, 5, 4, 3, 2, 2, 1, 1];
const SOFT: [u8; 7] = [6, 4, 3, 3, 2, 1, 1];
const FAINT: [u8; 3] = [2, 1, 1];

impl App {
    pub fn paint(&mut self, p: &mut Painter<Hit>) {
        self.size = p.size;
        self.wake = None;
        self.glide_on(Instant::now(), p.scale);
        if self.onboard.is_some() {
            return self.paint_onboard(p);
        }
        self.arrange(p.size);
        let whole = p.bounds();
        if !self.transparent() {
            p.fill(whole, self.color("editor.background").alpha(1.0));
        }
        if self.layout.editors.h > 0.0 && self.layout.editors.w > 0.0 {
            self.paint_editors(p);
            self.paint_depth(p);
            self.paint_margins(p);
        }
        if self.layout.panel.h > 0.0 {
            self.paint_panel(p);
        }
        if self.layout.sidebar.w > 0.0 {
            self.paint_sidebar(p);
        }
        if self.layout.second.w > 0.0 {
            self.paint_second(p);
        }
        if self.layout.activity.w > 0.0 {
            self.paint_activity(p);
        }
        if self.layout.title.h > 0.0 {
            self.paint_title(p);
        }
        if self.layout.status.h > 0.0 {
            self.paint_status(p);
        }
        self.paint_sashes(p);
        self.paint_extension_offers(p);
        self.paint_modal(p);
        self.follow_language();
        self.paint_rename(p);
        self.paint_said(p);
        self.paint_signature(p);
        self.paint_suggest(p);
        self.paint_hover(p);
        self.paint_notifications(p);
        self.fetch_tick();
        self.paint_quick(p);
        self.paint_menu(p);
        self.paint_landing(p);
        self.paint_dialog(p);
        self.paint_recording(p);
        self.paint_drag(p);
        self.paint_tooltip(p);
        let saving = self.saving.first().map(|(_, until)| *until);
        self.pulls.take_if(|_| self.pressed.is_none());
        for at in [self.auto_save, self.pulls, self.search_wake(), saving, self.disk_wake(), self.terminals_due()].into_iter().flatten() {
            self.wake_in(at.saturating_duration_since(Instant::now()));
        }
    }

    /// Divides the window among its parts.
    fn arrange(&mut self, (w, h): (f32, f32)) {
        let title = if self.full || self.config.str("window.menuBarVisibility") == "hidden" { 0.0 } else { TITLE };
        let status = if self.in_zen() && self.config.bool("zenMode.hideStatusBar") || !self.config.bool("workbench.statusBar.visible") { 0.0 } else { STATUS };
        let middle = Rect::new(0.0, title, w, (h - title - status).max(0.0));
        let width = if self.sidebar.visible { self.sidebar.width.clamp(170.0, (w - 200.0).max(170.0)).round() } else { 0.0 };
        let right = self.config.str("workbench.sideBar.location") == "right";
        let bar = if self.config.str("workbench.activityBar.location") == "default" && !(self.in_zen() && self.config.bool("zenMode.hideActivityBar")) { ACTIVITY } else { 0.0 };
        let second = &self.parts.second;
        let huge = second.visible && second.maximized;
        let width = if huge { 0.0 } else { width };
        let other = match second.visible {
            true if huge => w - bar,
            true => second.width.clamp(170.0, (w - bar - width - 200.0).max(170.0)).round(),
            false => 0.0,
        };
        let activity = Rect::new(if right { w - bar } else { 0.0 }, middle.y, bar, middle.h);
        let inner = Rect::new(if right { 0.0 } else { bar }, middle.y, w - bar, middle.h);
        // What stands at the left and at the right.
        let (at_left, at_right) = if right { (other, width) } else { (width, other) };
        let editors = Rect::new(inner.x + at_left, inner.y, (inner.w - at_left - at_right).max(0.0), inner.h);
        // The panel takes the lower part of the editors, or all of it.
        let place = self.panel_side();
        let shows = self.panel.visible && !huge;
        let beside = matches!(place, Side::Left | Side::Right);
        let size = match shows {
            false => 0.0,
            true if self.panel.maximized => if beside { editors.w } else { editors.h },
            true if beside => self.panel.width.clamp(170.0, (editors.w - 220.0).max(170.0)).min(editors.w).round(),
            true => self.panel.height.clamp(77.0, (editors.h - 70.0).max(77.0)).min(editors.h).round(),
        };
        let mut left = Rect { w: at_left, ..inner };
        let mut far = Rect::new(inner.right() - at_right, inner.y, at_right, inner.h);
        let (editors, panel) = if beside {
            let height = if size > 0.0 { editors.h } else { 0.0 };
            if place == Side::Right {
                (Rect { w: editors.w - size, ..editors }, Rect::new(editors.right() - size, editors.y, size, height))
            } else {
                (Rect::new(editors.x + size, editors.y, editors.w - size, editors.h), Rect::new(editors.x, editors.y, size, height))
            }
        } else {
            // It can go on below the side bars, which end above it then.
            let up = place == Side::Up;
            let (under_left, under_right) = (matches!(self.parts.alignment, "left" | "justify"), matches!(self.parts.alignment, "right" | "justify"));
            let shorter = |r: Rect| Rect { y: if up { r.y + size } else { r.y }, h: r.h - size, ..r };
            let from = if under_left { inner.x } else { editors.x };
            let to = if under_right { inner.right() } else { editors.right() };
            if under_left {
                left = shorter(left);
            }
            if under_right {
                far = shorter(far);
            }
            (shorter(editors), Rect::new(from, if up { inner.y } else { inner.bottom() - size }, to - from, size))
        };
        let (side, second) = if right { (far, left) } else { (left, far) };
        // One group alone can stand in the middle, as wide as the golden ratio has it.
        let margin = if self.centered && self.groups.len() == 1 && editors.w > 600.0 { (editors.w * 0.1909).round() } else { 0.0 };
        let editors = Rect::new(editors.x + margin, editors.y, editors.w - 2.0 * margin, editors.h);
        let layout = &mut self.layout;
        layout.activity = activity;
        layout.panel = panel;
        layout.title = Rect::new(0.0, 0.0, w, title);
        layout.status = Rect::new(0.0, h - status, w, status);
        layout.sidebar = side;
        layout.second = second;
        layout.editors = editors;
        layout.margin = margin;
    }

    /// The lines between centered editors and the room beside them.
    fn paint_margins(&self, p: &mut Painter<Hit>) {
        let place = self.layout.editors;
        if self.layout.margin > 0.0 {
            for x in [place.x - 1.0, place.right()] {
                p.fill(Rect::new(x, place.y, 1.0, place.h), self.color("editorGroup.border"));
            }
        }
    }

    /// Whether parts cast shadows on each other, which shows in light themes only.
    pub fn casts_shadows(&self) -> bool {
        self.theme.kind == crate::theme::Kind::Light && self.config.bool("workbench.shadows")
    }

    /// The shadows of the parts around the editors.
    fn paint_depth(&self, p: &mut Painter<Hit>) {
        if !self.casts_shadows() {
            return;
        }
        let place = self.layout.editors;
        // The panel casts the strongest shadow; above the editors the original has none at all.
        let (left, right, bottom): (&[u8], &[u8], &[u8]) = match self.panel_side() {
            Side::Down => (&DEEP, &SOFT, &DEEP),
            Side::Left => (&DEEP, &SOFT, &[]),
            Side::Right => (&SOFT, &DEEP, &[]),
            Side::Up => return,
        };
        for (edge, levels) in [(Side::Left, left), (Side::Right, right), (Side::Down, bottom), (Side::Up, &FAINT)] {
            shade(p, place, edge, levels);
        }
    }

    /// A button with an icon, 22 pixels square, that runs a command.
    pub fn paint_action(&self, p: &mut Painter<Hit>, place: Rect, icon: &str, color: Color, tooltip: &str, hit: Hit) {
        if self.hovered(place) {
            p.rounded(place, 6.0, self.color("toolbar.hoverBackground"));
        }
        p.icon(place, codicon(icon), 16.0, color);
        p.region_with(place, hit, Pointer::Hand, (!tooltip.is_empty()).then(|| tooltip.to_string()));
    }

    /// A button that is faint and does nothing while there is nothing for it to do.
    pub fn paint_action_if(&self, p: &mut Painter<Hit>, place: Rect, (icon, color, off): (&str, Color, Color), tooltip: &str, hit: Hit, can: bool) {
        if can {
            self.paint_action(p, place, icon, color, tooltip, hit);
        } else {
            p.icon(place, codicon(icon), 16.0, off);
            p.region_with(place, Hit::Nothing, Pointer::Default, Some(tooltip.to_string()));
        }
    }

    /// The name of a command with its shortcut, for tooltips.
    pub fn hint(&self, text: &str, command: &str) -> String {
        match self.keymap.label(command) {
            Some(keys) => format!("{text} ({keys})"),
            None => text.to_string(),
        }
    }

    fn paint_title(&mut self, p: &mut Painter<Hit>) {
        let rect = self.layout.title;
        let active = self.window_focused;
        let back = self.color(if active { "titleBar.activeBackground" } else { "titleBar.inactiveBackground" });
        let ink = self.color(if active { "titleBar.activeForeground" } else { "titleBar.inactiveForeground" });
        p.fill(rect, back);
        p.region(rect, Hit::Nothing, Pointer::Default);
        if let Some(border) = self.theme.get("titleBar.border") {
            p.hline(rect.x, rect.bottom() - p.hairline(), rect.w, border);
        }
        let title = self.window_title();
        p.text_center(Rect::new(140.0, 3.5, (rect.w - 280.0).max(0.0), 22.0), &title, Ink::new(13.0, ink));
        let swapped = self.config.str("workbench.sideBar.location") == "right";
        let bar = |right: bool, on: bool| match (right, on) {
            (true, true) => "layout-sidebar-right",
            (true, false) => "layout-sidebar-right-off",
            (false, true) => "layout-sidebar-left",
            (false, false) => "layout-sidebar-left-off",
        };
        let primary = (bar(swapped, self.sidebar.visible), "Toggle Primary Side Bar", Hit::command("workbench.action.toggleSidebarVisibility"));
        let secondary = (bar(!swapped, self.parts.second.visible), "Toggle Secondary Side Bar", Hit::command("workbench.action.toggleAuxiliaryBar"));
        let (at_right, at_left) = if swapped { (primary, secondary) } else { (secondary, primary) };
        let mut buttons = vec![
            ("gear", "Manage", Hit::command("workbench.action.manage")),
            at_right,
            (if self.panel.visible { "layout-panel" } else { "layout-panel-off" }, "Toggle Panel", Hit::command("workbench.action.togglePanel")),
            at_left,
            ("layout", "Customize Layout...", Hit::command("workbench.action.customizeLayout")),
        ];
        if self.config.str("workbench.notifications.position") == "top-right" && self.config.bool("workbench.notifications.showInTitleBar") {
            buttons.insert(1, (self.notifications.bell().0, "Toggle Notifications", Hit::command("notifications.toggleList")));
        }
        let mut x = rect.right() - 26.0;
        // The first is in the bar at the side where there is one.
        let from = usize::from(self.layout.activity.w > 0.0);
        for (icon, text, hit) in buttons.into_iter().skip(from) {
            let tooltip = match &hit {
                Hit::Command(id, _) => self.hint(text, id),
                _ => text.to_string(),
            };
            self.paint_action(p, Rect::new(x, 3.5, 22.0, 22.0), icon, ink, &tooltip, hit);
            x -= 26.0;
        }
    }

    /// `window.title`, with its variables filled in.
    fn window_title(&self) -> String {
        let template = self.config.str("window.title").to_string();
        let tab = self.group().tab();
        let document = self.active().map(|(_, d)| d);
        let path = self.active_path();
        let mut name = tab.map(|t| self.tab_name(t)).unwrap_or_default();
        if let (Some(super::groups::Content::Diff(_)), Some(path)) = (tab.map(|t| &t.content), &path) {
            name = format!("{name} ({})", super::editors::file_name(path));
        }
        if let Some(own) = tab.and_then(|t| self.untitled_number(t)) {
            name = format!("{name} • {own}");
        }
        let root = self.folders.first().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let folder = path.as_deref().and_then(|p| p.parent());
        let value = |variable: &str| -> String {
            match variable {
                "dirty" => if document.is_some_and(|d| d.is_dirty()) { "● ".into() } else { String::new() },
                "activeEditorShort" => name.clone(),
                "activeEditorMedium" => path.as_deref().map(|p| self.relative(p)).unwrap_or_else(|| name.clone()),
                "activeEditorLong" => path.as_deref().map(|p| p.display().to_string()).unwrap_or_else(|| name.clone()),
                "activeFolderShort" => folder.and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                "activeFolderMedium" => folder.map(|f| self.relative(f)).unwrap_or_default(),
                "activeFolderLong" => folder.map(|f| f.display().to_string()).unwrap_or_default(),
                "rootName" | "folderName" => root.clone(),
                "rootPath" | "folderPath" => self.folders.first().map(|f| f.display().to_string()).unwrap_or_default(),
                "appName" => "ttycode".into(),
                "separator" => "\u{0}".into(),
                _ => String::new(),
            }
        };
        let mut out = String::new();
        let mut rest = template.as_str();
        while let Some(at) = rest.find("${") {
            out.push_str(&rest[..at]);
            let Some(end) = rest[at..].find('}') else { break };
            out.push_str(&value(&rest[at + 2..at + end]));
            rest = &rest[at + end + 1..];
        }
        out.push_str(rest);
        // Separators only stand between things that are there.
        let title = out.split('\u{0}').map(str::trim_end).filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join(" - ");
        if title.trim().is_empty() { "ttycode".into() } else { title }
    }

    // The side bar.

    fn paint_sidebar(&mut self, p: &mut Painter<Hit>) {
        let rect = self.layout.sidebar;
        let back = self.color("sideBar.background");
        p.fill(rect, back);
        p.region(rect, Hit::Sidebar, Pointer::Default);
        let right = self.config.str("workbench.sideBar.location") == "right";
        if let Some(border) = self.theme.get("sideBar.border") {
            let x = if right { rect.x } else { rect.right() - p.hairline() };
            p.vline(x, rect.y, rect.h, border);
        }
        let inner = Rect::new(rect.x + if right { 1.0 } else { 0.0 }, rect.y, rect.w - 1.0, rect.h);
        let place = self.config.str("workbench.activityBar.location").to_string();
        p.clipped(inner, |p| {
            let (above, below) = match place.as_str() {
                "default" | "hidden" => (0.0, 0.0),
                "bottom" => (0.0, HEADER),
                _ => (HEADER, 0.0),
            };
            if above + below > 0.0 {
                let y = if below > 0.0 { inner.bottom() - HEADER } else { inner.y };
                self.paint_switcher(p, Rect::new(inner.x, y, inner.w, HEADER), below > 0.0, Part::Side);
            }
            let heading = Rect::new(inner.x, inner.y + above, inner.w, HEADER);
            let body = Rect::new(inner.x, heading.bottom(), inner.w, inner.h - above - below - HEADER);
            self.paint_heading(p, heading);
            let now = self.view_now(Part::Side);
            self.paint_view(p, now, body);
        });
    }

    /// The bar of icons at the side of the window.
    fn paint_activity(&mut self, p: &mut Painter<Hit>) {
        let rect = self.layout.activity;
        p.fill(rect, self.color("activityBar.background"));
        p.region(rect, Hit::Activity(Part::Side), Pointer::Default);
        let right = self.config.str("workbench.sideBar.location") == "right";
        if let Some(border) = self.theme.get("activityBar.border") {
            p.vline(if right { rect.x } else { rect.right() - p.hairline() }, rect.y, rect.h, border);
        }
        self.paint_action(p, Rect::new(rect.x + 13.0, rect.y + 6.5, 22.0, 22.0), "menu", self.color("activityBar.inactiveForeground"), "Application Menu", Hit::command("workbench.action.focusMenubar"));
        let mut y = rect.y + HEADER;
        for viewlet in self.views_in(Part::Side) {
            let place = Rect::new(rect.x, y, rect.w, ACTIVITY);
            let active = self.shows(viewlet);
            let color = self.color(if active || self.hovered(place) { "activityBar.foreground" } else { "activityBar.inactiveForeground" });
            p.icon(place, codicon(viewlet.icon()), 24.0, color);
            if active {
                p.fill(Rect::new(if right { rect.right() - 2.0 } else { rect.x }, y, 2.0, ACTIVITY), self.color("activityBar.activeBorder"));
            }
            if let Some(count) = self.view_badge(viewlet) {
                self.paint_badge(p, (rect.x + 32.0, y + 32.0), &count);
            }
            p.region_with(place, Hit::View(viewlet), Pointer::Hand, Some(self.hint(&viewlet.title(), viewlet.command())));
            y += ACTIVITY;
        }
        let place = Rect::new(rect.x, rect.bottom() - ACTIVITY, rect.w, ACTIVITY);
        if place.y > y {
            let color = self.color(if self.hovered(place) { "activityBar.foreground" } else { "activityBar.inactiveForeground" });
            p.icon(place, codicon("gear"), 24.0, color);
            p.region_with(place, Hit::command("workbench.action.manage"), Pointer::Hand, Some("Manage".into()));
        }
    }

    /// The row of icons that switches between views, which the original has at the top.
    pub fn paint_switcher(&mut self, p: &mut Painter<Hit>, rect: Rect, below: bool, part: Part) {
        p.region(rect, Hit::Activity(part), Pointer::Default);
        let menu = Rect::new(rect.x + 12.0, rect.y + 6.0, 22.0, 22.0);
        if part == Part::Side {
            self.paint_action(p, menu, "menu", self.color("activityBarTop.inactiveForeground"), "Application Menu", Hit::command("workbench.action.focusMenubar"));
        }
        if let Some(border) = self.theme.get("sideBar.border") {
            p.hline(rect.x, if below { rect.y } else { rect.bottom() - p.hairline() }, rect.w, border);
        }
        let mut x = rect.x + if part == Part::Side { 42.0 } else { 4.0 };
        let now = self.view_now(part);
        for viewlet in self.views_in(part) {
            let line = if below { rect.y + 3.0 } else { rect.bottom() - 2.0 };
            let colors = ["activityBarTop.foreground", "activityBarTop.inactiveForeground", "activityBarTop.activeBorder"];
            self.paint_view_tab(p, Rect::new(x, rect.y, ICON_TAB, rect.h), viewlet, now == Some(viewlet), colors, line);
            x += ICON_TAB;
        }
    }

    pub fn paint_badge(&self, p: &mut Painter<Hit>, center: (f32, f32), text: &str) {
        let ink = Ink::new(9.0, self.color("activityBarBadge.foreground"));
        let width = (p.measure(text, ink.font) + 7.0).max(13.0);
        let place = Rect::new((center.0 - width / 2.0).round(), (center.1 - 6.5).round(), width, 13.0);
        p.rounded(place, 6.5, self.color("activityBarBadge.background"));
        p.text_center(place, text, ink);
    }

    fn paint_heading(&mut self, p: &mut Painter<Hit>, rect: Rect) {
        let now = self.view_now(Part::Side);
        let title = now.map(|v| self.view_title(v).to_uppercase()).unwrap_or_default();
        let ink = Ink::new(11.0, self.color("sideBarTitle.foreground"));
        let buttons = now.map_or(0.0, |v| self.view_actions_width(v) + 8.0);
        let from = rect.x + 20.0 + p.text_more(Rect::new(rect.x + 20.0, rect.y, (rect.w - 24.0 - buttons).max(0.0), rect.h), &title, ink);
        if let Some(view) = now {
            self.paint_view_actions(p, view, (rect.right() - 34.0, rect.y + 6.5), from);
        }
    }

    /// The room the buttons of a view take beside its name.
    pub fn view_actions_width(&self, view: Container) -> f32 {
        26.0 * match view {
            Container::View(viewlet) => self.viewlet_actions(viewlet, Part::Side).len() as f32,
            Container::Panel(super::panel::PanelView::Problems) => 2.0,
            Container::Panel(_) => 5.0,
            _ => 0.0,
        }
    }

    /// The buttons of a view that is in the side bar at first, from the right one on.
    fn viewlet_actions(&self, viewlet: Viewlet, part: Part) -> Vec<(&'static str, &'static str, Hit)> {
        match viewlet {
            Viewlet::Explorer | Viewlet::Scm => vec![("ellipsis", "Views and More Actions...", Hit::ViewletMenu(part))],
            Viewlet::Search => {
                let some = !self.search.found.is_empty();
                let open = self.search.rows.iter().any(|r| matches!(r, super::results::SearchRow::Match(..)));
                vec![
                    if some && !open { ("expand-all", "Expand All", Hit::command("search.action.expandSearchResults")) } else { ("collapse-all", "Collapse All", Hit::command("search.action.collapseSearchResults")) },
                    if self.search.tree { ("list-tree", "View as List", Hit::command("search.action.viewAsList")) } else { ("list-flat", "View as Tree", Hit::command("search.action.viewAsTree")) },
                    ("new-file", "Open New Search Editor", Hit::command("search.action.openNewEditor")),
                    ("clear-all", "Clear Search Results", Hit::command("search.action.clearSearchResults")),
                    ("refresh", "Refresh", Hit::command("search.action.refreshSearchResults")),
                ]
            }
            Viewlet::Extensions => vec![
                ("ellipsis", "Views and More Actions...", Hit::ViewletMenu(part)),
                ("refresh", "Refresh", Hit::command("workbench.extensions.action.refreshExtension")),
            ],
        }
    }

    pub fn paint_viewlet_actions(&mut self, p: &mut Painter<Hit>, view: Container, (mut x, y): (f32, f32)) {
        let part = self.parts.part_of(view).unwrap_or(Part::Side);
        let Container::View(viewlet) = view else { return };
        let actions = self.viewlet_actions(viewlet, part);
        for (icon, tooltip, hit) in actions {
            let place = Rect::new(x, y, 22.0, 22.0);
            let ink = self.color("icon.foreground");
            let idle = viewlet == Viewlet::Search
                && match icon {
                    "refresh" | "clear-all" => self.search.field.is_empty(),
                    "new-file" => false,
                    _ => self.search.found.is_empty(),
                };
            if idle {
                p.icon(place, codicon(icon), 16.0, ink.alpha(ink.a * 0.4));
                p.region_with(place, Hit::Nothing, Pointer::Default, Some(tooltip.into()));
            } else {
                self.paint_action(p, place, icon, ink, tooltip, hit);
            }
            x -= 26.0;
        }
    }

    /// The heading of a section of the side bar, which opens and closes it. `buttons` is the room
    /// taken by what stands at its right end.
    pub fn paint_section(&self, p: &mut Painter<Hit>, rect: Rect, (name, title): (&'static str, &str), open: bool, first: bool, buttons: f32) {
        p.fill(rect, self.color("sideBarSectionHeader.background"));
        if !first && let Some(border) = self.theme.get("sideBarSectionHeader.border") {
            p.hline(rect.x, rect.y, rect.w, border);
        }
        let color = self.theme.get("sideBarSectionHeader.foreground").unwrap_or(self.color("sideBar.foreground"));
        // The line above takes a pixel of the room the rest is centered in.
        let line = if first { rect } else { Rect::new(rect.x, rect.y + 0.5, rect.w, rect.h) };
        p.icon(Rect::new(line.x + 2.0, line.y, 16.0, line.h), codicon(if open { "chevron-down" } else { "chevron-right" }), 16.0, self.color("icon.foreground"));
        p.text_fit(Rect::new(line.x + 20.0, line.y, (line.w - 24.0 - buttons).max(0.0), line.h), &title.to_uppercase(), Ink::new(11.0, color));
        p.region(rect, Hit::Pane(name), Pointer::Hand);
    }

    pub fn paint_button(&self, p: &mut Painter<Hit>, place: Rect, text: &str, primary: bool, hit: Hit) {
        let hovered = self.hovered(place);
        let kind = if primary { "button." } else { "button.secondary" };
        let name = |rest: &str| if primary { format!("{kind}{rest}") } else { format!("{kind}{}{}", rest[..1].to_uppercase(), &rest[1..]) };
        let back = self.color(&name(if hovered { "hoverBackground" } else { "background" }));
        p.rounded(place, 4.0, back);
        if let Some(border) = self.theme.get("button.border") {
            p.border(place, 4.0, p.hairline(), border);
        }
        p.text_center(place, text, Ink::new(13.0, self.color(&name("foreground"))));
        p.region(place, hit, Pointer::Hand);
    }

    // The status bar.

    fn paint_status(&mut self, p: &mut Painter<Hit>) {
        let rect = self.layout.status;
        let back = self.color(if self.folders.is_empty() { "statusBar.noFolderBackground" } else { "statusBar.background" });
        p.fill(rect, back);
        p.region(rect, Hit::StatusBar, Pointer::Default);
        if let Some(border) = self.theme.get("statusBar.border") {
            p.hline(rect.x, rect.y, rect.w, border);
        }
        self.follow_blame();
        self.status_places.clear();
        if self.focus == Focus::StatusBar && self.status_at.is_none() {
            p.border(rect, 0.0, p.hairline(), self.color("statusBar.focusBorder"));
        }
        let shown = |items: Vec<StatusItem>, hidden: &[String]| items.into_iter().filter(|i| !hidden.iter().any(|h| h == i.name)).collect::<Vec<_>>();
        let left = shown(self.status_left(), &self.hidden_status);
        let x = self.paint_status_items(p, rect, &left, false, rect.right());
        let items = shown(self.status_right(), &self.hidden_status);
        let right = self.paint_status_items(p, rect, &items, true, x);
        if let Some((text, until)) = &self.status_message {
            if Instant::now() < *until {
                let ink = Ink::new(12.0, self.color("statusBar.foreground"));
                p.text_fit(Rect::new(x + 8.0, rect.y, (right - x - 16.0).max(0.0), rect.h), text, ink);
                let left = until.saturating_duration_since(Instant::now());
                self.wake_in(left.max(Duration::from_millis(10)));
            } else {
                self.status_message = None;
            }
        }
    }

    /// Draws the items of one end of the bar, from the edge in, and returns where they stop. Those
    /// at the right end that would reach past `limit` are left out.
    fn paint_status_items(&mut self, p: &mut Painter<Hit>, bar: Rect, items: &[StatusItem], from_right: bool, limit: f32) -> f32 {
        let font = Ink::new(12.0, self.color("statusBar.foreground")).font;
        let mut at = if from_right { bar.right() } else { bar.x };
        // What an item takes of the bar, and the part of it that can be clicked.
        let mut places: Vec<(Rect, Rect)> = Vec::new();
        for (n, item) in items.iter().enumerate() {
            let width: f32 = item.parts.iter().map(|part| if let StatusPart::Text(text) = part { p.measure(text, font) } else { 16.0 }).sum();
            // Room to the left, inside and to the right. The first one goes on to the corner.
            let (before, inside, after) = match (n, item.pair) {
                (0, _) if from_right => (0.0, 8.0, 2.0),
                (0, _) => (2.0, 8.0, 0.0),
                (_, Some(Pair::First)) => (5.0, 3.0, 0.0),
                (_, Some(Pair::Second)) => (0.0, 3.0, 5.0),
                _ => (3.0, 5.0, 3.0),
            };
            // No item takes more than two fifths of the bar.
            let whole = (before + width + inside * 2.0 + after).min((bar.w * 0.4).round());
            let width = whole - before - inside * 2.0 - after;
            let x = if from_right { at - whole } else { at };
            if from_right && x < limit {
                break;
            }
            at = if from_right { x } else { x + whole };
            places.push((Rect::new(x, bar.y, whole, bar.h), Rect::new(x + before, bar.y, width + inside * 2.0, bar.h)));
        }
        let items = &items[..places.len()];
        let over: Vec<bool> = places.iter().map(|(_, label)| self.hovered(*label)).collect();
        for (n, item) in items.iter().enumerate() {
            // Two that belong together light up as one.
            let other = match (item.pair, from_right) {
                (Some(Pair::First), false) | (Some(Pair::Second), true) => Some(n + 1),
                (Some(_), _) => n.checked_sub(1),
                _ => None,
            };
            let paired = other.and_then(|o| items.get(o)).is_some_and(|o| o.pair.is_some() && o.pair != item.pair);
            let lit = over[n] || paired && over[other.unwrap_or(n)];
            let (whole, label) = places[n];
            self.paint_status_item(p, label, item, lit);
            self.status_places.push((whole, item.name));
        }
        at
    }

    fn paint_status_item(&self, p: &mut Painter<Hit>, place: Rect, item: &StatusItem, lit: bool) {
        let ink = Ink::new(12.0, item.color.unwrap_or(self.color(if lit { "statusBarItem.hoverForeground" } else { "statusBar.foreground" })));
        if lit {
            p.fill(place, self.color("statusBarItem.hoverBackground"));
        }
        if self.status_focus() == Some(item.name) {
            p.border(place.inset(1.0, 1.0), 0.0, p.hairline(), self.color("statusBarItem.focusBorder"));
        }
        let width: f32 = item.parts.iter().map(|part| if let StatusPart::Text(text) = part { p.measure(text, ink.font) } else { 16.0 }).sum();
        // One that is too long begins where it would, and ends in an ellipsis.
        let spare = place.w - width;
        let mut x = place.x + if spare < 5.0 { 5.0 } else { spare / 2.0 };
        for part in &item.parts {
            match part {
                StatusPart::Icon(name) => {
                    p.icon(Rect::new(x, place.y, 16.0, place.h), codicon(name), 16.0, ink.color);
                    x += 16.0;
                }
                StatusPart::Text(text) => x += p.text_fit(Rect::new(x, place.y, (place.right() - 3.0 - x).max(0.0), place.h), text, ink),
            }
        }
        p.region_with(place, item.hit.clone(), Pointer::Hand, Some(item.tooltip.clone()));
    }

    /// What there is in the status bar, and whether it shows.
    pub fn status_names(&self) -> Vec<(&'static str, bool)> {
        let mut names: Vec<&'static str> = Vec::new();
        for item in self.status_left().into_iter().chain(self.status_right().into_iter().rev()) {
            if !names.contains(&item.name) {
                names.push(item.name);
            }
        }
        names.into_iter().map(|name| (name, !self.hidden_status.iter().any(|h| h == name))).collect()
    }

    pub fn status_item_at(&self, x: f32) -> Option<&'static str> {
        self.status_places.iter().find(|(place, _)| place.x <= x && x < place.right()).map(|(_, name)| *name)
    }

    fn status_left(&self) -> Vec<StatusItem> {
        let mut out = Vec::new();
        let remote = match &self.files {
            crate::files::Files::Local => StatusItem::new("Remote Host", vec![StatusPart::Icon("remote")], "Open a Remote Window", Hit::Status("remote")),
            crate::files::Files::Remote(host) => {
                StatusItem::new("Remote Host", vec![StatusPart::Icon("remote"), StatusPart::Text(format!(" SSH: {}", host.destination))], "Editing on another machine", Hit::Status("remote"))
            }
        };
        out.push(remote);
        if let Some(repository) = self.repository().and_then(|r| self.scm.repositories.get(r)) {
            use StatusPart::{Icon, Text};
            let state = &repository.state;
            let running = |names: &[&str]| repository.running.iter().any(|r| names.contains(r));
            let several = if self.scm.repositories.len() > 1 { format!("{}, ", super::editors::file_name(&repository.root)) } else { String::new() };
            let label = state.label(&repository.root);
            if !label.is_empty() {
                let has = |group| state.count(group) > 0;
                use crate::git::Group;
                let icon = if running(&["Checkout"]) {
                    "loading"
                } else if state.head.branch.is_none() {
                    "git-commit"
                } else if state.unfinished.is_some() {
                    "git-branch-conflicts"
                } else if has(Group::Index) {
                    "git-branch-staged-changes"
                } else if has(Group::Working) || has(Group::Untracked) {
                    "git-branch-changes"
                } else {
                    "git-branch"
                };
                let tooltip = format!("{several}{label}, Checkout Branch/Tag...");
                out.push(StatusItem { pair: Some(Pair::First), ..StatusItem::new("Source Control Checkout", vec![Icon(icon), Text(format!(" {label}"))], &tooltip, Hit::command("git.checkout")) });
            }
            let syncing = running(&["Sync", "Push", "Pull", "Fetch"]);
            let head = &state.head;
            if head.branch.is_some() && head.commit.is_some() {
                let mut parts = vec![Icon(if head.upstream.is_none() { "cloud-upload" } else { "sync" })];
                if head.ahead + head.behind > 0 {
                    parts.push(Text(format!(" {}↓ {}↑", head.behind, head.ahead)));
                }
                let (tooltip, command) = match &head.upstream {
                    _ if syncing => ("Synchronizing Changes...".to_string(), ""),
                    None => ("Publish Branch".into(), "git.publish"),
                    Some(_) => (self.sync_tooltip(head), "git.sync"),
                };
                out.push(StatusItem { pair: Some(Pair::Second), ..StatusItem::new("Source Control Publish", parts, &tooltip, Hit::command(command)) });
            }
        }
        {
            use StatusPart::{Icon, Text};
            use crate::editor::document::Severity;
            let (errors, warnings) = (self.problems.count(Severity::Error), self.problems.count(Severity::Warning));
            let current = self.active().filter(|_| self.config.bool("problems.showCurrentInStatus")).and_then(|(view, document)| {
                let head = view.head();
                document.diagnostics.iter().filter(|d| d.range.start <= head && head <= d.range.end && d.severity != Severity::Hint).min_by_key(|d| d.severity)
            });
            let tooltip = match (errors, warnings) {
                (0, 0) => "No Problems".to_string(),
                _ => format!("Errors: {errors}, Warnings: {warnings}"),
            };
            let parts = vec![Icon("error"), Text(format!(" {errors} ")), Icon("warning"), Text(format!(" {warnings}"))];
            out.push(StatusItem::new("Problems", parts, &tooltip, Hit::command("workbench.actions.view.problems")));
            if let Some(problem) = current {
                let icon = match problem.severity {
                    Severity::Error => "error",
                    Severity::Warning => "warning",
                    _ => "info",
                };
                let text = problem.message.lines().next().unwrap_or_default();
                let shown = if text.chars().count() > 80 { text.chars().take(80).collect::<String>() + "…" } else { text.to_string() };
                out.push(StatusItem::new("Current Problem", vec![Icon(icon), Text(format!(" {shown}"))], &problem.message, Hit::command("editor.action.marker.next")));
            }
        }
        out
    }

    /// From the right edge in.
    fn status_right(&self) -> Vec<StatusItem> {
        use StatusPart::{Icon, Text};
        let mut out = Vec::new();
        // In the corner at the top the bell is in the title bar.
        if self.config.str("workbench.notifications.position") != "top-right" {
            let (bell, tooltip) = self.notifications.bell();
            out.push(StatusItem::new("Notifications", vec![Icon(bell)], &tooltip, Hit::Status("notifications")));
        }
        // The output has a cursor, too, but the bar stays with the editors.
        let shown = || self.group().tab().and_then(|t| t.view()).and_then(|view| Some((view, self.documents.get(&view.document)?)));
        let Some((view, document)) = (if self.focus == Focus::Output { shown() } else { self.active() }) else { return out };
        // The braces stand for the servers of the file, and turn while those work.
        let clients: Vec<&crate::lsp::Client<App>> = self.servers_of(document.id).iter().filter_map(|id| self.services.clients.iter().find(|c| c.id == *id)).collect();
        let busy = clients.iter().find_map(|c| c.progress.last().map(|(_, text)| text.clone())).or_else(|| clients.iter().any(|c| !c.ready).then(|| "Starting...".to_string()));
        out.push(StatusItem { pair: Some(Pair::Second), ..StatusItem::new("Editor Language", vec![Text(self.languages.name(&document.language))], "Select Language Mode", Hit::command("workbench.action.editor.changeLanguageMode")) });
        let tooltip = busy.clone().unwrap_or_else(|| if clients.is_empty() { "No language server is running for this file".into() } else { clients.iter().map(|c| c.server.name.as_str()).collect::<Vec<_>>().join(", ") });
        out.push(StatusItem { pair: Some(Pair::First), ..StatusItem::new("Editor Language Status", vec![Icon(if busy.is_some() { "loading" } else { "json" })], &tooltip, Hit::command("ttycode.languageServers")) });
        out.push(StatusItem::new("Editor End of Line", vec![Text(document.buffer.eol.label().into())], "Select End of Line Sequence", Hit::command("workbench.action.editor.changeEOL")));
        out.push(StatusItem::new("Editor Encoding", vec![Text(document.encoding.label().into())], "Select Encoding", Hit::command("workbench.action.editor.changeEncoding")));
        let indent = if document.indent.spaces { format!("Spaces: {}", document.indent.size) } else { format!("Tab Size: {}", document.indent.tab) };
        out.push(StatusItem::new("Editor Indentation", vec![Text(indent)], "Select Indentation", Hit::command("changeEditorIndentation")));
        let position = document.buffer.position(view.head());
        let line = document.buffer.line(position.line);
        let column = crate::text::visual_column(&line, position.column, document.indent.tab) + 1;
        let selected: usize = view.selections.iter().map(|s| s.range().len()).sum();
        let text = match (view.selections.len(), selected) {
            (1, 0) => format!("Ln {}, Col {column}", position.line + 1),
            (1, n) => format!("Ln {}, Col {column} ({n} selected)", position.line + 1),
            (n, 0) => format!("{n} selections"),
            (n, chars) => format!("{n} selections ({chars} characters selected)"),
        };
        out.push(StatusItem::new("Editor Selection", vec![Text(text)], "Go to Line/Column", Hit::command("workbench.action.gotoLine")));
        if let Some(said) = self.blamed_here() {
            let hit = if said.commit.is_some() { Hit::command("git.blameStatusBarItem.viewCommit") } else { Hit::StatusBar };
            out.push(StatusItem::new("Git Blame Information", vec![Icon("git-commit"), Text(format!(" {}", said.text))], &said.tooltip, hit));
        }
        if self.config.overtype {
            out.push(StatusItem::new("Editor Input Mode", vec![Text("OVR".into())], "Overtype", Hit::command("editor.action.toggleOvertypeInsertMode")));
        }
        if self.config.bool("editor.columnSelection") {
            out.push(StatusItem::new("Column Selection Mode", vec![Text("Column Selection".into())], "Disable Column Selection Mode", Hit::command("editor.action.toggleColumnSelection")));
        }
        out
    }

    // Lines that can be dragged.

    fn paint_sashes(&mut self, p: &mut Painter<Hit>) {
        let side = self.layout.sidebar;
        if side.w > 0.0 {
            let x = if self.config.str("workbench.sideBar.location") == "right" { side.x } else { side.right() - 1.0 };
            self.paint_sash(p, Rect::new(x - 2.0, side.y, 4.0, side.h), Hit::SidebarSash, Pointer::ColumnResize);
        }
        let second = self.layout.second;
        if second.w > 0.0 && !self.parts.second.maximized {
            let x = if self.config.str("workbench.sideBar.location") == "right" { second.right() - 1.0 } else { second.x };
            self.paint_sash(p, Rect::new(x - 2.0, second.y, 4.0, second.h), Hit::SecondSash, Pointer::ColumnResize);
        }
        let panel = self.layout.panel;
        if panel.h > 0.0 && !self.panel.maximized {
            let (place, pointer) = match self.panel_side() {
                Side::Down => (Rect::new(panel.x, panel.y - 2.0, panel.w, 4.0), Pointer::RowResize),
                Side::Up => (Rect::new(panel.x, panel.bottom() - 2.0, panel.w, 4.0), Pointer::RowResize),
                Side::Right => (Rect::new(panel.x - 2.0, panel.y, 4.0, panel.h), Pointer::ColumnResize),
                Side::Left => (Rect::new(panel.right() - 2.0, panel.y, 4.0, panel.h), Pointer::ColumnResize),
            };
            self.paint_sash(p, place, Hit::PanelSash, pointer);
        }
        if self.layout.editors.h <= 0.0 {
            return;
        }
        for divider in self.group_places().1 {
            let r = divider.rect;
            let (place, pointer) = if divider.stacked { (Rect::new(r.x, r.y - 2.0, r.w, 4.0), Pointer::RowResize) } else { (Rect::new(r.x - 2.0, r.y, 4.0, r.h), Pointer::ColumnResize) };
            self.paint_sash(p, place, Hit::GroupSash(divider), pointer);
        }
    }

    pub fn paint_sash(&self, p: &mut Painter<Hit>, place: Rect, hit: Hit, pointer: Pointer) {
        let dragged = self.pressed.as_ref().is_some_and(|d| d.dragging && std::mem::discriminant(&d.hit) == std::mem::discriminant(&hit));
        if dragged || self.hovered(place) {
            p.fill(place, self.color("sash.hoverBorder"));
        }
        p.region(place, hit, pointer);
    }

    /// Draws text with marked characters, for lists that were searched.
    pub fn marked(&self, p: &mut Painter<Hit>, rect: Rect, text: &str, marks: &[usize], ink: Ink) -> f32 {
        text_marked(p, rect, text, marks, ink, self.color("list.highlightForeground"))
    }
}

/// Darkens a place along one of its edges, by so many 255ths of black from the edge in.
pub fn shade<H>(p: &mut Painter<H>, place: Rect, edge: Side, levels: &[u8]) {
    for (at, level) in levels.iter().enumerate() {
        let at = at as f32;
        let line = match edge {
            Side::Left => Rect::new(place.x + at, place.y, 1.0, place.h),
            Side::Right => Rect::new(place.right() - at - 1.0, place.y, 1.0, place.h),
            Side::Up => Rect::new(place.x, place.y + at, place.w, 1.0),
            Side::Down => Rect::new(place.x, place.bottom() - at - 1.0, place.w, 1.0),
        };
        p.fill(line, Color::hex(0).alpha(f32::from(*level) / 255.0));
    }
}

/// The line that runs along the top of what is being worked on.
pub fn paint_progress<H>(p: &mut Painter<H>, place: Rect, since: Instant, color: Color) {
    let round = since.elapsed().as_secs_f32() % 2.0 / 2.0;
    let width = place.w * 0.25;
    let x = place.x - width + round * (place.w + width);
    p.clipped(place, |p| p.fill(Rect::new(x, place.y, width, place.h), color));
}

pub enum StatusPart {
    Icon(&'static str),
    Text(String),
}

pub struct StatusItem {
    /// What it is called where items are chosen.
    pub name: &'static str,
    pub parts: Vec<StatusPart>,
    pub tooltip: String,
    pub hit: Hit,
    pub pair: Option<Pair>,
    pub color: Option<Color>,
}

/// Which of two items that stand close together one is, from the left.
#[derive(Clone, Copy, PartialEq)]
pub enum Pair {
    First,
    Second,
}

impl StatusItem {
    pub fn new(name: &'static str, parts: Vec<StatusPart>, tooltip: &str, hit: Hit) -> StatusItem {
        StatusItem { name, parts, tooltip: tooltip.to_string(), hit, pair: None, color: None }
    }
}
