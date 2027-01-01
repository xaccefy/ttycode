//! Keeps the tokens of a document up to date while it is edited, and with them its brackets.
//!
//! Every line remembers the state it starts in. After an edit only the changed lines are
//! tokenized again, and those after them only as long as they start in another state than before.

use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::lang::config::Pair;
use crate::lang::grammar::Grammar;
use crate::lang::tokenizer::{State, Token, TokenKind, Tokenizer};
use crate::text::{Buffer, Change};
use crate::theme::Theme;

/// A bracket in a line of code, outside of strings and comments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bracket {
    /// Characters from the start of the line.
    pub column: usize,
    pub length: usize,
    /// Which of the language's pairs it belongs to.
    pub pair: u8,
    pub open: bool,
    /// How many brackets it is nested in; `None` for a closing one that nothing opened.
    pub depth: Option<u16>,
}

/// The brackets open at the start of a line, innermost first.
#[derive(Debug, PartialEq, Eq)]
struct Open {
    pair: u8,
    depth: u16,
    outer: Option<Rc<Open>>,
}

fn same_open(a: &Option<Rc<Open>>, b: &Option<Rc<Open>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Rc::ptr_eq(a, b) || (a.pair == b.pair && a.depth == b.depth && same_open(&a.outer, &b.outer)),
        _ => false,
    }
}

#[derive(Clone)]
struct Start {
    state: Rc<State>,
    open: Option<Rc<Open>>,
}

#[derive(Clone, Default)]
pub struct Line {
    pub tokens: Rc<[Token]>,
    pub brackets: Rc<[Bracket]>,
}

#[derive(Clone, Default)]
struct Entry {
    /// What the line starts in, once known.
    start: Option<Start>,
    line: Option<Line>,
    stale: bool,
}

pub struct Highlighter {
    tokenizer: Option<Tokenizer>,
    pairs: Vec<Pair>,
    entries: Vec<Entry>,
    /// Every line before this one is up to date.
    clean: usize,
}

impl Highlighter {
    /// `unbalanced` are the scopes in which brackets do not count.
    pub fn new(grammar: Option<Rc<Grammar>>, theme: Rc<Theme>, pairs: Vec<Pair>, unbalanced: &[String], lines: usize) -> Highlighter {
        let tokenizer = grammar.map(|grammar| {
            let mut tokenizer = Tokenizer::new(grammar, theme);
            tokenizer.unbalanced = unbalanced.into();
            tokenizer
        });
        // Nothing is kept about lines that stay plain, of which a large file has a million.
        let lines = if tokenizer.is_some() { lines } else { 0 };
        let mut highlighter = Highlighter { tokenizer, pairs, entries: vec![Entry { stale: true, ..Entry::default() }; lines], clean: 0 };
        highlighter.set_first();
        highlighter
    }

    fn set_first(&mut self) {
        if let (Some(tokenizer), Some(first)) = (&self.tokenizer, self.entries.first_mut()) {
            first.start = Some(Start { state: tokenizer.start(), open: None });
        }
    }

    /// Takes note of an edit: the lines it touched have to be looked at again.
    pub fn changed(&mut self, change: &Change) {
        if self.tokenizer.is_none() {
            return;
        }
        let (first, last) = (change.start.line, change.end.line.min(self.entries.len().saturating_sub(1)));
        let added = change.new_lines + 1;
        let start = self.entries.get(first).and_then(|e| e.start.clone());
        let old = self.entries.get(first).and_then(|e| e.line.clone());
        let fresh = std::iter::repeat_n(Entry { stale: true, ..Entry::default() }, added);
        self.entries.splice(first..=last, fresh);
        if let Some(entry) = self.entries.get_mut(first) {
            entry.start = start;
            // Shown until the line is tokenized again, which is within this frame most of the time.
            entry.line = old;
        }
        // The line after the edit starts in a state that is not known yet.
        self.clean = self.clean.min(first);
    }

