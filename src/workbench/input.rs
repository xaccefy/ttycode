//! What keys and the mouse do.

use std::time::{Duration, Instant};

use serde_json::json;

use super::field::Outcome;
use super::groups::{Group, GroupId};
use super::list::Bar;
use super::panel::{OUTPUT, Output};
use super::parts::Part;
use super::{App, Area, FieldId, Focus, Hit, Viewlet, code};
use crate::editor::View;
use crate::editor::edit::Editor;
use crate::keys::{Resolved, Stroke, chord_label};
use crate::term::input::{Button, Event, Key, KeyEvent, MouseEvent, MouseKind};
use crate::text::{Selection, Selections, words};

/// A mouse button held down.
#[derive(Debug, Clone)]
pub struct Press {
    pub hit: Hit,
    pub at: (f32, f32),
    pub dragging: bool,
    /// How far down the slider a scrollbar was taken hold of, or the size a part had.
    pub offset: f32,
    /// What was selected first, for selecting on by words or lines.
    pub first: std::ops::Range<usize>,
    pub count: u32,
    pub alt: bool,
    /// The keys held when it went down.
    pub mods: crate::term::input::Mods,
    /// How high the sections of the side bar were.
    pub sizes: Vec<f32>,
}

impl Press {
    fn new(hit: Hit, at: (f32, f32), count: u32, mods: crate::term::input::Mods) -> Press {
        Press { hit, at, dragging: false, offset: 0.0, first: 0..0, count, alt: mods.alt, mods, sizes: Vec::new() }
    }
}

/// Counts clicks that follow each other in one place.
#[derive(Debug, Default)]
pub struct Clicks {
    last: Option<(Instant, (f32, f32))>,
    count: u32,
}

impl Clicks {
    fn click(&mut self, at: (f32, f32)) -> u32 {
        let near = self.last.is_some_and(|(time, place)| time.elapsed() < Duration::from_millis(450) && (place.0 - at.0).abs() < 4.0 && (place.1 - at.1).abs() < 4.0);
        self.count = if near { self.count % 4 + 1 } else { 1 };
        self.last = Some((Instant::now(), at));
        self.count
    }
}

/// The view code is shown through: that of a group, or of the output.
pub fn view_in<'a>(groups: &'a mut [Group], output: &'a mut Output, id: GroupId) -> Option<&'a mut View> {
    if id == OUTPUT {
        return output.view.as_mut();
    }
    groups.iter_mut().find(|g| g.id == id)?.tab_mut()?.view_mut()
}

impl App {
    pub fn event(&mut self, event: Event) {
        if self.onboard.is_some() {
            return self.onboard_event(event);
        }
        // Whatever else is done is done where things are.
        if matches!(event, Event::Key(_) | Event::Paste(_)) || matches!(event, Event::Mouse(m) if matches!(m.kind, MouseKind::Press(_))) {
            self.glide = None;
        }
        match event {
            Event::Key(key) => self.key(key),
            Event::Mouse(mouse) => self.mouse_event(mouse),
            Event::Paste(text) => self.paste_text(&text),
            Event::Focus(focused) => {
                self.window_focused = focused;
                if !focused {
                    self.mouse = (-1.0, -1.0);
                    self.chord.clear();
                    if matches!(self.config.str("files.autoSave"), "onWindowChange" | "onFocusChange") {
                        self.save_all(false);
                    }
                } else {
                    self.look_for_changes();
                    self.refresh_git();
                }
            }
            _ => {}
        }
        self.leave_naming();
    }

    // The keyboard.

    pub fn key(&mut self, event: KeyEvent) {
        self.press_key(event);
        self.suggest_follow();
        self.signature_follow();
    }

    fn press_key(&mut self, event: KeyEvent) {
        self.last_key = Instant::now();
        self.hold(event.mods);
        // Any key but a shortcut for it puts the box away.
        if self.focus != Focus::Hover && self.hover.now.is_some() {
            let asked = self.keymap.lookup("editor.action.showHover", None).is_some_and(|b| b.chord.first() == Some(&Stroke::from_event(&event)) || self.chord.first() == b.chord.first());
            if !asked {
                self.close_hover();
            }
        }
        if self.recording.is_some() {
            return self.record_key(&event);
        }
        if self.details_key(&event) {
            return;
        }
        if self.records_search() {
            return self.record_search_key(&event);
        }
        let asked = self.tooltip_asked();
        self.tooltip = super::tooltips::Tooltip::default();
        if asked && event.key == Key::Escape {
            return;
        }
        // What is dragged goes back to where it was.
        if event.key == Key::Escape && !self.explorer.dragged.is_empty() {
            self.pressed = None;
            self.explorer.drop = None;
            self.explorer.dragged.clear();
            return;
        }
        if self.focus == Focus::Menu {
            return self.menu_key(event.key);
        }
        if self.focus == Focus::MenuButton && matches!(event.key, Key::Enter | Key::Char(' ') | Key::Right | Key::Escape) {
            return self.menu_button_key(event.key);
        }
        if self.focus == Focus::Dialog {
            return self.dialog_key(&event);
        }
        // What is offered below a field has its keys before shortcuts do.
        if self.focus == Focus::ExtensionsField && self.extensions_key(&event) {
            return;
        }
        if matches!(self.focus, Focus::SettingsField | Focus::Settings) && self.settings_key(&event) {
            return;
        }
        // The key for a menu opens that of the row in focus.
        let asks = event.key == Key::Menu || event.key == Key::F(10) && event.mods.shift && !event.mods.ctrl && !event.mods.alt;
        if asks && self.chord.is_empty() && self.context_focused_row() {
            return;
        }
        let stroke = Stroke::from_event(&event);
        let mut pressed = std::mem::take(&mut self.chord);
        let continued = !pressed.is_empty();
        pressed.push(stroke);
        // In a terminal a key may belong to the shell. The second one of a chord never does.
        let shell = self.focus == Focus::Terminal && !continued;
        match self.keymap.resolve(&pressed, &*self) {
            Resolved::More if shell && (event.key == Key::Escape || !self.config.bool("terminal.integrated.allowChords")) => {}
            Resolved::More => {
                self.status(format!("({}) was pressed. Waiting for second key of chord...", chord_label(&pressed)));
                self.chord = pressed;
                return;
            }
            Resolved::Command { id, .. } if shell && !self.skips_shell(&id) && !self.terminal_leaves(&event) => {}
            Resolved::Command { id, args } => {
                self.status_message = None;
                if self.run_with(&id, &args) {
                    return;
                }
            }
            Resolved::Nothing if continued => {
                self.status(format!("The key combination ({}) is not a command.", chord_label(&pressed)));
                return;
            }
            Resolved::Nothing => {}
        }
        self.type_key(&event);
    }

