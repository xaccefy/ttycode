//! One look at a document: what is selected in it, where it is scrolled to and what is folded.

use unicode_segmentation::UnicodeSegmentation;

use super::document::{Document, DocumentId};
use super::folding::Folded;
use super::lines::{LineMap, Row, Wrapping};
use crate::config::Config;
use crate::text::{self, Buffer, Position, Selection, Selections, words};

/// The size of the text of a view, known once it was painted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub line_height: f32,
    pub cell: f32,
    /// The part of the view that shows text.
    pub width: f32,
    pub height: f32,
}

impl Default for Metrics {
    fn default() -> Metrics {
        Metrics { line_height: 18.0, cell: 7.8, width: 800.0, height: 600.0 }
    }
}

/// How the view should follow the cursor with the next frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reveal {
    /// Scroll as little as it takes.
    Minimal,
    /// Put the cursor in the middle.
    Center,
    /// Put it in the middle if it is outside of the view.
    CenterIfOutside,
    Top,
    /// Put another place in the middle.
    At(usize),
}

pub struct View {
    pub document: DocumentId,
    pub selections: Selections,
    pub scroll_x: f32,
    pub scroll_y: f32,
    pub metrics: Metrics,
    pub map: LineMap,
    pub folded: Folded,
    /// Turns wrapping on or off for this view, whatever the settings say.
    pub wrap: Option<bool>,
    pub reveal: Option<Reveal>,
    /// Closing characters typed by the editor, which typing them passes over.
    pub auto_closed: Vec<usize>,
    /// Earlier selections, for `cursorUndo`.
    pub history: Vec<Selections>,
    /// Smaller selections that were expanded from, for shrinking again.
    pub expanded: Vec<Selections>,
    /// `editor.action.setSelectionAnchor`
    pub mark: Option<usize>,
    /// The widest line painted so far, in cells.
    pub widest: usize,
    pub snippet: Option<super::snippet::Session>,
    /// A place whose lines stand out while something like it is being picked.
    pub lit: Option<std::ops::Range<usize>>,
    /// Which of the lines that stick to the top the keyboard is on.
    pub stuck: Option<usize>,
    /// Ends with its last line, whatever the settings say.
    pub bounded: bool,
    /// Room kept above the first line for the box that lies over the top of the text.
    pub room: f32,
}

impl View {
    pub fn new(document: DocumentId) -> View {
        View {
            document,
            selections: Selections::default(),
            scroll_x: 0.0,
            scroll_y: 0.0,
            metrics: Metrics::default(),
            map: LineMap::default(),
            folded: Folded::default(),
            wrap: None,
            room: 0.0,
            reveal: None,
            auto_closed: Vec::new(),
            history: Vec::new(),
            expanded: Vec::new(),
            mark: None,
            widest: 0,
            snippet: None,
            lit: None,
            stuck: None,
            bounded: false,
        }
    }

    /// Another view of the same document, at the same place.
    pub fn copy(&self) -> View {
        let mut copy = View::new(self.document);
        copy.selections = self.selections.clone();
        copy.folded = self.folded.clone();
        copy.wrap = self.wrap;
        (copy.scroll_x, copy.scroll_y) = (self.scroll_x, self.scroll_y);
        copy
    }

    pub fn head(&self) -> usize {
        self.selections.primary().head
    }

    /// Selects something else and follows it.
    pub fn select(&mut self, selections: Selections) {
        if selections != self.selections {
            self.history.push(std::mem::replace(&mut self.selections, selections));
            if self.history.len() > 50 {
                self.history.remove(0);
            }
            self.expanded.clear();
        }
        self.reveal = Some(Reveal::Minimal);
    }

    pub fn wrapping(&self, document: &Document, config: &Config) -> Wrapping {
        let language = &document.language;
        let setting = config.str_for("editor.wordWrap", language);
        let column = config.number_for("editor.wordWrapColumn", language) as usize;
        let across = ((self.metrics.width - 14.0) / self.metrics.cell).floor().max(8.0) as usize;
        let width = match (self.wrap, setting) {
            (Some(false), _) => None,
            (Some(true), _) | (None, "on") => Some(across),
            (None, "wordWrapColumn") => Some(column),
            (None, "bounded") => Some(column.min(across)),
            _ => None,
        };
        let indent = match config.str_for("editor.wrappingIndent", language) {
            "none" => None,
            "indent" => Some(1),
            "deepIndent" => Some(2),
            _ => Some(0),
        };
        Wrapping { width, indent, tab: document.indent.tab }
    }

