//! The list of terminals beside them: names, icons and what is wrong with one, choosing several,
//! renaming in place, and moving them about.

use std::collections::BTreeSet;

use super::{Spot, Status, Terminal, Terminals};
use crate::gfx::{Color, Ink, Painter, Pointer, Rect, icons::codicon};
use crate::term::input::{Key, KeyEvent, Mods};
use crate::workbench::documents::Show;
use crate::workbench::field::{Field, Letters, Look};
use crate::workbench::groups::Content;
use crate::workbench::quick::Item;
use crate::workbench::{App, FieldId, Focus, Hit, tasks};

/// Widths of the list: with icons alone, the least with names, and what it begins with.
const NARROW: f32 = 46.0;
const WIDE: f32 = 80.0;
const USUAL: f32 = 120.0;
const MOST: f32 = 500.0;
/// Below this there is no room for buttons.
const BUTTONS: f32 = 105.0;
const ROW: f32 = 22.0;

#[derive(Default)]
pub struct Tabs {
    pub width: Option<f32>,
    /// The rows commands are about, and the one the keyboard is on.
    pub chosen: BTreeSet<u32>,
    pub focus: Option<u32>,
    anchor: Option<u32>,
    pub renaming: Option<(u32, Field)>,
    scroll: f32,
    /// Where what is dragged would go: beside a row, or a side of a terminal.
    pub target: Option<Target>,
    pub shown: bool,
}

/// A place to drop a terminal at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Target {
    /// Before the group of a terminal, or after all.
    Row(Option<u32>),
    /// Left or right of a terminal, or above and below it.
    Side(u32, bool),
}

impl Tabs {
    pub fn forget(&mut self, id: u32) {
        self.chosen.remove(&id);
        if self.focus == Some(id) {
            self.focus = None;
        }
        if self.renaming.as_ref().is_some_and(|(own, _)| *own == id) {
            self.renaming = None;
        }
    }

    fn choose(&mut self, id: u32) {
        self.chosen = BTreeSet::from([id]);
        (self.focus, self.anchor) = (Some(id), Some(id));
    }
}

/// How bad something is, for showing the worst.
fn rank(severity: &str) -> u8 {
    match severity {
        "error" => 3,
        "warning" => 2,
        "info" => 1,
        _ => 0,
    }
}

impl Terminal {
    /// The worst of what there is to say of it, and the last of those.
    pub fn status(&self) -> Option<&Status> {
        self.statuses.iter().max_by_key(|s| rank(s.severity))
    }

    /// The icon in the list and in the title of the panel.
    pub fn icon(&self) -> &'static str {
        self.sign.unwrap_or(match self.program.as_str() {
            _ if self.task => "tools",
            "bash" => "terminal-bash",
            "tmux" => "terminal-tmux",
            "pwsh" => "terminal-powershell",
            _ => "terminal",
        })
    }
}

impl Terminals {
    /// The menu of a name was asked for: it is about all that are chosen if the name is among them.
    /// Whether there are several.
    pub fn choose_for_menu(&mut self, id: u32) -> bool {
        if !self.tabs.chosen.contains(&id) {
            self.tabs.choose(id);
        }
        self.tabs.focus = Some(id);
        self.tabs.chosen.len() > 1
    }

    /// The terminals that go along when one is dragged.
    pub fn held(&self, id: u32) -> Vec<u32> {
        if self.tabs.chosen.contains(&id) { self.listed().into_iter().filter(|id| self.tabs.chosen.contains(id)).collect() } else { vec![id] }
    }

    /// The terminals a command from the list is about.
    pub fn meant(&self) -> Vec<u32> {
        match self.tabs.focus.or(self.shown) {
            Some(focus) if self.tabs.chosen.contains(&focus) => self.listed().into_iter().filter(|id| self.tabs.chosen.contains(id)).collect(),
            Some(focus) => vec![focus],
            None => Vec::new(),
        }
    }
}

impl App {
    /// What a terminal is called, and what is said beside it, by the patterns of the settings.
    pub fn terminal_names(&self, terminal: &Terminal) -> (String, String) {
        let title = match &terminal.name {
            Some(name) if !name.is_empty() => name.clone(),
            _ => self.fill_name(terminal, self.config.str("terminal.integrated.tabs.title")),
        };
        let title = if title.is_empty() { terminal.process().to_string() } else { title };
        (title, self.fill_name(terminal, self.config.str("terminal.integrated.tabs.description")))
    }

    pub fn terminal_label(&self, terminal: &Terminal) -> String {
        self.terminal_names(terminal).0
    }