    /// Brings the lines before `limit` up to date, for `budget` at most. True when done.
    pub fn update(&mut self, buffer: &Buffer, limit: usize, budget: Duration) -> bool {
        let Some(tokenizer) = &mut self.tokenizer else { return true };
        let limit = limit.min(self.entries.len());
        let deadline = Instant::now() + budget;
        let mut at = self.clean;
        while at < limit {
            if !self.entries[at].stale {
                at += 1;
                self.clean = at;
                continue;
            }
            let Some(start) = self.entries[at].start.clone() else { break };
            let text = buffer.line(at);
            let (tokens, state) = tokenizer.line(&text, at == 0, &start.state);
            let (brackets, open) = scan(&text, &tokens, &self.pairs, start.open);
            let entry = &mut self.entries[at];
            entry.line = Some(Line { tokens: tokens.into(), brackets: brackets.into() });
            entry.stale = false;
            at += 1;
            self.clean = at;
            if let Some(next) = self.entries.get_mut(at) {
                let same = next.start.as_ref().is_some_and(|s| State::same(&s.state, &state) && same_open(&s.open, &open));
                if !same {
                    next.start = Some(Start { state, open });
                    next.stale = true;
                }
            }
            if at % 16 == 0 && Instant::now() > deadline {
                return at >= limit;
            }
        }
        true
    }

    /// Whether every line is up to date.
    pub fn done(&self) -> bool {
        self.tokenizer.is_none() || self.clean >= self.entries.len()
    }

    /// The tokens and brackets of a line, as far as they are known.
    pub fn line(&self, line: usize) -> Option<&Line> {
        self.entries.get(line)?.line.as_ref()
    }

    /// What kind of text the character `column` of a line is part of.
    pub fn kind_at(&self, buffer: &Buffer, line: usize, column: usize) -> TokenKind {
        let Some(found) = self.line(line) else { return TokenKind::Code };
        let text = buffer.line(line);
        let byte = text.char_indices().nth(column).map_or(text.len(), |(at, _)| at);
        found.tokens.iter().find(|t| byte < t.end).or(found.tokens.last()).map_or(TokenKind::Code, |t| t.kind)
    }

    /// What kind of text `c` would be, were it typed at a place: tells whether a quote typed there
    /// would begin a string or end one.
    pub fn kind_if_typed(&mut self, buffer: &Buffer, line: usize, column: usize, c: char) -> TokenKind {
        let (Some(tokenizer), Some(start)) = (&mut self.tokenizer, self.entries.get(line).and_then(|e| e.start.clone())) else {
            return TokenKind::Code;
        };
        let mut text = buffer.line(line).into_owned();
        let byte = text.char_indices().nth(column).map_or(text.len(), |(at, _)| at);
        text.insert(byte, c);
        let (tokens, _) = tokenizer.line(&text, line == 0, &start.state);
        tokens.iter().find(|t| byte < t.end).or(tokens.last()).map_or(TokenKind::Code, |t| t.kind)
    }

    /// The innermost open bracket before a place that `close` would close.
    pub fn enclosing_open(&self, buffer: &Buffer, at: usize, close: &str, pairs: &[Pair]) -> Option<((usize, usize), usize)> {
        let wanted = pairs.iter().position(|(_, c)| c == close)? as u8;
        let position = buffer.position(at);
        let mut skip = 0usize;
        for line in (0..=position.line).rev() {
            for bracket in self.line(line)?.brackets.iter().rev() {
                if (line == position.line && bracket.column >= position.column) || bracket.pair != wanted {
                    continue;
                }
                if !bracket.open {
                    skip += 1;
                } else if skip > 0 {
                    skip -= 1;
                } else {
                    return Some(((buffer.line_start(line) + bracket.column, bracket.length), line));
                }
            }
        }
        None
    }

    /// The scopes at a place, outermost first, for the token inspector.
    pub fn scopes_at(&mut self, buffer: &Buffer, line: usize, column: usize) -> Vec<String> {
        let (Some(tokenizer), Some(start)) = (&mut self.tokenizer, self.entries.get(line).and_then(|e| e.start.clone())) else {
            return Vec::new();
        };
        let text = buffer.line(line);
        let byte = text.char_indices().nth(column).map_or(text.len(), |(at, _)| at);
        let (found, _) = tokenizer.scopes(&text, line == 0, &start.state);
        found.into_iter().find(|(end, _)| byte < *end).map(|(_, path)| path.iter().map(ToString::to_string).collect()).unwrap_or_default()
    }