    /// Gives a key no shortcut took to whatever has the focus.
    fn type_key(&mut self, event: &KeyEvent) {
        match self.focus {
            Focus::Terminal => self.terminal_key(event),
            Focus::Notifications if event.key == Key::Tab => self.notification_tab(event.mods.shift),
            Focus::StatusBar if matches!(event.key, Key::Enter | Key::Char(' ')) => self.press_status(),
            Focus::Hover => self.hover_key(event),
            Focus::Editor => {
                let text = if event.key == Key::Enter && !event.mods.any() { Some("\n".to_string()) } else { event.text.clone() };
                if let Some(text) = text {
                    if self.cannot_edit() {
                        return self.say("Cannot edit in read-only editor");
                    }
                    if text.chars().next().is_some_and(|c| self.commits(c)) {
                        self.accept_suggestion(None, false);
                    }
                    self.edit(|editor| editor.type_text(&text));
                    if let Some(c) = text.chars().next().filter(|c| matches!(c, '>' | '/')) {
                        self.close_tag(c);
                    }
                    self.typed(&text);
                }
            }
            Focus::Explorer | Focus::List(_) => {
                let Some(area) = self.tree_in_focus() else { return };
                match &event.text {
                    _ if event.key == Key::Tab => self.tab_in_tree(area),
                    // No shortcut is for the rows that stick to the top.
                    _ if event.key == Key::Up => self.arrow_in_sticky(area, "list.focusUp"),
                    _ if matches!(event.key, Key::Down | Key::Right) => self.arrow_in_sticky(area, "list.focusDown"),
                    Some(text) if !event.mods.ctrl && !event.mods.alt && !event.mods.meta => self.type_in_tree(area, text),
                    _ => {}
                }
            }
            _ => self.field_key(event),
        }
    }

    /// The text field that has the focus.
    pub fn field(&mut self) -> Option<&mut super::field::Field> {
        match self.focus {
            Focus::Quick => self.quick.as_mut().map(|q| &mut q.field),
            Focus::Naming => self.explorer.naming.as_mut().map(|n| &mut n.field),
            Focus::Find => Some(&mut self.find.field),
            Focus::Replace => Some(&mut self.find.replacement),
            Focus::ExtensionsField => Some(&mut self.extensions.field),
            Focus::Dialog => self.dialog.as_mut().and_then(|d| d.field.as_mut()),
            Focus::Field(id) => match id {
                FieldId::Message(at) => self.scm.repositories.get_mut(at).map(|r| &mut r.message),
                FieldId::Search | FieldId::SearchReplace | FieldId::SearchInclude | FieldId::SearchExclude => self.search.field_of(id),
                FieldId::Problems => Some(&mut self.problems.filter),
                FieldId::Output => Some(&mut self.output.filter),
                FieldId::Tree(area) => self.finds.get_mut(&area).filter(|f| f.open).map(|f| &mut f.field),
                FieldId::Results(at) => self.search_page_mut().map(|p| &mut p.fields[at]),
                FieldId::Rename => self.rename.as_mut().map(|r| &mut r.field),
                FieldId::Terminal => Some(&mut self.terminals.find.field),
                FieldId::TerminalName => self.terminals.tabs.renaming.as_mut().map(|(_, field)| field),
            },
            Focus::SettingsField | Focus::KeybindingsField | Focus::KeybindingsWhen | Focus::Settings => self.page_field(),
            _ => None,
        }
    }

    pub fn field_key(&mut self, event: &KeyEvent) {
        if self.focus == Focus::Settings && matches!(event.key, Key::Enter | Key::Escape) {
            return self.finish_setting(event.key == Key::Enter);
        }
        if self.focus == Focus::Field(FieldId::TerminalName) && self.terminal_name_key(event) {
            return;
        }
        if self.focus == Focus::Naming {
            match event.key {
                Key::Enter | Key::Escape => return self.finish_naming(event.key == Key::Enter),
                Key::F(2) => return self.turn_naming(),
                _ => {}
            }
        }
        if let Focus::Field(FieldId::Tree(area)) = self.focus
            && self.tree_find_key(area, event.key)
        {
            return;
        }
        if self.focus == Focus::Field(FieldId::Rename) && matches!(event.key, Key::Enter | Key::Escape) {
            return self.finish_rename(event.key == Key::Enter);
        }
        if event.key == Key::Enter && matches!(self.focus, Focus::Field(FieldId::Results(_))) {
            return self.search_again();
        }
        if self.search_field_key(event) {
            return;
        }
        if self.focus == Focus::KeybindingsWhen && self.condition_key(event) {
            return;
        }
        let Some(field) = self.field() else { return };
        let outcome = field.key(event);
        if self.focus == Focus::KeybindingsWhen {
            self.condition_changed(outcome);
        }
        let Some(field) = self.field() else { return };
        match outcome {
            Outcome::Copy { cut } => {
                let text = field.copied().to_string();
                if !text.is_empty() {
                    if cut {
                        field.insert("");
                        self.field_changed();
                    }
                    self.clipboard.write_text(&text);
                }
            }
            Outcome::Paste => {
                let text = self.clipboard.read_text();
                if let Some(field) = self.field() {
                    field.insert(&text);
                }
                self.field_changed();
            }
            Outcome::Changed => self.field_changed(),
            Outcome::Moved | Outcome::Ignored => {}
        }
    }

    /// What is typed in a field took effect.
    pub fn field_changed(&mut self) {
        match self.focus {
            Focus::Quick => self.quick_changed(),
            Focus::Find => self.find_changed(),
            Focus::Naming => self.naming_changed(),
            Focus::ExtensionsField => self.extensions_changed(),
            Focus::SettingsField | Focus::KeybindingsField => self.page_field_changed(),
            Focus::Field(FieldId::Search | FieldId::SearchInclude | FieldId::SearchExclude) => self.search_changed(),
            Focus::Field(FieldId::Problems) => self.problems_changed(),
            Focus::Field(FieldId::Output) => self.output.filtered(),
            Focus::Field(FieldId::Tree(area)) => self.tree_find_changed(area),
            Focus::Field(FieldId::Results(_)) => self.search_page_changed(),
            Focus::Field(FieldId::Terminal) => self.terminal_find_changed(),
            _ => {}
        }
    }

    pub fn paste_text(&mut self, text: &str) {
        self.last_key = Instant::now();
        if self.focus == Focus::Terminal {
            self.terminal_paste(text);
        } else if self.focus == Focus::Editor {
            let copied = crate::editor::edit::Copied { text: text.to_string(), ..Default::default() };
            let from = self.active().map_or(0, |(view, _)| view.selections.primary().start());
            self.edit(|editor| editor.paste(&copied));
            self.pasted(from);
        } else if let Some(field) = self.field() {
            field.insert(text.trim_end_matches('\n'));
            self.field_changed();
        }
    }

    /// Whether the text with the keyboard can only be read: the older side of a comparison always is.
    pub fn cannot_edit(&self) -> bool {
        let old = match self.group().tab().map(|t| &t.content) {
            Some(super::groups::Content::Diff(diff)) => diff.on_old,
            Some(super::groups::Content::Multi(multi)) => multi.current().is_some_and(|(_, d)| d.on_old),
            _ => false,
        };
        old && self.focus != Focus::Output || self.active().is_some_and(|(_, d)| d.read_only)
    }

