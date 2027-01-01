//! Keys, pasted text and the mouse in a terminal: what programs get of them, and selecting and
//! copying what they wrote.

use std::rc::Rc;
use std::time::{Duration, Instant};

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color as Ansi, NamedColor};

use super::Terminal;
use super::links::Link;
use super::screen::Screen;
use crate::gfx::Color;
use crate::term::encode::{self, KeyMode, MouseMode};
use crate::term::input::{Button, Key, KeyEvent, MouseEvent, MouseKind};
use crate::workbench::quick::Action;
use crate::workbench::{App, Focus};

/// How far a notch of the wheel goes.
const NOTCH: f32 = 50.0;

/// What the mouse does while its button is held.
#[derive(Debug, Clone, Copy)]
pub struct Dragging {
    pub id: u32,
    since: Instant,
    at: (f32, f32),
    /// Lines to go on by while it is beyond an edge, and when next.
    beyond: i32,
    pub next: Instant,
}

impl Terminal {
    /// The cell at a place of the window, and the half of it.
    pub(super) fn point_at(&self, x: f32, y: f32) -> (Point, Side) {
        let column = ((x - self.place.x) / self.cell.0).max(0.0);
        let row = ((y - self.place.y) / self.cell.1).floor().clamp(0.0, f32::from(self.size.rows) - 1.0);
        let beyond = column >= f32::from(self.size.columns);
        let side = if column.fract() < 0.5 && !beyond { Side::Left } else { Side::Right };
        let offset = self.screen().grid().display_offset() as i32;
        let column = (column as usize).min(self.size.columns as usize - 1);
        (Point::new(Line(row as i32 - offset), Column(column)), side)
    }

    /// Scrolls by a number of pixels, keeping what is left over of a line for the next time.
    fn scroll_pixels(&self, by: f32) {
        let mut screen = self.screen();
        let height = self.cell.1;
        let history = screen.grid().history_size() as f32;
        let row = history - screen.grid().display_offset() as f32;
        let before = Some(self.scrolled.get()).filter(|s| (s / height).round() == row).unwrap_or(row * height);
        let to = (before + by).clamp(0.0, history * height);
        self.scrolled.set(to);
        screen.scroll_display(Scroll::Delta((row - (to / height).round()) as i32));
    }
}

impl App {
    /// A key for the program in the active terminal.
    /// Whether the key is one the terminal has no bytes for, so that it stays a shortcut of the
    /// window. Without the protocol of kitty that is Ctrl+Shift with a letter.
    pub fn terminal_leaves(&self, event: &KeyEvent) -> bool {
        let Some(terminal) = self.terminals.active.and_then(|id| self.terminals.get(id)) else { return false };
        let chorded = event.mods.ctrl && event.mods.shift && !event.mods.alt && matches!(event.key, Key::Char(c) if c.is_alphabetic());
        chorded && !terminal.screen().mode().intersects(TermMode::KITTY_KEYBOARD_PROTOCOL)
    }

    pub fn terminal_key(&mut self, event: &KeyEvent) {
        let Some(id) = self.terminals.active else { return };
        let Some(terminal) = self.terminals.get(id) else { return };
        if terminal.ended.is_some() {
            // Any key that types something closes what has ended.
            if event.text.is_some() || event.key == Key::Enter {
                self.kill_terminal(id);
            }
            return;
        }
        let bytes = {
            let screen = terminal.screen();
            let mode = *screen.mode();
            let asked = [TermMode::DISAMBIGUATE_ESC_CODES, TermMode::REPORT_EVENT_TYPES, TermMode::REPORT_ALTERNATE_KEYS, TermMode::REPORT_ALL_KEYS_AS_ESC, TermMode::REPORT_ASSOCIATED_TEXT];
            let kitty = asked.iter().enumerate().map(|(bit, own)| u8::from(mode.contains(*own)) << bit).sum();
            encode::key(event, KeyMode { app_cursor: mode.contains(TermMode::APP_CURSOR), kitty })
        };
        if !bytes.is_empty() {
            self.type_bytes(id, bytes);
        }
    }