    /// The bracket that belongs to the one at `(line, index)`, as line and index in its line.
    fn partner(&self, line: usize, index: usize) -> Option<(usize, usize)> {
        let bracket = *self.line(line)?.brackets.get(index)?;
        let depth = bracket.depth?;
        let matches = |other: &Bracket| other.pair == bracket.pair && other.open != bracket.open && other.depth == Some(depth);
        // Brackets of the same depth cannot come between the two.
        if bracket.open {
            let mut from = index + 1;
            for at in line..self.clean {
                let brackets = &self.line(at)?.brackets;
                if let Some(found) = brackets[from.min(brackets.len())..].iter().position(matches) {
                    return Some((at, from + found));
                }
                from = 0;
            }
        } else {
            let mut until = Some(index);
            for at in (0..=line).rev() {
                let brackets = &self.line(at)?.brackets;
                if let Some(found) = brackets[..until.unwrap_or(brackets.len())].iter().rposition(matches) {
                    return Some((at, found));
                }
                until = None;
            }
        }
        None
    }

    /// The two brackets that belong together where the cursor touches one of them, as offsets with
    /// their lengths: the one at the cursor first.
    pub fn match_at(&self, buffer: &Buffer, at: usize) -> Option<((usize, usize), (usize, usize))> {
        let position = buffer.position(at);
        let brackets = &self.line(position.line)?.brackets;
        // The bracket after the cursor counts before the one it follows.
        let index = brackets
            .iter()
            .position(|b| b.column == position.column)
            .or_else(|| brackets.iter().position(|b| b.column + b.length == position.column))?;
        let own = brackets[index];
        let (line, other) = self.partner(position.line, index)?;
        let other = self.line(line)?.brackets[other];
        Some(((buffer.line_start(position.line) + own.column, own.length), (buffer.line_start(line) + other.column, other.length)))
    }

    /// The innermost pair of brackets around a place: the offsets of both, with their lengths.
    pub fn enclosing(&self, buffer: &Buffer, at: usize) -> Option<((usize, usize), (usize, usize))> {
        let position = buffer.position(at);
        let mut skip = 0usize;
        for line in (0..=position.line).rev() {
            let brackets = &self.line(line)?.brackets;
            for (index, bracket) in brackets.iter().enumerate().rev() {
                if line == position.line && bracket.column + usize::from(bracket.open) * bracket.length > position.column {
                    continue;
                }
                if bracket.depth.is_none() {
                    continue;
                }
                if !bracket.open {
                    skip += 1;
                } else if skip > 0 {
                    skip -= 1;
                } else if let Some((other_line, other)) = self.partner(line, index) {
                    let other = self.line(other_line)?.brackets[other];
                    return Some((
                        (buffer.line_start(line) + bracket.column, bracket.length),
                        (buffer.line_start(other_line) + other.column, other.length),
                    ));
                }
            }
        }
        None
    }
}

