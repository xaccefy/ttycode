//! Finding text in what a terminal shows and has shown.

use std::ops::Range;

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;

use super::super::field::{Field, Look};
use super::super::find::{Options, pattern};
use super::super::{App, FieldId, Focus, Hit};
use super::Terminal;
use crate::gfx::{Ink, Painter, Pointer, Rect};
use crate::text::words::{Class, SEPARATORS, classify};

/// The box to find text with, and what it found in the active terminal.
#[derive(Default)]
pub struct Finding {
    pub open: bool,
    pub field: Field,
    pub options: Options,
    pub invalid: bool,
    /// In the order they stand in, rows counted from the first the terminal ever had.
    pub found: Vec<Place>,
    pub current: Option<usize>,
    /// What was looked for in which terminal, to notice that it is no longer that.
    of: Option<(u32, String, Options)>,
}

/// Text that may go over several rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub start: (usize, usize),
    /// The last cell, which belongs to it.
    pub end: (usize, usize),
}

impl Place {
    /// The cells of it that are in a row of so many columns.
    pub fn cells(&self, row: usize, columns: usize) -> Option<Range<usize>> {
        if row < self.start.0 || row > self.end.0 {
            return None;
        }
        let from = if row == self.start.0 { self.start.1 } else { 0 };
        let to = if row == self.end.0 { self.end.1 + 1 } else { columns };
        Some(from..to)
    }
}

/// More than this many places are not looked for, as in VS Code.
const MOST: usize = 1000;

impl Terminal {
    /// The line with such a number, if it is still there.
    pub(super) fn line_numbered(&self, number: usize) -> Option<Line> {
        self.screen().line_numbered(number)
    }

    /// Every place a text is found at.
    fn search(&self, text: &str, options: Options) -> Result<Vec<Place>, regex::Error> {
        let mut out = Vec::new();
        if text.is_empty() {
            return Ok(out);
        }
        let pattern = pattern(text, options)?;
        let term = self.screen();
        let grid = term.grid();
        let first = term.marks.gone + grid.history_size();
        let regular = |c: Option<char>| c.is_some_and(|c| classify(c, SEPARATORS) == Class::Regular);
        // Rows that wrap are one line; `cells` says which byte of it is where.
        let mut line = String::new();
        let mut cells: Vec<(usize, (usize, usize))> = Vec::new();
        for row in grid.topmost_line().0..=grid.bottommost_line().0 {
            let number = first.saturating_add_signed(row as isize);
            let cells_of_row = &grid[Line(row)];
            for column in 0..grid.columns() {
                let cell = &cells_of_row[Column(column)];
                if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    cells.push((line.len(), (number, column)));
                    line.push(cell.c);
                }
            }
            if cells_of_row[grid.last_column()].flags.contains(Flags::WRAPLINE) {
                continue;
            }
            let length = line.trim_end().len();
            for found in pattern.find_iter(&line[..length]) {
                if found.is_empty() {
                    continue;
                }
                if options.word && (regular(line[..found.start()].chars().next_back()) || regular(line[found.end()..].chars().next())) {
                    continue;
                }
                let at = |byte: usize| cells[cells.partition_point(|(b, _)| *b <= byte) - 1].1;
                out.push(Place { start: at(found.start()), end: at(found.end() - 1) });
            }
            line.clear();
            cells.clear();
        }
        if out.len() > MOST {
            out.drain(..out.len() - MOST);
        }
        Ok(out)
    }

    /// Scrolls so that a line can be seen, with some of what is around it.
    pub(super) fn show_line(&self, number: usize) {
        let Some(line) = self.line_numbered(number) else { return };
        let mut term = self.screen();
        let (offset, rows) = (term.grid().display_offset() as i32, term.grid().screen_lines() as i32);
        let shown = line.0 + offset;
        if shown < 0 || shown >= rows {
            let wanted = (rows / 2 - line.0).max(0);
            term.scroll_display(Scroll::Delta(wanted - offset));
        }
    }
}

impl App {
    pub(super) fn open_terminal_find(&mut self) {
        if self.terminals.active.is_none() {
            return;
        }
        let selected = self.terminals.active().and_then(|t| t.screen().selection_to_string()).filter(|t| !t.is_empty() && !t.contains('\n'));
        let find = &mut self.terminals.find;
        find.open = true;
        if let Some(text) = selected {
            find.field.set(&text);
        }
        find.field.select_all();
        self.focus = Focus::Field(FieldId::Terminal);
        self.terminal_find_changed();
    }

    pub(super) fn close_terminal_find(&mut self) {
        self.terminals.find.open = false;
        self.terminals.find.found.clear();
        self.terminals.find.of = None;
        if self.focus == Focus::Field(FieldId::Terminal) {
            self.focus = Focus::Terminal;
        }
    }

    /// The text or an option changed: looks for the last place anew.
    pub fn terminal_find_changed(&mut self) {
        self.terminals.find.of = None;
        self.terminals.find.current = None;
        self.refresh_terminal_find(true);
        self.show_found();
    }