    /// Fills in a pattern. What stands between two parts goes when one of them is empty.
    fn fill_name(&self, terminal: &Terminal, pattern: &str) -> String {
        let folder = terminal.folder().unwrap_or_else(|| terminal.began.clone());
        let name_of = |path: &std::path::Path| path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
        let elsewhere = self.folders.len() > 1 || terminal.root.as_ref().is_some_and(|r| *r != folder);
        let (columns, rows) = terminal.fixed;
        let value = |name: &str| -> Option<String> {
            Some(match name {
                "cwd" => crate::paths::tildify(&folder),
                "cwdFolder" => if elsewhere { name_of(&folder) } else { String::new() },
                "workspaceFolder" | "workspaceFolderName" => terminal.root.as_deref().map(name_of).unwrap_or_default(),
                "local" => String::new(),
                "process" => terminal.process().to_string(),
                "sequence" => terminal.sequence.clone().unwrap_or_default(),
                "progress" => if terminal.progress.0 == 1 { format!("{}%", terminal.progress.1) } else { String::new() },
                "task" => if terminal.task { "Task".into() } else { String::new() },
                "fixedDimensions" => [columns.map(|c| format!("↔{c}")), rows.map(|r| format!("↕{r}"))].into_iter().flatten().collect::<Vec<_>>().join(" "),
                "shellType" => terminal.program.clone(),
                "shellCommand" => terminal.screen().marks.ran.last().filter(|r| r.end.is_none()).map(|r| r.text.clone()).unwrap_or_default(),
                "separator" => "\u{0}".into(),
                _ => return None,
            })
        };
        let filled = tasks::fill(pattern, &value);
        let parts: Vec<&str> = filled.split('\0').map(str::trim).filter(|p| !p.is_empty()).collect();
        parts.join(self.config.str("terminal.integrated.tabs.separator")).replace(['\n', '\r', '\t'], "")
    }

    /// The color of a terminal's icon.
    pub fn terminal_tint(&self, terminal: &Terminal) -> Color {
        terminal.tint.as_ref().map_or_else(|| self.color("icon.foreground"), |t| self.color(t))
    }

    /// What is said about a terminal when the mouse is on its name.
    pub fn terminal_said(&self, terminal: &Terminal) -> String {
        let mut said = self.terminal_label(terminal);
        said += &format!("\n\nProcess ID (PID): {}\nCommand line: {}", terminal.pid, terminal.line);
        for status in &terminal.statuses {
            said += &format!("\n\n{}", status.said);
        }
        said
    }

    fn status_color(&self, status: &Status) -> Color {
        self.color(match rank(status.severity) {
            3 => "terminal.ansiRed",
            2 => "terminal.ansiYellow",
            _ => "icon.foreground",
        })
    }

    /// Whether the terminals are listed beside them.
    pub fn lists_terminals(&self) -> bool {
        let groups = &self.terminals.groups;
        let count: usize = groups.iter().map(Vec::len).sum();
        self.config.bool("terminal.integrated.tabs.enabled")
            && match self.config.str("terminal.integrated.tabs.hideCondition") {
                "never" => true,
                "singleGroup" => groups.len() > 1,
                _ => count > 1,
            }
    }

    /// Whether something of the active terminal is shown in the title of the panel.
    pub fn title_shows(&self, setting: &str) -> bool {
        let one = self.terminals.groups.iter().map(Vec::len).sum::<usize>() == 1;
        let narrow = self.lists_terminals() && self.tabs_width() < WIDE;
        !self.terminals.groups.is_empty()
            && match self.config.str(setting) {
                "always" => true,
                "singleTerminal" => one,
                "singleTerminalOrNarrow" => one || narrow,
                _ => false,
            }
    }

    fn tabs_width(&self) -> f32 {
        self.terminals.tabs.width.unwrap_or(USUAL)
    }

