//! What the program has to say: boxes in the corner that go away by themselves, and behind the
//! bell the list that keeps them.

use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::json;

use super::popups::{Entry, Menu, severity_icon, wrap_at};
use super::quick::{Action, Item};
use super::{App, Area, Focus, Hit};
use crate::gfx::{Ink, Painter, Pointer, Rect, icons::codicon};

pub struct Notification {
    pub id: u64,
    pub severity: &'static str,
    message: Text,
    /// Who says it, such as an extension.
    pub source: String,
    pub buttons: Vec<(String, Action)>,
    /// What else can be done, in the menu of the gear.
    pub others: Vec<(String, Action)>,
    /// Shown whole, with its buttons.
    expanded: bool,
    /// Until when it is in the corner, if it is.
    corner: Option<Instant>,
    /// Stays in the corner until it is taken away.
    lasting: bool,
    /// How far along something is, `Some(None)` when nobody knows.
    pub progress: Option<Option<f32>>,
}

/// A line of text with links in it.
struct Text {
    plain: String,
    links: Vec<(Range<usize>, Rc<str>)>,
}

impl Text {
    /// Takes `[label](address)` for a link.
    fn read(message: &str) -> Text {
        let line = message.replace("\r\n", " ").replace(['\n', '\r'], " ");
        let mut rest: String = line.trim().chars().take(1000).collect();
        if line.trim().chars().count() > 1000 {
            rest.push_str("...");
        }
        let mut out = Text { plain: String::new(), links: Vec::new() };
        let mut rest = rest.as_str();
        while let Some(open) = rest.find('[') {
            let found = rest[open..].find("](").and_then(|n| {
                let middle = open + n;
                let close = middle + rest[middle..].find(')')?;
                let address = rest[middle + 2..close].split(' ').next().unwrap_or_default();
                let known = ["http://", "https://", "command:", "file:"].iter().any(|s| address.starts_with(s));
                (known && middle > open + 1).then_some((&rest[open + 1..middle], address, close + 1))
            });
            match found {
                Some((label, address, end)) => {
                    out.plain.push_str(&rest[..open]);
                    let from = out.plain.len();
                    out.plain.push_str(label);
                    out.links.push((from..out.plain.len(), address.into()));
                    rest = &rest[end..];
                }
                None => {
                    out.plain.push_str(&rest[..=open]);
                    rest = &rest[open + 1..];
                }
            }
        }
        out.plain.push_str(rest);
        out
    }
}

/// All that was said and not taken away yet, the latest first.
#[derive(Default)]
pub struct Notifications {
    pub list: Vec<Notification>,
    /// The list behind the bell is shown.
    pub center: bool,
    /// The one that has the focus, and which of its buttons.
    focus: Option<(u64, Option<usize>)>,
    /// How many came since the list was last looked at.
    unread: usize,
    /// Nothing but errors comes to the corner.
    pub quiet: bool,
    /// Those of whom nothing but errors is wanted.
    pub muted: Vec<String>,
    /// Everyone who ever said something.
    sources: Vec<String>,
    scroll: f32,
}

impl Notifications {
    fn get(&self, id: u64) -> Option<usize> {
        self.list.iter().position(|n| n.id == id)
    }

    /// Those in the corner, the lowest first.
    fn corner(&self) -> Vec<usize> {
        (0..self.list.len()).filter(|i| self.list[*i].corner.is_some()).take(3).collect()
    }

    pub fn in_corner(&self) -> bool {
        !self.center && self.list.iter().any(|n| n.corner.is_some())
    }

    fn hide_corner(&mut self) {
        self.list.iter_mut().for_each(|n| n.corner = None);
    }

    pub fn bell(&self) -> (&'static str, String) {
        let dot = self.unread > 0 || !self.center && !self.in_corner() && self.list.iter().any(|n| n.progress.is_some());
        let icon = match (self.quiet, dot) {
            (false, false) => "bell",
            (false, true) => "bell-dot",
            (true, false) => "bell-slash",
            (true, true) => "bell-slash-dot",
        };
        let working = if self.center || self.in_corner() { 0 } else { self.list.iter().filter(|n| n.progress.is_some()).count() };
        let tooltip = if self.quiet {
            "Do Not Disturb Mode is Enabled".to_string()
        } else if self.center {
            "Hide Notifications".into()
        } else if self.list.is_empty() {
            "No Notifications".into()
        } else {
            let new = match self.unread {
                0 => "No New Notifications".to_string(),
                1 => "1 New Notification".into(),
                n => format!("{n} New Notifications"),
            };
            if working > 0 { format!("{new} ({working} in progress)") } else { new }
        };
        (icon, tooltip)
    }
}

