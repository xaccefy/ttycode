//! What changed between two texts: lines first, then the words inside changed lines.

use std::collections::HashMap;
use std::ops::Range;

/// Lines of the old text that became lines of the new one; either side may be empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

/// Splits like the buffer does: a text ending in a line break has an empty last line.
pub fn split_lines(text: &str) -> Vec<&str> {
    text.split('\n').collect()
}

/// The changed runs between two sequences.
///
/// This is Myers' algorithm, run on both ends at once so that memory stays linear.
pub fn diff<T: PartialEq>(old: &[T], new: &[T]) -> Vec<Hunk> {
    let mut hunks = Vec::new();
    let mut budget = 40_000_000;
    walk(old, new, 0, 0, &mut budget, &mut hunks);
    // Neighbors belong together.
    let mut joined: Vec<Hunk> = Vec::new();
    for hunk in hunks {
        match joined.last_mut() {
            Some(last) if last.old.end == hunk.old.start && last.new.end == hunk.new.start => {
                last.old.end = hunk.old.end;
                last.new.end = hunk.new.end;
            }
            _ => joined.push(hunk),
        }
    }
    joined
}

fn walk<T: PartialEq>(mut old: &[T], mut new: &[T], mut a: usize, mut b: usize, budget: &mut usize, out: &mut Vec<Hunk>) {
    let same = old.iter().zip(new).take_while(|(x, y)| x == y).count();
    (old, new) = (&old[same..], &new[same..]);
    (a, b) = (a + same, b + same);
    let tail = old.iter().rev().zip(new.iter().rev()).take_while(|(x, y)| x == y).count();
    (old, new) = (&old[..old.len() - tail], &new[..new.len() - tail]);
    if old.is_empty() && new.is_empty() {
        return;
    }
    let whole = Hunk { old: a..a + old.len(), new: b..b + new.len() };
    if old.is_empty() || new.is_empty() {
        return out.push(whole);
    }
    match middle(old, new, budget) {
        Some((x, y)) if (x, y) != (0, 0) && (x, y) != (old.len(), new.len()) => {
            walk(&old[..x], &new[..y], a, b, budget, out);
            walk(&old[x..], &new[y..], a + x, b + y, budget, out);
        }
        _ => out.push(whole),
    }
}

/// A point the shortest way from one text to the other passes through, about halfway.
fn middle<T: PartialEq>(old: &[T], new: &[T], budget: &mut usize) -> Option<(usize, usize)> {
    let (n, m) = (old.len() as isize, new.len() as isize);
    let delta = n - m;
    let odd = delta & 1 != 0;
    let limit = (n + m + 1) / 2;
    let size = (2 * limit + 3) as usize;
    let mut forward = vec![0isize; size];
    let mut backward = vec![0isize; size];
    // Diagonals go from one before `-limit` to one after `limit`.
    let slot = |k: isize| (k + limit + 1) as usize;
    for d in 0..=limit {
        *budget = budget.checked_sub(d as usize + 1)?;
        for k in (-d..=d).step_by(2) {
            let mut x = if k == -d || (k != d && forward[slot(k - 1)] < forward[slot(k + 1)]) { forward[slot(k + 1)] } else { forward[slot(k - 1)] + 1 };
            let mut y = x - k;
            while x < n && y < m && x >= 0 && y >= 0 && old[x as usize] == new[y as usize] {
                x += 1;
                y += 1;
            }
            forward[slot(k)] = x;
            if odd && (k - delta).abs() < d && x + backward[slot(delta - k)] >= n {
                return Some((x.min(n) as usize, y.clamp(0, m) as usize));
            }
        }
        for k in (-d..=d).step_by(2) {
            let mut x = if k == -d || (k != d && backward[slot(k - 1)] < backward[slot(k + 1)]) { backward[slot(k + 1)] } else { backward[slot(k - 1)] + 1 };
            let mut y = x - k;
            while x < n && y < m && x >= 0 && y >= 0 && old[(n - x - 1) as usize] == new[(m - y - 1) as usize] {
                x += 1;
                y += 1;
            }
            backward[slot(k)] = x;
            if !odd && (k - delta).abs() <= d && x + forward[slot(delta - k)] >= n {
                return Some(((n - x).max(0) as usize, (m - y).clamp(0, m) as usize));
            }
        }
    }
    None
}

/// The changed lines between two texts.
pub fn lines(old: &str, new: &str, ignore_trailing_space: bool) -> Vec<Hunk> {
    let trim = |line| if ignore_trailing_space { str::trim(line) } else { line };
    // Lines become numbers, which compare at once.
    let mut numbers: HashMap<&str, u32> = HashMap::new();
    let mut number = |text| -> Vec<u32> {
        split_lines(text)
            .into_iter()
            .map(|line| {
                let next = numbers.len() as u32;
                *numbers.entry(trim(line)).or_insert(next)
            })
            .collect()
    };
    let (a, b) = (number(old), number(new));
    let mut hunks = diff(&a, &b);
    settle(&mut hunks, &a, &b, &split_lines(new));
    hunks
}

