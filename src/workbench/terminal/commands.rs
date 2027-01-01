//! The commands of the terminal, and going from one command that ran in it to another.

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use serde_json::Value;

use super::{Launch, Spot, Terminal};
use crate::workbench::documents::Show;
use crate::workbench::panel::PanelView;
use crate::workbench::popups::{Entry, Menu};
use crate::workbench::quick::Item;
use crate::workbench::{App, Focus};

/// Where one was brought to last, counted from the bottom at first.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Went {
    #[default]
    Bottom,
    Top,
    /// The line a prompt begins at.
    At(usize),
}

impl Terminal {
    /// The first lines of the prompts of commands that did something, and of one that still does.
    fn stops(&self) -> Vec<usize> {
        self.screen().marks.ran.iter().filter(|r| r.end.is_none() || r.code.is_some()).map(|r| r.prompt).collect()
    }

    /// Goes to the command before or after, and says where that is and how many lines it takes.
    fn go(&self, back: bool) -> Option<(usize, usize)> {
        let stops = self.stops();
        let mut screen = self.screen();
        let (top, rows, base, first) = (screen.top(), screen.grid().screen_lines(), screen.number(Line(0)), screen.marks.gone);
        let now = self.went.get();
        // Whoever scrolled meanwhile goes on from what is shown.
        let moved = match now {
            Went::At(line) => line < top || line >= top + rows,
            Went::Bottom => top != base,
            Went::Top => top != first,
        };
        let next = match (moved, now, back) {
            (true, _, true) => stops.iter().rposition(|s| *s < top),
            (true, _, false) => stops.iter().position(|s| *s > top),
            (_, Went::Bottom, true) => stops.len().checked_sub(1),
            (_, Went::Bottom, false) | (_, Went::Top, true) => None,
            (_, Went::Top, false) => Some(0).filter(|_| !stops.is_empty()),
            (_, Went::At(line), true) => stops.iter().rposition(|s| *s < line),
            (_, Went::At(line), false) => stops.iter().position(|s| *s > line),
        };
        let Some(line) = next.map(|n| stops[n]) else {
            self.went.set(if back { Went::Top } else { Went::Bottom });
            screen.scroll_display(if back { Scroll::Top } else { Scroll::Bottom });
            return None;
        };
        self.went.set(Went::At(line));
        let count = screen.marks.ran.iter().find(|r| r.prompt == line).map_or(1, |r| r.head());
        if line < top || line >= top + rows {
            screen.scroll_to(line.saturating_sub(rows / 4).max(first));
        }
        Some((line, count))
    }

    fn line_of(&self, went: Went) -> usize {
        let screen = self.screen();
        match went {
            Went::At(line) => line,
            Went::Top => screen.marks.gone,
            Went::Bottom => screen.number(screen.grid().bottommost_line()),
        }
    }

    /// Selects from one place up to the line before the other.
    fn select_lines(&self, from: Went, to: Went) {
        let (from, to) = (self.line_of(from), self.line_of(to));
        let (first, last) = (from.min(to), from.max(to).saturating_sub(1));
        let mut screen = self.screen();
        let (Some(first), Some(last)) = (screen.line_numbered(first), screen.line_numbered(last)) else { return };
        let mut selection = Selection::new(SelectionType::Lines, Point::new(first, Column(0)), Side::Left);
        selection.update(Point::new(last.max(first), Column(0)), Side::Right);
        screen.selection = Some(selection);
    }
}

impl super::screen::Screen {
    /// Scrolls so that a line is at the top, or as far as there is something to show.
    pub fn scroll_to(&mut self, number: usize) {
        let wanted = self.number(Line(0)) as i64 - number as i64;
        let offset = self.grid().display_offset() as i64;
        self.scroll_display(Scroll::Delta((wanted - offset) as i32));
    }
}

impl App {
    /// The number a command gives as its place, as `workbench.action.terminal.focusAtIndex3`.
    fn focus_terminal_at(&mut self, index: usize) {
        if let Some(id) = self.terminals.groups.get(index).and_then(|g| self.terminals.last_of(g)) {
            self.activate_terminal(id);
            self.show_terminal(true);
        }
    }

