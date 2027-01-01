//! Which part of which line is on which row, with long lines wrapped and folded ones left out.

use std::ops::Range;
use std::rc::Rc;

use super::folding::Folded;
use crate::text::{Buffer, Position, char_width};

/// How lines are laid out in rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Wrapping {
    /// Cells in a row; `None` lets lines run on.
    pub width: Option<usize>,
    /// Extra indentation of the rows a line goes on in: `None` starts them at the left edge.
    pub indent: Option<usize>,
    pub tab: usize,
}

/// A piece of a line shown on a row of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub line: usize,
    /// Characters of the line on this row.
    pub start: usize,
    pub end: usize,
    /// Cells the row is moved in by.
    pub indent: usize,
    /// Whether the line goes on in the next row.
    pub continues: bool,
    /// Room kept free above `line`, with nothing on it.
    pub spacer: bool,
}

impl Row {
    pub fn is_first(&self) -> bool {
        self.start == 0
    }
}

/// Where a line breaks, and how far the rows after the first are moved in.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Breaks {
    at: Vec<usize>,
    indent: usize,
}

/// Empty rows above a line, which a diff needs where the other side has more lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spacer {
    pub line: usize,
    pub rows: usize,
}

/// Room above a line that is not as high as rows are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gap {
    pub line: usize,
    pub height: f32,
    /// Right above the text of the line, rather than above the empty rows there are over it.
    pub close: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Key {
    version: u64,
    wrapping: Wrapping,
    folded: Folded,
    spacers: Rc<[Spacer]>,
    gaps: Rc<[Gap]>,
    hidden: Rc<[Range<usize>]>,
}

/// Turns rows into lines and back. Kept between frames, and made again when something changed.
#[derive(Default)]
pub struct LineMap {
    key: Option<Key>,
    /// Set by whoever aligns this text with another; sorted by line.
    pub spacers: Option<Rc<[Spacer]>>,
    /// Set by whoever puts something between the lines; sorted by line.
    pub gaps: Option<Rc<[Gap]>>,
    /// Lines that are left out whatever is folded, in order.
    pub hidden: Option<Rc<[Range<usize>]>>,
    lines: usize,
    /// The first row of each line, with the number of rows at the end; empty when every line is
    /// one row.
    starts: Vec<u32>,
    breaks: std::collections::HashMap<usize, Rc<Breaks>>,
    below: usize,
    /// The row each gap is above, and its height.
    gaps_at: Vec<(usize, f32)>,
}

/// Characters after and before which a line may break, as VS Code has them.
const BREAK_AFTER: &str = " \t})]?|/&.,;¢°′″‰℃、。｡､￠，．：；？！％・･ゝゞヽヾーァィゥェォッャュョヮヵヶぁぃぅぇぉっゃゅょゎゕゖㇰㇱㇲㇳㇴㇵㇶㇷㇸㇹㇺㇻㇼㇽㇾㇿ々〻ｧｨｩｪｫｬｭｮｯｰ”〉》」』】〕）］｝｣";
const BREAK_BEFORE: &str = "([{‘“〈《「『【〔（［｛｢£¥＄￡￥+＋";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    None,
    Before,
    After,
    Ideograph,
}

fn class(c: char) -> Class {
    if BREAK_AFTER.contains(c) {
        Class::After
    } else if BREAK_BEFORE.contains(c) {
        Class::Before
    } else if matches!(u32::from(c), 0x3040..=0x30ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff) {
        Class::Ideograph
    } else {
        Class::None
    }
}