const WIDTH: f32 = 450.0;
const ROW: f32 = 42.0;
const LINE: f32 = 22.0;
const HEAD: f32 = 35.0;

/// How a notification is laid out: its lines, how many buttons are at their right, and how high it is.
struct Shape {
    lines: Vec<Range<usize>>,
    tools: Vec<Tool>,
    height: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tool {
    More,
    Expand,
    Collapse,
    Clear,
}

impl App {
    /// Says something in the corner. The buttons are offers of what to do about it.
    pub fn notify(&mut self, severity: &'static str, message: &str, buttons: Vec<(&str, Action)>) -> u64 {
        self.notify_from("", severity, message, buttons)
    }

    pub fn notify_from(&mut self, source: &str, severity: &'static str, message: &str, buttons: Vec<(&str, Action)>) -> u64 {
        let id = u64::from(self.next_id());
        let message = Text::read(message);
        let all = &mut self.notifications;
        // Said again, it takes the place of the first time.
        let before = all.list.len();
        all.list.retain(|n| n.message.plain != message.plain || n.severity != severity || n.source != source || n.buttons.len() != buttons.len());
        all.unread = all.unread.saturating_sub(before - all.list.len());
        if !source.is_empty() && !all.sources.iter().any(|s| s == source) {
            all.sources.push(source.to_string());
        }
        let wait = match severity {
            "error" => 15,
            "warning" => 12,
            _ => 10,
        };
        let silent = severity != "error" && (all.quiet || all.muted.iter().any(|m| m == source));
        let lasting = severity == "error" && !buttons.is_empty();
        let notification = Notification {
            id,
            severity,
            message,
            source: source.to_string(),
            expanded: !buttons.is_empty(),
            buttons: buttons.into_iter().map(|(label, action)| (label.to_string(), action)).collect(),
            others: Vec::new(),
            corner: (!silent && !all.center).then(|| Instant::now() + Duration::from_secs(wait)),
            lasting,
            progress: None,
        };
        all.list.insert(0, notification);
        all.list.truncate(100);
        if !all.center {
            all.unread += 1;
        }
        id
    }

    /// Adds what is offered in the menu of the gear, for what is rarely wanted.
    pub fn offer_also(&mut self, id: u64, label: &str, action: Action) {
        if let Some(at) = self.notifications.get(id) {
            self.notifications.list[at].others.push((label.to_string(), action));
        }
    }

    /// Said without showing in the corner: it waits among the notifications.
    pub fn notify_quietly(&mut self, message: &str, buttons: Vec<(&str, Action)>) {
        let id = self.notify("info", message, buttons);
        if let Some(at) = self.notifications.get(id) {
            self.notifications.list[at].corner = None;
        }
    }

    pub fn inform(&mut self, message: &str) {
        self.notify("info", message, Vec::new());
    }

    pub fn warn(&mut self, message: &str) {
        self.notify("warning", message, Vec::new());
    }

    pub fn error(&mut self, message: &str) {
        self.notify("error", message, Vec::new());
    }

    pub fn dismiss(&mut self, id: u64) {
        let Some(at) = self.notifications.get(id) else { return };
        let corner = self.notifications.corner();
        self.notifications.list.remove(at);
        let all = &mut self.notifications;
        if !all.center {
            all.unread = all.unread.saturating_sub(1);
        }
        if all.list.is_empty() {
            all.center = false;
        }
        if all.focus.is_some_and(|(focus, _)| focus == id) {
            // The one that takes its place, or the one before it, has the focus next.
            let left: Vec<usize> = if all.center { (0..all.list.len()).collect() } else { all.corner() };
            let place = if all.center { at } else { corner.iter().position(|i| *i == at).unwrap_or(0) };
            all.focus = left.get(place).or(left.last()).map(|i| (all.list[*i].id, None));
            if all.focus.is_none() && self.focus == Focus::Notifications {
                self.focus_editor();
            }
        }
    }