    /// Changes the active document through the editor, and lets everyone know.
    pub fn edit<R>(&mut self, change: impl FnOnce(&mut Editor<'_>) -> R) -> Option<R> {
        if self.focus == Focus::Output {
            // Nothing can be typed there, but the cursor moves and text is copied.
            let view = self.output.view.as_mut()?;
            let document = self.documents.get_mut(&view.document)?;
            return Some(change(&mut Editor { view, document, config: &self.config, clipboard: &mut self.clipboard }));
        }
        let fixed = self.cannot_edit();
        let at = self.groups.iter().position(|g| g.id == self.active_group)?;
        let tab = self.groups[at].tab_mut()?;
        let tab_id = tab.id;
        let view = tab.view_mut()?;
        let document = self.documents.get_mut(&view.document)?;
        let id = document.id;
        let before = document.buffer.version;
        let read_only = std::mem::replace(&mut document.read_only, fixed);
        let mut editor = Editor { view, document, config: &self.config, clipboard: &mut self.clipboard };
        let out = change(&mut editor);
        document.read_only = read_only;
        if document.buffer.version != before {
            // A tab that is worked in stays.
            if let Some(tab) = self.groups[at].tabs.iter_mut().find(|t| t.id == tab_id) {
                tab.preview = false;
            }
            let position = self.groups[at].tab().and_then(|t| t.view()).map(|v| v.head()).unwrap_or(0);
            if let Some((path, place)) = self.documents.get(&id).and_then(|d| Some((d.path()?.to_path_buf(), d.buffer.position(position.min(d.buffer.len()))))) {
                self.last_edit = Some((path, place.line, place.column));
            }
            self.document_changed(id, Some(tab_id));
            self.show_edited(id);
        }
        Some(out)
    }

    // The mouse.

    pub fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        self.hit(x, y)
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        self.regions.iter().rev().find(|r| r.rect.contains(x, y)).map(|r| r.hit.clone())
    }

    /// Notes which keys are held along.
    fn hold(&mut self, mods: crate::term::input::Mods) {
        self.mods = mods;
        (self.held.ctrl, self.held.alt) = (mods.ctrl || mods.meta, mods.alt);
    }

    fn mouse_event(&mut self, event: MouseEvent) {
        let (x, y) = (event.x as f32, event.y as f32);
        self.mouse = (x, y);
        self.hold(event.mods);
        match event.kind {
            MouseKind::Move => {
                self.held.ctrl = event.mods.ctrl || event.mods.meta;
                self.held.alt = event.mods.alt;
                if let Some(Hit::Terminal(id)) = self.hit(x, y).filter(|_| self.menu.is_none() && self.pressed.is_none()) {
                    self.terminal_mouse(id, event, 0);
                }
                self.menu_hover();
                self.hover_tooltip();
                self.hover_moved();
                if self.pressed.is_some() {
                    // The button was let go outside of the window.
                    self.release();
                }
            }
            MouseKind::Press(button) => {
                self.tooltip = super::tooltips::Tooltip::default();
                self.last_key = Instant::now();
                if self.menu.is_some() {
                    return self.menu_click();
                }
                if self.recording.is_some() {
                    let hit = self.hit(x, y);
                    return self.press_recording(hit);
                }
                let Some(hit) = self.hit(x, y) else { return };
                match &hit {
                    Hit::Scroll(Area::SuggestDocs) => {
                        if let Some(now) = &mut self.suggest.now {
                            now.look.focused = true;
                        }
                    }
                    Hit::Suggestion(_) | Hit::SuggestEdge(..) | Hit::Scroll(Area::Suggest) | Hit::Scrollbar(Area::Suggest | Area::SuggestDocs) => {}
                    Hit::Command(id, _) if id.contains("Suggestion") => {}
                    Hit::Link(_) if self.suggest.now.is_some() => {}
                    _ => self.close_suggest(),
                }
                if !matches!(hit, Hit::Link(_) | Hit::HoverAction(_) | Hit::HoverTool(..) | Hit::Scroll(Area::Hover) | Hit::Scrollbar(Area::Hover)) {
                    self.close_hover();
                }
                if self.rename.is_some() && hit != Hit::Field(FieldId::Rename) && hit != Hit::Nothing {
                    self.finish_rename(false);
                }
                let count = self.clicks.click((x, y));
                match button {
                    Button::Left => self.press(hit, count, event),
                    Button::Middle => match hit {
                        Hit::Terminal(id) => {
                            self.press_terminal(id);
                            self.pressed = Some(Press::new(Hit::Terminal(id), (x, y), count, event.mods));
                            self.terminal_mouse(id, event, count);
                        }
                        Hit::TerminalTab(id) | Hit::TerminalAction(id, "title") => self.close_terminal(id),
                        Hit::Tab(group, index) | Hit::TabClose(group, index) => self.close_tab_by_mouse(group, index),
                        Hit::Tabs(group) | Hit::SingleTab(group) if self.tabs_shown() == "single" => {
                            let index = self.group_by_id(group).map_or(0, |g| g.active);
                            self.close_tab_by_mouse(group, index);
                        }
                        // An empty group is closed whole.
                        Hit::Group(group) if self.groups.len() > 1 && self.group_by_id(group).is_some_and(|g| g.tabs.is_empty()) => self.remove_group(group),
                        Hit::Notification(id) => self.dismiss(id),
                        Hit::ExplorerRow(index) | Hit::RowPart(Area::Explorer, index, _) => self.middle_click_row(Area::Explorer, index),
                        Hit::Row(area, index) => self.middle_click_row(area, index),
                        _ => {}
                    },
                    Button::Right => {
                        if let Hit::Terminal(id) = hit {
                            self.pressed = Some(Press::new(hit.clone(), (x, y), count, event.mods));
                            if self.terminal_mouse(id, event, count) {
                                return;
                            }
                        }
                        self.context_click(hit);
                    }
                }
            }
            MouseKind::Drag(Button::Left) => match self.pressed.as_ref().map(|p| p.hit.clone()) {
                Some(Hit::Terminal(id)) => {
                    self.terminal_mouse(id, event, 1);
                }
                _ => self.drag(),
            },
            MouseKind::Drag(_) => {
                if let Some(Hit::Terminal(id)) = self.pressed.as_ref().map(|p| p.hit.clone()) {
                    self.terminal_mouse(id, event, 1);
                }
            }
            MouseKind::Release(Button::Left) => {
                if let Some(Hit::Terminal(id)) = self.pressed.as_ref().map(|p| p.hit.clone()) {
                    self.terminal_mouse(id, event, 1);
                }
                if matches!(self.pressed.as_ref().map(|p| &p.hit), Some(Hit::Code(OUTPUT, code::Spot::Text))) {
                    self.output_pressed();
                }
                self.release();
            }
            MouseKind::Release(_) => {
                if let Some(Hit::Terminal(id)) = self.pressed.take().map(|p| p.hit) {
                    self.terminal_mouse(id, event, 1);
                }
            }
            MouseKind::Wheel(dx, dy) => {
                self.tooltip = super::tooltips::Tooltip::default();
                let Some(hit) = self.hit(x, y) else { return };
                if let Hit::Terminal(id) | Hit::Mark(id, _) | Hit::Stuck(id, _) = hit {
                    self.terminal_mouse(id, event, 0);
                    return;
                }
                let zoom = event.mods.ctrl && self.config.bool("editor.mouseWheelZoom") && matches!(hit, Hit::Code(..) | Hit::Diff(..));
                if zoom {
                    return self.run(if dy < 0 { "editor.action.fontZoomIn" } else { "editor.action.fontZoomOut" });
                }
                let fast = if event.mods.alt && self.wheel.sideways { 5.0 } else { 1.0 };
                let turned = event.mods.shift || event.mods.alt && !self.wheel.sideways;
                let (width, height) = self.wheel.step;
                if let Some(Area::Tabs(group)) = hit.area()
                    && self.wheel_tabs(group, if dx != 0 { dx } else { dy })
                {
                    return;
                }
                if let Some(area) = hit.area() {
                    let (dx, dy) = (dx as f32 * width * fast, dy as f32 * height * fast);
                    let (dx, dy) = if turned && dx == 0.0 { (dy, 0.0) } else { (dx, dy) };
                    self.wheel(area, dx, dy);
                }
            }
        }
    }