/// Slides runs of inserted or deleted lines that could sit in several places to where a person
/// would put them: ending at a blank line or a closing bracket rather than starting with it.
fn settle(hunks: &mut [Hunk], a: &[u32], b: &[u32], new: &[&str]) {
    for i in 0..hunks.len() {
        let after = hunks.get(i + 1).map_or((a.len(), b.len()), |h| (h.old.start, h.new.start));
        let hunk = &mut hunks[i];
        let insertion = hunk.old.is_empty();
        if !insertion && !hunk.new.is_empty() {
            continue;
        }
        let (range, text, limit) = if insertion { (&mut hunk.new, b, after.1) } else { (&mut hunk.old, a, after.0) };
        let mut moved = 0;
        while range.end < limit && text[range.start] == text[range.end] {
            range.start += 1;
            range.end += 1;
            moved += 1;
        }
        if insertion {
            // Of all the places it fits, the one that starts at the least indentation.
            let score = |start: usize| {
                let line = new.get(start).copied().unwrap_or("");
                if line.trim().is_empty() { (1, 0) } else { (0, line.len() - line.trim_start().len()) }
            };
            let best = (0..=moved).min_by_key(|back| (score(range.start - back), *back)).unwrap_or(0);
            range.start -= best;
            range.end -= best;
            moved -= best;
            hunk.old = hunk.old.start + moved..hunk.old.end + moved;
        } else {
            hunk.new = hunk.new.start + moved..hunk.new.end + moved;
        }
    }
}

/// The edits by which `old` becomes `new`: ranges of whole lines and what replaces them.
pub fn line_edits(old: &str, new: &str) -> Vec<(Range<usize>, String)> {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.split_inclusive('\n').collect(), new.split_inclusive('\n').collect());
    diff(&a, &b).into_iter().map(|h| (h.old, b[h.new].concat())).collect()
}

/// The characters that differ between two pieces of text, whole words at a time.
pub fn words(old: &str, new: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    fn parts(text: &str) -> Vec<&str> {
        let mut out = Vec::new();
        let mut from = 0;
        let mut last = None;
        for (at, c) in text.char_indices() {
            let kind = if c.is_alphanumeric() || c == '_' { 1 } else if c.is_whitespace() { 2 } else { 3 };
            if last.is_some_and(|l| l != kind || kind == 3) {
                out.push(&text[from..at]);
                from = at;
            }
            last = Some(kind);
        }
        if from < text.len() {
            out.push(&text[from..]);
        }
        out
    }
    fn ranges(parts: &[&str], runs: impl Iterator<Item = Range<usize>>) -> Vec<Range<usize>> {
        let mut starts = vec![0];
        for part in parts {
            starts.push(starts.last().unwrap_or(&0) + part.chars().count());
        }
        runs.filter(|r| !r.is_empty()).map(|r| starts[r.start]..starts[r.end]).collect()
    }
    let (a, b) = (parts(old), parts(new));
    let mut hunks = diff(&a, &b);
    // A space or two that did not change between changes is part of the change.
    let mut at = 1;
    while at < hunks.len() {
        let gap: usize = a[hunks[at - 1].old.end..hunks[at].old.start].iter().map(|p| p.chars().count()).sum();
        if gap <= 2 {
            let next = hunks.remove(at);
            hunks[at - 1].old.end = next.old.end;
            hunks[at - 1].new.end = next.new.end;
        } else {
            at += 1;
        }
    }
    (ranges(&a, hunks.iter().map(|h| h.old.clone())), ranges(&b, hunks.iter().map(|h| h.new.clone())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(old: &str, new: &str) -> String {
        let lines: Vec<&str> = old.split_inclusive('\n').collect();
        let mut out = String::new();
        let mut at = 0;
        for (range, text) in line_edits(old, new) {
            out.push_str(&lines[at..range.start].concat());
            out.push_str(&text);
            at = range.end;
        }
        out + &lines[at..].concat()
    }

    #[test]
    fn edits_lead_from_one_text_to_the_other() {
        let mut seed = 5u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 8) % n
        };
        for _ in 0..400 {
            let mut text = |n: u32| -> String { (0..next(n)).map(|_| format!("{}\n", next(6))).collect() };
            let (old, new) = (text(40), text(40));
            assert_eq!(apply(&old, &new), new);
        }
    }

    #[test]
    fn the_difference_is_as_small_as_can_be() {
        let hunks = diff(b"abcabba", b"cbabac");
        let changed: usize = hunks.iter().map(|h| h.old.len() + h.new.len()).sum();
        assert_eq!(changed, 5);
        assert!(diff(b"same", b"same").is_empty());
        assert_eq!(diff(b"", b"ab"), [Hunk { old: 0..0, new: 0..2 }]);
    }

    #[test]
    fn an_added_function_is_shown_whole() {
        let old = "fn a() {\n    1\n}\n\nfn c() {\n    3\n}\n";
        let new = "fn a() {\n    1\n}\n\nfn b() {\n    2\n}\n\nfn c() {\n    3\n}\n";
        assert_eq!(lines(old, new, false), [Hunk { old: 4..4, new: 4..8 }]);
    }

    #[test]
    fn changed_words_are_found_in_a_line() {
        let (old, new) = words("let lazy = dog(1);", "let sleepy = dog(2);");
        assert_eq!(old, [4..8, 15..16]);
        assert_eq!(new, [4..10, 17..18]);
        assert_eq!(words("a", "a"), (vec![], vec![]));
    }

    #[test]
    fn large_texts_that_share_nothing_do_not_take_forever() {
        let old: String = (0..30_000).map(|i| format!("a{i}\n")).collect();
        let new: String = (0..30_000).map(|i| format!("b{i}\n")).collect();
        let started = std::time::Instant::now();
        assert_eq!(apply(&old, &new), new);
        // Far more than it takes, for busy machines: without a limit on the work it would be minutes.
        assert!(started.elapsed().as_secs() < 30);
    }
}