    /// Shows how far along something is, or that nobody knows.
    pub fn set_progress(&mut self, id: u64, progress: Option<Option<f32>>) {
        if let Some(at) = self.notifications.get(id) {
            self.notifications.list[at].progress = progress;
        }
    }

    pub fn notification_button(&mut self, id: u64, index: usize) {
        let Some(at) = self.notifications.get(id) else { return };
        let action = self.notifications.list[at].buttons.get(index).map(|(_, action)| action.clone());
        self.dismiss(id);
        if let Some(action) = action {
            action(self);
        }
    }

    /// Shows it whole, or only its beginning. `None` changes from one to the other.
    fn expand_notification(&mut self, id: u64, on: Option<bool>) {
        let Some(at) = self.notifications.get(id) else { return };
        let one = &mut self.notifications.list[at];
        // Buttons are never hidden.
        if one.buttons.is_empty() {
            one.expanded = on.unwrap_or(!one.expanded);
        }
    }

    pub fn show_notifications(&mut self) {
        let all = &mut self.notifications;
        all.hide_corner();
        all.unread = 0;
        all.scroll = 0.0;
        all.center = true;
        all.focus = all.list.first().map(|n| (n.id, None));
        self.focus = Focus::Notifications;
    }

    pub fn hide_notifications(&mut self) {
        self.notifications.center = false;
        self.notifications.unread = 0;
        self.notifications.focus = None;
        if self.focus == Focus::Notifications {
            self.focus_editor();
        }
    }

    pub fn toggle_notifications(&mut self) {
        if self.notifications.center { self.hide_notifications() } else { self.show_notifications() }
    }

    fn mute(&mut self, source: &str) {
        let muted = &mut self.notifications.muted;
        match muted.iter().position(|m| m == source) {
            Some(at) => drop(muted.remove(at)),
            None => muted.push(source.to_string()),
        }
        let muted = json!(self.notifications.muted);
        self.remember("notifications.muted", muted);
    }

    fn set_quiet(&mut self, on: bool) {
        self.notifications.quiet = on;
        if on {
            self.notifications.hide_corner();
            self.hide_notifications();
        }
        self.remember("notifications.doNotDisturbMode", json!(on));
    }

    /// Moves the focus among those that are shown.
    fn step_notification(&mut self, by: isize) {
        let all = &mut self.notifications;
        let shown: Vec<usize> = if all.center { (0..all.list.len()).collect() } else { all.corner() };
        if shown.is_empty() {
            return;
        }
        let now = all.focus.and_then(|(id, _)| shown.iter().position(|i| all.list[*i].id == id));
        // In the corner the latest is the lowest.
        let by = if all.center { by } else { by.saturating_neg() };
        let last = shown.len() as isize - 1;
        let next = match (now, by) {
            (None, _) => 0,
            (Some(at), 1 | -1) => (at as isize + by).clamp(0, last),
            (_, by) => if by < 0 { 0 } else { last },
        };
        all.focus = Some((all.list[shown[next as usize]].id, None));
    }