    /// Runs a command of the terminal. False when `id` is not one.
    pub fn terminal_command(&mut self, id: &str, args: &Value) -> bool {
        match id {
            "workbench.action.createTerminalEditor" | "workbench.action.createTerminalEditorSameGroup" => {
                self.new_terminal_tab(false);
                return true;
            }
            "workbench.action.createTerminalEditorSide" => {
                self.new_terminal_tab(true);
                return true;
            }
            "workbench.action.quickOpenTerm" => {
                self.quick_open("term ");
                return true;
            }
            "terminal.focus" => {
                self.show_terminal_panel(true);
                return true;
            }
            _ => {}
        }
        let Some(name) = id.strip_prefix("workbench.action.terminal.") else { return false };
        let scroll = |app: &mut App, to: Scroll| {
            if let Some(terminal) = app.terminals.active() {
                terminal.screen().scroll_display(to);
            }
        };
        // From the list a command is about what is chosen there.
        let meant = if matches!(self.focus, Focus::TerminalTabs) || name.ends_with("ActiveTab") { self.terminals.meant() } else { self.terminals.active.into_iter().collect() };
        match name {
            "toggleTerminal" => {
                let there = self.shows(PanelView::Terminal);
                if there && self.focused_view() == Some(PanelView::Terminal.into()) {
                    self.hide_terminal();
                } else {
                    self.show_terminal_panel(true);
                }
            }
            "focus" => self.show_terminal(true),
            "focusInstance" => self.show_terminal(true),
            "focusTabs" => {
                self.show_terminal_panel(false);
                if self.lists_terminals() {
                    self.terminals.tabs.focus = self.terminals.shown;
                    self.focus = Focus::TerminalTabs;
                } else {
                    self.focus = Focus::Terminal;
                }
            }
            "new" if self.config.str("terminal.integrated.defaultLocation") == "editor" => self.new_terminal_tab(false),
            "new" => self.new_terminal_somewhere(true),
            "newInActiveWorkspace" => {
                let folder = self.active_path().and_then(|p| self.folders.iter().find(|f| p.starts_with(f)).cloned());
                self.new_terminal(Launch { folder, ..Launch::default() }, Spot::Panel);
                self.show_terminal_panel(true);
            }
            "newWithCwd" => match args["cwd"].as_str() {
                Some(folder) => {
                    let folder = Some(self.resolve(folder));
                    self.new_terminal(Launch { folder, ..Launch::default() }, Spot::Panel);
                    self.show_terminal_panel(true);
                }
                None => self.new_terminal_somewhere(true),
            },
            "newWithProfile" => match args["profileName"].as_str().and_then(|n| self.profiles().into_iter().find(|p| p.name == n)) {
                Some(profile) => self.new_shell(&profile, false),
                None => self.pick_profile(),
            },
            "split" | "splitActiveTab" => {
                if meant.is_empty() {
                    return self.terminal_command("workbench.action.terminal.new", args);
                }
                meant.into_iter().for_each(|id| self.split_terminal(id));
            }
            "splitInActiveWorkspace" => {
                let Some(id) = self.terminals.shown else { return true };
                self.new_terminal(Launch::default(), Spot::Beside(id));
                self.show_terminal(true);
            }
            "unsplit" | "unsplitActiveTab" => meant.into_iter().for_each(|id| self.unsplit_terminals(id)),
            "join" | "joinActiveTab" => self.join_terminals(),
            "kill" | "killViewOrEditor" | "killActiveTab" => self.close_terminals(meant),
            "killEditor" => self.close_terminals(self.terminals.active.filter(|id| self.terminals.in_editor(*id)).into_iter().collect()),
            "killAll" => {
                let all: Vec<u32> = self.terminals.all.iter().map(|t| t.id).collect();
                all.into_iter().for_each(|id| self.kill_terminal(id));
            }
            "moveToEditor" | "moveToEditorActiveTab" => meant.into_iter().for_each(|id| self.move_to_editor(id, Show::default())),
            "moveToTerminalPanel" => self.move_to_panel(),
            "copySelection" => self.copy_terminal(false),
            "copyAndClearSelection" => self.copy_terminal(true),
            "copySelectionAsHtml" => match self.terminal_html() {
                Some((html, text)) => self.clipboard.write_html(&html, &text),
                None => self.warn("The terminal has no selection to copy"),
            },
            "paste" => {
                let text = self.clipboard.read_text();
                self.paste_carefully(text);
            }
            "pasteSelection" => self.paste_selection(),
            "selectAll" => {
                if let Some(terminal) = self.terminals.active() {
                    let mut screen = terminal.screen();
                    let (top, bottom, last) = (screen.grid().topmost_line(), screen.grid().bottommost_line(), screen.grid().last_column());
                    let mut selection = Selection::new(SelectionType::Simple, Point::new(top, Column(0)), Side::Left);
                    selection.update(Point::new(bottom, last), Side::Right);
                    screen.selection = Some(selection);
                }
            }
            "clearSelection" => {
                if !self.terminal_selects() {
                    return false;
                }
                if let Some(terminal) = self.terminals.active() {
                    terminal.screen().selection = None;
                }
            }
            "clear" => {
                if let Some(terminal) = self.terminals.active() {
                    terminal.screen().clear();
                    terminal.went.set(Went::Bottom);
                }
            }
            "scrollUp" => scroll(self, Scroll::Delta(1)),
            "scrollDown" => scroll(self, Scroll::Delta(-1)),
            "scrollUpPage" | "scrollDownPage" => {
                // A line of the page before stays in sight.
                let rows = self.terminals.active().map_or(1, |t| i32::from(t.size.rows) - 1).max(1);
                scroll(self, Scroll::Delta(if name == "scrollUpPage" { rows } else { -rows }));
            }
            "scrollToTop" => scroll(self, Scroll::Top),
            "scrollToBottom" => scroll(self, Scroll::Bottom),
            "focusNext" | "focusPrevious" => {
                let groups = &self.terminals.groups;
                if let Some(at) = self.terminals.shown.and_then(|a| self.terminals.group_of(a)) {
                    let step = if name == "focusNext" { 1 } else { groups.len() - 1 };
                    self.focus_terminal_at((at + step) % groups.len());
                }
            }
            "focusNextPane" | "focusPreviousPane" => {
                if let Some((at, group)) = self.terminals.active.and_then(|a| Some((a, self.terminals.groups[self.terminals.group_of(a)?].clone()))) {
                    let step = if name == "focusNextPane" { 1 } else { group.len() - 1 };
                    let place = group.iter().position(|i| *i == at).unwrap_or(0);
                    self.activate_terminal(group[(place + step) % group.len()]);
                    self.show_terminal(true);
                }
            }
            _ if name.starts_with("focusAtIndex") => {
                if let Some(index) = name[12..].parse::<usize>().ok().and_then(|n| n.checked_sub(1)) {
                    self.focus_terminal_at(index);
                }
            }
            "rename" => {
                if let Some(id) = self.terminals.active {
                    self.rename_terminal(id, false);
                }
            }
            "renameActiveTab" => {
                if let Some(id) = self.terminals.tabs.focus.or(self.terminals.shown) {
                    self.rename_terminal(id, true);
                }
            }
            "renameWithArg" => match args["name"].as_str().zip(self.terminals.active) {
                Some((new, id)) => self.name_terminal(id, new),
                None => self.warn("No name argument provided"),
            },
            "changeColor" | "changeColorActiveTab" => self.pick_terminal_color(meant),
            "changeIcon" | "changeIconActiveTab" => self.pick_terminal_icon(meant),
            "sizeToContentWidth" | "sizeToContentWidthActiveTab" => meant.into_iter().for_each(|id| self.fit_to_content(id)),
            "setDimensions" => self.ask_dimensions(),
            "relaunch" => {
                if let Some(id) = self.terminals.active {
                    self.relaunch_terminal(id);
                }
            }
            "runSelectedText" => {
                let Some((view, document)) = self.active() else { return true };
                let selection = view.selections.primary();
                let text = if selection.is_empty() { document.buffer.line(document.buffer.line_of(selection.head)).into_owned() } else { document.buffer.slice(selection.range()) };
                self.run_text(text.trim_end_matches('\n'));
            }
            "runActiveFile" => match self.active_path() {
                Some(path) => self.run_text(&crate::files::quote(&path.display().to_string())),
                None => self.warn("Only files on disk can be run in the terminal"),
            },
            "focusFind" => self.open_terminal_find(),
            "hideFind" => self.close_terminal_find(),
            "findNext" => self.terminal_find_next(true),
            "findPrevious" => self.terminal_find_next(false),
            "toggleFindCaseSensitive" | "toggleFindWholeWord" | "toggleFindRegex" => {
                let options = &mut self.terminals.find.options;
                match name {
                    "toggleFindCaseSensitive" => options.case ^= true,
                    "toggleFindWholeWord" => options.word ^= true,
                    _ => options.regex ^= true,
                }
                self.terminal_find_changed();
            }
            "scrollToPreviousCommand" => self.go_to_command(true, false),
            "scrollToNextCommand" => self.go_to_command(false, false),
            "selectToPreviousCommand" => self.go_to_command(true, true),
            "selectToNextCommand" => self.go_to_command(false, true),
            "selectToPreviousLine" | "selectToNextLine" => {
                let Some(terminal) = self.terminals.active() else { return true };
                let begun = terminal.selecting.get().unwrap_or(terminal.went.get());
                terminal.selecting.set(Some(begun));
                let now = terminal.line_of(terminal.went.get());
                let next = if name.contains("Next") { now + 1 } else { now.saturating_sub(1).max(terminal.screen().marks.gone) };
                terminal.went.set(Went::At(next));
                terminal.select_lines(Went::At(next), begun);
                terminal.show_line(next);
            }
            "runRecentCommand" => self.pick_command(),
            "goToRecentDirectory" => self.pick_folder(),
            "clearPreviousSessionHistory" => self.forget_history(),
            "copyLastCommand" | "copyLastCommandOutput" | "copyLastCommandAndLastCommandOutput" => {
                let Some(terminal) = self.terminals.active() else { return true };
                let Some(last) = terminal.screen().marks.ran.iter().rfind(|r| r.end.is_some()).cloned() else { return true };
                let output = terminal.text_between(last.output, last.end.unwrap_or(usize::MAX));
                let text = match name {
                    "copyLastCommand" => last.text.clone(),
                    "copyLastCommandOutput" => output,
                    _ if last.text.is_empty() => output,
                    _ => format!("{}\n{output}", last.text),
                };
                if !text.is_empty() {
                    self.clipboard.write_text(&text);
                }
            }
            "sendSequence" => match args["text"].as_str() {
                Some(text) => {
                    let text = self.fill_terminal(text, None);
                    if let Some(id) = self.terminals.active {
                        self.type_bytes(id, text.into_bytes());
                    }
                }
                None => self.prompt("Enter sequence to send to the terminal", "", |_, _| None, |app, text| {
                    let text = unescaped(text);
                    if let Some(id) = app.terminals.active {
                        app.type_bytes(id, text);
                    }
                }),
            },
            "sendSignal" => match args["signal"].as_str() {
                Some(signal) => self.signal_terminal(signal),
                None => {
                    let mut items: Vec<Item> = SIGNALS.iter().map(|(name, _, says)| Item::new(*name, move |app: &mut App| app.signal_terminal(name)).describe(*says)).collect();
                    let by_hand = |app: &mut App| app.prompt("Enter signal name (e.g., SIGTERM, SIGKILL)", "", |_, _| None, |app, name| app.signal_terminal(name));
                    items.push(Item::new("Manually enter signal", by_hand).heading(""));
                    self.pick("Select signal to send to terminal process", items);
                }
            },
            "searchWorkspace" => {
                let Some(text) = self.terminals.active.and_then(|id| self.selected_text(id)) else { return false };
                self.run("workbench.action.findInFiles");
                self.search.field.set(text.trim());
                self.start_search();
            }
            "openDetectedLink" => self.pick_link(),
            "openFileLink" => self.follow_last(true),
            "openUrlLink" => self.follow_last(false),
            "resizePaneLeft" | "resizePaneRight" | "resizePaneUp" | "resizePaneDown" => self.resize_pane(&name[10..]),
            "fontZoomIn" => self.zoom_terminals(1.0),
            "fontZoomOut" => self.zoom_terminals(-1.0),
            "fontZoomReset" => self.reset_setting("terminal.integrated.fontSize"),
            "toggleStickyScroll" => {
                let on = self.config.bool("terminal.integrated.stickyScroll.enabled");
                self.write_setting("terminal.integrated.stickyScroll.enabled", serde_json::json!(!on));
            }
            // These send what the shell has for it.
            "deleteWordLeft" => self.send_keys(b"\x17"),
            "deleteWordRight" => self.send_keys(b"\x1bd"),
            "deleteToLineStart" => self.send_keys(b"\x15"),
            "moveToLineStart" => self.send_keys(b"\x01"),
            "moveToLineEnd" => self.send_keys(b"\x05"),
            "openSettings" => self.open_settings("@feature:terminal"),
            "selectDefaultShell" => self.pick_default_profile(),
            _ => return false,
        }
        true
    }

