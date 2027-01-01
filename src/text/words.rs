//! Where words begin and end, as VS Code's word commands have it.

use super::Buffer;

/// `editor.wordSeparators` by default.
pub const SEPARATORS: &str = "`~!@#$%^&*()-=+[{]}\\|;:'\",.<>/?";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Regular,
    Space,
    Separator,
}

pub fn classify(c: char, separators: &str) -> Class {
    if c.is_whitespace() {
        Class::Space
    } else if separators.contains(c) {
        Class::Separator
    } else {
        Class::Regular
    }
}

#[derive(Debug, Clone, Copy)]
struct Word {
    start: usize,
    end: usize,
    kind: Class,
}

fn word_at_columns(line: &[char], start: usize, separators: &str) -> Word {
    let kind = classify(line[start], separators);
    let mut end = start;
    while end < line.len() && classify(line[end], separators) == kind {
        end += 1;
    }
    Word { start, end, kind }
}

/// The word or run of separators that begins before `column`, nearest to it.
fn previous(line: &[char], column: usize, separators: &str) -> Option<Word> {
    let mut at = column.min(line.len());
    while at > 0 && classify(line[at - 1], separators) == Class::Space {
        at -= 1;
    }
    if at == 0 {
        return None;
    }
    let kind = classify(line[at - 1], separators);
    let end = at;
    while at > 0 && classify(line[at - 1], separators) == kind {
        at -= 1;
    }
    Some(Word { start: at, end, kind })
}

/// The word or run of separators that ends after `column`, nearest to it.
fn next(line: &[char], column: usize, separators: &str) -> Option<Word> {
    let mut at = column;
    while at < line.len() && classify(line[at], separators) == Class::Space {
        at += 1;
    }
    (at < line.len()).then(|| {
        let mut word = word_at_columns(line, at, separators);
        while word.start > 0 && classify(line[word.start - 1], separators) == word.kind {
            word.start -= 1;
        }
        word
    })
}

fn chars(buffer: &Buffer, line: usize) -> Vec<char> {
    buffer.line(line).chars().collect()
}

/// Whether a single separator stands right before a word: moving passes over both at once.
fn lone_separator(text: &[char], word: &Word, separators: &str) -> bool {
    word.kind == Class::Separator && word.end - word.start == 1 && text.get(word.end).is_some_and(|c| classify(*c, separators) == Class::Regular)
}

/// `cursorWordLeft`: to the start of the word before, passing over a single separator.
pub fn left(buffer: &Buffer, at: usize, separators: &str) -> usize {
    left_by(buffer, at, separators, true)
}

/// `cursorWordStartLeft`, and `cursorWordLeft` with several cursors: stops at every separator.
pub fn start_left(buffer: &Buffer, at: usize, separators: &str) -> usize {
    left_by(buffer, at, separators, false)
}

fn left_by(buffer: &Buffer, at: usize, separators: &str, fast: bool) -> usize {
    let position = buffer.position(at);
    let (mut line, mut column) = (position.line, position.column);
    if column == 0 {
        if line == 0 {
            return 0;
        }
        line -= 1;
        column = buffer.line_len(line);
    }
    let text = chars(buffer, line);
    let mut word = previous(&text, column, separators);
    if let Some(found) = word.filter(|w| fast && lone_separator(&text, w, separators)) {
        word = previous(&text, found.start, separators);
    }
    buffer.line_start(line) + word.map_or(0, |w| w.start)
}

/// `cursorWordEndRight`: to the end of the word after, passing over a single separator.
pub fn right(buffer: &Buffer, at: usize, separators: &str) -> usize {
    let position = buffer.position(at);
    let (mut line, mut column) = (position.line, position.column);
    if column == buffer.line_len(line) {
        if line + 1 >= buffer.line_count() {
            return buffer.len();
        }
        line += 1;
        column = 0;
    }
    let text = chars(buffer, line);
    let mut word = next(&text, column, separators);
    if let Some(found) = word.filter(|w| lone_separator(&text, w, separators)) {
        word = next(&text, found.end, separators);
    }
    buffer.line_start(line) + word.map_or(text.len(), |w| w.end)
}