    /// A command for the notifications. False when `id` is not one.
    pub fn notification_command(&mut self, id: &str) -> bool {
        let focused = self.notifications.focus.map(|(id, _)| id).filter(|_| self.focus == Focus::Notifications);
        match id {
            "notifications.showList" => self.show_notifications(),
            "notifications.hideList" => self.hide_notifications(),
            "notifications.toggleList" => self.toggle_notifications(),
            "notifications.clearAll" => {
                let ids: Vec<u64> = self.notifications.list.iter().filter(|n| n.progress.is_none()).map(|n| n.id).collect();
                ids.into_iter().for_each(|id| self.dismiss(id));
                self.hide_notifications();
            }
            "notifications.hideToasts" => {
                self.notifications.hide_corner();
                if self.focus == Focus::Notifications {
                    self.focus_editor();
                }
            }
            "notifications.focusToasts" => {
                if let Some(first) = self.notifications.corner().first() {
                    self.notifications.focus = Some((self.notifications.list[*first].id, None));
                    self.focus = Focus::Notifications;
                }
            }
            "notifications.focusNextToast" | "list.focusDown" if focused.is_some() => self.step_notification(1),
            "notifications.focusPreviousToast" | "list.focusUp" if focused.is_some() => self.step_notification(-1),
            "notifications.focusFirstToast" | "list.focusFirst" | "list.focusPageUp" if focused.is_some() => self.step_notification(-100),
            "notifications.focusLastToast" | "list.focusLast" | "list.focusPageDown" if focused.is_some() => self.step_notification(100),
            "notification.clear" => {
                if let Some(id) = focused {
                    self.dismiss(id);
                }
            }
            "notification.expand" | "notification.collapse" => {
                if let Some(one) = focused {
                    self.expand_notification(one, Some(id == "notification.expand"));
                }
            }
            "notification.toggle" => match self.notifications.focus {
                Some((one, Some(button))) => self.notification_button(one, button),
                Some((one, None)) => self.expand_notification(one, None),
                None => {}
            },
            "notification.acceptPrimaryAction" => {
                if let Some(one) = focused.or(self.notifications.list.first().map(|n| n.id)) {
                    self.notification_button(one, 0);
                }
            }
            "notifications.toggleDoNotDisturbMode" => self.set_quiet(!self.notifications.quiet),
            "notifications.toggleDoNotDisturbModeBySource" => self.pick_muted(),
            "workbench.action.setNotificationsPosition.bottomRight" => self.write_setting("workbench.notifications.position", json!("bottom-right")),
            "workbench.action.setNotificationsPosition.bottomLeft" => self.write_setting("workbench.notifications.position", json!("bottom-left")),
            "workbench.action.setNotificationsPosition.topRight" => self.write_setting("workbench.notifications.position", json!("top-right")),
            _ => return false,
        }
        true
    }

    /// Tab goes through the buttons of the one in focus.
    pub fn notification_tab(&mut self, back: bool) {
        let Some((id, button)) = self.notifications.focus else { return };
        let count = self.notifications.get(id).map_or(0, |at| self.notifications.list[at].buttons.len());
        let next = match (button, back) {
            (None, false) => (count > 0).then_some(0),
            (None, true) => count.checked_sub(1),
            (Some(at), false) => (at + 1 < count).then_some(at + 1),
            (Some(at), true) => at.checked_sub(1),
        };
        self.notifications.focus = Some((id, next));
    }

    /// Chooses whose notifications are wanted.
    fn pick_muted(&mut self) {
        let mut names = self.notifications.sources.clone();
        names.extend(self.notifications.muted.iter().filter(|m| !self.notifications.sources.contains(m)).cloned());
        names.sort();
        let items = names
            .into_iter()
            .map(|name| {
                let on = !self.notifications.muted.contains(&name);
                let again = name.clone();
                let item = Item::new(name, move |app| {
                    app.mute(&again);
                    app.pick_muted();
                });
                if on { item.icon("check") } else { item.icon("blank") }
            })
            .collect::<Vec<_>>();
        if items.is_empty() {
            return self.status("Nobody sent a notification yet");
        }
        self.pick("Select sources to enable all notifications from", items);
    }

    pub fn press_notification(&mut self, id: u64, count: u32) {
        self.notifications.focus = Some((id, None));
        self.focus = Focus::Notifications;
        if count == 2 {
            self.expand_notification(id, None);
        }
    }

    pub fn notification_tool(&mut self, id: u64, tool: &str) {
        // Menus open below the button.
        let place = self.regions.iter().rev().find(|r| r.rect.contains(self.mouse.0, self.mouse.1)).map(|r| r.rect).unwrap_or_default();
        let at = (place.x, place.bottom());
        match tool {
            "more" => self.notification_more(id, at),
            "clear" => self.dismiss(id),
            "toggle" => self.expand_notification(id, None),
            which => self.notifications_menu(which, at),
        }
    }

    /// The menu a notification has behind its gear.
    fn notification_more(&mut self, id: u64, at: (f32, f32)) {
        let Some(index) = self.notifications.get(id) else { return };
        let source = self.notifications.list[index].source.clone();
        let muted = self.notifications.muted.contains(&source);
        let label = if muted { format!("Turn On All Notifications from '{source}'") } else { format!("Turn Off Info and Warning Notifications from '{source}'") };
        let entries = vec![Entry::action(&label, move |app| app.mute(&source))];
        self.open_menu(Menu::new(at, entries));
    }

