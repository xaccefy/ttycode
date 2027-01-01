//! The text of a document, its history, and the changes made to it.

use std::borrow::Cow;
use std::ops::Range;
use std::time::{Duration, Instant};

use ropey::Rope;

use super::Position;
use super::selection::Selections;

/// Replaces the characters in `range` by `text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
}

impl Edit {
    pub fn new(range: Range<usize>, text: impl Into<String>) -> Edit {
        Edit { range, text: text.into() }
    }

    pub fn insert(at: usize, text: impl Into<String>) -> Edit {
        Edit::new(at..at, text)
    }

    pub fn delete(range: Range<usize>) -> Edit {
        Edit::new(range, "")
    }
}

/// What an edit is to the person making it: edits of one kind in a row are undone together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKind {
    Typing,
    Deleting,
    Other,
}

/// An edit as others need to hear of it: positions from before it, in UTF-16 for language servers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub start: Position,
    pub end: Position,
    pub start_utf16: usize,
    pub end_utf16: usize,
    /// Characters replaced and inserted, for moving what is attached to the text.
    pub range: Range<usize>,
    pub text: String,
    /// Line breaks inserted.
    pub new_lines: usize,
}

struct Applied {
    at: usize,
    removed: String,
    inserted: String,
}

struct Step {
    /// In the order they were applied: from the end of the text to its start.
    edits: Vec<Applied>,
    before: Selections,
    after: Selections,
    kind: EditKind,
    at: Instant,
    /// Nothing more is added to this step.
    closed: bool,
    /// Which state of the text this step led to.
    state: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Eol {
    Lf,
    Crlf,
}

impl Eol {
    pub fn text(self) -> &'static str {
        match self {
            Eol::Lf => "\n",
            Eol::Crlf => "\r\n",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Eol::Lf => "LF",
            Eol::Crlf => "CRLF",
        }
    }
}

pub struct Buffer {
    rope: Rope,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// Goes up with every change.
    pub version: u64,
    /// Names the current state of the text; undoing comes back to an old name.
    state: u64,
    states: u64,
    saved: u64,
    pub eol: Eol,
}

/// Typing goes on in one undo step until the person pauses this long.
const PAUSE: Duration = Duration::from_millis(1500);
const HISTORY: usize = 2000;