    pub fn scroll(&mut self, area: Area, dx: f32, dy: f32) {
        match area {
            Area::Explorer => self.explorer.list.scroll_by(dy),
            Area::Quick => {
                if let Some(quick) = &mut self.quick {
                    quick.list.scroll += dy;
                }
            }
            Area::Extensions(section) => self.extensions.list_mut(section).scroll_by(dy),
            Area::Tabs(id) => {
                if let Some(group) = self.group_by_id(id) {
                    group.scroll += if dx != 0.0 { dx } else { dy };
                }
            }
            Area::Editor(id) if self.scroll_multi(id, dx, dy) => {}
            Area::Editor(id) => {
                let speed = self.config.number("editor.mouseWheelScrollSensitivity") as f32;
                if let Some(view) = view_in(&mut self.groups, &mut self.output, id) {
                    view.scroll_y = (view.scroll_y + dy * speed).clamp(0.0, view.max_scroll(&self.config));
                    view.scroll_x = (view.scroll_x + dx * speed).clamp(0.0, code::max_scroll_x(view));
                }
            }
            Area::Page(id) => self.scroll_page(id, dy),
            Area::Terminal(id) => self.scroll_terminal(id, dy),
            Area::TerminalTabs => self.scroll_terminal_tabs(dy),
            Area::Suggest | Area::SuggestDocs => self.scroll_suggest(area == Area::SuggestDocs, dy),
            Area::Hover => self.scroll_hover(dy),
            Area::Notifications => self.scroll_notifications(dy),
            Area::Menu => self.menu_wheel(dy),
            Area::Settings | Area::Keybindings => {}
            _ => self.list_mut(area).scroll_by(dy),
        }
    }

