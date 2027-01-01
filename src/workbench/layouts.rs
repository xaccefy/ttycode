//! Ways to arrange the whole window: zen mode, full screen, and the box they are chosen in.

use std::rc::Rc;

use serde_json::json;

use super::App;
use super::groups::Side;
use super::parts::Part;
use super::quick::{Button, Item, Quick};

/// How things were before zen mode, which puts most of the window away.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Before {
    parts: Vec<Part>,
    full: bool,
    centered: bool,
    quiet: bool,
}

/// One line of "Customize Layout": what it is called, its icon, the command, and whether it is on.
type Choice = (&'static str, &'static str, &'static str, bool);

impl App {
    pub fn in_zen(&self) -> bool {
        self.zen.is_some()
    }

    fn enter_zen(&mut self) {
        let on = |name: &str| self.config.bool(&format!("zenMode.{name}"));
        let (full, center, numbers, silent) = (on("fullScreen"), on("centerLayout"), on("hideLineNumbers"), on("silentNotifications"));
        let before = Before {
            parts: Part::ALL.into_iter().filter(|part| self.part_visible(*part)).collect(),
            full: self.full,
            centered: self.centered,
            quiet: self.notifications.quiet,
        };
        before.parts.iter().for_each(|part| self.hide_part(*part));
        self.full |= full;
        self.centered |= center;
        self.config.numberless = numbers;
        self.notifications.quiet |= silent;
        self.zen = Some(before);
    }

    fn leave_zen(&mut self) {
        let Some(before) = self.zen.take() else { return };
        let focus = self.focus;
        for part in before.parts {
            self.show_part(part, false);
        }
        self.focus = focus;
        (self.full, self.centered, self.notifications.quiet) = (before.full, before.centered, before.quiet);
        self.config.numberless = false;
    }

    /// Runs a command that arranges the window. False when `id` is not one.
    pub fn layout_command(&mut self, id: &str) -> bool {
        match id {
            "workbench.action.toggleZenMode" => if self.in_zen() { self.leave_zen() } else { self.enter_zen() },
            "workbench.action.exitZenMode" => self.leave_zen(),
            "workbench.action.zenHideEditorTabs" | "workbench.action.zenShowEditorTab" | "workbench.action.zenShowMultipleEditorTabs" => {
                let how = if id.contains("Hide") { "none" } else if id.ends_with("Tab") { "single" } else { "multiple" };
                self.write_setting("zenMode.showTabs", json!(how));
            }
            "workbench.action.toggleFullScreen" => self.full = !self.full,
            "workbench.action.toggleCenteredLayout" => self.centered = !self.centered,
            "workbench.action.toggleMenuBar" => {
                let now = if self.menu_bar_shows() { "compact" } else { "classic" };
                self.write_setting("window.menuBarVisibility", json!(now));
            }
            "workbench.action.toggleActivityBarVisibility" => {
                let place = if self.config.str("workbench.activityBar.location") == "hidden" { self.bar_before } else { "hidden" };
                self.bar_before = match self.config.str("workbench.activityBar.location") {
                    "top" => "top",
                    "bottom" => "bottom",
                    _ => "default",
                };
                self.write_setting("workbench.activityBar.location", json!(place));
            }
            "workbench.action.moveSideBarLeft" => self.write_setting("workbench.sideBar.location", json!("left")),
            "workbench.action.moveSideBarRight" => self.write_setting("workbench.sideBar.location", json!("right")),
            "workbench.action.alignQuickInputTop" => self.box_in_middle = false,
            "workbench.action.alignQuickInputCenter" => self.box_in_middle = true,
            "workbench.action.customizeLayout" => self.customize_layout(),
            "workbench.action.increaseViewSize" => self.resize_part(1.0, 1.0),
            "workbench.action.decreaseViewSize" => self.resize_part(-1.0, -1.0),
            "workbench.action.increaseViewWidth" => self.resize_group(60.0, 0.0),
            "workbench.action.decreaseViewWidth" => self.resize_group(-60.0, 0.0),
            "workbench.action.increaseViewHeight" => self.resize_group(0.0, 60.0),
            "workbench.action.decreaseViewHeight" => self.resize_group(0.0, -60.0),
            _ => return false,
        }
        true
    }

    /// Whether the menus are named in the title bar.
    fn menu_bar_shows(&self) -> bool {
        matches!(self.config.str("window.menuBarVisibility"), "classic" | "visible")
    }

    /// Makes the part with the keyboard larger or smaller, by one step in each direction.
    fn resize_part(&mut self, x: f32, y: f32) {
        const STEP: f32 = 60.0;
        match self.focused_part() {
            Some(Part::Side) => self.sidebar.width = (self.sidebar.width + x * STEP).max(170.0),
            Some(Part::Second) => self.parts.second.width = (self.parts.second.width + x * STEP).max(170.0),
            Some(Part::Panel) if matches!(self.panel_side(), Side::Left | Side::Right) => self.panel.width = (self.panel.width + x * STEP).max(170.0),
            Some(Part::Panel) => self.panel.height = (self.panel.height + y * STEP).max(77.0),
            None => self.resize_group(x * STEP, y * STEP),
        }
    }

    /// Makes the active editor larger or smaller, at the cost of its neighbours or the parts beside it.
    fn resize_group(&mut self, x: f32, y: f32) {
        let own = self.active_group;
        if x != 0.0 && !self.resize_beside(own, x, false) && self.sidebar.visible {
            self.sidebar.width = (self.sidebar.width - x).max(170.0);
        }
        if y != 0.0 && !self.resize_beside(own, y, true) && self.panel.visible && matches!(self.panel_side(), Side::Up | Side::Down) {
            self.panel.height = (self.panel.height - y).max(77.0);
        }
    }

    /// Moves a line beside a group. False when there is none in that direction.
    fn resize_beside(&mut self, own: super::groups::GroupId, by: f32, stacked: bool) -> bool {
        let (groups, dividers) = self.group_places();
        let Some((_, place)) = groups.into_iter().find(|(id, _)| *id == own) else { return false };
        // The far edge is moved if it can be, and otherwise the near one.
        let gap = |line: crate::gfx::Rect, edge: f32| if stacked { (line.y - edge).abs() } else { (line.x - edge).abs() };
        let (near, far) = if stacked { (place.y, place.bottom()) } else { (place.x, place.right()) };
        let touches = |edge: f32| dividers.iter().find(|d| d.stacked == stacked && gap(d.rect, edge) < 3.0);
        let (line, sign) = match (touches(far), touches(near)) {
            (Some(line), _) => (line.clone(), 1.0),
            (None, Some(line)) => (line.clone(), -1.0),
            _ => return false,
        };
        self.pane.resize(&line.path, line.index, by * sign, line.length);
        true
    }

    fn layout_choices(&self) -> Vec<(&'static str, Vec<Choice>)> {
        let right = self.config.str("workbench.sideBar.location") == "right";
        let (own, other) = if right { ("layout-sidebar-right", "layout-sidebar-left") } else { ("layout-sidebar-left", "layout-sidebar-right") };
        let aligned = |name: &str| self.parts.alignment == name;
        vec![
            (
                "Visibility",
                vec![
                    ("Menu Bar", "layout-menubar", "workbench.action.toggleMenuBar", self.menu_bar_shows()),
                    ("Activity Bar", if right { "layout-activitybar-right" } else { "layout-activitybar-left" }, "workbench.action.toggleActivityBarVisibility", self.config.str("workbench.activityBar.location") != "hidden"),
                    ("Primary Side Bar", own, "workbench.action.toggleSidebarVisibility", self.sidebar.visible),
                    ("Secondary Side Bar", other, "workbench.action.toggleAuxiliaryBar", self.parts.second.visible),
                    ("Panel", "layout-panel", "workbench.action.togglePanel", self.panel.visible),
                    ("Status Bar", "layout-statusbar", "workbench.action.toggleStatusbarVisibility", self.config.bool("workbench.statusBar.visible")),
                ],
            ),
            (
                "Primary Side Bar Position",
                vec![
                    ("Left", "layout-sidebar-left", "workbench.action.moveSideBarLeft", !right),
                    ("Right", "layout-sidebar-right", "workbench.action.moveSideBarRight", right),
                ],
            ),
            (
                "Panel Alignment",
                vec![
                    ("Left", "layout-panel-left", "workbench.action.alignPanelLeft", aligned("left")),
                    ("Right", "layout-panel-right", "workbench.action.alignPanelRight", aligned("right")),
                    ("Center", "layout-panel-center", "workbench.action.alignPanelCenter", aligned("center")),
                    ("Justify", "layout-panel-justify", "workbench.action.alignPanelJustify", aligned("justify")),
                ],
            ),
            (
                "Quick Input Position",
                vec![
                    ("Top", "arrow-up", "workbench.action.alignQuickInputTop", !self.box_in_middle),
                    ("Center", "circle", "workbench.action.alignQuickInputCenter", self.box_in_middle),
                ],
            ),
            (
                "Modes",
                vec![
                    ("Full Screen", "screen-full", "workbench.action.toggleFullScreen", self.full),
                    ("Zen Mode", "target", "workbench.action.toggleZenMode", self.in_zen()),
                    ("Centered Layout", "layout-centered", "workbench.action.toggleCenteredLayout", self.centered),
                ],
            ),
        ]
    }

    fn layout_items(&self) -> Vec<Item> {
        let mut out = Vec::new();
        for (heading, choices) in self.layout_choices() {
            // What is only shown or not has an eye, and of the rest what holds has a tick.
            let eyes = heading == "Visibility";
            for (at, (name, icon, command, on)) in choices.into_iter().enumerate() {
                let mut item = Item::new(name, move |app: &mut App| app.run(command)).icon(icon);
                item.keys = self.keymap.label(command).map(|k| k.split(' ').map(str::to_string).collect()).unwrap_or_default();
                if eyes {
                    let (icon, what) = if on { ("eye", "Select to Hide") } else { ("eye-closed", "Select to Show") };
                    item = item.button(icon, format!("{name} ({what})"), move |app: &mut App| app.run(command));
                } else if on {
                    item.mark = Some("check");
                }
                out.push(if at == 0 { item.heading(heading) } else { item });
            }
        }
        out
    }

    fn customize_layout(&mut self) {
        if self.quick.as_ref().is_some_and(|q| q.fixed.is_some()) {
            return self.close_quick(true);
        }
        let mut quick = Quick::pick("", self.layout_items());
        quick.title = Some("Customize Layout".into());
        quick.fixed = Some(Rc::new(App::layout_items));
        quick.tools = vec![Button::new("discard", "Restore Defaults", App::reset_layout), Button::new("close", "Close", |app| app.close_quick(true))];
        self.open_quick(quick);
    }

    fn reset_layout(&mut self) {
        for key in ["workbench.activityBar.location", "workbench.sideBar.location", "workbench.statusBar.visible", "workbench.panel.defaultLocation", "window.menuBarVisibility"] {
            self.reset_setting(key);
        }
        self.parts.alignment = "center";
        self.box_in_middle = false;
        self.refresh_fixed();
    }

    /// Makes the items of a box that stays open anew.
    pub fn refresh_fixed(&mut self) {
        let Some(make) = self.quick.as_ref().and_then(|q| q.fixed.clone()) else { return };
        let items = make(self);
        if let Some(quick) = &mut self.quick {
            (quick.all, quick.items) = (items.clone(), items);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workbench::Focus;
    use crate::workbench::tests::{Stage, app};

    #[test]
    fn zen_mode_puts_parts_away_and_brings_them_back() {
        let mut stage = Stage::new(app());
        stage.app.run("workbench.action.focusPanel");
        stage.app.run("workbench.action.toggleZenMode");
        stage.draw();
        let layout = &stage.app.layout;
        assert_eq!((layout.editors.w, layout.title.h, layout.status.h), (1440.0 - 2.0 * layout.editors.x, 0.0, 0.0));
        assert!(stage.app.config.numberless);
        // A side bar can be asked for all the same.
        stage.app.run("workbench.action.toggleSidebarVisibility");
        stage.draw();
        assert!(stage.app.layout.sidebar.w > 0.0);
        stage.app.run("workbench.action.exitZenMode");
        stage.draw();
        assert!(stage.app.part_visible(Part::Side) && stage.app.part_visible(Part::Panel) && !stage.app.config.numberless);
        assert!(stage.app.layout.title.h > 0.0);
    }

    #[test]
    fn the_layout_box_stays_open_while_things_are_chosen() {
        let mut stage = Stage::new(app());
        stage.app.run("workbench.action.customizeLayout");
        let at = |app: &App, name: &str| app.quick.as_ref().and_then(|q| q.items.iter().position(|i| i.label == name)).expect("listed");
        let index = at(&stage.app, "Justify");
        stage.app.quick_accept(Some(index));
        assert_eq!(stage.app.parts.alignment, "justify");
        assert_eq!(stage.app.focus, Focus::Quick);
        assert_eq!(stage.app.quick.as_ref().expect("open").items[index].mark, Some("check"));
    }

    #[test]
    fn a_centered_layout_leaves_the_same_room_on_both_sides() {
        let mut stage = Stage::new(app());
        stage.draw();
        assert_eq!(stage.app.layout.margin, 0.0);
        let wide = stage.app.layout.editors;
        stage.app.run("workbench.action.toggleCenteredLayout");
        stage.draw();
        let (editors, margin) = (stage.app.layout.editors, stage.app.layout.margin);
        assert!(margin > 0.0);
        assert_eq!((editors.x, editors.w), (wide.x + margin, wide.w - 2.0 * margin));
    }

    #[test]
    fn a_narrow_status_bar_leaves_out_what_does_not_fit() {
        let stage = Stage::sized(app(), (220, 400));
        let places = &stage.app.status_places;
        assert!(!places.is_empty());
        for (n, (first, _)) in places.iter().enumerate() {
            assert!(places.iter().skip(n + 1).all(|(other, _)| first.right() <= other.x || other.right() <= first.x), "{places:?}");
        }
    }
}