    fn send_keys(&mut self, bytes: &[u8]) {
        if let Some(id) = self.terminals.active {
            self.type_bytes(id, bytes.to_vec());
        }
    }

    /// Runs text of the editor as commands, and leaves the keyboard where the settings want it.
    fn run_text(&mut self, text: &str) {
        let before = self.focus;
        self.show_terminal(true);
        if let Some(id) = self.terminals.active {
            self.type_bytes(id, format!("{}\r", text.replace("\r\n", "\r").replace('\n', "\r")).into_bytes());
        }
        if self.config.str("terminal.integrated.focusAfterRun") == "none" {
            self.focus = before;
        }
    }

    pub(super) fn zoom_terminals(&mut self, by: f64) {
        let size = (self.config.number("terminal.integrated.fontSize") + by).clamp(6.0, 100.0);
        self.write_setting("terminal.integrated.fontSize", serde_json::json!(size));
    }

    fn signal_terminal(&mut self, name: &str) {
        let Some((_, number, _)) = SIGNALS.iter().find(|(own, ..)| *own == name) else { return };
        if let Some(terminal) = self.terminals.active() {
            // SAFETY: sends a signal to the process that was started here.
            unsafe { libc::kill(terminal.pid, *number) };
        }
    }

    /// Makes a terminal larger or smaller beside others, or the panel around it, by four cells.
    fn resize_pane(&mut self, to: &str) {
        let Some(id) = self.terminals.active else { return };
        let Some(group) = self.terminals.group_of(id).map(|g| self.terminals.groups[g].clone()) else { return };
        let Some(cell) = self.terminals.get(id).map(|t| t.cell) else { return };
        let upright = matches!(self.panel_side(), crate::workbench::groups::Side::Left | crate::workbench::groups::Side::Right);
        let sideways = matches!(to, "Left" | "Right");
        let grows = matches!(to, "Right" | "Down");
        if sideways == upright {
            // Across the direction they stand in it is the panel that changes.
            let step = 4.0 * if sideways { cell.0 } else { cell.1 } * if grows { -1.0 } else { 1.0 };
            let size = if sideways { &mut self.panel.width } else { &mut self.panel.height };
            *size = (*size + step).max(77.0);
            return;
        }
        let at = group.iter().position(|i| *i == id).unwrap_or(0);
        // The last one is changed by the line before it.
        let line = if at + 1 == group.len() { at.checked_sub(1) } else { Some(at) };
        if let Some(line) = line {
            let step = 4.0 * if sideways { cell.0 } else { cell.1 } * if grows { 1.0 } else { -1.0 };
            self.drag_terminal_sash(group[line], (step, step));
        }
    }