    /// Paints the terminals of the panel, and the list of them.
    pub fn paint_terminals(&mut self, p: &mut Painter<Hit>, rect: Rect) {
        self.refresh_terminal_find(self.terminals.active().is_some_and(|t| t.shared.stale.load(std::sync::atomic::Ordering::Acquire)));
        let listed = self.lists_terminals();
        self.terminals.tabs.shown = listed;
        let width = if listed { self.tabs_width().min(rect.w - 100.0).max(NARROW) } else { 0.0 };
        let left = self.config.str("terminal.integrated.tabs.location") == "left";
        let body = Rect::new(rect.x + if left { width } else { 0.0 }, rect.y, rect.w - width, rect.h);
        let Some(group) = self.terminals.shown.and_then(|a| self.terminals.group_of(a)).map(|g| self.terminals.groups[g].clone()) else {
            p.region(rect, Hit::Nothing, Pointer::Default);
            return;
        };
        // Beside each other, or on top of each other where the panel stands at a side.
        let upright = matches!(self.panel_side(), crate::workbench::groups::Side::Left | crate::workbench::groups::Side::Right);
        let shares: Vec<f32> = group.iter().map(|id| self.terminals.get(*id).map_or(1.0, |t| t.share)).collect();
        let all: f32 = shares.iter().sum();
        let line = self.color("terminal.border");
        let length = if upright { body.h } else { body.w };
        let mut from = 0.0;
        for (index, id) in group.iter().enumerate() {
            let last = index + 1 == group.len();
            let size = if last { length - from } else { (length * shares[index] / all).floor() };
            // A line between two belongs to the second.
            let edge = if index > 0 { 1.0 } else { 0.0 };
            let whole = if upright { Rect::new(body.x, body.y + from, body.w, size) } else { Rect::new(body.x + from, body.y, size, body.h) };
            let place = if upright { Rect::new(whole.x, whole.y + edge, whole.w, whole.h - edge) } else { Rect::new(whole.x + edge, whole.y, whole.w - edge, whole.h) };
            from += size;
            if index > 0 {
                if upright { p.hline(whole.x, whole.y, whole.w, line) } else { p.vline(whole.x, whole.y, whole.h, line) }
            }
            p.clipped(place, |p| self.paint_terminal(p, *id, place, upright && !last));
            if self.terminals.find.open && self.terminals.active == Some(*id) {
                self.paint_terminal_find(p, place);
            }
            if let Some(Target::Side(_, after)) = self.terminals.tabs.target.filter(|t| matches!(t, Target::Side(on, _) if on == id)) {
                let half = if upright { Rect { y: place.y + if after { place.h / 2.0 } else { 0.0 }, h: place.h / 2.0, ..place } } else { Rect { x: place.x + if after { place.w / 2.0 } else { 0.0 }, w: place.w / 2.0, ..place } };
                p.fill(half, self.color("terminal.dropBackground"));
            }
        }
        let mut from = 0.0;
        for (index, id) in group.iter().enumerate().take(group.len().saturating_sub(1)) {
            from += (length * shares[index] / all).floor();
            let sash = if upright { Rect::new(body.x, body.y + from - 2.0, body.w, 4.0) } else { Rect::new(body.x + from - 2.0, body.y, 4.0, body.h) };
            self.paint_terminal_sash(p, sash, *id, upright);
        }
        if listed {
            let place = Rect::new(if left { rect.x } else { body.right() }, rect.y, width, rect.h);
            self.paint_terminal_tabs(p, place, left);
            let sash = Rect::new(if left { place.right() - 2.0 } else { place.x - 2.0 }, place.y, 4.0, place.h);
            self.paint_terminal_sash(p, sash, 0, false);
        }
    }

    /// Paints the buttons for terminals in the title of the panel, from right to left, and the name
    /// of the terminal where there is no list for it.
    pub fn paint_terminal_title(&mut self, p: &mut Painter<Hit>, mut x: f32, y: f32, from: f32) {
        let theme = self.theme.clone();
        let ink = theme.color("icon.foreground");
        let buttons = self.title_shows("terminal.integrated.tabs.showActions");
        self.paint_action(p, Rect::new(x, y, 22.0, 22.0), "ellipsis", ink, "Views and More Actions...", Hit::command("ttycode.terminal.more"));
        if buttons {
            for (icon, tooltip, command) in [("trash", "Kill Terminal", "workbench.action.terminal.kill"), ("split-horizontal", "Split Terminal", "workbench.action.terminal.split")] {
                x -= 26.0;
                self.paint_action(p, Rect::new(x, y, 22.0, 22.0), icon, ink, &self.hint(tooltip, command), Hit::command(command));
            }
        }
        x -= 19.0;
        // Smaller than the others, as it belongs to the button before it.
        let more = Rect::new(x, y, 16.0, 22.0);
        if self.hovered(more) {
            p.rounded(more, 5.0, theme.color("toolbar.hoverBackground"));
        }
        p.icon(more, codicon("chevron-down"), 12.0, ink);
        p.region_with(more, Hit::command("ttycode.terminal.profiles"), Pointer::Hand, Some("Launch Profile...".into()));
        x -= 21.0;
        self.paint_action(p, Rect::new(x, y, 22.0, 22.0), "add", ink, &self.hint("New Terminal", "workbench.action.terminal.new"), Hit::command("workbench.action.terminal.new"));
        let Some(terminal) = self.terminals.shown.and_then(|id| self.terminals.get(id)).filter(|_| self.title_shows("terminal.integrated.tabs.showActiveTerminal")) else { return };
        let (label, more) = self.terminal_names(terminal);
        let label = if more.is_empty() { label } else { format!("{label}{}{more}", self.config.str("terminal.integrated.tabs.separator")) };
        let status = terminal.status();
        let color = status.map_or(theme.color("foreground"), |s| self.status_color(s));
        let text = Ink::new(11.0, color);
        let most = (x - from - 40.0).max(0.0);
        let label = p.shorten(&label, text.font, most).into_owned();
        let width = p.measure(&label, text.font);
        let beside = if status.is_some() { 18.0 } else { 0.0 };
        let place = Rect::new(x - width - 26.0 - beside, y, width + 22.0 + beside, 22.0);
        if place.x < from {
            return;
        }
        if self.hovered(place) {
            p.rounded(Rect { x: place.x - 3.0, w: place.w + 6.0, ..place }, 5.0, theme.color("toolbar.hoverBackground"));
        }
        let tint = terminal.tint.as_ref().map_or(if status.is_some() { color } else { ink }, |t| theme.color(t));
        p.icon(Rect::new(place.x, y, 16.0, 22.0), codicon(terminal.icon()), 14.0, tint);
        p.text(Rect::new(place.x + 19.0, y, width, 22.0), &label, text);
        if let Some(status) = status {
            p.icon(Rect::new(place.right() - 15.0, y, 14.0, 22.0), codicon(status.icon), 14.0, color);
        }
        p.region_with(place, Hit::TerminalAction(terminal.id, "title"), Pointer::Hand, Some(self.terminal_said(terminal)));
    }