    pub fn notification_menu(&mut self, id: u64) {
        let Some(at) = self.notifications.get(id) else { return };
        let text = self.notifications.list[at].message.plain.clone();
        let mut entries: Vec<Entry> = Vec::new();
        for (label, action) in self.notifications.list[at].others.clone() {
            entries.push(Entry::action(&label, move |app| {
                app.dismiss(id);
                action(app);
            }));
        }
        if entries.is_empty() {
            entries.push(Entry::action("Copy Text", move |app| app.clipboard.write_text(&text)));
        }
        self.open_menu(Menu::new(self.mouse, entries));
    }

    /// The menus in the head of the list.
    fn notifications_menu(&mut self, which: &str, at: (f32, f32)) {
        let entries = if which == "position" {
            let now = self.config.str("workbench.notifications.position").to_string();
            [("Bottom Right", "bottomRight", "bottom-right"), ("Bottom Left", "bottomLeft", "bottom-left"), ("Top Right", "topRight", "top-right")]
                .into_iter()
                .map(|(label, id, value)| Entry::command(self, label, &format!("workbench.action.setNotificationsPosition.{id}")).checked(now == value || now.is_empty() && value == "bottom-right"))
                .collect()
        } else {
            let label = if self.notifications.quiet { "Disable Do Not Disturb Mode" } else { "Enable Do Not Disturb Mode" };
            let mut entries = vec![Entry::command(self, label, "notifications.toggleDoNotDisturbMode").keys("")];
            let mut names = self.notifications.sources.clone();
            names.sort();
            if !names.is_empty() {
                entries.push(Entry::Separator);
            }
            for name in names.iter().take(10) {
                let on = !self.notifications.muted.contains(name);
                let source = name.clone();
                entries.push(Entry::action(name, move |app| app.mute(&source)).checked(on));
            }
            if names.len() > 10 {
                entries.push(Entry::Separator);
                entries.push(Entry::command(self, "More…", "notifications.toggleDoNotDisturbModeBySource"));
            }
            entries
        };
        self.open_menu(Menu::new(at, entries));
    }

    pub fn scroll_notifications(&mut self, by: f32) {
        self.notifications.scroll = (self.notifications.scroll + by).max(0.0);
    }

    // Drawing.

    fn notification_shape(&self, p: &Painter<Hit>, one: &Notification, width: f32, lit: bool) -> Shape {
        let ink = Ink::new(13.0, self.color("notifications.foreground"));
        let foldable = one.buttons.is_empty();
        let whole = p.measure(&one.message.plain, ink.font);
        // Room for the text beside the icon and so many buttons.
        let room = |tools: usize| width - 10.0 - 26.0 - if tools == 0 { 0.0 } else { 4.0 + 26.0 * tools as f32 };
        let mut tools = Vec::new();
        if !one.source.is_empty() || !one.others.is_empty() {
            tools.push(Tool::More);
        }
        let details = !one.source.is_empty() || !one.buttons.is_empty();
        let more_to_show = details || whole > room(tools.len() + usize::from(one.progress.is_none()));
        let expanded = one.expanded && more_to_show;
        if foldable && more_to_show {
            tools.push(if expanded { Tool::Collapse } else { Tool::Expand });
        }
        if one.progress.is_none() {
            tools.push(Tool::Clear);
        }
        if !expanded {
            // Without the mouse on it all the room is for the text.
            let lines = vec![0..one.message.plain.len()];
            return Shape { lines, tools: if lit { tools } else { Vec::new() }, height: ROW };
        }
        let lines = wrap_at(p, &one.message.plain, ink, room(tools.len()) - 4.0);
        let height = ROW + (lines.len().max(1) - 1) as f32 * LINE + if details { ROW } else { 0.0 };
        Shape { lines, tools, height }
    }