    /// Makes a terminal as wide as the longest line that shows, or lets it follow the window again.
    fn fit_to_content(&mut self, id: u32) {
        let Some(terminal) = self.terminals.get_mut(id) else { return };
        if terminal.fixed != (None, None) {
            terminal.fixed = (None, None);
            return;
        }
        let longest = {
            let screen = terminal.screen();
            let top = -(screen.grid().display_offset() as i32);
            (top..=screen.grid().bottommost_line().0).map(|row| screen.line_text(Line(row)).0.chars().count()).max().unwrap_or(0)
        };
        let most = (4096.0 / terminal.cell.0) as usize;
        if longest.min(most) > terminal.size.columns as usize {
            terminal.fixed.0 = Some(longest.min(most) as u16);
        }
    }

    fn ask_dimensions(&mut self) {
        let Some(id) = self.terminals.active else { return };
        let check = |_: &App, text: &str| (!text.chars().all(|c| c.is_ascii_digit())).then(|| "Enter a number or leave empty size automatically".to_string());
        self.prompt("Enter a number of columns or leave empty for automatic width", "", check, move |app, text| {
            let columns = text.parse::<u16>().ok().filter(|n| *n > 0);
            app.prompt("Enter a number of rows or leave empty for automatic height", "", check, move |app, text| {
                if let Some(terminal) = app.terminals.get_mut(id) {
                    terminal.fixed = (columns, text.parse::<u16>().ok().filter(|n| *n > 0));
                }
                app.show_terminal(true);
            });
        });
    }

