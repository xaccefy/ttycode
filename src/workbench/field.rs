//! A box to type text into: search, rename, the command palette.

use unicode_segmentation::UnicodeSegmentation;

use crate::gfx::{Ink, Painter, Pointer, Rect};
use crate::term::input::{Key, KeyEvent};
use crate::text::words::{Class, SEPARATORS, classify};
use crate::theme::Theme;

#[derive(Debug, Clone, Default)]
pub struct Field {
    text: String,
    /// Places in bytes, on character boundaries.
    pub anchor: usize,
    pub head: usize,
    scroll: f32,
    undo: Vec<(String, usize)>,
    /// Takes line breaks.
    pub multiline: bool,
    /// Shows dots in the place of what is typed.
    pub secret: bool,
    /// Whether it was last written in the font of the system.
    plain: bool,
    /// The size it was last written in, and how far from the edge of its box.
    size: f32,
    inset: f32,
}

/// What a key did to a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing: the key is for someone else.
    Ignored,
    Moved,
    Changed,
    /// The selected text is to be copied, and `cut` out of the field.
    Copy { cut: bool },
    Paste,
}

/// How a field is drawn.
#[derive(Clone, Copy)]
pub struct Look<'a> {
    pub placeholder: &'a str,
    pub focused: bool,
    pub size: f32,
    /// A color that says something is wrong with what was typed.
    pub invalid: bool,
    /// Room kept free at the right for buttons.
    pub right: f32,
    pub letters: Letters,
}

/// The font of a field. In places the original leaves the choice to the system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Letters {
    #[default]
    Own,
    /// What is typed is in the font of the system, but not the hint before that.
    Typed,
    System,
}

impl Field {
    pub fn new(text: &str) -> Field {
        let mut field = Field::default();
        field.set(text);
        field
    }