    /// Brings the rows up to date with the text and the settings.
    pub fn layout(&mut self, document: &Document, config: &Config) {
        let wrapping = self.wrapping(document, config);
        self.map.update(&document.buffer, wrapping, &self.folded);
    }

    /// Takes note that the text changed, here or in another view of it.
    pub fn text_changed(&mut self, changes: &[text::Change], own: bool) {
        for change in changes {
            self.folded.changed(change.start.line, change.end.line, change.new_lines);
        }
        if !own {
            self.selections = self.selections.shift(changes);
        }
        for change in changes {
            let inserted = change.text.chars().count();
            // These are characters, not places between them: text put in front pushes them on.
            self.auto_closed.retain_mut(|at| {
                let gone = change.range.contains(at);
                if *at >= change.range.end {
                    *at = *at - change.range.len() + inserted;
                }
                !gone
            });
        }
        if let Some(mark) = &mut self.mark {
            changes.iter().for_each(|change| *mark = text::selection::shift(*mark, change));
        }
        if let Some(snippet) = &mut self.snippet {
            snippet.follow(changes);
        }
    }

    // Where things are.

    /// The cell of a place in its row.
    pub fn cell_of(&self, buffer: &Buffer, position: Position, tab: usize) -> (usize, usize) {
        let index = self.map.row_of(position);
        let row = self.map.row(buffer, index);
        if row.line != position.line {
            return (index, 0);
        }
        let line = buffer.line(position.line);
        if row.is_first() {
            return (index, text::visual_column(&line, position.column, tab));
        }
        let part: String = line.chars().skip(row.start).take(position.column.saturating_sub(row.start)).collect();
        (index, row.indent + text::visual_column(&part, usize::MAX, tab))
    }

    /// The place at a cell of a row, the nearest one where there is none.
    pub fn at_cell(&self, buffer: &Buffer, index: usize, cell: usize, tab: usize) -> usize {
        let row = self.map.row(buffer, index);
        if row.spacer {
            // Nothing is there: the end of the line above.
            return if row.line == 0 { 0 } else { buffer.line_end(row.line - 1) };
        }
        buffer.line_start(row.line) + self.column_in_row(buffer, row, cell, tab)
    }

    fn column_in_row(&self, buffer: &Buffer, row: Row, cell: usize, tab: usize) -> usize {
        let line = buffer.line(row.line);
        if row.is_first() && !row.continues {
            return text::column_at_visual(&line, cell, tab);
        }
        let part: String = line.chars().skip(row.start).take(row.end - row.start).collect();
        let column = row.start + text::column_at_visual(&part, cell.saturating_sub(row.indent), tab);
        // The end of a row that goes on is the start of the next one.
        if row.continues { column.min(row.end.saturating_sub(1)) } else { column }
    }

    /// How many whole rows fit.
    pub fn page(&self) -> usize {
        ((self.metrics.height / self.metrics.line_height).floor() as usize).max(1)
    }

    pub fn first_row(&self) -> usize {
        self.map.row_at(self.scroll_y, self.metrics.line_height).floor().max(0.0) as usize
    }

    /// The farthest the view scrolls down.
    pub fn max_scroll(&self, config: &Config) -> f32 {
        let below = if config.bool("editor.scrollBeyondLastLine") && !self.bounded { self.metrics.height - self.metrics.line_height } else { 0.0 };
        (self.end_scroll(config) + below).max(0.0)
    }

    /// How far down the last line is at the lower edge; below zero where all lines fit.
    pub fn end_scroll(&self, config: &Config) -> f32 {
        let padding = config.number("editor.padding.top") as f32 + config.number("editor.padding.bottom") as f32 + self.room;
        self.map.height(self.metrics.line_height) + padding - self.metrics.height
    }