fn wrap(text: &str, width: usize, wrapping: Wrapping) -> Option<Breaks> {
    let tab = wrapping.tab.max(1);
    // Most lines are short: do not look at them closely.
    if text.len() * 2 <= width || (text.is_ascii() && !text.contains('\t') && text.len() <= width) {
        return None;
    }
    let mut indent = 0;
    if let Some(extra) = wrapping.indent {
        for c in text.chars().take_while(|c| matches!(c, ' ' | '\t')) {
            indent += char_width(c, indent, tab);
        }
        for _ in 0..extra {
            indent += tab - indent % tab;
        }
        if indent + 2 > width || text.trim().is_empty() {
            indent = 0;
        }
    }
    let mut at = Vec::new();
    // The last place the row could break, with the column there.
    let mut candidate = 0;
    let mut candidate_column = 0;
    let mut column = 0;
    let mut row_start = 0;
    let mut previous = (' ', Class::None);
    for (index, c) in text.chars().enumerate() {
        let kind = class(c);
        let breaks = c != ' '
            && ((previous.1 == Class::After && kind != Class::After)
                || (previous.1 != Class::Before && kind == Class::Before)
                || (previous.1 == Class::Ideograph && kind != Class::After)
                || (kind == Class::Ideograph && previous.1 != Class::Before));
        if index > row_start && breaks {
            candidate = index;
            candidate_column = column;
        }
        let limit = if at.is_empty() { width } else { width - indent };
        let own = char_width(c, column, tab);
        if column + own > limit && index > row_start {
            // Nowhere to break: break right here.
            if candidate <= row_start {
                candidate = index;
                candidate_column = column;
            }
            at.push(candidate);
            row_start = candidate;
            column -= candidate_column;
            candidate = 0;
            candidate_column = 0;
        }
        column += char_width(c, column, tab);
        previous = (c, kind);
    }
    (!at.is_empty()).then_some(Breaks { at, indent })
}

impl LineMap {
    pub fn update(&mut self, buffer: &Buffer, wrapping: Wrapping, folded: &Folded) {
        let spacers = self.spacers.clone().unwrap_or_else(|| Rc::from([]));
        let gaps = self.gaps.clone().unwrap_or_else(|| Rc::from([]));
        let left_out = self.hidden.clone().unwrap_or_else(|| Rc::from([]));
        let same = self.key.as_ref().is_some_and(|k| k.version == buffer.version && k.wrapping == wrapping && k.folded == *folded && k.spacers == spacers && k.gaps == gaps && k.hidden == left_out);
        if same {
            return;
        }
        self.key = Some(Key { version: buffer.version, wrapping, folded: folded.clone(), spacers: spacers.clone(), gaps: gaps.clone(), hidden: left_out.clone() });
        self.lines = buffer.line_count();
        self.starts.clear();
        self.breaks.clear();
        self.below = 0;
        self.gaps_at.clear();
        if wrapping.width.is_none() && folded.is_empty() && spacers.is_empty() && left_out.is_empty() {
            self.gaps_at.extend(gaps.iter().map(|g| (g.line.min(self.lines), g.height)));
            return;
        }
        let mut hidden = vec![false; self.lines];
        for fold in folded.iter() {
            hidden[(fold.start + 1).min(self.lines)..(fold.end + 1).min(self.lines)].fill(true);
        }
        for range in left_out.iter() {
            hidden[range.start.min(self.lines)..range.end.min(self.lines)].fill(true);
        }
        let mut row = 0u32;
        let mut spacers = spacers.iter().peekable();
        let (mut far, mut close) = (gaps.iter().filter(|g| !g.close).peekable(), gaps.iter().filter(|g| g.close).peekable());
        self.starts.reserve(self.lines + 1);
        for (line, hidden) in hidden.into_iter().enumerate() {
            while let Some(gap) = far.next_if(|g| g.line <= line) {
                self.gaps_at.push((row as usize, gap.height));
            }
            while let Some(spacer) = spacers.next_if(|s| s.line <= line) {
                row += spacer.rows as u32;
            }
            while let Some(gap) = close.next_if(|g| g.line <= line) {
                self.gaps_at.push((row as usize, gap.height));
            }
            self.starts.push(row);
            if hidden {
                continue;
            }
            row += 1;
            if let Some(width) = wrapping.width
                && let Some(breaks) = wrap(&buffer.line(line), width.max(4), wrapping)
            {
                row += breaks.at.len() as u32;
                self.breaks.insert(line, Rc::new(breaks));
            }
        }
        self.starts.push(row);
        // Room below the last line.
        self.gaps_at.extend(far.map(|g| (row as usize, g.height)));
        self.below = spacers.map(|s| s.rows).sum();
        self.gaps_at.extend(close.map(|g| (row as usize + self.below, g.height)));
    }

    pub fn row_count(&self) -> usize {
        self.starts.last().map_or(self.lines, |r| *r as usize) + self.below
    }