    /// A field that can hold several lines.
    pub fn lines() -> Field {
        Field { multiline: true, ..Field::default() }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Replaces the text, with the cursor after it.
    pub fn set(&mut self, text: &str) {
        self.text = text.to_string();
        self.anchor = self.text.len();
        self.head = self.text.len();
    }

    /// The same where the text may have several lines.
    pub fn set_lines(&mut self, text: &str) {
        self.multiline = text.contains('\n');
        self.set(text);
    }

    /// Whether the cursor is in the first line, or in the last.
    pub fn at_edge(&self, last: bool) -> bool {
        if last { !self.text[self.head..].contains('\n') } else { !self.text[..self.head].contains('\n') }
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.head = self.text.len();
    }

    /// Selects a range of bytes.
    pub fn select(&mut self, range: std::ops::Range<usize>) {
        self.anchor = range.start.min(self.text.len());
        self.head = range.end.min(self.text.len());
    }

    fn range(&self) -> std::ops::Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn selected(&self) -> &str {
        &self.text[self.range()]
    }

    /// What copying and cutting take: nothing of what is not shown.
    pub fn copied(&self) -> &str {
        if self.secret { "" } else { self.selected() }
    }

    /// Types over what is selected.
    pub fn insert(&mut self, text: &str) {
        let text = if self.multiline { text.to_string() } else { text.replace(['\n', '\r'], " ") };
        self.undo.push((self.text.clone(), self.head));
        let range = self.range();
        self.text.replace_range(range.clone(), &text);
        self.head = range.start + text.len();
        self.anchor = self.head;
    }

    fn previous(&self, at: usize) -> usize {
        self.text[..at].graphemes(true).next_back().map_or(0, |g| at - g.len())
    }

    fn next(&self, at: usize) -> usize {
        self.text[at..].graphemes(true).next().map_or(at, |g| at + g.len())
    }

    fn word_left(&self, at: usize) -> usize {
        let trimmed = self.text[..at].trim_end();
        let Some(last) = trimmed.chars().next_back() else { return 0 };
        let class = classify(last, SEPARATORS);
        trimmed.len() - trimmed.chars().rev().take_while(|c| classify(*c, SEPARATORS) == class).map(char::len_utf8).sum::<usize>()
    }

    fn word_right(&self, at: usize) -> usize {
        let rest = &self.text[at..];
        let space = rest.len() - rest.trim_start().len();
        let Some(first) = rest[space..].chars().next() else { return self.text.len() };
        let class = classify(first, SEPARATORS);
        at + space + rest[space..].chars().take_while(|c| classify(*c, SEPARATORS) == class).map(char::len_utf8).sum::<usize>()
    }

    fn line_start(&self, at: usize) -> usize {
        self.text[..at].rfind('\n').map_or(0, |n| n + 1)
    }

    fn line_end(&self, at: usize) -> usize {
        self.text[at..].find('\n').map_or(self.text.len(), |n| at + n)
    }

    /// The place `lines` lines away, in the same column.
    fn vertical(&self, at: usize, lines: isize) -> usize {
        let start = self.line_start(at);
        let column = self.text[start..at].chars().count();
        let target = if lines < 0 {
            if start == 0 {
                return 0;
            }
            self.line_start(start - 1)
        } else {
            let end = self.line_end(at);
            if end == self.text.len() {
                return end;
            }
            end + 1
        };
        let line = &self.text[target..self.line_end(target)];
        target + line.char_indices().nth(column).map_or(line.len(), |(b, _)| b)
    }

    fn go(&mut self, to: usize, extend: bool) -> Outcome {
        self.head = to;
        if !extend {
            self.anchor = to;
        }
        Outcome::Moved
    }

    fn delete(&mut self, to: usize) -> Outcome {
        if self.anchor == self.head {
            self.anchor = to;
        }
        if self.anchor == self.head {
            return Outcome::Moved;
        }
        self.insert("");
        Outcome::Changed
    }

    pub fn key(&mut self, event: &KeyEvent) -> Outcome {
        let mods = event.mods;
        let word = mods.ctrl || mods.alt;
        let command = mods.ctrl || mods.meta;
        let range = self.range();
        match event.key {
            Key::Left if !mods.shift && !range.is_empty() && !word => self.go(range.start, false),
            Key::Right if !mods.shift && !range.is_empty() && !word => self.go(range.end, false),
            Key::Left => self.go(if word { self.word_left(self.head) } else { self.previous(self.head) }, mods.shift),
            Key::Right => self.go(if word { self.word_right(self.head) } else { self.next(self.head) }, mods.shift),
            Key::Up if self.multiline => self.go(self.vertical(self.head, -1), mods.shift),
            Key::Down if self.multiline => self.go(self.vertical(self.head, 1), mods.shift),
            Key::Home => self.go(if mods.ctrl { 0 } else { self.line_start(self.head) }, mods.shift),
            Key::End => self.go(if mods.ctrl { self.text.len() } else { self.line_end(self.head) }, mods.shift),
            Key::Backspace => self.delete(if word { self.word_left(self.head) } else { self.previous(self.head) }),
            Key::Delete if !mods.shift => self.delete(if word { self.word_right(self.head) } else { self.next(self.head) }),
            Key::Enter if self.multiline && !command => {
                self.insert("\n");
                Outcome::Changed
            }
            Key::Char('a') if command => {
                self.select_all();
                Outcome::Moved
            }
            Key::Char('c') if command && !mods.shift => Outcome::Copy { cut: false },
            Key::Char('x') if command => Outcome::Copy { cut: true },
            Key::Char('v') if command => Outcome::Paste,
            Key::Char('z') if command => match self.undo.pop() {
                Some((text, head)) => {
                    self.text = text;
                    self.go(head, false);
                    Outcome::Changed
                }
                None => Outcome::Moved,
            },
            _ => match &event.text {
                Some(text) if !command => {
                    let text = text.clone();
                    self.insert(&text);
                    Outcome::Changed
                }
                _ => Outcome::Ignored,
            },
        }
    }

    /// Puts the cursor at the character nearest to `x`, which counts from the edge of the box.
    pub fn click<H>(&mut self, painter: &Painter<H>, x: f32, extend: bool) {
        let to = self.at(painter, x);
        self.go(to, extend);
    }

    fn at<H>(&self, painter: &Painter<H>, x: f32) -> usize {
        let font = if self.plain { crate::gfx::reading_font(self.size) } else { crate::gfx::ui(self.size) };
        let wanted = x - self.inset + self.scroll;
        let mut from = 0.0;
        for (at, unit) in self.text.grapheme_indices(true) {
            let width = painter.measure(unit, font);
            if wanted < from + width / 2.0 {
                return at;
            }
            from += width;
        }
        self.text.len()
    }

    /// Selects the word at a place, for a double click.
    pub fn select_word(&mut self, at: usize) {
        let start = self.text[..at].chars().rev().take_while(|c| classify(*c, SEPARATORS) == Class::Regular).map(char::len_utf8).sum::<usize>();
        let end = self.text[at..].chars().take_while(|c| classify(*c, SEPARATORS) == Class::Regular).map(char::len_utf8).sum::<usize>();
        self.select(at - start..at + end);
    }

    /// Draws the box and what is in it. `hit` is what a click on it stands for.
    pub fn paint<H: Clone>(&mut self, p: &mut Painter<H>, rect: Rect, theme: &Theme, look: Look<'_>, hit: H) {
        self.paint_in(p, rect, 7.0, theme, look, hit);
    }

    /// Like `paint`, with the text `inset` from the edges.
    pub fn paint_in<H: Clone>(&mut self, p: &mut Painter<H>, rect: Rect, inset: f32, theme: &Theme, look: Look<'_>, hit: H) {
        let radius = 4.0;
        p.rounded(rect, radius, theme.color("input.background"));
        let line = p.hairline();
        if look.invalid {
            p.border(rect, radius, line, theme.color("inputValidation.errorBorder"));
        } else if look.focused {
            p.border(rect, radius, line, theme.color("focusBorder"));
        } else if let Some(color) = theme.get("input.border") {
            p.border(rect, radius, line, color);
        }
        let inside = Rect::new(rect.x + inset, rect.y, rect.w - 2.0 * inset - look.right, rect.h);
        p.region(Rect::new(rect.x, rect.y, rect.w - look.right, rect.h), hit, Pointer::Text);
        self.paint_text(p, inside, theme, look);
        self.inset = inset;
    }

    /// Draws only the text with its selection and cursor.
    pub fn paint_text<H>(&mut self, p: &mut Painter<H>, rect: Rect, theme: &Theme, look: Look<'_>) {
        if self.secret && !self.text.is_empty() {
            let before = self.text[..self.head].chars().count();
            let dots = "•".repeat(self.text.chars().count());
            let at = before * "•".len();
            let mut shown = Field { text: dots, anchor: at, head: at, ..Field::default() };
            return shown.paint_text(p, rect, theme, look);
        }
        self.plain = look.letters != Letters::Own;
        (self.size, self.inset) = (look.size, 0.0);
        let system = crate::gfx::reading_font(look.size);
        let ink = Ink { font: if self.plain { system } else { crate::gfx::ui(look.size) }, color: theme.get("input.foreground").unwrap_or(theme.color("foreground")) };
        let height = (look.size * 1.4).round();
        let lines: Vec<&str> = self.text.split('\n').collect();
        let row = self.text[..self.head].matches('\n').count();
        let top = if self.multiline {
            let first = (row + 1).saturating_sub((rect.h / height).floor().max(1.0) as usize);
            rect.y + 4.0 - first as f32 * height
        } else {
            rect.y + ((rect.h - height) / 2.0).floor()
        };
        let before = p.measure(&self.text[self.line_start(self.head)..self.head], ink.font);
        if !self.multiline {
            // Keep the cursor in sight.
            let whole = p.measure(&self.text, ink.font);
            self.scroll = self.scroll.min((whole - rect.w + 2.0).max(0.0)).min(before).max(before - rect.w + 2.0).max(0.0);
        } else {
            self.scroll = 0.0;
        }
        let (range, scroll) = (self.range(), self.scroll);
        let caret = Rect::new(rect.x + before - scroll, top + row as f32 * height, 1.0, height);
        p.clipped(Rect::new(rect.x - 1.0, rect.y, rect.w + 2.0, rect.h), |p| {
            if self.text.is_empty() {
                let faint = theme.color("input.placeholderForeground");
                let hint = Ink { font: if look.letters == Letters::System { system } else { crate::gfx::ui(look.size) }, color: faint };
                p.text_fit(Rect::new(rect.x, top, rect.w, height), look.placeholder, hint);
            }
            let mut start = 0;
            for (number, line) in lines.iter().enumerate() {
                let y = top + number as f32 * height;
                let (from, to) = (range.start.clamp(start, start + line.len()), range.end.clamp(start, start + line.len()));
                if from < to {
                    let x = rect.x - scroll + p.measure(&line[..from - start], ink.font);
                    let width = p.measure(&line[from - start..to - start], ink.font);
                    let color = theme.get("selection.background").unwrap_or(theme.color("editor.selectionBackground"));
                    p.fill(Rect::new(x, y, width, height), color);
                }
                p.text(Rect::new(rect.x - scroll, y, rect.w, height), line, ink);
                start += line.len() + 1;
            }
            // Like in a browser the cursor does not show beside what is selected.
            if look.focused && range.is_empty() {
                p.fill(caret, ink.color);
            }
        });
        if look.focused {
            p.caret = Some(caret);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::input::Mods;

    fn press(field: &mut Field, keys: &str) {
        for name in keys.split(' ') {
            let stroke = crate::keys::Stroke::parse(name).unwrap();
            let text = match stroke.key {
                Key::Char(c) if stroke.mods.types_text() => Some(c.to_string()),
                _ => None,
            };
            field.key(&KeyEvent { key: stroke.key, mods: stroke.mods, text });
        }
    }

    #[test]
    fn a_password_is_not_copied() {
        let mut field = Field::new("open sesame");
        field.select_all();
        assert_eq!(field.copied(), "open sesame");
        field.secret = true;
        assert_eq!(field.copied(), "");
    }

    #[test]
    fn a_field_edits_like_any_other() {
        let mut field = Field::default();
        press(&mut field, "a b space c d");
        assert_eq!(field.text(), "ab cd");
        press(&mut field, "ctrl+left x");
        assert_eq!(field.text(), "ab xcd");
        press(&mut field, "home delete end backspace");
        assert_eq!(field.text(), "b xc");
        press(&mut field, "ctrl+backspace");
        assert_eq!(field.text(), "b ");
        press(&mut field, "ctrl+z");
        assert_eq!(field.text(), "b xc");
        press(&mut field, "ctrl+a y");
        assert_eq!(field.text(), "y");
        assert_eq!(field.key(&KeyEvent { key: Key::Char('c'), mods: Mods { ctrl: true, ..Mods::NONE }, text: None }), Outcome::Copy { cut: false });
        field.insert("one\ntwo");
        assert_eq!(field.text(), "yone two");
    }
}