    fn paint_notification(&self, p: &mut Painter<Hit>, one: &Notification, row: Rect, shape: &Shape) {
        let color = self.color("notifications.foreground");
        let ink = Ink::new(13.0, color);
        let link = Ink::new(13.0, self.color("notificationLink.foreground"));
        p.region(row, Hit::Notification(one.id), Pointer::Default);
        let (icon, tone) = severity_icon(one.severity);
        p.icon(Rect::new(row.x + 8.0, row.y + 10.0, 20.0, LINE), codicon(icon), 18.0, self.color(tone));
        let left = row.x + 31.0;
        let tools = shape.tools.len() as f32;
        let room = row.right() - 5.0 - left - if tools > 0.0 { 4.0 + 26.0 * tools } else { 0.0 };
        for (at, line) in shape.lines.iter().enumerate() {
            let place = Rect::new(left, row.y + 10.0 + at as f32 * LINE, room, LINE);
            if shape.height == ROW && one.message.links.is_empty() {
                p.text_fit(place, &one.message.plain, ink);
                continue;
            }
            p.clipped(place, |p| {
                let mut x = left;
                let mut from = line.start;
                for (part, address) in one.message.links.iter().filter(|(part, _)| part.start < line.end && part.end > line.start) {
                    let (start, end) = (part.start.max(line.start), part.end.min(line.end));
                    x += p.text(Rect { x, ..place }, &one.message.plain[from..start], ink);
                    let wide = p.text(Rect { x, ..place }, &one.message.plain[start..end], link);
                    p.region_with(Rect::new(x, place.y, wide, LINE), Hit::Link(address.clone()), Pointer::Hand, None);
                    x += wide;
                    from = end;
                }
                p.text(Rect { x, ..place }, &one.message.plain[from..line.end], ink);
            });
        }
        let mut x = row.right() - 5.0 - 26.0 * tools;
        for tool in &shape.tools {
            let place = Rect::new(x, row.y + 10.0, 22.0, 22.0);
            let up = self.config.str("workbench.notifications.position") == "top-right";
            let (icon, tooltip) = match tool {
                Tool::More => ("gear", "More Actions..."),
                Tool::Expand => (if up { "chevron-down" } else { "chevron-up" }, "Expand Notification"),
                Tool::Collapse => (if up { "chevron-up" } else { "chevron-down" }, "Collapse Notification"),
                Tool::Clear => ("close", "Clear Notification"),
            };
            let name = match tool {
                Tool::More => "more",
                Tool::Clear => "clear",
                _ => "toggle",
            };
            let tone = if self.notifications.focus.is_some_and(|(id, _)| id == one.id) { color } else { self.color("icon.foreground") };
            self.paint_action(p, place, icon, tone, tooltip, Hit::NotificationTool(one.id, name));
            x += 26.0;
        }
        let details = shape.height - ROW - (shape.lines.len() as f32 - 1.0) * LINE;
        if details >= ROW {
            let bottom = Rect::new(row.x + 10.0, row.bottom() - 42.0, row.w - 20.0, 32.0);
            let mut right = row.right() - 10.0;
            for (at, (label, _)) in one.buttons.iter().enumerate().rev() {
                let width = Self::small_button_width(p, label, at == 0);
                let focused = self.focus == Focus::Notifications && self.notifications.focus == Some((one.id, Some(at)));
                self.paint_small_button(p, Rect::new(right - width, bottom.y + 4.0, width, 24.0), label, at == 0, focused, Hit::NotificationButton(one.id, at));
                right -= width + 10.0;
            }
            if !one.source.is_empty() {
                p.text_fit(Rect { w: (right - bottom.x).max(0.0), ..bottom }, &format!("Source: {}", one.source), Ink::new(12.0, color));
            }
        }
        if let Some(progress) = one.progress {
            let track = Rect::new(row.x, row.bottom() - 2.0, row.w, 2.0);
            match progress {
                Some(done) => p.fill(Rect { w: track.w * done.clamp(0.0, 1.0), ..track }, self.color("progressBar.background")),
                None => super::frame::paint_progress(p, track, self.started, self.color("progressBar.background")),
            }
        }
    }