    /// Something was typed: what was looked at before is left for it.
    pub(super) fn type_bytes(&mut self, id: u32, bytes: Vec<u8>) {
        let Some(terminal) = self.terminals.get_mut(id) else { return };
        {
            let mut screen = terminal.screen();
            screen.scroll_display(Scroll::Bottom);
            screen.selection = None;
        }
        terminal.typed_last = bytes.clone();
        terminal.went.set(super::commands::Went::Bottom);
        terminal.selecting.set(None);
        terminal.write(bytes);
        if self.terminals.flash.is_some_and(|(own, ..)| own == id) {
            self.terminals.flash = None;
        }
    }

    /// Text that was pasted into the terminal this program runs in, or dropped there.
    pub fn terminal_paste(&mut self, text: &str) {
        let Some((id, terminal)) = self.terminals.active.and_then(|id| Some((id, self.terminals.get(id)?))) else { return };
        if terminal.ended.is_some() {
            return;
        }
        let bracketed = terminal.screen().mode().contains(TermMode::BRACKETED_PASTE) && !self.config.bool("terminal.integrated.ignoreBracketedPasteMode");
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        let text = if bracketed { format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")) } else { text };
        self.type_bytes(id, text.into_bytes());
    }

    /// Pastes from the clipboard. Several lines are asked about first when the program would run
    /// each of them right away.
    pub(super) fn paste_carefully(&mut self, text: String) {
        let Some(terminal) = self.terminals.active() else { return };
        if text.is_empty() {
            return;
        }
        let bracketed = terminal.screen().mode().contains(TermMode::BRACKETED_PASTE);
        let lines: Vec<&str> = text.split('\n').map(|l| l.trim_end_matches('\r')).collect();
        let asks = match self.config.get("terminal.integrated.enableMultiLinePasteWarning") {
            serde_json::Value::Bool(on) => if *on { "auto" } else { "never" },
            serde_json::Value::String(s) if s == "always" || s == "never" => s,
            _ => "auto",
        };
        if lines.len() == 1 || asks == "never" || asks == "auto" && bracketed {
            return self.terminal_paste(&text);
        }
        if asks == "auto" && lines.len() == 2 && lines[1].trim().is_empty() {
            // A line that was copied with its end is not run by pasting it.
            return self.terminal_paste(lines[0]);
        }
        let mut detail = String::from("Preview:");
        for line in lines.iter().take(3) {
            let shown: String = line.chars().take(30).collect();
            detail += &format!("\n{shown}{}", if line.chars().count() > 30 { "…" } else { "" });
        }
        if lines.len() > 3 {
            detail += "\n…";
        }
        let one = lines.concat();
        let count = lines.len();
        let paste = |text: String| -> Action {
            Rc::new(move |app: &mut App| {
                app.focus = Focus::Terminal;
                app.terminal_paste(&text);
            })
        };
        let buttons = vec![("Paste", paste(text.clone())), ("Paste as one line", paste(one)), ("Cancel", Rc::new(|app: &mut App| app.focus = Focus::Terminal) as Action)];
        let never: Action = Rc::new(|app: &mut App| app.write_setting("terminal.integrated.enableMultiLinePasteWarning", serde_json::json!("never")));
        self.ask_until("warning", &format!("Are you sure you want to paste {count} lines of text into the terminal?"), &detail, buttons, "Do not ask me again", never);
    }

    /// The mouse over a terminal. Programs that asked for it get it, unless Shift is held. True
    /// when that was all there is to do.
    pub fn terminal_mouse(&mut self, id: u32, event: MouseEvent, count: u32) -> bool {
        let (x, y) = self.mouse;
        let Some(terminal) = self.terminals.get(id) else { return true };
        let (point, side) = terminal.point_at(x, y);
        let mode = *terminal.screen().mode();
        let asked = MouseMode {
            clicks: mode.contains(TermMode::MOUSE_REPORT_CLICK),
            drags: mode.contains(TermMode::MOUSE_DRAG),
            moves: mode.contains(TermMode::MOUSE_MOTION),
            sgr: mode.contains(TermMode::SGR_MOUSE),
        };
        let sensitivity = self.config.number("terminal.integrated.mouseWheelScrollSensitivity") as f32;
        let fast = if event.mods.alt { self.config.number("terminal.integrated.fastScrollSensitivity") as f32 } else { 1.0 };
        if let MouseKind::Wheel(_, dy) = event.kind
            && event.mods.ctrl
            && dy != 0
            && self.config.bool("terminal.integrated.mouseWheelZoom")
        {
            self.zoom_terminals(if dy < 0 { 1.0 } else { -1.0 });
            return true;
        }
        if mode.intersects(TermMode::MOUSE_MODE) && !event.mods.shift && !self.terminals.dragging.is_some_and(|d| d.id == id) {
            let offset = terminal.screen().grid().display_offset() as i32;
            let bytes = encode::mouse(event.kind, point.column.0, (point.line.0 + offset).max(0) as usize, event.mods, asked);
            // Moving within a cell is no news.
            let moving = matches!(event.kind, MouseKind::Move | MouseKind::Drag(_));
            if !bytes.is_empty() && !(moving && *terminal.reported.borrow() == bytes) {
                *terminal.reported.borrow_mut() = bytes.clone();
                terminal.write(bytes);
            }
            return !matches!(event.kind, MouseKind::Press(Button::Right));
        }
        let by_ctrl = self.config.str("editor.multiCursorModifier") == "ctrlCmd";
        let follows = if by_ctrl { event.mods.alt } else { event.mods.ctrl };
        match event.kind {
            MouseKind::Press(Button::Left) => {
                let now = Instant::now();
                self.terminals.dragging = Some(Dragging { id, since: now, at: (x, y), beyond: 0, next: now });
                self.terminals.followed = self.terminals.link.clone().filter(|(own, ..)| *own == id && follows).map(|(_, _, link)| link);
                let on_link = self.terminals.link.as_ref().filter(|(own, ..)| *own == id).map(|(_, place, _)| *place);
                let Some(terminal) = self.terminals.get(id) else { return true };
                let mut screen = terminal.screen();
                if event.mods.shift && let Some(selection) = &mut screen.selection {
                    selection.update(point, side);
                    return true;
                }
                let mut selection = Selection::new(
                    match count % 3 {
                        1 if event.mods.alt && !by_ctrl => SelectionType::Block,
                        1 => SelectionType::Simple,
                        2 => SelectionType::Semantic,
                        _ => SelectionType::Lines,
                    },
                    point,
                    side,
                );
                // Twice on a link takes all of it.
                if count == 2
                    && let Some(place) = on_link
                    && let (Some(from), Some(to)) = (screen.line_numbered(place.start.0), screen.line_numbered(place.end.0))
                {
                    selection = Selection::new(SelectionType::Simple, Point::new(from, Column(place.start.1)), Side::Left);
                    selection.update(Point::new(to, Column(place.end.1)), Side::Right);
                }
                screen.selection = Some(selection);
            }
            MouseKind::Drag(Button::Left) => {
                let edge = if y < terminal.place.y { y - terminal.place.y } else { (y - terminal.place.bottom()).max(0.0) };
                {
                    let mut screen = terminal.screen();
                    if let Some(selection) = &mut screen.selection {
                        selection.update(point, side);
                    }
                }
                if let Some(dragging) = &mut self.terminals.dragging {
                    // The further beyond, the faster it goes on.
                    let part = (edge / 50.0).clamp(-1.0, 1.0);
                    dragging.beyond = if edge == 0.0 { 0 } else { part.signum() as i32 + (part * 14.0).round() as i32 };
                }
            }
            MouseKind::Release(Button::Left) => {
                let dragging = self.terminals.dragging.take();
                let followed = self.terminals.followed.take();
                let Some(terminal) = self.terminals.get(id) else { return true };
                let short = terminal.screen().selection_to_string().is_none_or(|t| t.trim_end().chars().count() <= 1);
                let quick = dragging.is_some_and(|d| d.since.elapsed() < Duration::from_millis(500) && (d.at.0 - x).abs() < 4.0);
                if terminal.screen().selection.as_ref().is_some_and(Selection::is_empty) {
                    terminal.screen().selection = None;
                }
                if let Some(link) = followed.filter(|_| short) {
                    self.open_link(&link);
                } else if short && quick && event.mods.alt && !by_ctrl && self.config.bool("terminal.integrated.altClickMovesCursor") {
                    terminal.screen().selection = None;
                    let bytes = terminal.screen().way_to(point);
                    if !bytes.is_empty() {
                        self.type_bytes(id, bytes);
                    }
                } else if let Some(text) = self.selected_text(id) {
                    self.terminals.primary = text.clone();
                    self.clipboard.write_selection(&text);
                    if self.config.bool("terminal.integrated.copyOnSelection") {
                        self.clipboard.write_text(&text);
                    }
                }
            }
            MouseKind::Press(Button::Middle) => {
                let text = if self.config.str("terminal.integrated.middleClickBehavior") == "paste" { self.clipboard.read_text() } else { self.selection_text() };
                self.terminal_paste(&text);
            }
            MouseKind::Press(Button::Right) => return self.right_click(id, event.mods.shift),
            MouseKind::Wheel(_, dy) if dy != 0 && !event.mods.shift => {
                if mode.contains(TermMode::ALT_SCREEN) {
                    // Programs that fill the screen scroll with the arrows.
                    let arrow = match (dy < 0, mode.contains(TermMode::APP_CURSOR)) {
                        (true, true) => "\x1bOA",
                        (true, false) => "\x1b[A",
                        (false, true) => "\x1bOB",
                        (false, false) => "\x1b[B",
                    };
                    terminal.write(arrow.repeat(dy.unsigned_abs() as usize));
                } else {
                    terminal.scroll_pixels(dy as f32 * NOTCH * sensitivity * fast);
                }
            }
            _ => {}
        }
        true
    }

    /// The right button, which the settings can give other things to do. False when it is to open
    /// a menu.
    fn right_click(&mut self, id: u32, shift: bool) -> bool {
        let does = self.config.str("terminal.integrated.rightClickBehavior").to_string();
        self.activate_terminal(id);
        self.focus = Focus::Terminal;
        match does.as_str() {
            _ if shift => return false,
            "copyPaste" if self.terminal_selects() => self.run("workbench.action.terminal.copyAndClearSelection"),
            "copyPaste" | "paste" => self.run("workbench.action.terminal.paste"),
            "nothing" => {}
            "selectWord" => {
                if !self.terminal_selects()
                    && let Some(terminal) = self.terminals.get(id)
                {
                    let (point, side) = terminal.point_at(self.mouse.0, self.mouse.1);
                    terminal.screen().selection = Some(Selection::new(SelectionType::Semantic, point, side));
                }
                return false;
            }
            _ => return false,
        }
        true
    }

    /// Goes on scrolling while something is selected beyond an edge.
    pub(super) fn drag_on(&mut self) {
        let Some(dragging) = self.terminals.dragging.filter(|d| d.beyond != 0 && d.next <= Instant::now()) else { return };
        let (x, y) = self.mouse;
        if let Some(terminal) = self.terminals.get(dragging.id) {
            terminal.screen().scroll_display(Scroll::Delta(-dragging.beyond));
            let (point, side) = terminal.point_at(x, y);
            let mut screen = terminal.screen();
            let last = screen.grid().last_column();
            if let Some(selection) = &mut screen.selection {
                let block = selection.ty == SelectionType::Block;
                let end = if dragging.beyond > 0 { (Point::new(point.line, last), Side::Right) } else { (Point::new(point.line, Column(0)), Side::Left) };
                let (point, side) = if block { (point, side) } else { end };
                selection.update(point, side);
            }
        }
        if let Some(own) = &mut self.terminals.dragging {
            own.next = Instant::now() + Duration::from_millis(50);
        }
    }

    /// What is selected in a terminal.
    pub(super) fn selected_text(&self, id: u32) -> Option<String> {
        self.terminals.get(id)?.screen().selection_to_string().filter(|t| !t.is_empty())
    }

    /// What was selected last, here or elsewhere.
    fn selection_text(&mut self) -> String {
        self.clipboard.read_selection().unwrap_or_else(|| self.terminals.primary.clone())
    }

    pub(super) fn paste_selection(&mut self) {
        let text = self.selection_text();
        self.paste_carefully(text);
    }

    pub(super) fn copy_terminal(&mut self, clear: bool) {
        let Some(text) = self.terminals.active.and_then(|id| self.selected_text(id)) else {
            return self.warn("The terminal has no selection to copy");
        };
        self.clipboard.write_text(&text);
        if clear && let Some(terminal) = self.terminals.active() {
            terminal.screen().selection = None;
        }
    }

    pub fn terminal_selects(&self) -> bool {
        self.terminals.active().is_some_and(|t| t.screen().selection.as_ref().is_some_and(|s| !s.is_empty()))
    }

    /// Scrolls a terminal as its scrollbar is moved.
    pub fn scroll_terminal(&mut self, id: u32, by: f32) {
        if let Some(terminal) = self.terminals.get(id) {
            terminal.scroll_pixels(by);
        }
    }

    /// What is selected, as a page with its colors and as plain text.
    pub fn terminal_html(&self) -> Option<(String, String)> {
        let terminal = self.terminals.active()?;
        let screen = terminal.screen();
        let text = screen.selection_to_string().filter(|t| !t.is_empty())?;
        let range = screen.selection.as_ref()?.to_range(&screen.term)?;
        Some((self.html_of(&screen, range.start, range.end), text))
    }

    /// A part of a terminal as a page.
    pub(super) fn html_of(&self, screen: &Screen, start: Point, end: Point) -> String {
        let css = |color: Color| format!("#{:02x}{:02x}{:02x}", (color.r * 255.0).round() as u8, (color.g * 255.0).round() as u8, (color.b * 255.0).round() as u8);
        let (front, back) = (self.terminal_color(NamedColor::Foreground as usize), self.terminal_color(NamedColor::Background as usize));
        let size = self.config.number("terminal.integrated.fontSize");
        let family = self.config.str("terminal.integrated.fontFamily").replace('"', "&quot;");
        let mut html = format!("<html><body><!--StartFragment--><pre><div style='color: {}; background-color: {}; font-family: {family}; font-size: {size}px;'>", css(front), css(back.alpha(1.0)));
        let shown = |color: Ansi, bold: bool| match color {
            Ansi::Spec(rgb) => Color::hex(u32::from(rgb.r) << 16 | u32::from(rgb.g) << 8 | u32::from(rgb.b)),
            Ansi::Indexed(index) => self.terminal_color(usize::from(index)),
            Ansi::Named(name) => self.terminal_color(if bold && (name as usize) < 8 { name as usize + 8 } else { name as usize }),
        };
        let grid = screen.grid();
        for line in start.line.0..=end.line.0 {
            let row = &grid[Line(line)];
            let from = if line == start.line.0 { start.column.0 } else { 0 };
            let to = if line == end.line.0 { end.column.0 + 1 } else { grid.columns() };
            html.push_str("<div>");
            let mut open: Option<String> = None;
            let last = (from..to).rev().find(|c| row[Column(*c)].c != ' ').map_or(from, |c| c + 1);
            for column in from..last {
                let cell = &row[Column(column)];
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    continue;
                }
                let flags = cell.flags;
                let bold = flags.contains(Flags::BOLD);
                let (fore, behind) = if flags.contains(Flags::INVERSE) { (cell.bg, cell.fg) } else { (cell.fg, cell.bg) };
                let mut style = String::new();
                if !matches!(fore, Ansi::Named(NamedColor::Foreground)) {
                    style += &format!("color: {};", css(shown(fore, bold)));
                }
                if !matches!(behind, Ansi::Named(NamedColor::Background)) {
                    style += &format!("background-color: {};", css(shown(behind, false)));
                }
                for (flag, says) in [(Flags::BOLD, "font-weight: bold;"), (Flags::ITALIC, "font-style: italic;"), (Flags::ALL_UNDERLINES, "text-decoration: underline;"), (Flags::STRIKEOUT, "text-decoration: line-through;"), (Flags::DIM, "opacity: 0.5;"), (Flags::HIDDEN, "visibility: hidden;")] {
                    if flags.intersects(flag) {
                        style += says;
                    }
                }
                if open.as_ref() != Some(&style) {
                    if open.is_some() {
                        html.push_str("</span>");
                    }
                    html.push_str(&if style.is_empty() { "<span>".to_string() } else { format!("<span style='{style}'>") });
                    open = Some(style);
                }
                match cell.c {
                    '<' => html.push_str("&lt;"),
                    '>' => html.push_str("&gt;"),
                    '&' => html.push_str("&amp;"),
                    c => html.push(c),
                }
                html.extend(cell.zerowidth().into_iter().flatten());
            }
            if open.is_some() {
                html.push_str("</span>");
            }
            html.push_str("</div>");
        }
        html.push_str("</div></pre><!--EndFragment--></body></html>");
        html
    }

