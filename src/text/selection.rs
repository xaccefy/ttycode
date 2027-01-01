//! What is selected: one or more ranges, each with the end the cursor is at.

use std::ops::Range;

use super::buffer::Change;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Selection {
    /// Where the selection was begun.
    pub anchor: usize,
    /// Where the cursor is.
    pub head: usize,
    /// The cell the cursor keeps to while moving up and down through shorter lines.
    pub goal: Option<usize>,
}

impl Selection {
    pub fn new(anchor: usize, head: usize) -> Selection {
        Selection { anchor, head, goal: None }
    }

    pub fn caret(at: usize) -> Selection {
        Selection::new(at, at)
    }

    pub fn start(&self) -> usize {
        self.anchor.min(self.head)
    }

    pub fn end(&self) -> usize {
        self.anchor.max(self.head)
    }

    pub fn range(&self) -> Range<usize> {
        self.start()..self.end()
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub fn is_reversed(&self) -> bool {
        self.head < self.anchor
    }

    /// The selection with its cursor moved to `head`, the anchor staying when `extend`.
    pub fn moved(&self, head: usize, extend: bool) -> Selection {
        Selection::new(if extend { self.anchor } else { head }, head)
    }
}

/// At least one selection, in the order of the text; the *primary* one is where the view follows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selections {
    list: Vec<Selection>,
    primary: usize,
}

impl Default for Selections {
    fn default() -> Selections {
        Selections::single(Selection::caret(0))
    }
}

impl Selections {
    pub fn single(selection: Selection) -> Selections {
        Selections { list: vec![selection], primary: 0 }
    }

    /// Puts selections in order and joins those that overlap. `primary` is an index into `list`.
    pub fn new(list: Vec<Selection>, primary: usize) -> Selections {
        if list.is_empty() {
            return Selections::default();
        }
        let main = list[primary.min(list.len() - 1)];
        let mut sorted = list;
        sorted.sort_by_key(|s| (s.start(), s.end()));
        let mut joined: Vec<Selection> = Vec::with_capacity(sorted.len());
        for next in sorted {
            if let Some(last) = joined.last_mut() {
                // Touching is not overlapping, unless one of them is only a cursor.
                let overlap = next.start() < last.end() || (next.start() == last.end() && (next.is_empty() || last.is_empty()));
                if overlap {
                    let (start, end) = (last.start().min(next.start()), last.end().max(next.end()));
                    let reversed = if last.is_empty() { next.is_reversed() } else { last.is_reversed() };
                    let goal = last.goal.or(next.goal);
                    *last = if reversed { Selection::new(end, start) } else { Selection::new(start, end) };
                    last.goal = goal;
                    continue;
                }
            }
            joined.push(next);
        }
        let primary = joined.iter().position(|s| s.start() <= main.start() && main.end() <= s.end()).unwrap_or(0);
        Selections { list: joined, primary }
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Selection> {
        self.list.iter()
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn primary(&self) -> Selection {
        self.list[self.primary]
    }

    pub fn primary_index(&self) -> usize {
        self.primary
    }

    pub fn all_empty(&self) -> bool {
        self.list.iter().all(Selection::is_empty)
    }

    pub fn map(&self, change: impl FnMut(&Selection) -> Selection) -> Selections {
        Selections::new(self.list.iter().map(change).collect(), self.primary)
    }

    /// Adds a selection and makes it the primary one.
    pub fn with(&self, selection: Selection) -> Selections {
        let mut list = self.list.clone();
        list.push(selection);
        let last = list.len() - 1;
        Selections::new(list, last)
    }

    /// Without the selection at `index`, if it is not the only one.
    pub fn without(&self, index: usize) -> Selections {
        if self.list.len() < 2 {
            return self.clone();
        }
        let mut list = self.list.clone();
        list.remove(index);
        let primary = if self.primary > index { self.primary - 1 } else { self.primary.min(list.len() - 1) };
        Selections { list, primary }
    }

    /// Moves the selections along with a change of the text around them.
    pub fn shift(&self, changes: &[Change]) -> Selections {
        self.map(|s| {
            let mut out = *s;
            for change in changes {
                out.anchor = shift(out.anchor, change);
                out.head = shift(out.head, change);
            }
            out
        })
    }
}

/// Where the offset `at` is after `change`.
pub fn shift(at: usize, change: &Change) -> usize {
    shift_by(at, &change.range, change.text.chars().count())
}

/// Where the offset `at` is once `range` was replaced by `inserted` characters. What is inserted
/// at a place goes after it.
pub fn shift_by(at: usize, range: &Range<usize>, inserted: usize) -> usize {
    if at < range.start || (at == range.start && range.is_empty() && inserted > 0) {
        at
    } else if at >= range.end {
        at - range.len() + inserted
    } else {
        range.start + inserted.min(at - range.start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_selections_become_one() {
        let selections = Selections::new(vec![Selection::new(5, 9), Selection::new(1, 6), Selection::caret(20)], 0);
        assert_eq!(selections.iter().map(Selection::range).collect::<Vec<_>>(), [1..9, 20..20]);
        assert_eq!(selections.primary().range(), 1..9);
        let touching = Selections::new(vec![Selection::new(0, 3), Selection::new(3, 6)], 1);
        assert_eq!(touching.len(), 2);
        let caret = Selections::new(vec![Selection::new(0, 3), Selection::caret(3)], 1);
        assert_eq!(caret.len(), 1);
    }

    #[test]
    fn joining_keeps_the_direction() {
        let selections = Selections::new(vec![Selection::new(9, 5), Selection::new(6, 1)], 0);
        assert!(selections.primary().is_reversed());
    }
}