    pub fn paint_notifications(&mut self, p: &mut Painter<Hit>) {
        let position = self.config.str("workbench.notifications.position").to_string();
        let width = WIDTH.min(p.size.0 - 16.0);
        let x = if position == "bottom-left" { 8.0 } else { p.size.0 - width - 8.0 };
        let top = position == "top-right";
        if self.notifications.list.iter().any(|n| n.progress == Some(None)) && (self.notifications.center || self.notifications.in_corner()) {
            self.wake_in(Duration::from_millis(50));
        }
        if self.notifications.center {
            return self.paint_notification_list(p, x, width, top);
        }
        let now = Instant::now();
        let over = match self.hit_at(self.mouse.0, self.mouse.1) {
            Some(Hit::Notification(id) | Hit::NotificationButton(id, _) | Hit::NotificationTool(id, _)) => Some(id),
            _ => None,
        };
        let focused = self.notifications.focus.map(|(id, _)| id).filter(|_| self.focus == Focus::Notifications);
        for one in &mut self.notifications.list {
            let stays = one.lasting || one.progress.is_some() || one.buttons.is_empty() && one.expanded;
            if one.corner.is_some_and(|until| until <= now) && !stays && over != Some(one.id) && focused != Some(one.id) && self.window_focused {
                one.corner = None;
            }
        }
        // More than most of the window is never covered.
        let mut left = ((p.size.1 - 57.0) * 0.618).round();
        let mut edge = if top { self.layout.title.bottom() + 8.0 } else { p.size.1 - self.layout.status.h - 8.0 };
        for index in self.notifications.corner() {
            let one = &self.notifications.list[index];
            let lit = over == Some(one.id) || focused == Some(one.id);
            let shape = self.notification_shape(p, one, width, lit);
            left -= shape.height + 10.0;
            if left < 0.0 {
                break;
            }
            let row = Rect::new(x, if top { edge } else { edge - shape.height }, width, shape.height);
            let place = row.inset(-1.0, -1.0);
            p.lifted(place, 4.0);
            p.rounded(place, 4.0, self.color("notifications.background"));
            if focused == Some(one.id) {
                p.rounded(row, 4.0, self.color("list.focusBackground"));
            } else if over == Some(one.id) {
                p.rounded(row, 4.0, self.color("list.hoverBackground"));
            }
            p.border(place, 4.0, p.hairline(), self.theme.get("notificationToast.border").or(self.theme.get("editorWidget.border")).unwrap_or(self.color("notifications.border")));
            self.paint_notification(p, one, row, &shape);
            edge = if top { edge + shape.height + 10.0 } else { edge - shape.height - 10.0 };
        }
        if let Some(next) = self.notifications.list.iter().filter_map(|n| n.corner).min() {
            self.wake_in(next.saturating_duration_since(now).max(Duration::from_millis(250)));
        }
    }

