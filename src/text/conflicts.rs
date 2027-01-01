//! The places where a merge could not decide, as git marks them in a file. Goes by the rules of
//! the extension VS Code comes with.

use std::ops::Range;

use super::{Buffer, Edit};

/// One of them. All numbers are lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// `<<<<<<<`, and `>>>>>>>` at its end.
    pub start: usize,
    pub end: usize,
    /// `|||||||`: below it stands what both sides began with, if git was asked to write that.
    pub common: Vec<usize>,
    /// `=======`
    pub middle: usize,
}

/// What a conflict is replaced with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Take {
    Current,
    Incoming,
    Both,
}

/// What a line of a conflict is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    CurrentHeader,
    Current,
    CommonHeader,
    Common,
    Middle,
    Incoming,
    IncomingHeader,
}

impl Conflict {
    pub fn current(&self) -> Range<usize> {
        self.start + 1..self.common.first().copied().unwrap_or(self.middle)
    }

    pub fn incoming(&self) -> Range<usize> {
        self.middle + 1..self.end
    }

    pub fn part(&self, line: usize) -> Option<Part> {
        Some(match line {
            _ if line < self.start || line > self.end => return None,
            _ if line == self.start => Part::CurrentHeader,
            _ if line == self.end => Part::IncomingHeader,
            _ if line == self.middle => Part::Middle,
            _ if line > self.middle => Part::Incoming,
            _ if self.common.contains(&line) => Part::CommonHeader,
            _ if self.current().contains(&line) => Part::Current,
            _ => Part::Common,
        })
    }

    /// The characters of it, with the line break after its last line.
    pub fn range(&self, buffer: &Buffer) -> Range<usize> {
        lines(buffer, &(self.start..self.end + 1))
    }

    /// Puts some of its lines, just as they are, in its place.
    pub fn leaving(&self, buffer: &Buffer, of: Range<usize>) -> Edit {
        Edit::new(self.range(buffer), buffer.slice(lines(buffer, &of)))
    }

    /// The change that decides it.
    pub fn taking(&self, buffer: &Buffer, take: Take) -> Edit {
        let text = |of: Range<usize>| buffer.slice(lines(buffer, &of));
        let new = match take {
            // A side with nothing but an empty line is taken for an empty one.
            Take::Current | Take::Incoming => Some(text(if take == Take::Current { self.current() } else { self.incoming() })).filter(|t| t != "\n").unwrap_or_default(),
            Take::Both => text(self.current()) + &text(self.incoming()),
        };
        Edit::new(self.range(buffer), new)
    }
}

/// The characters of some lines, with their line breaks.
fn lines(buffer: &Buffer, lines: &Range<usize>) -> Range<usize> {
    let at = |line: usize| if line < buffer.line_count() { buffer.line_start(line) } else { buffer.len() };
    at(lines.start)..at(lines.end)
}

/// All conflicts in a text. One that begins inside of another ends the search.
pub fn find(buffer: &Buffer) -> Vec<Conflict> {
    let mut out = Vec::new();
    let mut open: Option<(usize, Vec<usize>, Option<usize>)> = None;
    for (at, line) in buffer.rope().lines().enumerate() {
        // Few lines begin like a marker: the others are not looked at.
        if !matches!(line.chars().next(), Some('<' | '|' | '=' | '>')) {
            continue;
        }
        let line = buffer.line(at);
        if line.starts_with("<<<<<<<") {
            if open.is_some() {
                break;
            }
            open = Some((at, Vec::new(), None));
        } else if let Some((start, common, middle)) = &mut open {
            match middle {
                None if line.starts_with("|||||||") => common.push(at),
                None if line == "=======" => *middle = Some(at),
                _ if line.starts_with(">>>>>>>") => {
                    if let Some(middle) = *middle {
                        out.push(Conflict { start: *start, end: at, common: std::mem::take(common), middle });
                    }
                    open = None;
                }
                _ => {}
            }
        }
    }
    out
}

/// Whether a file still has markers in it, for the question before it is staged.
pub fn has_markers(text: &str) -> bool {
    text.lines().any(|line| {
        let after = |mark: &str| line.strip_prefix(mark).is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace));
        line == "=======" || after("<<<<<<<") || after(">>>>>>>")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "a\n<<<<<<< HEAD\nours\n||||||| base\nold\n=======\ntheirs\nmore\n>>>>>>> topic\nb\n<<<<<<< HEAD\n=======\n\n>>>>>>> topic";

    fn taken(text: &str, take: Take) -> String {
        let mut buffer = Buffer::new(text);
        let edits = find(&buffer).iter().map(|c| c.taking(&buffer, take)).collect();
        buffer.edit(edits, crate::text::EditKind::Other, &Default::default(), |_| Default::default());
        buffer.plain()
    }

    #[test]
    fn conflicts_are_found_with_all_their_parts() {
        let found = find(&Buffer::new(TEXT));
        assert_eq!(found, [Conflict { start: 1, end: 8, common: vec![3], middle: 5 }, Conflict { start: 10, end: 13, common: vec![], middle: 11 }]);
        assert_eq!((found[0].current(), found[0].incoming()), (2..3, 6..8));
        let parts: Vec<Option<Part>> = (0..10).map(|line| found[0].part(line)).collect();
        use Part::*;
        assert_eq!(parts, [None, Some(CurrentHeader), Some(Current), Some(CommonHeader), Some(Common), Some(Middle), Some(Incoming), Some(Incoming), Some(IncomingHeader), None]);
    }

    #[test]
    fn one_side_is_taken_or_both() {
        assert_eq!(taken(TEXT, Take::Current), "a\nours\nb\n");
        assert_eq!(taken(TEXT, Take::Incoming), "a\ntheirs\nmore\nb\n");
        assert_eq!(taken(TEXT, Take::Both), "a\nours\ntheirs\nmore\nb\n\n");
    }

    #[test]
    fn what_only_looks_like_one_is_left_alone() {
        let count = |text: &str| find(&Buffer::new(text)).len();
        assert_eq!(count("<<<<<<< a\nx\n>>>>>>> b\n"), 0, "nothing parts the sides");
        assert_eq!(count("<<<<<<< a\nx\n======= \ny\n>>>>>>> b\n"), 0, "nor does this");
        assert_eq!(count("<<<<<<< a\n=======\n>>>>>>> b\n<<<<<<< a\n<<<<<<< a\n=======\n>>>>>>> b\n"), 1);
        assert_eq!(count("Title\n=======\n"), 0);
        assert!(has_markers("x\n>>>>>>> topic\n") && has_markers("=======\n") && !has_markers("======= \n<<<<<<<<\n"));
    }
}