    // Commands that ran.

    /// Goes to the command before or after, selecting up to it if asked to.
    fn go_to_command(&mut self, back: bool, select: bool) {
        let Some((id, terminal)) = self.terminals.active.and_then(|id| Some((id, self.terminals.get(id)?))) else { return };
        if select {
            terminal.selecting.set(Some(terminal.selecting.get().unwrap_or(terminal.went.get())));
        } else {
            terminal.selecting.set(None);
        }
        let there = terminal.go(back);
        if let Some(begun) = terminal.selecting.get() {
            terminal.select_lines(terminal.went.get(), begun);
        }
        self.terminals.flash = there.map(|(line, count)| (id, line, count, std::time::Instant::now()));
    }

    /// Goes to a command, above what it wrote.
    pub fn go_to_line_of_terminal(&mut self, id: u32, number: usize) {
        let Some(terminal) = self.terminals.get(id) else { return };
        let Some(ran) = terminal.screen().marks.ran.iter().find(|r| r.line == number).cloned() else { return };
        terminal.went.set(Went::At(ran.prompt));
        terminal.show_line(ran.prompt);
        self.terminals.flash = Some((id, ran.prompt, ran.head(), std::time::Instant::now()));
    }

    /// What can be done with a command, at the mark beside its prompt.
    pub fn command_menu(&mut self, id: u32, line: usize, right: bool) {
        self.activate_terminal(id);
        let Some(terminal) = self.terminals.get(id) else { return };
        let Some(ran) = terminal.screen().marks.ran.iter().find(|r| r.line == line).cloned() else { return };
        let mut entries = Vec::new();
        if right {
            entries.push(Entry::action("Toggle Visibility", |app: &mut App| app.pick_decorations()));
        }
        let text = ran.text.clone();
        if !text.is_empty() {
            let (again, copied, trusted) = (text.clone(), text.clone(), ran.trusted);
            entries.push(Entry::action("Rerun Command", move |app: &mut App| app.run_again(&again, trusted)));
            entries.push(Entry::Separator);
            entries.push(Entry::action("Copy Command", move |app: &mut App| app.clipboard.write_text(&copied)));
        }
        if ran.has_output() {
            let output = terminal.text_between(ran.output, ran.end.unwrap_or(usize::MAX));
            let both = if text.is_empty() { output.clone() } else { format!("{text}\n{output}") };
            let plain = output.clone();
            entries.push(Entry::action("Copy Command and Output", move |app: &mut App| app.clipboard.write_text(&both)));
            entries.push(Entry::action("Copy Output", move |app: &mut App| app.clipboard.write_text(&plain)));
            let (from, to) = (ran.output, ran.end.unwrap_or(ran.output + 1).max(ran.output + 1) - 1);
            entries.push(Entry::action("Copy Output as HTML", move |app: &mut App| {
                let html = app.terminals.get(id).and_then(|terminal| {
                    let screen = terminal.screen();
                    let (from, to) = (screen.line_numbered(from)?, screen.line_numbered(to)?);
                    Some(app.html_of(&screen, Point::new(from, Column(0)), Point::new(to, screen.grid().last_column())))
                });
                if let Some(html) = html {
                    app.clipboard.write_html(&html, &output);
                }
            }));
        }
        if !entries.is_empty() {
            entries.push(Entry::Separator);
        }
        entries.push(Entry::action("Run Recent Command", |app: &mut App| app.run("workbench.action.terminal.runRecentCommand")));
        entries.push(Entry::action("Go To Recent Directory", |app: &mut App| app.run("workbench.action.terminal.goToRecentDirectory")));
        entries.push(Entry::Separator);
        entries.push(Entry::action("Learn About Shell Integration", |app: &mut App| app.open_url("https://code.visualstudio.com/docs/terminal/shell-integration")));
        let place = self.regions.iter().rev().find(|r| r.hit == crate::workbench::Hit::Mark(id, line)).map(|r| r.rect);
        let at = place.map_or(self.mouse, |r| (r.x, r.bottom()));
        self.open_menu(Menu::new(at, entries));
    }