    /// Looks again when something was written meanwhile, or another terminal is shown.
    pub(super) fn refresh_terminal_find(&mut self, written: bool) {
        let Some(id) = self.terminals.active.filter(|_| self.terminals.find.open) else { return };
        let wanted = (id, self.terminals.find.field.text().to_string(), self.terminals.find.options);
        if !written && self.terminals.find.of.as_ref() == Some(&wanted) {
            return;
        }
        let Some(terminal) = self.terminals.get(id) else { return };
        let result = terminal.search(&wanted.1, wanted.2);
        let find = &mut self.terminals.find;
        let before = find.current.and_then(|c| find.found.get(c)).copied();
        find.invalid = result.is_err();
        find.found = result.unwrap_or_default();
        let kept = before.and_then(|b| find.found.iter().position(|p| *p == b));
        find.current = kept.or(find.found.len().checked_sub(1));
        find.of = Some(wanted);
    }

    /// Goes to the next place down, or up, and around the ends.
    pub(super) fn terminal_find_next(&mut self, down: bool) {
        self.refresh_terminal_find(false);
        let find = &mut self.terminals.find;
        let count = find.found.len();
        if count == 0 {
            return;
        }
        find.current = Some(match (find.current, down) {
            (Some(at), true) => (at + 1) % count,
            (Some(at), false) => (at + count - 1) % count,
            (None, _) => count - 1,
        });
        self.show_found();
    }

    fn show_found(&self) {
        let find = &self.terminals.find;
        if let (Some(terminal), Some(place)) = (self.terminals.active(), find.current.and_then(|c| find.found.get(c))) {
            terminal.show_line(place.start.0);
        }
    }

    /// The box itself, at the top right of the terminal.
    pub(super) fn paint_terminal_find(&mut self, p: &mut Painter<Hit>, rect: Rect) {
        let theme = self.theme.clone();
        let (width, counted) = (419.0f32.min(rect.w - 84.0).max(170.0), rect.w > 411.0);
        let place = Rect::new((rect.right() - 28.0 - width).max(rect.x), rect.y, width, 37.0);
        p.lifted(place, 4.0);
        p.rounded_corners(place, [0.0, 0.0, 4.0, 4.0], theme.color("editorWidget.background"));
        if let Some(border) = theme.get("widget.border").or(theme.get("editorWidget.border")) {
            // It hangs from the edge above: only the lower corners are round.
            p.clipped(place, |p| p.border(Rect { y: place.y - 8.0, h: place.h + 8.0, ..place }, 4.0, p.hairline(), border));
            p.hline(place.x, place.y, place.w, border);
        }
        p.region(place, Hit::Nothing, Pointer::Default);
        let input = Rect::new(place.x + 5.0, place.y + 5.0, place.w - 79.0 - if counted { 78.0 } else { 0.0 }, 27.0);
        let find = &self.terminals.find;
        let (count, current, options, invalid) = (find.found.len(), find.current, find.options, find.invalid);
        let missing = count == 0 && !find.field.is_empty();
        let look = Look { placeholder: "Find", focused: self.focus == Focus::Field(FieldId::Terminal), size: 13.0, invalid, right: 66.0, letters: super::super::field::Letters::Own };
        self.terminals.find.field.paint(p, input, &theme, look, Hit::Field(FieldId::Terminal));
        for (index, (icon, tooltip, on, command)) in [
            ("case-sensitive", "Match Case", options.case, "workbench.action.terminal.toggleFindCaseSensitive"),
            ("whole-word", "Match Whole Word", options.word, "workbench.action.terminal.toggleFindWholeWord"),
            ("regex", "Use Regular Expression", options.regex, "workbench.action.terminal.toggleFindRegex"),
        ]
        .into_iter()
        .enumerate()
        {
            self.paint_toggle(p, Rect::new(input.right() - 66.0 + index as f32 * 22.0, input.y + 3.0, 20.0, 20.0), icon, tooltip, on, command);
        }
        let text = match current.filter(|_| count > 0) {
            Some(at) => format!("{} of {count}{}", at + 1, if count >= MOST { "+" } else { "" }),
            None => "No results".into(),
        };
        let color = theme.color(if missing { "errorForeground" } else { "editorWidget.foreground" });
        if counted {
            p.text_fit(Rect::new(input.right() + 5.0, input.y, 73.0, input.h), &text, Ink::new(12.0, color));
        }
        let mut x = place.right() - 71.0;
        for (icon, tooltip, command) in [
            ("arrow-up", "Previous Match", "workbench.action.terminal.findPrevious"),
            ("arrow-down", "Next Match", "workbench.action.terminal.findNext"),
            ("close", "Close", "workbench.action.terminal.hideFind"),
        ] {
            let ink = theme.color("icon.foreground");
            self.paint_action_if(p, Rect::new(x, input.y + 3.5, 20.0, 20.0), (icon, ink, ink.alpha(ink.a * 0.3)), &self.hint(tooltip, command), Hit::command(command), icon == "close" || count > 0);
            x += 23.0;
        }
    }
}

impl Terminal {
    /// The text of rows from one number up to another.
    pub(super) fn text_between(&self, from: usize, to: usize) -> String {
        let term = self.screen();
        let grid = term.grid();
        let first = term.marks.gone + grid.history_size();
        let mut out = String::new();
        for row in grid.topmost_line().0..=grid.bottommost_line().0 {
            let number = first.saturating_add_signed(row as isize);
            if number < from || number >= to {
                continue;
            }
            let cells = &grid[Line(row)];
            let line: String = (0..grid.columns()).map(|c| &cells[Column(c)]).filter(|c| !c.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)).map(|c| c.c).collect();
            if cells[grid.last_column()].flags.contains(Flags::WRAPLINE) {
                out.push_str(&line);
            } else {
                out.push_str(line.trim_end());
                out.push('\n');
            }
        }
        out.trim_end().to_string()
    }
}