    /// The list behind the bell.
    fn paint_notification_list(&mut self, p: &mut Painter<Hit>, x: f32, width: f32, top: bool) {
        let focused = self.focus == Focus::Notifications;
        let over = match self.hit_at(self.mouse.0, self.mouse.1) {
            Some(Hit::Notification(id) | Hit::NotificationButton(id, _) | Hit::NotificationTool(id, _)) => Some(id),
            _ => None,
        };
        let current = self.notifications.focus.map(|(id, _)| id);
        let shapes: Vec<Shape> = self.notifications.list.iter().map(|one| self.notification_shape(p, one, width, over == Some(one.id) || focused)).collect();
        let content: f32 = shapes.iter().map(|s| s.height).sum();
        let room = (p.size.1 - self.layout.title.h - self.layout.status.h - 24.0).min(400.0);
        let height = content.min(room);
        self.notifications.scroll = self.notifications.scroll.clamp(0.0, (content - height).max(0.0));
        if focused && let Some(at) = current.and_then(|id| self.notifications.get(id)) {
            // The one in focus is always in sight.
            let from: f32 = shapes[..at].iter().map(|s| s.height).sum();
            let scroll = self.notifications.scroll;
            if self.notifications.focus != self.notifications_seen {
                self.notifications.scroll = scroll.min(from).max(from + shapes[at].height - height);
            }
        }
        self.notifications_seen = self.notifications.focus;
        // A beak on the bar points at the bell.
        if !top && let Some((bell, _)) = self.status_places.iter().find(|(_, name)| *name == "Notifications") {
            let (middle, edge) = (bell.x + bell.w / 2.0, self.theme.get("statusBar.border").unwrap_or(self.color("statusBar.background")));
            for row in 0..5 {
                let half = 5.0 - row as f32;
                p.fill(Rect::new(middle - half, self.layout.status.y - 1.0 - row as f32, 2.0 * half, 1.0), edge);
            }
        }
        let whole = HEAD + height;
        let y = if top { self.layout.title.bottom() + 8.0 } else { p.size.1 - self.layout.status.h - 8.0 - whole };
        let place = Rect::new(x - 1.0, y - 1.0, width + 2.0, whole + 2.0);
        p.lifted(place, 4.0);
        p.rounded(place, 4.0, self.color("notifications.background"));
        p.region(place, Hit::Scroll(Area::Notifications), Pointer::Default);
        let empty = self.notifications.list.is_empty();
        let ink = Ink::new(11.0, self.theme.get("notificationCenterHeader.foreground").unwrap_or(self.color("foreground")));
        p.text(Rect::new(x + 8.0, y, width, HEAD), if empty { "NO NEW NOTIFICATIONS" } else { "NOTIFICATIONS" }, ink);
        let tone = self.color("icon.foreground");
        let tools = [
            ("clear-all", "Clear All Notifications", Hit::command("notifications.clearAll")),
            ("bell-slash", "Configure Do Not Disturb...", Hit::NotificationTool(0, "quiet")),
            ("arrow-swap", "Configure Notifications Position...", Hit::NotificationTool(0, "position")),
            (if top { "chevron-up" } else { "chevron-down" }, "Hide Notifications", Hit::command("notifications.hideList")),
        ];
        for (at, (icon, tooltip, hit)) in tools.into_iter().enumerate() {
            let button = Rect::new(x + width - 5.0 - 26.0 * (4 - at) as f32, y + 6.5, 22.0, 22.0);
            let off = at == 0 && empty;
            let tooltip = if at == 3 { self.hint(tooltip, "notifications.hideList") } else { tooltip.to_string() };
            self.paint_action(p, button, icon, if off { tone.alpha(tone.a * 0.4) } else { tone }, &tooltip, if off { Hit::Nothing } else { hit });
        }
        let view = Rect::new(x, y + HEAD, width, height);
        let scroll = self.notifications.scroll;
        let count = shapes.len();
        p.clipped(view, |p| {
            let mut from = view.y - scroll;
            for (at, (one, shape)) in self.notifications.list.iter().zip(&shapes).enumerate() {
                let row = Rect::new(x, from, width, shape.height);
                from += shape.height;
                if row.bottom() < view.y || row.y > view.bottom() {
                    continue;
                }
                if focused && current == Some(one.id) {
                    p.fill(row, self.color("list.focusBackground"));
                } else if over == Some(one.id) {
                    p.fill(row, self.color("list.hoverBackground"));
                }
                self.paint_notification(p, one, row, shape);
                if at + 1 < count {
                    p.hline(row.x, row.bottom() - p.hairline(), row.w, self.color("notifications.border"));
                }
                if focused && current == Some(one.id) {
                    p.border(row, 0.0, p.hairline(), self.color("focusBorder"));
                }
            }
        });
        p.border(place, 4.0, p.hairline(), self.theme.get("notificationCenter.border").or(self.theme.get("editorWidget.border")).unwrap_or(self.color("notifications.border")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_found_in_messages() {
        let text = Text::read("See [the log](command:git.showOutput) or\n[a page](https://example.org \"title\") now [x] [y](z)");
        assert_eq!(text.plain, "See the log or a page now [x] [y](z)");
        let links: Vec<(&str, &str)> = text.links.iter().map(|(part, address)| (&text.plain[part.clone()], &**address)).collect();
        assert_eq!(links, [("the log", "command:git.showOutput"), ("a page", "https://example.org")]);
    }

    fn one(id: u64) -> Notification {
        Notification { id, severity: "info", message: Text::read("Hello"), source: String::new(), buttons: Vec::new(), others: Vec::new(), expanded: false, corner: Some(Instant::now()), lasting: false, progress: None }
    }

    #[test]
    fn the_bell_tells_what_is_new() {
        let mut all = Notifications::default();
        assert_eq!(all.bell(), ("bell", "No Notifications".to_string()));
        all.list = vec![one(1), one(2)];
        all.unread = 2;
        assert_eq!(all.bell(), ("bell-dot", "2 New Notifications".to_string()));
        all.unread = 0;
        assert_eq!(all.bell(), ("bell", "No New Notifications".to_string()));
        all.hide_corner();
        all.list[0].progress = Some(None);
        assert_eq!(all.bell(), ("bell-dot", "No New Notifications (1 in progress)".to_string()));
        all.quiet = true;
        assert_eq!(all.bell().0, "bell-slash-dot");
    }

    #[test]
    fn no_more_than_three_are_in_the_corner() {
        let all = Notifications { list: (0..5).map(one).collect(), ..Default::default() };
        assert_eq!(all.corner(), vec![0, 1, 2]);
    }
}