    /// Scrolls so that the cursor is where [`View::reveal`] wants it.
    pub fn follow_cursor(&mut self, document: &Document, config: &Config) {
        let Some(reveal) = self.reveal.take() else { return };
        let buffer = &document.buffer;
        let place = if let Reveal::At(at) = reveal { at } else { self.head() };
        let (row, cell) = self.cell_of(buffer, buffer.position(place), document.indent.tab);
        let Metrics { line_height, height, .. } = self.metrics;
        let top = self.map.top_of(row, line_height) + config.number("editor.padding.top") as f32 + self.room;
        let margin = (config.number("editor.cursorSurroundingLines") as f32 * line_height).min((height - line_height) / 2.0).max(0.0);
        let outside = top < self.scroll_y || top + line_height > self.scroll_y + height;
        let sticky = if config.bool("editor.stickyScroll.enabled") && reveal == Reveal::Minimal && row > 0 { 0.0 } else { margin };
        match reveal {
            Reveal::Center | Reveal::At(_) => self.scroll_y = top - (height - line_height) / 2.0,
            Reveal::CenterIfOutside if outside => self.scroll_y = top - (height - line_height) / 2.0,
            Reveal::Top => self.scroll_y = top,
            _ => {
                if top - margin.max(sticky) < self.scroll_y {
                    self.scroll_y = top - margin.max(sticky);
                } else if top + line_height + margin > self.scroll_y + height {
                    self.scroll_y = top + line_height + margin - height;
                }
            }
        }
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll(config));
        self.follow_sideways(cell, config);
    }

    /// Scrolls sideways so that a cell is in sight.
    pub fn follow_sideways(&mut self, cell: usize, config: &Config) {
        let width = self.metrics.cell;
        let x = cell as f32 * width;
        // Some room beside the cursor, as `editor.revealHorizontalRightPadding` has.
        let room = (15.0 * width).min(self.metrics.width / 4.0);
        if self.map.is_plain() || self.wrap == Some(false) || config.str("editor.wordWrap") == "off" {
            if x < self.scroll_x {
                self.scroll_x = (x - room).max(0.0);
            } else if x + room > self.scroll_x + self.metrics.width {
                self.scroll_x = x + room - self.metrics.width;
            }
        } else {
            self.scroll_x = 0.0;
        }
    }

    // Moving.

    /// Moves every cursor by `to`; one with something selected and `extend` off starts from the
    /// side of the selection it moves towards.
    pub fn move_each(&mut self, extend: bool, mut to: impl FnMut(&View, &Selection) -> Selection) {
        let moved: Vec<Selection> = self.selections.iter().map(|s| to(self, s)).collect();
        let list = moved.into_iter().zip(self.selections.iter()).map(|(m, s)| Selection { anchor: if extend { s.anchor } else { m.head }, ..m }).collect();
        let selections = Selections::new(list, self.selections.primary_index());
        self.select(selections);
    }

    pub fn left(&mut self, buffer: &Buffer, count: usize, extend: bool) {
        self.move_each(extend, |_, s| {
            if !extend && !s.is_empty() {
                return Selection::caret(s.start());
            }
            Selection::caret((0..count).fold(s.head, |at, _| previous_unit(buffer, at)))
        });
    }

    pub fn right(&mut self, buffer: &Buffer, count: usize, extend: bool) {
        self.move_each(extend, |_, s| {
            if !extend && !s.is_empty() {
                return Selection::caret(s.end());
            }
            Selection::caret((0..count).fold(s.head, |at, _| next_unit(buffer, at)))
        });
    }

    /// Moves up or down by `rows`, keeping to the column the movement began in.
    pub fn vertical(&mut self, buffer: &Buffer, rows: isize, extend: bool, tab: usize) {
        self.move_each(extend, |view, s| {
            let from = match (extend || s.is_empty(), rows < 0) {
                (true, _) => s.head,
                (false, true) => s.start(),
                (false, false) => s.end(),
            };
            view.vertically(buffer, Selection { anchor: s.anchor, head: from, goal: s.goal }, rows, tab)
        });
    }

    fn vertically(&self, buffer: &Buffer, s: Selection, rows: isize, tab: usize) -> Selection {
        let (row, cell) = self.cell_of(buffer, buffer.position(s.head), tab);
        let goal = s.goal.unwrap_or(cell);
        let last = self.map.row_count().saturating_sub(1);
        let target = row as isize + rows;
        let head = if target < 0 {
            0
        } else if target as usize > last {
            buffer.len()
        } else {
            self.at_cell(buffer, target as usize, goal, tab)
        };
        Selection { anchor: head, head, goal: Some(goal) }
    }

    /// To the first character that is not a space, or from there to the very start.
    pub fn home(&mut self, buffer: &Buffer, extend: bool) {
        self.move_each(extend, |view, s| {
            let position = buffer.position(s.head);
            let row = view.map.row(buffer, view.map.row_of(position));
            let line = buffer.line(position.line);
            let text = line.chars().skip(row.start).take(row.end - row.start);
            let first = row.start + text.clone().take_while(|c| c.is_whitespace()).count();
            let first = if first == row.end { row.start } else { first };
            let column = if position.column == first { row.start } else { first };
            Selection::caret(buffer.line_start(position.line) + column)
        });
    }

    pub fn end(&mut self, buffer: &Buffer, extend: bool) {
        self.move_each(extend, |view, s| {
            let position = buffer.position(s.head);
            let row = view.map.row(buffer, view.map.row_of(position));
            // On a row that goes on, the end is before its last character; again, the line's end.
            let column = if row.continues && position.column + 1 != row.end { row.end - 1 } else { buffer.line_len(position.line) };
            Selection::caret(buffer.line_start(position.line) + column)
        });
    }

    /// Moves by words with one of the functions in [`words`].
    pub fn by_words(&mut self, buffer: &Buffer, extend: bool, separators: &str, step: fn(&Buffer, usize, &str) -> usize) {
        self.move_each(extend, |_, s| Selection::caret(step(buffer, s.head, separators)));
    }

    pub fn to(&mut self, at: usize, extend: bool) {
        self.move_each(extend, |_, _| Selection::caret(at));
    }

    /// Adds a cursor on the row above the first or below the last one.
    pub fn add_cursor(&mut self, buffer: &Buffer, rows: isize, tab: usize) {
        let mut list: Vec<Selection> = self.selections.iter().copied().collect();
        let added: Vec<Selection> = list.iter().map(|s| self.vertically(buffer, *s, rows, tab)).collect();
        let primary = list.len();
        list.extend(added);
        let selections = Selections::new(list, primary);
        self.select(selections);
    }

    /// Selects a rectangle of cells between two corners.
    pub fn select_block(&mut self, buffer: &Buffer, from: (usize, usize), to: (usize, usize), tab: usize) {
        let rows: Vec<usize> = if from.0 <= to.0 { (from.0..=to.0).collect() } else { (to.0..=from.0).rev().collect() };
        let list: Vec<Selection> = rows
            .into_iter()
            .filter(|row| {
                // Lines that do not reach the rectangle are left out.
                let shown = self.map.row(buffer, *row);
                let width = text::visual_column(&buffer.line(shown.line), shown.end, tab);
                width >= from.1.min(to.1) || from.0 == to.0
            })
            .map(|row| Selection::new(self.at_cell(buffer, row, from.1, tab), self.at_cell(buffer, row, to.1, tab)))
            .collect();
        let last = list.len().saturating_sub(1);
        if !list.is_empty() {
            let selections = Selections::new(list, last);
            self.select(selections);
        }
    }

    /// Unfolds what hides any of the cursors.
    pub fn reveal_folded(&mut self, buffer: &Buffer) {
        if self.folded.is_empty() {
            return;
        }
        for selection in self.selections.clone().iter() {
            self.folded.reveal(buffer.line_of(selection.head));
        }
    }

    /// The word the primary cursor is on.
    pub fn word(&self, buffer: &Buffer, separators: &str) -> Option<std::ops::Range<usize>> {
        words::word_at(buffer, self.head(), separators)
    }
}

/// The start of what a person sees as the character before `at`.
pub fn previous_unit(buffer: &Buffer, at: usize) -> usize {
    match buffer.char_before(at) {
        None => 0,
        Some('\n') => at - 1,
        Some(c) if c.is_ascii() && buffer.char_at(at).is_none_or(|c| c.is_ascii()) => at - 1,
        Some(_) => {
            let position = buffer.position(at);
            let line: String = buffer.line(position.line).chars().take(position.column).collect();
            at - line.graphemes(true).next_back().map_or(1, |g| g.chars().count())
        }
    }
}

/// The end of what a person sees as the character after `at`.
pub fn next_unit(buffer: &Buffer, at: usize) -> usize {
    match buffer.char_at(at) {
        None => buffer.len(),
        Some('\n') => at + 1,
        Some(c) if c.is_ascii() && buffer.char_at(at + 1).is_none_or(|c| c.is_ascii()) => at + 1,
        Some(_) => {
            let position = buffer.position(at);
            let line: String = buffer.line(position.line).chars().skip(position.column).collect();
            at + line.graphemes(true).next().map_or(1, |g| g.chars().count())
        }
    }
}