    /// A click on the name in the title of the panel.
    pub fn press_terminal_title(&mut self, id: u32, alt: bool) {
        self.terminals.tabs.choose(id);
        if alt { self.split_terminal(id) } else { self.terminal_tab_menu(id) }
    }

    /// A line between two parts that can be dragged; it lights up under the mouse.
    fn paint_terminal_sash(&mut self, p: &mut Painter<Hit>, place: Rect, id: u32, across: bool) {
        let hit = Hit::TerminalAction(id, "sash");
        if self.hovered(place) || self.pressed.as_ref().is_some_and(|p| p.hit == hit) {
            p.fill(place, self.color("sash.hoverBorder"));
        }
        p.region(place, hit, if across { Pointer::RowResize } else { Pointer::ColumnResize });
    }

    fn paint_terminal_tabs(&mut self, p: &mut Painter<Hit>, rect: Rect, left: bool) {
        let theme = self.theme.clone();
        p.region(rect, Hit::TerminalAction(0, "tabs"), Pointer::Default);
        let border = theme.color("terminal.border");
        p.vline(if left { rect.right() - 1.0 } else { rect.x }, rect.y, rect.h, border);
        let inner = Rect::new(rect.x + if left { 0.0 } else { 1.0 }, rect.y, rect.w - 1.0, rect.h);
        let named = rect.w >= WIDE;
        let count = self.terminals.listed().len() as f32;
        self.terminals.tabs.scroll = self.terminals.tabs.scroll.clamp(0.0, (count * ROW - rect.h).max(0.0));
        let focused = self.focus == Focus::TerminalTabs && self.window_focused;
        let chosen = if self.terminals.tabs.chosen.is_empty() { self.terminals.shown.into_iter().collect() } else { self.terminals.tabs.chosen.clone() };
        let target = self.terminals.tabs.target;
        let mut y = inner.y - self.terminals.tabs.scroll;
        let mut inputs = None;
        p.clipped(inner, |p| {
            for group in self.terminals.groups.clone() {
                for (index, id) in group.iter().enumerate() {
                    let Some(terminal) = self.terminals.get(*id) else { continue };
                    let place = Rect::new(inner.x, y, inner.w, ROW);
                    y += ROW;
                    let hovered = self.hovered(place) && self.menu.is_none();
                    let (is_chosen, on) = (chosen.contains(id), focused && self.terminals.tabs.focus == Some(*id));
                    let mut ink = Ink::new(13.0, theme.color("foreground"));
                    let ground = match (is_chosen, focused) {
                        (true, true) => Some("list.activeSelectionBackground"),
                        (true, false) => Some("list.inactiveSelectionBackground"),
                        (false, true) if on => Some("list.focusBackground"),
                        _ if hovered => Some("list.hoverBackground"),
                        _ => None,
                    };
                    if target == Some(Target::Row(Some(*id))) {
                        p.fill(place, theme.color("list.dropBackground"));
                    } else if let Some(ground) = ground {
                        p.fill(place, theme.color(ground));
                    }
                    if is_chosen && focused {
                        ink = ink.color(theme.get("list.activeSelectionForeground").unwrap_or(ink.color));
                    }
                    if on {
                        let name = if is_chosen { "list.focusAndSelectionOutline" } else { "list.focusOutline" };
                        p.border(place, 0.0, p.hairline(), theme.get(name).unwrap_or_else(|| theme.color("list.focusOutline")));
                    }
                    if let Some(line) = theme.get("terminal.tab.activeBorder").filter(|_| self.terminals.shown == Some(*id)) {
                        p.fill(Rect::new(place.x, place.y, 1.0, place.h), line);
                    }
                    p.region_with(place, Hit::TerminalTab(*id), Pointer::Hand, Some(self.terminal_said(terminal)));
                    let mark = match index {
                        _ if group.len() == 1 => "",
                        0 => "┌ ",
                        i if i + 1 == group.len() => "└ ",
                        _ => "├ ",
                    };
                    let status = terminal.status();
                    let tint = self.terminal_tint(terminal);
                    if !named {
                        let width = p.measure(mark, ink.font) + 16.0;
                        let x = place.x + ((place.w - width) / 2.0).max(0.0);
                        p.text(Rect { x, ..place }, mark, ink);
                        let icon = status.map_or(terminal.icon(), |s| s.icon);
                        p.icon(Rect::new(x + width - 16.0, place.y, 16.0, ROW), codicon(icon), 16.0, tint);
                        continue;
                    }
                    let mut x = place.x + 10.0;
                    x += p.text(Rect { x, ..place }, mark, ink);
                    p.icon(Rect::new(x, place.y, 16.0, ROW), codicon(terminal.icon()), 16.0, tint);
                    x += 16.0 + p.measure(" ", ink.font);
                    let buttons = rect.w >= BUTTONS && (hovered || focused && (is_chosen || on));
                    let mut right = place.right() - 10.0;
                    if buttons {
                        for (action, icon, said, command) in [("kill", "trash", "Kill", "workbench.action.terminal.killActiveTab"), ("split", "split-horizontal", "Split", "workbench.action.terminal.splitActiveTab")] {
                            right -= 20.0;
                            self.paint_action(p, Rect::new(right, place.y + 1.0, 20.0, 20.0), icon, ink.color, &self.hint(said, command), Hit::TerminalAction(*id, action));
                        }
                    }
                    if let Some(status) = status {
                        right -= 18.0;
                        p.icon(Rect::new(right, place.y, 16.0, ROW), codicon(status.icon), 16.0, self.status_color(status));
                    }
                    if self.terminals.tabs.renaming.as_ref().is_some_and(|(own, _)| own == id) {
                        inputs = Some(Rect::new(place.x + 10.0, place.y, place.w - 20.0, ROW));
                        continue;
                    }
                    let (label, more) = self.terminal_names(terminal);
                    let room = (right - x).max(0.0);
                    let used = p.text_fit(Rect { x, w: room, ..place }, &label, ink);
                    if !more.is_empty() && room - used > 14.0 {
                        let small = Ink::new(11.7, ink.color).fade(0.7);
                        p.text_fit(Rect { x: x + used + 5.9, w: room - used - 5.9, ..place }, &more, small);
                    }
                }
            }
            if target == Some(Target::Row(None)) {
                p.fill(Rect::new(inner.x, y, inner.w, (inner.bottom() - y).max(0.0)), theme.color("list.dropBackground"));
            }
        });
        if let Some(place) = inputs
            && let Some((id, mut field)) = self.terminals.tabs.renaming.take()
        {
            let look = Look { placeholder: "", focused: self.focus == Focus::Field(FieldId::TerminalName), size: 13.0, invalid: false, right: 0.0, letters: Letters::Own };
            field.paint(p, place, &theme, look, Hit::Field(FieldId::TerminalName));
            self.terminals.tabs.renaming = Some((id, field));
        }
    }