    /// Runs a command once more. What only some program claims to have been one is asked about.
    pub(super) fn run_again(&mut self, text: &str, trusted: bool) {
        if trusted {
            return self.type_command(text);
        }
        let own = text.to_string();
        let yes: crate::workbench::quick::Action = std::rc::Rc::new(move |app: &mut App| app.type_command(&own));
        self.notify("info", &format!("Do you want to run the command: {text}"), vec![("Yes", yes), ("No", std::rc::Rc::new(|_: &mut App| {}))]);
    }

    /// Where marks are shown: beside commands, at the right, both or not at all.
    fn pick_decorations(&mut self) {
        let now = self.config.str("terminal.integrated.shellIntegration.decorationsEnabled").to_string();
        let (gutter, ruler) = (matches!(now.as_str(), "both" | "gutter"), matches!(now.as_str(), "both" | "overviewRuler"));
        let set = |gutter: bool, ruler: bool| {
            let value = match (gutter, ruler) {
                (true, true) => "both",
                (true, false) => "gutter",
                (false, true) => "overviewRuler",
                _ => "never",
            };
            move |app: &mut App| app.write_setting("terminal.integrated.shellIntegration.decorationsEnabled", serde_json::json!(value))
        };
        let tick = |on: bool| if on { "check" } else { "blank" };
        let items = vec![
            Item::new("Gutter command decorations", set(!gutter, ruler)).icon(tick(gutter)),
            Item::new("Overview ruler command decorations", set(gutter, !ruler)).icon(tick(ruler)),
        ];
        self.pick("Toggle visibility", items);
    }
}

const SIGNALS: [(&str, i32, &str); 9] = [
    ("SIGINT", libc::SIGINT, "Interrupt process (Ctrl+C)"),
    ("SIGTERM", libc::SIGTERM, "Terminate process gracefully"),
    ("SIGKILL", libc::SIGKILL, "Force kill process"),
    ("SIGSTOP", libc::SIGSTOP, "Stop process"),
    ("SIGCONT", libc::SIGCONT, "Continue process"),
    ("SIGHUP", libc::SIGHUP, "Hangup"),
    ("SIGQUIT", libc::SIGQUIT, "Quit process"),
    ("SIGUSR1", libc::SIGUSR1, "User-defined signal 1"),
    ("SIGUSR2", libc::SIGUSR2, "User-defined signal 2"),
];

/// Text with `\n`, `\r`, `\e` and `\x1b` as they are typed.
fn unescaped(text: &str) -> Vec<u8> {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('e') => out.push('\x1b'),
            Some('x') => {
                let digits: String = chars.clone().take(2).collect();
                if let Some(c) = u32::from_str_radix(&digits, 16).ok().and_then(char::from_u32) {
                    out.push(c);
                    chars.nth(1);
                }
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out.into_bytes()
}