    /// Follows an address: files open here, the rest elsewhere.
    pub fn open_address(&mut self, address: &str) {
        match address.strip_prefix("file://") {
            Some(path) => self.open(std::path::Path::new(path), crate::workbench::documents::Show::default()),
            None => self.open_url(address),
        }
    }

    pub(super) fn follow_last(&mut self, files: bool) {
        let Some(terminal) = self.terminals.active() else { return };
        let found = terminal.screen().last_link(files, &self.resolver(terminal.folder()));
        if let Some(link) = found {
            self.open_link(&link);
        }
    }
}

impl Screen {
    /// The arrows that bring the cursor to a cell: over the lines of a program that fills the
    /// screen, and otherwise along the line that is typed.
    fn way_to(&self, to: Point) -> Vec<u8> {
        let grid = self.grid();
        if grid.display_offset() != 0 {
            return Vec::new();
        }
        let kind = if self.mode().contains(TermMode::APP_CURSOR) { 'O' } else { '[' };
        let press = |arrow: char, times: i32| format!("\x1b{kind}{arrow}").repeat(times.max(0) as usize);
        let from = grid.cursor.point;
        let columns = grid.columns() as i32;
        let (dx, dy) = (to.column.0 as i32 - from.column.0 as i32, to.line.0 - from.line.0);
        let sideways = |by: i32| press(if by < 0 { 'D' } else { 'C' }, by.abs());
        if self.alternate() {
            (press(if dy < 0 { 'A' } else { 'B' }, dy.abs()) + &sideways(dx)).into_bytes()
        } else {
            sideways(dy * columns + dx).into_bytes()
        }
    }

    /// The last address on the screen, or the last file.
    fn last_link(&self, files: bool, resolve: super::links::Resolve<'_>) -> Option<Link> {
        let grid = self.grid();
        (grid.topmost_line().0..=grid.bottommost_line().0).rev().take(1000).find_map(|row| {
            let text = self.line_text(Line(row)).0;
            let found = super::links::find_links(&text, resolve, &mut std::iter::empty(), " ");
            found.into_iter().map(|f| f.link).rfind(|link| matches!((files, link), (true, Link::File { .. }) | (false, Link::Url(_))))
        })
    }
}