    pub fn scroll_terminal_tabs(&mut self, by: f32) {
        self.terminals.tabs.scroll += by;
    }

    /// A click on a name in the list.
    pub fn press_terminal_tab(&mut self, id: u32, count: u32, mods: Mods) {
        let listed = self.terminals.listed();
        let tabs = &mut self.terminals.tabs;
        if mods.shift {
            let place = |id: Option<u32>| listed.iter().position(|i| Some(*i) == id);
            let (from, to) = (place(tabs.anchor).unwrap_or(0), place(Some(id)).unwrap_or(0));
            tabs.chosen = listed[from.min(to)..=from.max(to)].iter().copied().collect();
            tabs.focus = Some(id);
        } else if mods.ctrl {
            if tabs.chosen.is_empty() {
                tabs.chosen.extend(self.terminals.shown);
            }
            if !tabs.chosen.remove(&id) {
                tabs.chosen.insert(id);
            }
            (tabs.focus, tabs.anchor) = (Some(id), Some(id));
        } else {
            tabs.choose(id);
            self.activate_terminal(id);
        }
        let at_once = self.config.str("terminal.integrated.tabs.focusMode") == "singleClick";
        self.focus = if (count == 2 || at_once) && !mods.shift && !mods.ctrl { Focus::Terminal } else { Focus::TerminalTabs };
    }