    /// How far down a row begins, where every row is `height` high.
    pub fn top_of(&self, row: usize, height: f32) -> f32 {
        row as f32 * height + self.gaps_at.iter().take_while(|(at, _)| *at <= row).map(|(_, gap)| gap).sum::<f32>()
    }

    /// Where the gap with this number begins.
    pub fn gap_top(&self, number: usize, height: f32) -> f32 {
        let row = self.gaps_at.get(number).map_or(0, |(row, _)| *row);
        row as f32 * height + self.gaps_at.iter().take(number).map(|(_, gap)| gap).sum::<f32>()
    }

    /// The height of all rows and what is between them.
    pub fn height(&self, height: f32) -> f32 {
        self.row_count() as f32 * height + self.gaps_at.iter().map(|(_, gap)| gap).sum::<f32>()
    }

    /// The row that is `y` below the first, counted on past the last one. What is between two rows
    /// belongs to the lower one.
    pub fn row_at(&self, y: f32, height: f32) -> f32 {
        let mut passed = 0.0;
        for (row, gap) in &self.gaps_at {
            let top = *row as f32 * height + passed;
            if y < top {
                break;
            }
            if y < top + gap {
                return *row as f32;
            }
            passed += gap;
        }
        (y - passed) / height
    }

    /// How many rows a line takes; none if it is left out.
    pub fn rows_of(&self, line: usize) -> usize {
        if self.starts.is_empty() {
            return 1;
        }
        if self.starts.get(line) == self.starts.get(line + 1) { 0 } else { 1 + self.breaks.get(&line).map_or(0, |b| b.at.len()) }
    }

    pub fn row(&self, buffer: &Buffer, row: usize) -> Row {
        let row = row.min(self.row_count().saturating_sub(1));
        if self.starts.is_empty() {
            return Row { line: row, start: 0, end: buffer.line_len(row), indent: 0, continues: false, spacer: false };
        }
        // The last line starting at or before the row; hidden lines share the row after them.
        let line = self.starts[..self.lines].partition_point(|s| *s as usize <= row).saturating_sub(1);
        let length = buffer.line_len(line);
        let rows = 1 + self.breaks.get(&line).map_or(0, |b| b.at.len());
        let first = self.starts[line] as usize;
        if row < first || row >= first + rows {
            let line = if row < first { line } else { (line + 1).min(self.lines) };
            return Row { line, start: 0, end: 0, indent: 0, continues: false, spacer: true };
        }
        let part = row - first;
        match self.breaks.get(&line) {
            None => Row { line, start: 0, end: length, indent: 0, continues: false, spacer: false },
            Some(breaks) => Row {
                line,
                start: if part == 0 { 0 } else { breaks.at[part - 1] },
                end: breaks.at.get(part).copied().unwrap_or(length),
                indent: if part == 0 { 0 } else { breaks.indent },
                continues: part < breaks.at.len(),
                spacer: false,
            },
        }
    }

    /// The row a place is on. A place between two rows belongs to the second.
    pub fn row_of(&self, position: Position) -> usize {
        if self.starts.is_empty() {
            return position.line.min(self.lines.saturating_sub(1));
        }
        let line = position.line.min(self.lines.saturating_sub(1));
        let first = self.starts[line] as usize;
        // A hidden line is found on the row of the fold it is in.
        if self.starts[line] == self.starts[line + 1] {
            return first.saturating_sub(1);
        }
        first + self.breaks.get(&line).map_or(0, |b| b.at.partition_point(|at| *at <= position.column))
    }