impl Buffer {
    /// Takes in text with any line breaks; the more frequent kind is what gets written back.
    pub fn new(text: &str) -> Buffer {
        let breaks = text.bytes().filter(|b| *b == b'\n').count();
        let crlf = text.matches("\r\n").count();
        let eol = if crlf * 2 > breaks { Eol::Crlf } else { Eol::Lf };
        Buffer { rope: Rope::from_str(&normalize(text)), undo: Vec::new(), redo: Vec::new(), version: 1, state: 0, states: 0, saved: 0, eol }
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    pub fn len(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn is_empty(&self) -> bool {
        self.rope.len_chars() == 0
    }

    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    /// The text with the line breaks it is saved with.
    pub fn text(&self) -> String {
        let text = self.rope.to_string();
        if self.eol == Eol::Crlf { text.replace('\n', "\r\n") } else { text }
    }

    /// The text with `\n` for line breaks.
    pub fn plain(&self) -> String {
        self.rope.to_string()
    }

    /// A line without its line break.
    pub fn line(&self, line: usize) -> Cow<'_, str> {
        if line >= self.line_count() {
            return Cow::Borrowed("");
        }
        let from = self.rope.line_to_byte(line);
        let to = if line + 1 < self.line_count() { self.rope.line_to_byte(line + 1) - 1 } else { self.rope.len_bytes() };
        let (chunk, start, ..) = self.rope.chunk_at_byte(from);
        match chunk.get(from - start..to - start) {
            Some(whole) => Cow::Borrowed(whole),
            None => Cow::Owned(self.rope.byte_slice(from..to).into()),
        }
    }

    /// The number of characters in a line, without its line break.
    pub fn line_len(&self, line: usize) -> usize {
        if line >= self.line_count() {
            return 0;
        }
        let start = self.rope.line_to_char(line);
        if line + 1 < self.line_count() { self.rope.line_to_char(line + 1) - 1 - start } else { self.rope.len_chars() - start }
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.rope.line_to_char(line.min(self.line_count()))
    }

    pub fn line_end(&self, line: usize) -> usize {
        self.line_start(line) + self.line_len(line)
    }

    pub fn line_of(&self, at: usize) -> usize {
        self.rope.char_to_line(at.min(self.len()))
    }

    pub fn position(&self, at: usize) -> Position {
        let at = at.min(self.len());
        let line = self.rope.char_to_line(at);
        Position { line, column: at - self.rope.line_to_char(line) }
    }

    /// The offset of a position; one past the end of its line or of the text is moved back.
    pub fn offset(&self, position: Position) -> usize {
        if position.line >= self.line_count() {
            return self.len();
        }
        self.line_start(position.line) + position.column.min(self.line_len(position.line))
    }

    pub fn slice(&self, range: Range<usize>) -> String {
        let end = range.end.min(self.len());
        self.rope.slice(range.start.min(end)..end).to_string()
    }

    pub fn char_at(&self, at: usize) -> Option<char> {
        self.rope.get_char(at)
    }

    pub fn char_before(&self, at: usize) -> Option<char> {
        self.rope.get_char(at.checked_sub(1)?)
    }

    /// The column of a place in its line, counted in UTF-16 units.
    pub fn utf16_column(&self, at: usize) -> usize {
        let line = self.rope.char_to_line(at.min(self.len()));
        self.rope.char_to_utf16_cu(at.min(self.len())) - self.rope.char_to_utf16_cu(self.rope.line_to_char(line))
    }

    /// The offset of a line and a UTF-16 column, as language servers give places.
    pub fn offset_utf16(&self, line: usize, column: usize) -> usize {
        if line >= self.line_count() {
            return self.len();
        }
        let start = self.rope.line_to_char(line);
        let end = self.line_end(line);
        let wanted = self.rope.char_to_utf16_cu(start) + column;
        self.rope.utf16_cu_to_char(wanted.min(self.rope.char_to_utf16_cu(end))).min(end)
    }

    pub fn is_dirty(&self) -> bool {
        self.state != self.saved
    }

    /// Remembers the text as it is now as what is on disk.
    pub fn mark_saved(&mut self) {
        self.saved = self.state;
        self.break_undo();
    }

    /// Makes the text count as changed whatever happens, as when its file is gone.
    pub fn mark_dirty(&mut self) {
        self.saved = u64::MAX;
    }

    /// The next edit starts an undo step of its own.
    pub fn break_undo(&mut self) {
        if let Some(step) = self.undo.last_mut() {
            step.closed = true;
        }
    }

    /// How many steps can be undone, for joining those that follow.
    pub fn undo_depth(&self) -> usize {
        self.undo.len()
    }

    /// Makes all steps after the first `depth` a single one.
    pub fn join_undo(&mut self, depth: usize) {
        if self.undo.len() <= depth + 1 {
            return;
        }
        let mut later = self.undo.drain(depth..);
        let Some(mut step) = later.next() else { return };
        for next in later {
            step.edits.extend(next.edits);
            (step.after, step.state, step.at, step.kind) = (next.after, next.state, next.at, EditKind::Other);
        }
        step.closed = true;
        self.undo.push(step);
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Makes `edits`, all given in offsets from before any of them, and tells what changed from
    /// the end of the text to its start. Edits that overlap an earlier one are left out.
    pub fn edit(&mut self, mut edits: Vec<Edit>, kind: EditKind, before: &Selections, after: impl FnOnce(&Buffer) -> Selections) -> Vec<Change> {
        edits.sort_by_key(|e| (e.range.start, e.range.end));
        let mut kept: Vec<Edit> = Vec::with_capacity(edits.len());
        for mut edit in edits {
            edit.range.end = edit.range.end.min(self.len());
            edit.range.start = edit.range.start.min(edit.range.end);
            if edit.text.contains('\r') {
                edit.text = normalize(&edit.text).into_owned();
            }
            if kept.last().is_some_and(|last: &Edit| edit.range.start < last.range.end) || (edit.range.is_empty() && edit.text.is_empty()) {
                continue;
            }
            kept.push(edit);
        }
        if kept.is_empty() {
            return Vec::new();
        }
        let mut changes = Vec::with_capacity(kept.len());
        let mut applied = Vec::with_capacity(kept.len());
        for edit in kept.into_iter().rev() {
            changes.push(self.change(&edit));
            let removed = self.replace(&edit.range, &edit.text);
            applied.push(Applied { at: edit.range.start, removed, inserted: edit.text });
        }
        self.version += 1;
        self.states += 1;
        self.state = self.states;
        let after = after(self);
        self.redo.clear();
        self.remember(applied, kind, before, after);
        changes
    }

    fn change(&self, edit: &Edit) -> Change {
        Change {
            start: self.position(edit.range.start),
            end: self.position(edit.range.end),
            start_utf16: self.utf16_column(edit.range.start),
            end_utf16: self.utf16_column(edit.range.end),
            range: edit.range.clone(),
            new_lines: edit.text.bytes().filter(|b| *b == b'\n').count(),
            text: edit.text.clone(),
        }
    }

    fn replace(&mut self, range: &Range<usize>, text: &str) -> String {
        let removed = if range.is_empty() { String::new() } else { self.rope.slice(range.clone()).to_string() };
        if !range.is_empty() {
            self.rope.remove(range.clone());
        }
        if !text.is_empty() {
            self.rope.insert(range.start, text);
        }
        removed
    }

    fn remember(&mut self, edits: Vec<Applied>, kind: EditKind, before: &Selections, after: Selections) {
        let now = Instant::now();
        // Typing one more character belongs to the step before it, up to the start of a new word.
        if let Some(last) = self.undo.last_mut()
            && kind != EditKind::Other
            && !last.closed
            && last.kind == kind
            && last.after == *before
            && now - last.at < PAUSE
            && last.edits.len() % edits.len() == 0
            && !(kind == EditKind::Typing && starts_word(&last.edits, &edits))
            && !edits.iter().any(|e| e.inserted.contains('\n'))
        {
            last.edits.extend(edits);
            last.after = after;
            last.at = now;
            last.state = self.state;
            return;
        }
        self.undo.push(Step { edits, before: before.clone(), after, kind, at: now, closed: false, state: self.state });
        if self.undo.len() > HISTORY {
            self.undo.remove(0);
        }
    }

    /// Takes back the last step; tells what changed and what was selected before it.
    pub fn undo(&mut self) -> Option<(Vec<Change>, Selections)> {
        let mut step = self.undo.pop()?;
        let mut changes = Vec::new();
        for edit in step.edits.iter().rev() {
            let back = Edit::new(edit.at..edit.at + edit.inserted.chars().count(), edit.removed.clone());
            changes.push(self.change(&back));
            self.replace(&back.range, &back.text);
        }
        self.version += 1;
        let selections = step.before.clone();
        std::mem::swap(&mut self.state, &mut step.state);
        self.state = self.undo.last().map_or(0, |s| s.state);
        step.closed = true;
        self.redo.push(step);
        self.break_undo();
        Some((changes, selections))
    }

    pub fn redo(&mut self) -> Option<(Vec<Change>, Selections)> {
        let mut step = self.redo.pop()?;
        let mut changes = Vec::new();
        for edit in &step.edits {
            let again = Edit::new(edit.at..edit.at + edit.removed.chars().count(), edit.inserted.clone());
            changes.push(self.change(&again));
            self.replace(&again.range, &again.text);
        }
        self.version += 1;
        self.state = step.state;
        step.closed = true;
        let selections = step.after.clone();
        self.undo.push(step);
        Some((changes, selections))
    }

    /// The edits that turn the text into `text`, line by line, so that what did not change keeps
    /// its place.
    pub fn edits_to(&self, text: &str) -> Vec<Edit> {
        let text = normalize(text);
        let old = self.plain();
        super::diff::line_edits(&old, &text)
            .into_iter()
            .map(|(lines, replacement)| Edit::new(self.line_start(lines.start)..self.line_start(lines.end), replacement))
            .collect()
    }
}

/// Whether what is typed begins a word after a space, which begins a new undo step.
fn starts_word(before: &[Applied], now: &[Applied]) -> bool {
    let space = |edits: &[Applied]| edits.last().and_then(|e| e.inserted.chars().last()).is_some_and(char::is_whitespace);
    !space(before) && space(now)
}

/// Line breaks of every kind as `\n`.
pub fn normalize(text: &str) -> Cow<'_, str> {
    if text.contains('\r') { Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n")) } else { Cow::Borrowed(text) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::Selection;

    fn at(offset: usize) -> Selections {
        Selections::single(Selection::caret(offset))
    }

    fn typed(buffer: &mut Buffer, place: usize, text: &str) {
        let end = place + text.chars().count();
        buffer.edit(vec![Edit::insert(place, text)], EditKind::Typing, &at(place), |_| at(end));
    }

    #[test]
    fn only_line_breaks_break_lines() {
        // Form feeds and the like do not, or the numbers of lines would not be those of others.
        let buffer = Buffer::new("a\u{c}b\u{b}c\u{2028}d\u{85}e\nf");
        assert_eq!(buffer.line_count(), 2);
        assert_eq!((buffer.line_len(0), buffer.line(1).as_ref()), (9, "f"));
        let long = "x".repeat(5000) + "\n" + &"é".repeat(3000) + "\nend";
        let buffer = Buffer::new(&long);
        for (at, line) in long.split('\n').enumerate() {
            assert_eq!((buffer.line(at).as_ref(), buffer.line_len(at)), (line, line.chars().count()));
        }
    }

    #[test]
    fn several_edits_use_the_offsets_from_before() {
        let mut buffer = Buffer::new("one two three");
        let changes = buffer.edit(
            vec![Edit::new(0..3, "1"), Edit::new(8..13, "3!"), Edit::new(4..7, "")],
            EditKind::Other,
            &at(0),
            |_| at(1),
        );
        assert_eq!(buffer.plain(), "1  3!");
        assert_eq!(changes.iter().map(|c| c.range.start).collect::<Vec<_>>(), [8, 4, 0]);
        let (_, selections) = buffer.undo().unwrap();
        assert_eq!(buffer.plain(), "one two three");
        assert_eq!(selections, at(0));
        buffer.redo().unwrap();
        assert_eq!(buffer.plain(), "1  3!");
    }

    #[test]
    fn typing_is_undone_word_by_word() {
        let mut buffer = Buffer::new("");
        for (i, c) in "let x = 1".chars().enumerate() {
            typed(&mut buffer, i, &c.to_string());
        }
        buffer.undo();
        assert_eq!(buffer.plain(), "let x =");
        buffer.undo();
        assert_eq!(buffer.plain(), "let x");
        while buffer.can_undo() {
            buffer.undo();
        }
        assert_eq!(buffer.plain(), "");
        while buffer.can_redo() {
            buffer.redo();
        }
        assert_eq!(buffer.plain(), "let x = 1");
    }

    #[test]
    fn undoing_to_what_was_saved_is_not_a_change() {
        let mut buffer = Buffer::new("a");
        assert!(!buffer.is_dirty());
        typed(&mut buffer, 1, "b");
        assert!(buffer.is_dirty());
        buffer.undo();
        assert!(!buffer.is_dirty());
        buffer.redo();
        buffer.mark_saved();
        assert!(!buffer.is_dirty());
        buffer.undo();
        assert!(buffer.is_dirty());
        buffer.redo();
        assert!(!buffer.is_dirty());
        buffer.undo();
        typed(&mut buffer, 1, "c");
        assert!(buffer.is_dirty());
    }

    #[test]
    fn windows_line_breaks_are_written_back() {
        let buffer = Buffer::new("a\r\nb\r\n");
        assert_eq!(buffer.line_count(), 3);
        assert_eq!(buffer.line(0), "a");
        assert_eq!(buffer.text(), "a\r\nb\r\n");
        assert_eq!(buffer.plain(), "a\nb\n");
    }

    #[test]
    fn places_convert_to_utf16_and_back() {
        let buffer = Buffer::new("a😀b\nxyz");
        assert_eq!(buffer.utf16_column(2), 3);
        assert_eq!(buffer.offset_utf16(0, 3), 2);
        assert_eq!(buffer.offset_utf16(0, 99), 3);
        assert_eq!(buffer.offset_utf16(1, 2), 6);
        assert_eq!(buffer.position(6), Position::new(1, 2));
        assert_eq!(buffer.offset(Position::new(0, 50)), 3);
        assert_eq!(buffer.offset(Position::new(9, 0)), buffer.len());
    }

    #[test]
    fn replacing_the_text_touches_only_the_lines_that_differ() {
        let mut buffer = Buffer::new("a\nb\nc\nd\n");
        let edits = buffer.edits_to("a\nB\nc\nd\ne\n");
        assert_eq!(edits, [Edit::new(2..4, "B\n"), Edit::new(8..8, "e\n")]);
        buffer.edit(edits, EditKind::Other, &at(0), |_| at(0));
        assert_eq!(buffer.plain(), "a\nB\nc\nd\ne\n");
    }

    #[test]
    fn random_edits_undo_to_the_start() {
        let mut buffer = Buffer::new("the quick\nbrown fox\n");
        let original = buffer.plain();
        let mut seed = 99u32;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 8) as usize % n.max(1)
        };
        for _ in 0..300 {
            let len = buffer.len();
            let mut edits = Vec::new();
            for _ in 0..1 + next(3) {
                let start = next(len + 1);
                let end = (start + next(5)).min(len);
                edits.push(Edit::new(start..end, ["", "x", "\n", "日本", "ab c"][next(5)]));
            }
            buffer.edit(edits, [EditKind::Typing, EditKind::Deleting, EditKind::Other][next(3)], &at(0), |_| at(0));
        }
        let end = buffer.plain();
        while buffer.undo().is_some() {}
        assert_eq!(buffer.plain(), original);
        while buffer.redo().is_some() {}
        assert_eq!(buffer.plain(), end);
    }
}