    /// Commands while the list has the keyboard. False when `id` is not one of them.
    pub fn terminal_tabs_command(&mut self, id: &str) -> bool {
        let listed = self.terminals.listed();
        let at = self.terminals.tabs.focus.or(self.terminals.shown).and_then(|f| listed.iter().position(|i| *i == f)).unwrap_or(0);
        let go = |app: &mut App, to: usize, extend: bool| {
            let Some(id) = listed.get(to.min(listed.len().saturating_sub(1))).copied() else { return };
            app.terminals.tabs.focus = Some(id);
            if extend {
                app.terminals.tabs.chosen.insert(id);
            }
        };
        match id {
            "list.focusDown" => go(self, at + 1, false),
            "list.focusUp" => go(self, at.saturating_sub(1), false),
            "list.expandSelectionDown" => go(self, at + 1, true),
            "list.expandSelectionUp" => go(self, at.saturating_sub(1), true),
            "list.focusFirst" | "list.focusPageUp" => go(self, 0, false),
            "list.focusLast" | "list.focusPageDown" => go(self, listed.len(), false),
            "list.selectAll" => self.terminals.tabs.chosen = listed.iter().copied().collect(),
            "list.clear" => {
                self.terminals.tabs.chosen.clear();
                self.terminals.tabs.focus = self.terminals.shown;
            }
            "list.select" | "list.selectAndPreserveFocus" => {
                if let Some(chosen) = listed.get(at).copied() {
                    self.terminals.tabs.choose(chosen);
                    self.activate_terminal(chosen);
                    if id == "list.select" {
                        self.focus = Focus::Terminal;
                    }
                }
            }
            "list.toggleSelection" => {
                if let Some(id) = listed.get(at)
                    && !self.terminals.tabs.chosen.remove(id)
                {
                    self.terminals.tabs.chosen.insert(*id);
                }
            }
            _ => return false,
        }
        true
    }

    /// Lets a terminal be renamed where its name stands, or asks for the name where it does not.
    pub(super) fn rename_terminal(&mut self, id: u32, in_place: bool) {
        let Some(terminal) = self.terminals.get(id) else { return };
        let label = self.terminal_label(terminal);
        if in_place && self.terminals.tabs.shown && self.tabs_width() >= WIDE {
            let mut field = Field::default();
            field.set(&label);
            field.select_all();
            self.terminals.tabs.focus = Some(id);
            self.terminals.tabs.renaming = Some((id, field));
            self.focus = Focus::Field(FieldId::TerminalName);
            return;
        }
        self.prompt("Enter terminal name", &label, |_, _| None, move |app, name| app.name_terminal(id, name));
    }

    pub(super) fn name_terminal(&mut self, id: u32, name: &str) {
        if let Some(terminal) = self.terminals.get_mut(id) {
            terminal.name = (!name.trim().is_empty()).then(|| name.trim().to_string());
        }
    }

    /// The new name is typed, or not wanted.
    pub fn finish_terminal_name(&mut self, take: bool) {
        if let Some((id, field)) = self.terminals.tabs.renaming.take()
            && take
        {
            for id in if self.terminals.tabs.chosen.contains(&id) { self.terminals.meant() } else { vec![id] } {
                self.name_terminal(id, field.text());
            }
        }
        self.focus = Focus::TerminalTabs;
    }

    pub fn terminal_name_key(&mut self, event: &KeyEvent) -> bool {
        match event.key {
            Key::Enter => self.finish_terminal_name(true),
            Key::Escape => self.finish_terminal_name(false),
            _ => return false,
        }
        true
    }

    // Moving them about.

    /// The mouse goes on with a name from the list, or that in the title of the panel.
    pub fn drag_terminal_tab(&mut self, id: u32) {
        let (x, y) = self.mouse;
        let target = match self.hit_at(x, y) {
            Some(Hit::TerminalTab(on)) => Some(Target::Row(Some(on))),
            Some(Hit::TerminalAction(0, "tabs")) => Some(Target::Row(None)),
            Some(Hit::Terminal(on)) if !self.terminals.in_editor(on) => self.terminals.get(on).map(|t| {
                let upright = matches!(self.panel_side(), crate::workbench::groups::Side::Left | crate::workbench::groups::Side::Right);
                let after = if upright { y > t.place.y + t.place.h / 2.0 } else { x > t.place.x + t.place.w / 2.0 };
                Target::Side(on, after)
            }),
            _ => None,
        };
        self.terminals.tabs.target = target.filter(|t| !matches!(t, Target::Row(Some(on)) if *on == id));
    }