    fn press(&mut self, hit: Hit, count: u32, event: MouseEvent) {
        let (x, y) = self.mouse;
        let mods = event.mods;
        let mut press = Press::new(hit.clone(), (x, y), count, mods);
        // A click anywhere else puts the box away.
        if self.quick.as_ref().is_some_and(|q| !q.stays) && !matches!(hit, Hit::QuickField | Hit::QuickItem(_) | Hit::QuickButton(..) | Hit::QuickTool(_) | Hit::QuickOk | Hit::QuickNo | Hit::Nothing) && !matches!(hit, Hit::Scrollbar(Area::Quick)) {
            // The text stays where it was brought to.
            if let Some(quick) = &mut self.quick {
                quick.before = None;
            }
            self.close_quick(true);
        }
        match hit {
            Hit::Command(id, args) => {
                self.run_with(&id, &args);
            }
            Hit::Code(group, spot) => {
                if group != OUTPUT {
                    self.activate_group(group);
                }
                self.press_code(group, spot, count, event, &mut press);
            }
            // Rows are chosen when the button is let go, unless they were dragged.
            Hit::Row(area, _) | Hit::Twistie(area, _) | Hit::Sticky(area, _) => self.focus = Self::focus_of(area),
            Hit::ExplorerRow(_) | Hit::RowPart(..) => self.focus = Focus::Explorer,
            Hit::PaneSash(index) => {
                press.sizes = self.sidebar.panes.sizes();
                if count == 2 {
                    self.sidebar.panes.drag(index, &press.sizes.clone(), 0.0);
                }
            }
            Hit::RowAction(area, index, action) => self.row_action(area, index, action),
            Hit::Field(id) => self.press_field(Focus::Field(id), x, count, mods.shift),
            Hit::Terminal(id) => {
                self.press_terminal(id);
                self.terminal_mouse(id, event, count);
            }
            Hit::Behind => self.close_modal(),
            Hit::SettingLink(key) => self.show_setting(&key),
            Hit::Mark(id, line) => self.command_menu(id, line, false),
            Hit::Diff(group, file, deed) => {
                self.activate_group(group);
                self.press_diff(group, file, deed, count, event, &mut press);
            }
            Hit::Stuck(id, line) => {
                self.press_terminal(id);
                self.go_to_line_of_terminal(id, line);
            }
            Hit::TerminalTab(id) => self.press_terminal_tab(id, count, mods),
            Hit::TerminalAction(0, "sash") if count == 2 => self.fit_terminal_tabs(),
            Hit::TerminalAction(0, "tabs") if count == 2 => self.run("workbench.action.terminal.new"),
            Hit::TerminalAction(id, "title") => self.press_terminal_title(id, mods.alt),
            Hit::TerminalAction(id, action) => self.terminal_action(id, action),
            Hit::Link(url) => self.follow(&url),
            Hit::Suggestion(index) => self.accept_suggestion(Some(index), false),
            Hit::SuggestEdge(name, _) => press.sizes = self.suggest_extent(name),
            Hit::HoverAction(command) => self.hover_action(command),
            Hit::HoverTool(index, tool) => self.hover_tool(index, tool),
            Hit::Lens(id, index) => self.run_lens(id, index),
            Hit::Conflict(group, index, how) => {
                self.activate_group(group);
                self.decide_one(Some(index), how);
            }
            Hit::PeekCode if count == 2 => {
                if let Some(at) = self.list(Area::References).and_then(|l| l.focus) {
                    self.open_reference(at, super::tree::Opened::Fully);
                }
            }
            Hit::PanelSash => {
                let beside = matches!(self.panel_side(), super::groups::Side::Left | super::groups::Side::Right);
                if count == 2 {
                    if beside { self.panel.width = 420.0 } else { self.panel.height = 304.0 }
                }
                press.offset = if beside { self.panel.width } else { self.panel.height };
            }
            Hit::Scrollbar(area) => self.press_scrollbar(area, &mut press),
            Hit::SidebarSash => {
                if count == 2 {
                    self.sidebar.width = 300.0;
                }
                press.offset = self.sidebar.width;
            }
            Hit::SecondSash => {
                if count == 2 {
                    self.parts.second.width = 300.0;
                }
                press.offset = self.parts.second.width;
            }
            Hit::GroupSash(_) if count == 2 => self.pane.even(),
            // Icons can be dragged: they act when the button is let go again.
            Hit::View(_) => {}
            Hit::ViewletMenu(part) => self.viewlet_menu(part),
            Hit::Pane(_) => {}
            Hit::Sidebar | Hit::Scroll(Area::Explorer) if self.shows(Viewlet::Explorer) => {
                self.focus = Focus::Explorer;
                let list = &mut self.explorer.list;
                list.chosen.clear();
                (list.focus, list.anchor) = (None, None);
                if count == 2 && !self.folders.is_empty() {
                    self.begin_naming(false);
                }
            }
            Hit::Scroll(area) if self.list(area).is_some() && self.row_count(area) > 0 => {
                // The room below the rows of a list.
                self.focus = Self::focus_of(area);
                let list = self.list_mut(area);
                list.chosen.clear();
                (list.focus, list.anchor) = (None, None);
            }
            Hit::Tab(group, index) => self.press_tab(group, index, count),
            Hit::TabClose(group, index) => self.press_tab_button(group, index),
            Hit::TabsSlider(group) => press.offset = self.group_by_id(group).map_or(0.0, |g| g.scroll),
            Hit::GroupCommand(group, command) => {
                self.activate_group(group);
                self.focus_editor();
                let other = self.with_alt(command).filter(|_| mods.alt);
                self.run(other.map_or(command, |(_, command)| command));
            }
            Hit::Tabs(group) | Hit::SingleTab(group) | Hit::Group(group) => {
                self.activate_group(group);
                self.focus_editor();
                let empty = self.group().tabs.is_empty();
                if count == 2 && self.tabs_shown() == "single" && !empty {
                    self.run("workbench.action.keepEditor");
                } else if count == 2 && (empty || matches!(hit, Hit::Tabs(_))) {
                    self.new_tab_at_end();
                }
            }
            Hit::Crumb(_, path) => self.pick_beside(&path),
            Hit::CrumbSymbol(group, depth) => {
                self.activate_group(group);
                self.pick_symbol_beside(depth);
            }
            Hit::QuickItem(index) => self.quick_accept(Some(index)),
            Hit::QuickButton(index, button) => self.quick_button(index, button),
            Hit::QuickTool(index) => self.quick_tool(index),
            Hit::QuickOk => self.quick_accept(None),
            Hit::QuickNo => self.close_quick(true),
            Hit::DialogButton(index) => self.close_dialog(Some(index)),
            Hit::DialogClose => self.close_dialog(None),
            Hit::DialogTick => self.tick_dialog(),
            Hit::Notification(id) => self.press_notification(id, count),
            Hit::NotificationButton(id, index) => self.notification_button(id, index),
            Hit::NotificationTool(id, tool) => self.notification_tool(id, tool),
            Hit::Status("notifications") => self.toggle_notifications(),
            Hit::Status("remote") => self.run("workbench.action.remote.showMenu"),
            Hit::QuickField => self.press_field(Focus::Quick, x, count, mods.shift),
            Hit::FindField => self.press_field(Focus::Find, x, count, mods.shift),
            Hit::ReplaceField => self.press_field(Focus::Replace, x, count, mods.shift),
            Hit::ExplorerField => self.press_field(Focus::Naming, x, count, mods.shift),
            Hit::ExtensionsField => self.press_field(Focus::ExtensionsField, x, count, mods.shift),
            Hit::PageField(group) => {
                self.activate_group(group);
                self.focus_editor();
                let focus = self.focus;
                self.press_field(focus, x, count, mods.shift);
            }
            Hit::Extension(section, index) => self.press_extension(section, index, count),
            Hit::ExtensionButton(section, index, part) => self.extension_button(section, index, part),
            Hit::ExtensionHead(title) => self.press_extension_head(title),
            Hit::ExtensionFilter => self.press_extension_filter(),
            Hit::ExtensionOffer(index) => self.take_offered_filter(index),
            Hit::Page(group, index) => {
                self.activate_group(group);
                self.press_page(group, index, count);
            }
            _ => {}
        }
        self.pressed = Some(press);
    }

    /// Puts the cursor of a field where it was clicked.
    fn press_field(&mut self, focus: Focus, x: f32, count: u32, extend: bool) {
        self.focus = focus;
        let place = self.regions.iter().rev().find(|r| r.rect.contains(self.mouse.0, self.mouse.1)).map(|r| r.rect);
        let from = place.map_or(0.0, |r| r.x);
        if let (Some(painter), Some(field)) = (self.measure.take(), self.field()) {
            field.click(&painter, x - from, extend);
            match count {
                2 => {
                    let at = field.head;
                    field.select_word(at);
                }
                3 => field.select_all(),
                _ => {}
            }
            self.measure = Some(painter);
        }
    }

    fn press_scrollbar(&mut self, area: Area, press: &mut Press) {
        press.dragging = true;
        let Some((track, bar)) = self.bar(area) else { return };
        let Some((top, size)) = bar.slider(track.h) else { return };
        let at = self.mouse.1 - track.y;
        // Outside of the slider the click jumps there.
        press.offset = if at >= top && at <= top + size { at - top } else { size / 2.0 };
        if at < top || at > top + size {
            self.scroll_to(area, bar.scroll_at(track.h, at - size / 2.0));
        }
    }

    /// The track and the measure of the scrollbar of an area.
    fn bar(&self, area: Area) -> Option<(crate::gfx::Rect, Bar)> {
        let track = self.regions.iter().rev().find(|r| r.hit == Hit::Scrollbar(area))?.rect;
        let of = |list: &super::list::List| Bar { content: list.count as f32 * list.row_height(), scroll: list.scroll, width: 10.0 };
        let bar = match area {
            Area::Explorer => of(&self.explorer.list),
            Area::Extensions(section) => of(self.extensions.list(section)),
            Area::Quick => {
                let quick = self.quick.as_ref()?;
                let content = quick.items.iter().map(|i| if i.detail.is_empty() { 22.0 } else { 40.0 }).sum();
                Bar { content, scroll: quick.list.scroll, width: 10.0 }
            }
            Area::Editor(id) => {
                let view = if id == OUTPUT { self.output.view.as_ref()? } else { self.groups.iter().find(|g| g.id == id)?.tab()?.view()? };
                Bar { content: view.max_scroll(&self.config) + track.h, scroll: view.scroll_y, width: 14.0 }
            }
            Area::Page(id) => self.page_bar(id)?,
            Area::Terminal(id) => self.terminal_bar(id)?,
            Area::Suggest => {
                let list = &self.suggest.now.as_ref()?.list;
                Bar { content: list.content(), scroll: list.scroll, width: 10.0 }
            }
            Area::SuggestDocs => self.suggest_docs_bar()?,
            _ => {
                let list = self.list(area)?;
                Bar { content: list.content(), scroll: list.scroll, width: 10.0 }
            }
        };
        Some((track, bar))
    }