/// `cursorWordStartRight`: to the start of the word after.
pub fn right_start(buffer: &Buffer, at: usize, separators: &str) -> usize {
    let position = buffer.position(at);
    let text = chars(buffer, position.line);
    if position.column == text.len() {
        return if position.line + 1 < buffer.line_count() { buffer.line_start(position.line + 1) } else { at };
    }
    let mut column = position.column;
    let kind = classify(text[column], separators);
    if kind != Class::Space {
        while column < text.len() && classify(text[column], separators) == kind {
            column += 1;
        }
    }
    while column < text.len() && classify(text[column], separators) == Class::Space {
        column += 1;
    }
    buffer.line_start(position.line) + column
}

/// The place `deleteWordLeft` deletes back to.
pub fn delete_left(buffer: &Buffer, at: usize, separators: &str) -> usize {
    let position = buffer.position(at);
    let text = chars(buffer, position.line);
    let column = position.column;
    if column > 1 {
        // More than one space goes on its own.
        let spaces = text[..column].iter().rev().take_while(|c| matches!(c, ' ' | '\t')).count();
        if spaces > 1 {
            return at - spaces;
        }
    }
    if column == 0 {
        return at.saturating_sub(1);
    }
    buffer.line_start(position.line) + previous(&text, column, separators).map_or(0, |w| w.start)
}

/// The place `deleteWordRight` deletes up to.
pub fn delete_right(buffer: &Buffer, at: usize, separators: &str) -> usize {
    let position = buffer.position(at);
    let text = chars(buffer, position.line);
    let column = position.column;
    if column == text.len() {
        return (at + 1).min(buffer.len());
    }
    let spaces = text[column..].iter().take_while(|c| matches!(c, ' ' | '\t')).count();
    if spaces > 1 {
        return at + spaces;
    }
    buffer.line_start(position.line) + next(&text, column, separators).map_or(text.len(), |w| w.end)
}

/// The parts of a word written `likeThis` or `like_this`.
pub fn part_left(buffer: &Buffer, at: usize, separators: &str) -> usize {
    let limit = left(buffer, at, separators);
    let mut at = at;
    while at > limit + 1 {
        at -= 1;
        if part_boundary(buffer, at) {
            return at;
        }
    }
    limit
}

pub fn part_right(buffer: &Buffer, at: usize, separators: &str) -> usize {
    let limit = right(buffer, at, separators);
    let mut at = at;
    while at + 1 < limit {
        at += 1;
        if part_boundary(buffer, at) {
            return at;
        }
    }
    limit
}

fn part_boundary(buffer: &Buffer, at: usize) -> bool {
    let (Some(before), Some(after)) = (buffer.char_before(at), buffer.char_at(at)) else { return true };
    (before == '_' && after != '_')
        || (before != '_' && after == '_')
        || (before.is_lowercase() && after.is_uppercase())
        || (before.is_uppercase() && after.is_uppercase() && buffer.char_at(at + 1).is_some_and(char::is_lowercase))
}

/// The word at a place, if there is one: what a double click selects and `editor.action.rename`
/// renames.
pub fn word_at(buffer: &Buffer, at: usize, separators: &str) -> Option<std::ops::Range<usize>> {
    let position = buffer.position(at);
    let text = chars(buffer, position.line);
    let regular = |i: usize| text.get(i).is_some_and(|c| classify(*c, separators) == Class::Regular);
    let mut start = position.column;
    if !regular(start) && !(start > 0 && regular(start - 1)) {
        return None;
    }
    let mut end = start;
    while start > 0 && regular(start - 1) {
        start -= 1;
    }
    while regular(end) {
        end += 1;
    }
    let base = buffer.line_start(position.line);
    Some(base + start..base + end)
}