    /// The terminal the mouse holds: by its name in the panel, or by its tab among the editors.
    pub fn terminal_in_hand(&self, hit: &Hit) -> Option<u32> {
        match hit {
            Hit::TerminalTab(id) | Hit::TerminalAction(id, "title") => Some(*id),
            Hit::Tab(group, index) => match self.groups.iter().find(|g| g.id == *group)?.tabs.get(*index)?.content {
                Content::Terminal(id) => Some(id),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn drop_terminal_tab(&mut self, id: u32) {
        let Some(target) = self.terminals.tabs.target.take() else { return };
        let ids = self.terminals.held(id);
        ids.iter().for_each(|id| self.take_from_editors(*id));
        match target {
            Target::Row(before) => {
                // Whole groups move, unless parts of one were chosen.
                for id in ids {
                    let Some(group) = self.terminals.group_of(id) else { continue };
                    let moved = self.terminals.groups.remove(group);
                    let at = before.and_then(|b| self.terminals.group_of(b)).map_or(self.terminals.groups.len(), |to| if to >= group { to + 1 } else { to });
                    self.terminals.groups.insert(at.min(self.terminals.groups.len()), moved);
                }
            }
            Target::Side(on, after) => {
                for id in ids.into_iter().filter(|id| *id != on) {
                    self.terminals.groups.iter_mut().for_each(|g| g.retain(|i| *i != id));
                    self.terminals.groups.retain(|g| !g.is_empty());
                    if let Some(group) = self.terminals.group_of(on) {
                        let at = self.terminals.groups[group].iter().position(|i| *i == on).unwrap_or(0) + usize::from(after);
                        self.terminals.groups[group].insert(at, id);
                        self.terminals.groups[group].clone().into_iter().for_each(|i| self.terminals.get_mut(i).into_iter().for_each(|t| t.share = 1.0));
                    }
                    self.activate_terminal(id);
                }
                self.focus = Focus::Terminal;
            }
        }
    }

    /// Goes on with the line between two terminals, or that of the list.
    pub fn drag_terminal_sash(&mut self, id: u32, by: (f32, f32)) {
        if id == 0 {
            let left = self.config.str("terminal.integrated.tabs.location") == "left";
            let width = self.tabs_width() + if left { by.0 } else { -by.0 };
            self.terminals.tabs.width = Some(width.clamp(NARROW, MOST));
            return;
        }
        let Some(group) = self.terminals.group_of(id).map(|g| self.terminals.groups[g].clone()) else { return };
        let upright = matches!(self.panel_side(), crate::workbench::groups::Side::Left | crate::workbench::groups::Side::Right);
        let Some(next) = group.iter().position(|i| *i == id).and_then(|at| group.get(at + 1)).copied() else { return };
        let size = |id: u32| self.terminals.get(id).map_or(1.0, |t| if upright { t.place.h } else { t.place.w + super::paint::GUTTER + super::paint::RULER });
        let total: f32 = group.iter().map(|i| size(*i)).sum();
        let shares: f32 = group.iter().filter_map(|i| self.terminals.get(*i)).map(|t| t.share).sum();
        let step = if upright { by.1 } else { by.0 } / total.max(1.0) * shares;
        let least = 80.0 / total.max(1.0) * shares;
        let (Some(one), Some(two)) = (self.terminals.get(id).map(|t| t.share), self.terminals.get(next).map(|t| t.share)) else { return };
        let step = step.clamp((least - one).min(0.0), (two - least).max(0.0));
        self.terminals.get_mut(id).into_iter().for_each(|t| t.share = one + step);
        self.terminals.get_mut(next).into_iter().for_each(|t| t.share = two - step);
    }

    /// The width of the list is set: too narrow for names is narrow altogether.
    pub fn drop_terminal_sash(&mut self, id: u32) {
        if id == 0 && let Some(width) = &mut self.terminals.tabs.width {
            if *width < (NARROW + WIDE) / 2.0 {
                *width = NARROW;
            } else {
                *width = width.max(WIDE);
            }
        }
    }

    /// Twice on the line of the list makes it as wide as its names need, or narrow again.
    pub fn fit_terminal_tabs(&mut self) {
        let usual = self.terminals.tabs.width.is_none_or(|w| w <= NARROW);
        self.terminals.tabs.width = if usual { None } else { Some(NARROW) };
    }

    // Commands.

    pub(super) fn pick_terminal_color(&mut self, ids: Vec<u32>) {
        let set = |tint: Option<String>| {
            let ids = ids.clone();
            move |app: &mut App| {
                for id in &ids {
                    if let Some(terminal) = app.terminals.get_mut(*id) {
                        terminal.tint.clone_from(&tint);
                    }
                }
            }
        };
        let mut items = Vec::new();
        for name in ["Black", "Red", "Green", "Yellow", "Blue", "Magenta", "Cyan", "White"] {
            let key = format!("terminal.ansi{name}");
            let color = self.color(&key);
            items.push(Item { icon: Some((codicon("circle-filled"), Some(color))), ..Item::new(name, set(Some(key.clone()))).describe(key) });
        }
        items.push(Item::new("Reset to default", set(None)).heading(""));
        self.pick("Select a color for the terminal", items);
    }

    pub(super) fn pick_terminal_icon(&mut self, ids: Vec<u32>) {
        let items = crate::gfx::icons::names()
            .map(|name| {
                let ids = ids.clone();
                Item::new(name, move |app: &mut App| {
                    for id in &ids {
                        if let Some(terminal) = app.terminals.get_mut(*id) {
                            terminal.sign = Some(name);
                        }
                    }
                })
                .icon(name)
            })
            .collect();
        self.pick("Select an icon for the terminal", items);
    }

    /// Puts terminals beside each other: those chosen in the list, or one that is asked for.
    pub(super) fn join_terminals(&mut self) {
        let Some(active) = self.terminals.shown else { return };
        let meant = self.terminals.meant();
        if meant.len() > 1 {
            let first = meant[0];
            meant[1..].iter().for_each(|id| self.terminals.join(first, *id));
            return self.activate_terminal(first);
        }
        let others: Vec<u32> = self.terminals.listed().into_iter().filter(|id| self.terminals.group_of(*id) != self.terminals.group_of(active)).collect();
        if others.is_empty() {
            return self.warn("Insufficient terminals for the join action");
        }
        let items = others
            .into_iter()
            .filter_map(|id| {
                let terminal = self.terminals.get(id)?;
                Some(Item::new(self.terminal_label(terminal), move |app: &mut App| app.terminals.join(active, id)).icon(terminal.icon()))
            })
            .collect();
        self.pick("Select a terminal to join", items);
    }

    /// Gives every one of a group a place of its own again.
    pub(super) fn unsplit_terminals(&mut self, id: u32) {
        let Some(at) = self.terminals.group_of(id).filter(|g| self.terminals.groups[*g].len() > 1) else { return };
        let group = std::mem::take(&mut self.terminals.groups[at]);
        self.terminals.groups.splice(at..=at, group.into_iter().map(|id| vec![id]));
    }

    /// The terminals there are, and an offer to make another.
    pub fn terminal_items(&self) -> Vec<Item> {
        let mut items: Vec<Item> = Vec::new();
        for (group, ids) in self.terminals.groups.iter().enumerate() {
            for (index, id) in ids.iter().enumerate() {
                let Some(terminal) = self.terminals.get(*id) else { continue };
                let id = *id;
                let label = if ids.len() > 1 { format!("{}.{}", group + 1, index + 1) } else { (group + 1).to_string() };
                let (name, more) = self.terminal_names(terminal);
                let item = Item::new(format!("{label}: {name}"), move |app: &mut App| {
                    app.activate_terminal(id);
                    app.show_terminal(true);
                });
                items.push(item.describe(more).icon(terminal.icon()).button("gear", "Rename Terminal", move |app| app.rename_terminal(id, false)).button("trash", "Kill Terminal", move |app| app.close_terminal(id)));
            }
        }
        for terminal in self.terminals.all.iter().filter(|t| self.terminals.in_editor(t.id)) {
            let id = terminal.id;
            items.push(Item::new(self.terminal_label(terminal), move |app: &mut App| app.show_terminal_tab(id, true)).icon(terminal.icon()));
        }
        let mut last = Item::new("Create New Terminal", |app| app.run("workbench.action.terminal.new"));
        if !items.is_empty() {
            last = last.heading("");
        }
        items.push(last);
        let mut other = Item::new("Create New Terminal With Profile...", |app| app.run("workbench.action.terminal.newWithProfile"));
        other.always = false;
        items.push(other);
        items
    }

    pub fn split_terminal(&mut self, id: u32) {
        let folder = match self.config.str("terminal.integrated.splitCwd") {
            "workspaceRoot" => None,
            "initial" => self.terminals.get(id).map(|t| t.began.clone()),
            _ => self.terminals.get(id).and_then(Terminal::folder),
        };
        let again = self.terminals.get(id).map(|t| t.again.clone()).filter(|a| a.shell).unwrap_or_default();
        let spot = if self.terminals.in_editor(id) { Spot::Editor } else { Spot::Beside(id) };
        let new = self.new_terminal(super::Launch { folder, program: again.program, env: again.env, shell: again.shell, ..Default::default() }, spot);
        match (spot, new) {
            (Spot::Editor, Some(new)) => self.open_terminal_tab(new, Show { beside: true, ..Show::default() }),
            _ => self.show_terminal(true),
        }
    }

    /// A button beside a name in the list, or one of its lines was pressed.
    pub fn terminal_action(&mut self, id: u32, action: &str) {
        match action {
            "split" => self.split_terminal(id),
            "kill" => {
                let ids = if self.terminals.tabs.chosen.contains(&id) { self.terminals.meant() } else { vec![id] };
                self.close_terminals(ids);
            }
            "tabs" => self.focus = Focus::TerminalTabs,
            _ => {}
        }
    }
}