    fn scroll_to(&mut self, area: Area, to: f32) {
        let now = self.bar(area).map_or(0.0, |(_, bar)| bar.scroll);
        match area {
            Area::Editor(id) => {
                if let Some(view) = view_in(&mut self.groups, &mut self.output, id) {
                    view.scroll_y = to.clamp(0.0, view.max_scroll(&self.config));
                }
            }
            _ => self.scroll(area, 0.0, to - now),
        }
    }

    pub fn press_code(&mut self, group: GroupId, spot: code::Spot, count: u32, event: MouseEvent, press: &mut Press) {
        let (x, y) = self.mouse;
        // Among search results a double click goes to where they are.
        if count == 2 && spot == code::Spot::Text && group == self.active_group && self.search_page().is_some() {
            let there = self.config.str("search.searchEditor.doubleClickBehaviour").to_string();
            if there != "selectWord" {
                press.hit = Hit::Nothing;
                self.follow_result(there == "openLocationToSide");
                return;
            }
        }
        self.focus = if group == OUTPUT { Focus::Output } else { Focus::Editor };
        let geometry = self.geometry_of(group);
        let separators = words::SEPARATORS;
        let mods = event.mods;
        let multi_with_ctrl = self.config.str("editor.multiCursorModifier") == "ctrlCmd";
        let add = if multi_with_ctrl { mods.ctrl } else { mods.alt };
        let follow = if multi_with_ctrl { mods.alt } else { mods.ctrl };
        let config = &self.config;
        let Some(view) = view_in(&mut self.groups, &mut self.output, group) else { return };
        let Some(document) = self.documents.get_mut(&view.document) else { return };
        let offset = geometry.offset_at(view, document, x, y);
        let line = document.buffer.line_of(offset);
        match spot {
            code::Spot::Folding => {
                let row = geometry.row_at(view, y).max(0.0) as usize;
                let line = view.map.row(&document.buffer, row).line;
                if !view.folded.remove(line)
                    && let Some(fold) = document.folds().iter().find(|f| f.start == line)
                {
                    view.folded.add(*fold);
                }
                press.hit = Hit::Nothing;
            }
            code::Spot::LineNumbers | code::Spot::Glyphs => {
                let end = if line + 1 < document.buffer.line_count() { document.buffer.line_start(line + 1) } else { document.buffer.len() };
                let range = document.buffer.line_start(line)..end;
                let anchor = if mods.shift { view.selections.primary().anchor } else { range.start };
                press.first = range.clone();
                press.count = 3;
                view.select(Selections::single(Selection::new(anchor, range.end)));
            }
            code::Spot::Sticky(line) => {
                let start = document.buffer.line_start(line);
                view.select(Selections::single(Selection::caret(start)));
                view.reveal = Some(crate::editor::view::Reveal::Center);
                press.hit = Hit::Nothing;
            }
            code::Spot::Change(_) => {
                press.hit = Hit::Nothing;
                let line = view.map.row(&document.buffer, geometry.row_at(view, y).max(0.0) as usize).line;
                self.show_change(Some(line), 0);
            }
            code::Spot::Minimap => {
                press.dragging = true;
                self.drag_minimap(group);
            }
            code::Spot::Scrollbar => {
                press.hit = Hit::Scrollbar(Area::Editor(group));
                press.dragging = true;
                let bar = Bar { content: view.max_scroll(config) + geometry.rect.h, scroll: view.scroll_y, width: 14.0 };
                if let Some((top, size)) = bar.slider(geometry.rect.h) {
                    let at = y - geometry.rect.y;
                    press.offset = if at >= top && at <= top + size { at - top } else { size / 2.0 };
                    if at < top || at > top + size {
                        view.scroll_y = bar.scroll_at(geometry.rect.h, at - size / 2.0);
                    }
                }
            }
            code::Spot::HorizontalScrollbar => {
                press.dragging = true;
                press.offset = view.scroll_x;
            }
            code::Spot::Text => {
                let range = match count {
                    2 => words::run_at(&document.buffer, offset, separators),
                    3 => {
                        let end = if line + 1 < document.buffer.line_count() { document.buffer.line_start(line + 1) } else { document.buffer.len() };
                        document.buffer.line_start(line)..end
                    }
                    4 => 0..document.buffer.len(),
                    _ => offset..offset,
                };
                press.first = range.clone();
                let selection = if mods.shift { Selection::new(view.selections.primary().anchor, offset) } else { Selection::new(range.start, range.end) };
                if mods.shift && mods.alt {
                    let from = view.cell_of(&document.buffer, document.buffer.position(view.selections.primary().anchor), document.indent.tab);
                    let to = geometry.cell_at(view, x, y);
                    view.select_block(&document.buffer, from, to, document.indent.tab);
                } else if add && !mods.shift {
                    // A click on a cursor takes it away again.
                    let existing = view.selections.iter().position(|s| s.is_empty() && s.head == offset);
                    let selections = match existing {
                        Some(index) if view.selections.len() > 1 && count == 1 => view.selections.without(index),
                        _ => view.selections.with(selection),
                    };
                    view.select(selections);
                } else {
                    view.select(Selections::single(selection));
                }
                view.snippet = None;
                document.buffer.break_undo();
                view.reveal = if count == 1 { None } else { view.reveal };
                if follow && count == 1 && !add {
                    press.hit = Hit::Nothing;
                    let place = document.buffer.position(offset);
                    let text = document.buffer.line(place.line).into_owned();
                    let link = crate::editor::inline::links(&text).into_iter().find(|r| r.contains(&place.column)).filter(|_| config.bool("editor.links"));
                    if let Some(range) = link {
                        let url: String = text.chars().skip(range.start).take(range.len()).collect();
                        return self.open_address(&url);
                    }
                    self.run("editor.action.revealDefinition");
                }
            }
        }
    }

    /// Where the parts of the code in a group were last painted.
    pub fn geometry_of(&self, group: GroupId) -> code::Geometry {
        self.geometries.get(&group).copied().unwrap_or_default()
    }

    fn drag_minimap(&mut self, group: GroupId) {
        let geometry = self.geometry_of(group);
        let y = self.mouse.1;
        let config = &self.config;
        if let Some(view) = view_in(&mut self.groups, &mut self.output, group) {
            let part = ((y - geometry.rect.y) / geometry.rect.h).clamp(0.0, 1.0);
            let rows = view.map.row_count() as f32 * geometry.line_height;
            let shown = (rows / geometry.line_height * 2.0).min(geometry.rect.h) / geometry.rect.h;
            view.scroll_y = (part / shown.max(0.01) * rows - geometry.rect.h / 2.0).clamp(0.0, view.max_scroll(config));
        }
    }