/// Finds the brackets of a line in the parts that are code.
fn scan(text: &str, tokens: &[Token], pairs: &[Pair], mut open: Option<Rc<Open>>) -> (Vec<Bracket>, Option<Rc<Open>>) {
    let mut out = Vec::new();
    if pairs.is_empty() {
        return (out, open);
    }
    let bytes = text.as_bytes();
    let starts: Vec<u8> = pairs.iter().flat_map(|(a, b)| [a.as_bytes()[0], b.as_bytes()[0]]).collect();
    let mut from = 0;
    let mut column = 0;
    let mut counted = 0;
    for token in tokens {
        let end = token.end.min(text.len());
        let mut at = from;
        from = end;
        if token.kind != TokenKind::Code || !token.balanced {
            continue;
        }
        while at < end {
            if !starts.contains(&bytes[at]) || !text.is_char_boundary(at) {
                at += 1;
                continue;
            }
            // Words such as `begin` count only on their own.
            let whole = |name: &str| {
                let word = name.as_bytes()[0].is_ascii_alphanumeric();
                let part = |i: Option<usize>| i.and_then(|i| bytes.get(i)).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
                text[at..end].starts_with(name) && !(word && (part(at.checked_sub(1)) || part(Some(at + name.len()))))
            };
            let found = pairs.iter().enumerate().find_map(|(i, (a, b))| {
                if whole(a) { Some((i as u8, true, a.len())) } else if whole(b) { Some((i as u8, false, b.len())) } else { None }
            });
            let Some((pair, opens, length)) = found else {
                at += 1;
                continue;
            };
            column += text[counted..at].chars().count();
            counted = at;
            let depth = if opens {
                let depth = open.as_ref().map_or(0, |o| o.depth + 1);
                open = Some(Rc::new(Open { pair, depth, outer: open.take() }));
                Some(depth)
            } else {
                // One that was never closed inside gives way to its closed parent.
                let mut node = open.clone();
                while node.as_ref().is_some_and(|o| o.pair != pair) {
                    node = node.and_then(|o| o.outer.clone());
                }
                node.map(|found| {
                    open = found.outer.clone();
                    found.depth
                })
            };
            out.push(Bracket { column, length: text[at..at + length].chars().count(), pair, open: opens, depth });
            at += length;
        }
    }
    (out, open)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::Languages;
    use crate::text::{Edit, EditKind, Selections};
    use crate::theme::{Customizations, builtin_themes};

    const LONG: Duration = Duration::from_secs(5);

    fn highlighter(language: &str, buffer: &Buffer) -> Highlighter {
        let languages = Languages::builtin();
        let theme = Rc::new(builtin_themes()[0].load(&Customizations::default()).unwrap());
        let config = languages.config(language);
        Highlighter::new(languages.grammar(language), theme, config.colorized.clone(), languages.unbalanced_scopes(language), buffer.line_count())
    }

    fn edit(buffer: &mut Buffer, highlighter: &mut Highlighter, edits: Vec<Edit>) {
        for change in buffer.edit(edits, EditKind::Other, &Selections::default(), |_| Selections::default()) {
            highlighter.changed(&change);
        }
    }

    #[test]
    fn editing_gives_the_same_tokens_as_starting_over() {
        let source = include_str!("../lang/selector.rs");
        let mut buffer = Buffer::new(source);
        let mut live = highlighter("rust", &buffer);
        assert!(live.update(&buffer, usize::MAX, LONG));
        let mut seed = 3u32;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 8) as usize % n.max(1)
        };
        for round in 0..60 {
            let start = next(buffer.len());
            let end = (start + next(40)).min(buffer.len());
            let text = ["", "/*", "*/", "\"", "{\n", "}\n\n", "fn x() {}", "// c\n"][next(8)];
            edit(&mut buffer, &mut live, vec![Edit::new(start..end, text)]);
            assert!(live.update(&buffer, usize::MAX, LONG));
            if round % 10 != 9 {
                continue;
            }
            let mut fresh = highlighter("rust", &buffer);
            fresh.update(&buffer, usize::MAX, LONG);
            assert_eq!(live.entries.len(), buffer.line_count());
            for line in 0..buffer.line_count() {
                let (a, b) = (live.line(line).unwrap(), fresh.line(line).unwrap());
                assert_eq!(a.tokens, b.tokens, "line {line} after round {round}");
                assert_eq!(a.brackets, b.brackets, "line {line} after round {round}");
            }
        }
    }

    #[test]
    fn brackets_pair_up_outside_of_strings_and_comments() {
        let text = "fn a(x: [u8; 2]) {\n    let s = \"}\"; // }\n    b(c(1), 2)\n}\n";
        let buffer = Buffer::new(text);
        let mut h = highlighter("rust", &buffer);
        h.update(&buffer, usize::MAX, LONG);
        let at = |needle: &str| text.find(needle).unwrap();
        assert_eq!(h.match_at(&buffer, at("{")), Some(((at("{"), 1), (text.len() - 2, 1))));
        assert_eq!(h.match_at(&buffer, at("(c(")).map(|(_, other)| other.0), Some(at(", 2)") + 3));
        assert_eq!(h.match_at(&buffer, at("let")), None);
        let inside = h.enclosing(&buffer, at("1)")).unwrap();
        assert_eq!((inside.0.0, inside.1.0), (at("(1)"), at("(1)") + 2));
        let outside = h.enclosing(&buffer, at("let")).unwrap();
        assert_eq!(outside.0.0, at("{"));
        assert!(h.line(1).unwrap().brackets.is_empty());
    }

    #[test]
    fn arrows_and_comparisons_are_not_brackets() {
        let buffer = Buffer::new("const f = (a) => a > 1 && a << 2;\nlet list: Array<string>;\n");
        let mut h = highlighter("typescript", &buffer);
        h.update(&buffer, usize::MAX, LONG);
        let count = |line: usize| h.line(line).unwrap().brackets.len();
        assert_eq!((count(0), count(1)), (2, 2));
    }

    #[test]
    fn a_stray_closing_bracket_is_told_apart() {
        let buffer = Buffer::new("a) (b]\n");
        let mut h = highlighter("typescript", &buffer);
        h.update(&buffer, usize::MAX, LONG);
        let depths: Vec<_> = h.line(0).unwrap().brackets.iter().map(|b| b.depth).collect();
        assert_eq!(depths, [None, Some(0), None]);
    }
}