    /// Whether every line is shown on one row.
    pub fn is_plain(&self) -> bool {
        self.starts.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::super::folding::{Fold, FoldKind};
    use super::*;

    fn rows(text: &str, width: Option<usize>, folded: &Folded) -> Vec<String> {
        let buffer = Buffer::new(text);
        let mut map = LineMap::default();
        map.update(&buffer, Wrapping { width, indent: Some(0), tab: 4 }, folded);
        (0..map.row_count())
            .map(|r| {
                let row = map.row(&buffer, r);
                for column in row.start..row.end {
                    assert_eq!(map.row_of(Position::new(row.line, column)), r, "column {column} of {row:?}");
                }
                let part: String = buffer.line(row.line).chars().skip(row.start).take(row.end - row.start).collect();
                " ".repeat(row.indent) + &part
            })
            .collect()
    }

    #[test]
    fn lines_wrap_between_words() {
        let none = Folded::default();
        assert_eq!(rows("short", Some(10), &none), ["short"]);
        assert_eq!(rows("hello wide world", Some(10), &none), ["hello ", "wide world"]);
        assert_eq!(rows("abcdefghijklmnop", Some(6), &none), ["abcdef", "ghijkl", "mnop"]);
        assert_eq!(rows("  indented words here", Some(12), &none), ["  indented ", "  words here"]);
        assert_eq!(rows("foo(bar, baz)", Some(6), &none), ["foo", "(bar, ", "baz)"]);
        assert_eq!(rows("日本語日本語", Some(6), &none), ["日本語", "日本語"]);
        assert_eq!(rows("a\n\nb", Some(6), &none), ["a", "", "b"]);
    }

    #[test]
    fn folded_lines_take_no_rows() {
        let mut folded = Folded::default();
        folded.add(Fold { start: 1, end: 3, kind: FoldKind::Block });
        assert_eq!(rows("a\nb\nc\nd\ne", None, &folded), ["a", "b", "e"]);
        let buffer = Buffer::new("a\nb\nc\nd\ne");
        let mut map = LineMap::default();
        map.update(&buffer, Wrapping { width: None, indent: None, tab: 4 }, &folded);
        assert_eq!(map.row_of(Position::new(2, 0)), 1);
        assert_eq!(map.row_of(Position::new(4, 0)), 2);
    }

    #[test]
    fn spacers_push_lines_down() {
        let buffer = Buffer::new("a\nb\nc");
        let mut map = LineMap { spacers: Some(Rc::from([Spacer { line: 0, rows: 1 }, Spacer { line: 2, rows: 2 }, Spacer { line: 3, rows: 1 }])), ..LineMap::default() };
        map.update(&buffer, Wrapping { width: None, indent: None, tab: 4 }, &Folded::default());
        let rows: Vec<(usize, bool)> = (0..map.row_count()).map(|r| map.row(&buffer, r)).map(|r| (r.line, r.spacer)).collect();
        assert_eq!(rows, [(0, true), (0, false), (1, false), (2, true), (2, true), (2, false), (3, true)]);
        assert_eq!((0..3).map(|l| map.row_of(Position::new(l, 0))).collect::<Vec<_>>(), [1, 2, 5]);
    }

    #[test]
    fn lines_are_left_out_and_something_else_takes_their_place() {
        let buffer = Buffer::new("a\nb\nc\nd\ne");
        let gap = |line, close| Gap { line, height: 24.0, close };
        let mut map = LineMap { hidden: Some(Rc::from([0..2, 4..5])), gaps: Some(Rc::from([gap(0, false), gap(4, false)])), ..LineMap::default() };
        map.update(&buffer, Wrapping { width: None, indent: None, tab: 4 }, &Folded::default());
        assert_eq!((map.row_count(), map.rows_of(0), map.rows_of(2)), (2, 0, 1));
        assert_eq!((map.row(&buffer, 0).line, map.row(&buffer, 1).line), (2, 3));
        // The first two stand below the room above them, and there is as much again at the end.
        assert_eq!((map.top_of(0, 10.0), map.top_of(1, 10.0), map.height(10.0)), (24.0, 34.0, 68.0));
        assert_eq!((map.row_at(5.0, 10.0), map.row_at(29.0, 10.0), map.row_at(39.0, 10.0)), (0.0, 0.5, 1.5));

        // Close to the text, or above the empty rows over it.
        for (close, top) in [(true, 20.0), (false, 10.0)] {
            let mut map = LineMap { spacers: Some(Rc::from([Spacer { line: 1, rows: 1 }])), gaps: Some(Rc::from([gap(1, close)])), ..LineMap::default() };
            map.update(&buffer, Wrapping { width: None, indent: None, tab: 4 }, &Folded::default());
            assert_eq!((map.top_of(1, 10.0), map.top_of(2, 10.0)), (if close { 10.0 } else { 34.0 }, 44.0), "{top}");
        }
    }
}