/// What a double click selects: a word, or the run of spaces or separators there.
pub fn run_at(buffer: &Buffer, at: usize, separators: &str) -> std::ops::Range<usize> {
    if let Some(word) = word_at(buffer, at, separators) {
        return word;
    }
    let position = buffer.position(at);
    let text = chars(buffer, position.line);
    let base = buffer.line_start(position.line);
    let Some(column) = (!text.is_empty()).then(|| position.column.min(text.len() - 1)) else { return at..at };
    let kind = classify(text[column], separators);
    let mut start = column;
    while start > 0 && classify(text[start - 1], separators) == kind {
        start -= 1;
    }
    let end = word_at_columns(&text, column, separators).end;
    base + start..base + end
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Moves over a text repeatedly and marks each stop with `|`.
    fn stops(text: &str, mut at: usize, step: impl Fn(&Buffer, usize, &str) -> usize) -> String {
        let buffer = Buffer::new(text);
        let mut marks = Vec::new();
        for _ in 0..100 {
            let next = step(&buffer, at, SEPARATORS);
            if next == at {
                break;
            }
            marks.push(next);
            at = next;
        }
        let mut out: Vec<char> = text.chars().collect();
        marks.sort_unstable_by(|a, b| b.cmp(a));
        marks.into_iter().for_each(|m| out.insert(m, '|'));
        out.into_iter().collect()
    }

    // The expectations are those of VS Code's own tests for these commands.
    #[test]
    fn moving_left_by_words() {
        let text = "    \tMy First Line\t ";
        assert_eq!(stops(text, text.len(), left), "|    \t|My |First |Line\t ");
        let text = "    /* Just some   more   text a+= 3 +5-3 + 7 */  ";
        assert_eq!(stops(text, text.len(), start_left), "|    |/* |Just |some   |more   |text |a|+= |3 |+|5|-|3 |+ |7 |*/  ");
        assert_eq!(stops(text, text.len(), left), "|    |/* |Just |some   |more   |text |a|+= |3 +|5-|3 |+ |7 |*/  ");
        assert_eq!(stops("foo.bar", 7, left), "|foo.|bar");
    }

    #[test]
    fn moving_right_by_words() {
        let text = "    /* Just some   more   text a+= 3 +5-3 + 7 */  ";
        assert_eq!(stops(text, 0, right), "    /*| Just| some|   more|   text| a|+=| 3| +5|-3| +| 7| */|  |");
        assert_eq!(stops("console.log(err)", 0, right), "console|.log|(err|)|");
        assert_eq!(stops("a\nb", 0, right), "a|\nb|");
    }

    #[test]
    fn deleting_by_words() {
        let buffer = Buffer::new("one  two(three");
        assert_eq!(delete_left(&buffer, 14, SEPARATORS), 9);
        assert_eq!(delete_left(&buffer, 9, SEPARATORS), 8);
        assert_eq!(delete_left(&buffer, 5, SEPARATORS), 3);
        assert_eq!(delete_right(&buffer, 0, SEPARATORS), 3);
        assert_eq!(delete_right(&buffer, 3, SEPARATORS), 5);
    }

    #[test]
    fn parts_of_words() {
        assert_eq!(stops("fooBarBaz", 0, part_right), "foo|Bar|Baz|");
        assert_eq!(stops("HTTPServer", 10, part_left), "|HTTP|Server");
        assert_eq!(stops("a_word", 0, part_right), "a|_|word|");
    }

    #[test]
    fn words_under_the_cursor() {
        let buffer = Buffer::new("let foo_bar = (x);");
        assert_eq!(word_at(&buffer, 5, SEPARATORS), Some(4..11));
        assert_eq!(word_at(&buffer, 11, SEPARATORS), Some(4..11));
        assert_eq!(word_at(&buffer, 13, SEPARATORS), None);
        assert_eq!(run_at(&buffer, 17, SEPARATORS), 16..18);
    }
}
