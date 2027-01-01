//! Text being edited: the buffer, selections in it, and the rules for words and lines.

pub mod buffer;
pub mod compare;
pub mod conflicts;
pub mod diff;
pub mod encoding;
pub mod selection;
pub mod words;

pub use buffer::{Buffer, Change, Edit, EditKind};
pub use selection::{Selection, Selections};

/// A place in a text: zero based line, and column in characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Hash)]
pub struct Position {
    pub line: usize,
    pub column: usize,
}

impl Position {
    pub fn new(line: usize, column: usize) -> Position {
        Position { line, column }
    }
}

/// How many cells a character takes at `column`, counting tabs.
pub fn char_width(c: char, column: usize, tab: usize) -> usize {
    use unicode_width::UnicodeWidthChar;
    match c {
        '\t' => tab - column % tab,
        // Control characters are shown as a symbol.
        c if c.is_control() => 1,
        c => c.width().unwrap_or(0),
    }
}

/// The cell at which character `column` of `line` starts.
pub fn visual_column(line: &str, column: usize, tab: usize) -> usize {
    line.chars().take(column).fold(0, |at, c| at + char_width(c, at, tab))
}

/// The character of `line` nearest to the cell `wanted`.
pub fn column_at_visual(line: &str, wanted: usize, tab: usize) -> usize {
    let mut at = 0;
    for (column, c) in line.chars().enumerate() {
        let width = char_width(c, at, tab);
        if at + width > wanted {
            // The nearer side of the character.
            return if width > 1 && (wanted - at) * 2 >= width { column + 1 } else { column };
        }
        at += width;
    }
    line.chars().count()
}

/// The whitespace a line starts with.
pub fn leading_whitespace(line: &str) -> &str {
    let end = line.find(|c: char| !matches!(c, ' ' | '\t')).unwrap_or(line.len());
    &line[..end]
}

/// How a file indents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Indent {
    pub size: usize,
    pub tab: usize,
    pub spaces: bool,
}

impl Default for Indent {
    fn default() -> Indent {
        Indent { size: 4, tab: 4, spaces: true }
    }
}

impl Indent {
    /// Whitespace `width` cells wide.
    pub fn whitespace(&self, width: usize) -> String {
        if self.spaces { " ".repeat(width) } else { "\t".repeat(width / self.tab) + &" ".repeat(width % self.tab) }
    }

    /// One level of indentation.
    pub fn unit(&self) -> String {
        self.whitespace(self.size)
    }

    /// Guesses from the lines of a file, as `editor.detectIndentation` does.
    pub fn guess<'a>(lines: impl Iterator<Item = &'a str>, default: Indent) -> Indent {
        let (mut with_tabs, mut with_spaces) = (0usize, 0usize);
        let mut previous = (String::new(), 0usize);
        let mut scores = [0usize; 9];
        for line in lines.take(10_000) {
            let space = leading_whitespace(line);
            if space.len() == line.trim_end_matches(['\r', '\n']).len() {
                continue;
            }
            let tabs = space.bytes().filter(|b| *b == b'\t').count();
            let spaces = space.len() - tabs;
            if tabs > 0 {
                with_tabs += 1;
            } else if spaces > 1 {
                with_spaces += 1;
            }
            // The step between this line and the last one, where both are indented alike.
            let shared = space.bytes().zip(previous.0.bytes()).take_while(|(a, b)| a == b).count();
            let (rest, before) = (&space[shared..], &previous.0[shared..]);
            let tab_step = rest.bytes().chain(before.bytes()).filter(|b| *b == b'\t').count();
            if tab_step == 0 {
                let step = rest.len().abs_diff(before.len());
                // A step after a line ending in a comma aligns with something: it is no indent.
                if step <= 8 {
                    scores[step] += 1;
                }
            }
            previous = (space.to_string(), 0);
        }
        let spaces = match with_tabs.cmp(&with_spaces) {
            std::cmp::Ordering::Equal => default.spaces,
            other => other == std::cmp::Ordering::Less,
        };
        let mut guess = Indent { spaces, ..default };
        if spaces && with_spaces > 0 {
            let mut best = 0;
            for size in [2, 4, 6, 8, 3, 5, 7] {
                if scores[size] > best {
                    best = scores[size];
                    guess.size = size;
                }
            }
            // Steps of four with some of two are a file indented by two.
            if guess.size == 4 && scores[4] > 0 && scores[2] > 0 && scores[2] * 2 >= scores[4] {
                guess.size = 2;
            }
            guess.tab = guess.size;
        }
        guess
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_count_tabs_and_wide_characters() {
        assert_eq!(visual_column("\tab", 2, 4), 5);
        assert_eq!(visual_column("a\tb", 2, 4), 4);
        assert_eq!(visual_column("日本x", 2, 4), 4);
        assert_eq!(column_at_visual("\tab", 5, 4), 2);
        assert_eq!(column_at_visual("\tab", 1, 4), 0);
        assert_eq!(column_at_visual("\tab", 3, 4), 1);
        assert_eq!(column_at_visual("ab", 9, 4), 2);
    }

    #[test]
    fn indentation_is_guessed_from_the_text() {
        let guess = |text: &str| Indent::guess(text.lines(), Indent::default());
        assert_eq!(guess("a\n  b\n    c\n  d\n").size, 2);
        assert_eq!(guess("a\n    b\n        c\n").size, 4);
        assert!(!guess("a\n\tb\n\t\tc\n").spaces);
        assert_eq!(guess("plain\ntext\n"), Indent::default());
        assert_eq!(Indent { size: 4, tab: 4, spaces: false }.whitespace(10), "\t\t  ");
    }
}