    pub(super) fn drag(&mut self) {
        let (x, y) = self.mouse;
        let Some(mut press) = self.pressed.take() else { return };
        if !press.dragging && ((x - press.at.0).abs() > 3.0 || (y - press.at.1).abs() > 3.0 || matches!(press.hit, Hit::Code(..))) {
            press.dragging = true;
        }
        if !press.dragging {
            self.pressed = Some(press);
            return;
        }
        match press.hit.clone() {
            Hit::Code(group, code::Spot::Minimap) => self.drag_minimap(group),
            Hit::Code(group, code::Spot::HorizontalScrollbar) => {
                let geometry = self.geometry_of(group);
                if let Some(view) = view_in(&mut self.groups, &mut self.output, group) {
                    let content = code::max_scroll_x(view) + geometry.text_width;
                    view.scroll_x = (press.offset + (x - press.at.0) * content / geometry.text_width).clamp(0.0, code::max_scroll_x(view));
                }
            }
            Hit::Code(group, _) => self.drag_select(group, &press),
            Hit::Diff(group, file, deed) => self.drag_diff(group, file, deed, &press),
            Hit::Scrollbar(area) => {
                if let Some((track, bar)) = self.bar(area) {
                    let to = bar.scroll_at(track.h, y - track.y - press.offset);
                    self.scroll_to(area, to);
                }
            }
            Hit::SidebarSash => {
                let right = self.config.str("workbench.sideBar.location") == "right";
                let width = press.offset + if right { press.at.0 - x } else { x - press.at.0 };
                // Dragged far enough in, it goes away.
                self.sidebar.visible = width > 85.0;
                self.sidebar.width = width.clamp(170.0, (self.size.0 - 200.0).max(170.0));
            }
            Hit::SecondSash => {
                let at_left = self.config.str("workbench.sideBar.location") == "right";
                let width = press.offset + if at_left { x - press.at.0 } else { press.at.0 - x };
                self.parts.second.visible = width > 85.0;
                self.parts.second.width = width.clamp(170.0, (self.size.0 - 200.0).max(170.0));
            }
            Hit::PanelSash => {
                use super::groups::Side;
                let size = press.offset
                    + match self.panel_side() {
                        Side::Down => press.at.1 - y,
                        Side::Up => y - press.at.1,
                        Side::Right => press.at.0 - x,
                        Side::Left => x - press.at.0,
                    };
                if matches!(self.panel_side(), Side::Left | Side::Right) { self.panel.width = size.max(170.0) } else { self.panel.height = size.max(77.0) }
                if size < 40.0 {
                    self.hide_panel();
                } else {
                    self.panel.visible = true;
                }
            }
            Hit::GroupSash(divider) => {
                let delta = if divider.stacked { y - press.at.1 } else { x - press.at.0 };
                self.pane.resize(&divider.path, divider.index, delta, divider.length);
                press.at = (x, y);
            }
            Hit::ExplorerRow(index) | Hit::RowPart(Area::Explorer, index, _) => {
                if self.explorer.dragged.is_empty() {
                    self.explorer.dragged = self.dragged(index);
                }
                self.drag_explorer();
                self.pressed = Some(press);
                return self.drag_over_tab();
            }
            Hit::PaneSash(index) => self.sidebar.panes.drag(index, &press.sizes, y - press.at.1),
            Hit::SuggestEdge(name, side) => self.drag_suggest(name, side, &press.sizes, (x - press.at.0, y - press.at.1)),
            Hit::Tab(..) | Hit::Tabs(_) | Hit::TerminalTab(_) | Hit::TerminalAction(_, "title") => {
                if let Some(id) = self.terminal_in_hand(&press.hit) {
                    self.drag_terminal_tab(id);
                }
                self.pressed = Some(press);
                return self.drag_over_tab();
            }
            Hit::TabsSlider(id) => {
                if let Some(group) = self.group_by_id(id) {
                    let (room, total) = group.extent;
                    let size = (room * room / total.max(1.0)).max(20.0).min(room);
                    group.scroll = (press.offset + (x - press.at.0) * (total - room) / (room - size).max(1.0)).clamp(0.0, (total - room).max(0.0));
                }
            }
            Hit::TerminalAction(id, "sash") => {
                self.drag_terminal_sash(id, (x - press.at.0, y - press.at.1));
                press.at = (x, y);
            }
            Hit::TerminalAction(id, "sideways") => {
                self.drag_terminal_sideways(id, x - press.at.0);
                press.at = (x, y);
            }
            Hit::QuickField | Hit::FindField | Hit::ReplaceField | Hit::ExplorerField | Hit::ExtensionsField | Hit::PageField(_) | Hit::Field(_) => {
                let place = self.regions.iter().rev().find(|r| r.hit == press.hit).map(|r| r.rect);
                if let (Some(place), Some(painter)) = (place, self.measure.take()) {
                    if let Some(field) = self.field() {
                        field.click(&painter, x - place.x, true);
                    }
                    self.measure = Some(painter);
                }
            }
            _ => {}
        }
        self.pressed = Some(press);
    }

    /// Selects from where the button went down to where the mouse is, by the unit it began with.
    fn drag_select(&mut self, group: GroupId, press: &Press) {
        let (x, y) = self.mouse;
        let geometry = self.geometry_of(group);
        // Beyond the edge the view scrolls along.
        let seen = self.seen_in(group, geometry.rect);
        let over = if y < seen.y { y - seen.y } else { (y - seen.bottom()).max(0.0) };
        let whole = over == 0.0 || !self.scroll_multi(group, 0.0, over.clamp(-120.0, 120.0) * 0.5);
        let config = &self.config;
        let Some(view) = view_in(&mut self.groups, &mut self.output, group) else { return };
        let Some(document) = self.documents.get(&view.document) else { return };
        if over != 0.0 && whole {
            // Down to the last line, not into what is below it.
            let most = view.end_scroll(config).max(view.scroll_y);
            view.scroll_y = (view.scroll_y + over.clamp(-120.0, 120.0) * 0.5).clamp(0.0, most);
        }
        let y = y.clamp(geometry.rect.y, geometry.rect.bottom() - 1.0);
        let offset = geometry.offset_at(view, document, x, y);
        let buffer = &document.buffer;
        let first = &press.first;
        let selection = match press.count {
            2 => {
                let word = words::run_at(buffer, offset, words::SEPARATORS);
                if offset < first.start { Selection::new(first.end, word.start) } else { Selection::new(first.start, word.end.max(first.end)) }
            }
            3 => {
                let line = buffer.line_of(offset);
                if offset < first.start {
                    Selection::new(first.end, buffer.line_start(line))
                } else {
                    let end = if line + 1 < buffer.line_count() { buffer.line_start(line + 1) } else { buffer.len() };
                    Selection::new(first.start, end)
                }
            }
            _ if press.alt && press.count == 1 && view.selections.len() == 1 => {
                let from = view.cell_of(buffer, buffer.position(first.start), document.indent.tab);
                let to = geometry.cell_at(view, x, y);
                view.select_block(buffer, from, to, document.indent.tab);
                view.reveal = None;
                return;
            }
            _ => Selection::new(first.start, offset),
        };
        let selections = if view.selections.len() > 1 { view.selections.without(view.selections.primary_index()).with(selection) } else { Selections::single(selection) };
        view.select(selections);
        view.reveal = None;
        self.pulls = (over != 0.0).then(|| Instant::now() + Duration::from_millis(30));
    }

