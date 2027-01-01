//! Parts of a document that can be folded away.

use crate::lang::config::LanguageConfig;
use crate::text::Buffer;

/// Lines that fold into the first of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fold {
    pub start: usize,
    /// The last line hidden.
    pub end: usize,
    /// Imports, comments or regions, for the commands that fold only those.
    pub kind: FoldKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoldKind {
    Block,
    Comment,
    Imports,
    Region,
    /// Made from a selection.
    Manual,
}

/// Finds what can be folded by indentation, and by the markers for regions a language has.
pub fn by_indentation(buffer: &Buffer, config: &LanguageConfig, tab: usize) -> Vec<Fold> {
    struct Below {
        indent: i64,
        /// The last line of what is below with this indentation.
        end: usize,
        line: usize,
        region: bool,
    }
    let count = buffer.line_count();
    if count > 200_000 {
        return Vec::new();
    }
    let mut out = Vec::new();
    // From the bottom up, as VS Code does: what is open below ends at a line indented less.
    let mut stack = vec![Below { indent: -1, end: count, line: count, region: false }];
    for line in (0..count).rev() {
        let text = buffer.line(line);
        let space = crate::text::leading_whitespace(&text);
        if space.len() == text.len() {
            if config.folding_off_side {
                // Blank lines belong to what is below them.
                if let Some(top) = stack.last_mut() {
                    top.end = line;
                }
            }
            continue;
        }
        let indent = crate::text::visual_column(space, usize::MAX, tab) as i64;
        if let Some((start, end)) = &config.folding_markers {
            if end.matches(&text) {
                stack.push(Below { indent: -2, end: line, line, region: true });
                continue;
            }
            if start.matches(&text) {
                if let Some(at) = stack.iter().rposition(|b| b.region) {
                    let region = &stack[at];
                    if region.line > line {
                        out.push(Fold { start: line, end: region.line, kind: FoldKind::Region });
                    }
                    let end = region.line;
                    stack.truncate(at);
                    stack.push(Below { indent, end: line, line: end, region: false });
                    continue;
                }
            }
        }
        while stack.last().is_some_and(|b| b.indent > indent && !b.region) {
            let below = stack.pop().expect("just looked at");
            if stack.last().is_none_or(|b| b.indent <= indent || b.region) {
                // `below` is the outermost of what is indented more than this line.
                let end = stack.last().map_or(count, |b| b.end).saturating_sub(1);
                let end = last_with_text(buffer, end, line, config.folding_off_side);
                if end > line {
                    out.push(Fold { start: line, end, kind: FoldKind::Block });
                }
                let _ = below;
            }
        }
        match stack.last_mut() {
            Some(top) if top.indent == indent && !top.region => top.end = line,
            _ => stack.push(Below { indent, end: line, line, region: false }),
        }
    }
    out.sort_by_key(|f| (f.start, std::cmp::Reverse(f.end)));
    out.dedup_by_key(|f| f.start);
    out
}

/// Without `off_side` the blank lines after a block stay visible.
fn last_with_text(buffer: &Buffer, mut end: usize, start: usize, off_side: bool) -> usize {
    if off_side {
        while end > start && buffer.line(end).trim().is_empty() {
            end -= 1;
        }
    }
    end
}

/// The folded parts of a view.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Folded {
    /// Sorted by their first line; none inside another.
    ranges: Vec<Fold>,
}

impl Folded {
    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Fold> {
        self.ranges.iter()
    }

    pub fn contains(&self, start: usize) -> bool {
        self.ranges.iter().any(|f| f.start == start)
    }

    pub fn add(&mut self, fold: Fold) {
        if !self.contains(fold.start) {
            self.ranges.push(fold);
            self.ranges.sort_by_key(|f| (f.start, std::cmp::Reverse(f.end)));
        }
    }

    pub fn remove(&mut self, start: usize) -> bool {
        let before = self.ranges.len();
        self.ranges.retain(|f| f.start != start);
        self.ranges.len() != before
    }

    pub fn clear(&mut self) {
        self.ranges.clear();
    }

    pub fn is_hidden(&self, line: usize) -> bool {
        self.ranges.iter().any(|f| f.start < line && line <= f.end)
    }

    /// Unfolds whatever hides `line`.
    pub fn reveal(&mut self, line: usize) -> bool {
        let before = self.ranges.len();
        self.ranges.retain(|f| !(f.start < line && line <= f.end));
        self.ranges.len() != before
    }

    /// Follows an edit: `lines` were replaced by `added` lines.
    pub fn changed(&mut self, first: usize, last: usize, added: usize) {
        let delta = added as isize - (last - first) as isize;
        let moved = |line: usize| (line as isize + delta).max(0) as usize;
        self.ranges.retain_mut(|fold| {
            if last < fold.start || (last == fold.start && first < fold.start) {
                fold.start = moved(fold.start);
                fold.end = moved(fold.end);
                true
            } else if first > fold.end {
                true
            } else if first == fold.start && last == fold.start && added == 0 {
                // Typing on the visible line keeps the rest folded.
                true
            } else {
                // An edit inside opens it.
                false
            }
        });
    }

    /// Drops what the document no longer folds there.
    pub fn keep_only(&mut self, folds: &[Fold]) {
        self.ranges.retain_mut(|range| match folds.binary_search_by_key(&range.start, |f| f.start) {
            Ok(at) => {
                *range = folds[at];
                true
            }
            Err(_) => false,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::Languages;

    fn folds(language: &str, text: &str) -> Vec<(usize, usize)> {
        let languages = Languages::builtin();
        by_indentation(&Buffer::new(text), &languages.config(language), 4).into_iter().map(|f| (f.start, f.end)).collect()
    }

    #[test]
    fn blocks_fold_by_their_indentation() {
        let text = "fn a() {\n    if x {\n        y\n    }\n    z\n}\n\nfn b() {\n    c\n}\n";
        assert_eq!(folds("rust", text), [(0, 4), (1, 2), (7, 8)]);
    }

    #[test]
    fn python_blocks_end_before_the_blank_lines_after_them() {
        let text = "def a():\n    x\n    y\n\n\ndef b():\n    z\n";
        assert_eq!(folds("python", text), [(0, 2), (5, 6)]);
    }

    #[test]
    fn regions_fold_between_their_markers() {
        let text = "// #region one\nlet a = 1;\nlet b = 2;\n// #endregion\nlet c = 3;\n";
        assert_eq!(folds("typescript", text), [(0, 3)]);
    }

    #[test]
    fn folded_parts_follow_edits() {
        let mut folded = Folded::default();
        folded.add(Fold { start: 5, end: 8, kind: FoldKind::Block });
        folded.changed(1, 1, 2);
        assert_eq!(folded.iter().map(|f| (f.start, f.end)).collect::<Vec<_>>(), [(7, 10)]);
        assert!(folded.is_hidden(8) && !folded.is_hidden(7) && !folded.is_hidden(11));
        folded.changed(9, 9, 0);
        assert!(folded.is_empty(), "an edit inside opens the fold");
    }
}