    fn release(&mut self) {
        // Where something would go is known only as long as it is held.
        let falls = self.load().zip(self.landing());
        let view = self.view_in_hand().and_then(|view| Some((view, self.view_landing(view)?)));
        self.dwell = None;
        let Some(press) = self.pressed.take() else { return };
        if let Hit::Diff(group, file, deed) = press.hit {
            return self.release_diff(group, file, deed, press.dragging);
        }
        if !press.dragging {
            return self.click(press);
        }
        if let Some((view, (part, at, ..))) = view {
            return self.move_view(view, part, at);
        }
        match press.hit {
            Hit::ExplorerRow(_) | Hit::RowPart(Area::Explorer, ..) if falls.is_none() || self.explorer.drop.is_some() => self.drop_explorer(),
            Hit::TerminalAction(id, "sash") => self.drop_terminal_sash(id),
            hit => {
                if let Some((load, landing)) = falls {
                    self.drop_load(load, landing);
                } else if let Some(id) = self.terminal_in_hand(&hit) {
                    self.drop_terminal_tab(id);
                }
            }
        }
        (self.explorer.drop, self.explorer.dragged) = (None, Vec::new());
    }

    /// The button was let go where it went down: what only happens then.
    fn click(&mut self, press: Press) {
        match press.hit {
            Hit::Row(area, index) => self.click_row(area, index, press.count, press.mods, false),
            Hit::ExplorerRow(index) => self.click_row(Area::Explorer, index, press.count, press.mods, false),
            Hit::RowPart(area, index, part) => {
                self.click_row(area, index, press.count, press.mods, false);
                self.explorer.part = (index, part);
            }
            Hit::Twistie(area, index) => {
                if self.sticky_rows(area).iter().any(|(i, _)| *i == index) {
                    self.press_sticky(area, index);
                }
                self.click_row(area, index, press.count, press.mods, true);
            }
            Hit::Sticky(area, index) => self.press_sticky(area, index),
            // Of several tabs only the one that was clicked stays chosen.
            Hit::Tab(id, _) if !self.mods.ctrl && !self.mods.shift => {
                if let Some(group) = self.group_by_id(id) {
                    group.selected.clear();
                }
            }
            Hit::SingleTab(_) => self.run("workbench.action.quickOpen"),
            Hit::View(view) => match self.parts.part_of(view) {
                // In a side bar the icon of what shows puts the bar away.
                Some(part) if part != Part::Panel && self.shows(view) && self.config.str("workbench.activityBar.iconClickBehavior") != "focus" => self.hide_part(part),
                _ => self.show_container(view, true),
            },
            Hit::Pane(name) => match self.sidebar.open.iter().position(|n| *n == name) {
                Some(at) => drop(self.sidebar.open.remove(at)),
                None => self.sidebar.open.push(name),
            },
            _ => {}
        }
    }

    fn context_click(&mut self, hit: Hit) {
        // The text of a comparison that is pressed is the one the keyboard goes to.
        let hit = match hit {
            Hit::Diff(group, file, super::diff::Deed::Text(old, spot)) => {
                self.enter_side(group, file, old);
                Hit::Code(group, spot)
            }
            hit => hit,
        };
        match hit {
            Hit::Tab(group, index) | Hit::TabClose(group, index) => self.tab_menu(group, index),
            Hit::Tabs(group) | Hit::SingleTab(group) if self.tabs_shown() == "single" => {
                let index = self.group_by_id(group).map_or(0, |g| g.active);
                self.tab_menu(group, index);
            }
            Hit::Tabs(group) | Hit::SingleTab(group) | Hit::TabsSlider(group) => self.tabs_menu(group),
            Hit::View(view) => self.activity_menu(self.parts.part_of(view).unwrap_or(Part::Side), Some(view)),
            Hit::Activity(part) => self.activity_menu(part, None),
            Hit::Pane(name) => self.section_menu(name),
            Hit::PanelTitle => self.activity_menu(Part::Panel, None),
            Hit::Notification(id) => self.notification_menu(id),
            // Whatever is in the status bar has the menu of the bar.
            _ if self.layout.status.contains(self.mouse.0, self.mouse.1) => self.status_menu(),
            Hit::RowPart(area, index, part) => {
                self.explorer.part = (index, part);
                self.context_row(area, index);
            }
            Hit::ExplorerRow(index) | Hit::Twistie(Area::Explorer, index) | Hit::Sticky(Area::Explorer, index) => {
                self.explorer.part = (index, 0);
                self.context_row(Area::Explorer, index);
            }
            Hit::Sidebar | Hit::Scroll(Area::Explorer) if self.shows(Viewlet::Explorer) => {
                self.explorer.list.focus = None;
                self.focus = Focus::Explorer;
                self.explorer_menu();
            }
            Hit::Page(group, index) if index >= 16 && matches!(self.group_by_id(group).and_then(|g| g.tab()).map(|t| &t.content), Some(super::groups::Content::Keybindings(_))) => {
                self.activate_group(group);
                self.shortcut_menu(group, index);
            }
            Hit::Extension(section, index) | Hit::ExtensionButton(section, index, _) => self.extension_menu(section, index),
            Hit::Row(area, index) | Hit::Twistie(area, index) | Hit::Sticky(area, index) | Hit::RowAction(area, index, _) => self.context_row(area, index),
            Hit::TerminalTab(id) | Hit::TerminalAction(id, "title" | "split" | "kill") => self.terminal_tab_menu(id),
            Hit::Mark(id, line) => self.command_menu(id, line, true),
            Hit::Stuck(id, _) => self.stuck_menu(id),
            Hit::Terminal(id) => self.terminal_menu(id),
            Hit::Code(group, code::Spot::Text) => {
                if group == OUTPUT {
                    self.focus = Focus::Output;
                } else {
                    self.activate_group(group);
                    self.focus = Focus::Editor;
                }
                let geometry = self.geometry_of(group);
                let (x, y) = self.mouse;
                if let Some((view, document)) = self.active_mut() {
                    let offset = geometry.offset_at(view, document, x, y);
                    // A click into the selection keeps it.
                    if !view.selections.iter().any(|s| s.start() <= offset && offset <= s.end() && !s.is_empty()) {
                        view.select(Selections::single(Selection::caret(offset)));
                        view.reveal = None;
                    }
                }
                self.code_menu();
            }
            _ => {}
        }
    }

    /// Runs a command that takes no arguments.
    pub fn run(&mut self, id: &str) {
        self.run_with(id, &json!(null));
    }
}
