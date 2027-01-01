//! What a comparison of two texts shows: which lines changed, and which characters in them.
//!
//! This follows the way VS Code finds it step by step (`defaultLinesDiffComputer`), because every
//! rule in it is something a person sees: lines are matched first, runs that could sit in several
//! places slide to where they read best, and what is left of a word or a line between two changes
//! belongs to them.

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::time::{Duration, Instant};

use super::Position;
use super::diff::{Hunk, split_lines};

/// Characters of the old text that became characters of the new one; either side may be empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub old: Range<Position>,
    pub new: Range<Position>,
}

/// Changed lines, and what changed inside of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub lines: Hunk,
    pub pieces: Vec<Piece>,
}

/// The changes between two texts, and whether there was time to find all that is the same. `trim`
/// leaves out changes of space around lines. After `patience` what is not matched yet counts as
/// changed.
pub fn changes(old: &str, new: &str, trim: bool, patience: Duration) -> (Vec<Change>, bool) {
    let (old, new) = (split_lines(old), split_lines(new));
    let old: Vec<Line> = old.into_iter().map(Line::new).collect();
    let new: Vec<Line> = new.into_iter().map(Line::new).collect();
    let clock = Clock { until: Instant::now() + patience, late: Cell::new(false) };
    let found = compare(&old, &new, trim, &clock);
    (found, !clock.late.get())
}

/// Says when it takes too long.
struct Clock {
    until: Instant,
    late: Cell<bool>,
}

impl Clock {
    fn is_late(&self) -> bool {
        if !self.late.get() && Instant::now() > self.until {
            self.late.set(true);
        }
        self.late.get()
    }
}

struct Line<'a> {
    text: &'a str,
    chars: Vec<char>,
}

impl<'a> Line<'a> {
    fn new(text: &'a str) -> Line<'a> {
        Line { text, chars: text.chars().collect() }
    }

    fn len(&self) -> usize {
        self.chars.len()
    }

    fn indent(&self) -> usize {
        self.chars.iter().take_while(|c| is_space(**c)).count()
    }
}

fn is_space(c: char) -> bool {
    c == ' ' || c == '\t'
}

/// Numbers for lines, which compare at once. Lines that differ in the space around them only get the
/// same one.
fn number<'a>(lines: &[Line<'a>], known: &mut HashMap<&'a str, u32>) -> Vec<u32> {
    lines
        .iter()
        .map(|line| {
            let next = known.len() as u32;
            *known.entry(line.text.trim()).or_insert(next)
        })
        .collect()
}

fn compare(old: &[Line], new: &[Line], trim: bool, clock: &Clock) -> Vec<Change> {
    if old.len() <= 1 && old.len() == new.len() && old.iter().zip(new).all(|(a, b)| a.text == b.text) {
        return Vec::new();
    }
    let blank = |lines: &[Line]| lines.len() == 1 && lines[0].chars.is_empty();
    if blank(old) || blank(new) {
        // Nothing became something, or the other way around: that is one change.
        let all = |lines: &[Line]| Position::default()..end_of(lines);
        return vec![Change { lines: Hunk { old: 0..old.len(), new: 0..new.len() }, pieces: vec![Piece { old: all(old), new: all(new) }] }];
    }
    let mut known = HashMap::new();
    let (a, b) = (number(old, &mut known), number(new, &mut known));
    let (first, second) = (Lines { numbers: &a, lines: old }, Lines { numbers: &b, lines: new });
    let mut found = if a.len() + b.len() < 1700 {
        by_table(&first, &second, clock, |i, j| {
            if old[i].text != new[j].text {
                0.99
            } else if new[j].chars.is_empty() {
                0.1
            } else {
                1.0 + (1.0 + new[j].len() as f64).ln()
            }
        })
    } else {
        by_path(&first, &second, clock)
    };
    optimize(&first, &second, &mut found);
    join_across_short_lines(old, &mut found);

    let mut pieces = Vec::new();
    // Lines that were matched may still differ in the space around them.
    let only_space = |from: (usize, usize), count: usize, pieces: &mut Vec<Piece>| {
        if trim {
            return;
        }
        for (i, j) in (from.0..from.0 + count).zip(from.1..) {
            if old[i].text != new[j].text {
                pieces.extend(refine(old, new, &Run { a: i..i + 1, b: j..j + 1 }, trim, clock));
            }
        }
    };
    let mut last = (0, 0);
    for run in &found {
        only_space(last, run.a.start - last.0, &mut pieces);
        last = (run.a.end, run.b.end);
        pieces.extend(refine(old, new, run, trim, clock));
    }
    only_space(last, old.len() - last.0, &mut pieces);
    by_lines(pieces, old, new)
}

fn end_of(lines: &[Line]) -> Position {
    Position::new(lines.len() - 1, lines[lines.len() - 1].len())
}

/// A run of one sequence that stands where the other has another run.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Run {
    a: Range<usize>,
    b: Range<usize>,
}

impl Run {
    fn between(from: (usize, usize), to: (usize, usize)) -> Run {
        Run { a: from.0..to.0, b: from.1..to.1 }
    }

    fn starts(&self) -> (usize, usize) {
        (self.a.start, self.b.start)
    }

    fn ends(&self) -> (usize, usize) {
        (self.a.end, self.b.end)
    }

    fn join(&self, other: &Run) -> Run {
        let join = |x: &Range<usize>, y: &Range<usize>| x.start.min(y.start)..x.end.max(y.end);
        Run { a: join(&self.a, &other.a), b: join(&self.b, &other.b) }
    }

    fn common(&self, other: &Run) -> Run {
        let common = |x: &Range<usize>, y: &Range<usize>| {
            let start = x.start.max(y.start);
            start..x.end.min(y.end).max(start)
        };
        Run { a: common(&self.a, &other.a), b: common(&self.b, &other.b) }
    }

    fn moved(&self, by: isize) -> Run {
        let moved = |r: &Range<usize>| r.start.saturating_add_signed(by)..r.end.saturating_add_signed(by);
        Run { a: moved(&self.a), b: moved(&self.b) }
    }

    fn swapped(&self) -> Run {
        Run { a: self.b.clone(), b: self.a.clone() }
    }
}

fn overlap(x: &Range<usize>, y: &Range<usize>) -> bool {
    x.start.max(y.start) < x.end.min(y.end)
}

/// What is compared: lines, or the characters of some lines.
trait Sequence {
    fn len(&self) -> usize;
    fn at(&self, index: usize) -> u32;
    /// How well a run may begin or end before `index`; more is better.
    fn boundary(&self, index: usize) -> u32;
    /// Whether two of them are the same in every respect.
    fn same(&self, x: usize, y: usize) -> bool;
}

struct Lines<'a> {
    numbers: &'a [u32],
    lines: &'a [Line<'a>],
}

impl Sequence for Lines<'_> {
    fn len(&self) -> usize {
        self.numbers.len()
    }

    fn at(&self, index: usize) -> u32 {
        self.numbers[index]
    }

    fn boundary(&self, index: usize) -> u32 {
        let indent = |at: Option<usize>| at.and_then(|at| self.lines.get(at)).map_or(0, |l| l.indent() as u32);
        1000u32.saturating_sub(indent(index.checked_sub(1)) + indent(Some(index)))
    }

    fn same(&self, x: usize, y: usize) -> bool {
        match (self.lines.get(x), self.lines.get(y)) {
            (Some(x), Some(y)) => x.text == y.text,
            _ => false,
        }
    }
}

/// The characters of a part of a text, with line breaks between its lines.
struct Slice {
    chars: Vec<u32>,
    first_line: usize,
    /// For each line: where it begins in `chars`, the column that is, and how much space before it
    /// was left out.
    lines: Vec<(usize, usize, usize)>,
}

const BREAK: u32 = '\n' as u32;

impl Slice {
    fn new(lines: &[Line], range: &Range<Position>, trim: bool) -> Slice {
        let mut out = Slice { chars: Vec::new(), first_line: range.start.line, lines: Vec::new() };
        for number in range.start.line..=range.end.line {
            let skipped = if number == range.start.line { range.start.column } else { 0 };
            let mut chars = &lines[number].chars[skipped.min(lines[number].len())..];
            let mut space = 0;
            if trim {
                space = chars.iter().take_while(|c| c.is_whitespace()).count();
                chars = &chars[space..];
                let end = chars.len() - chars.iter().rev().take_while(|c| c.is_whitespace()).count();
                chars = &chars[..end];
            }
            if number == range.end.line {
                chars = &chars[..chars.len().min(range.end.column.saturating_sub(skipped + space))];
            }
            out.lines.push((out.chars.len(), skipped, space));
            out.chars.extend(chars.iter().map(|c| u32::from(*c)));
            if number < range.end.line {
                out.chars.push(BREAK);
            }
        }
        out
    }

    fn line_of(&self, index: usize) -> usize {
        self.lines.partition_point(|(start, ..)| *start <= index).saturating_sub(1)
    }

    /// The place of a character. At the start of a line that may be before the space left out.
    fn place(&self, index: usize, before_space: bool) -> Position {
        let line = self.line_of(index);
        let (start, column, space) = self.lines[line];
        let offset = index - start;
        Position::new(self.first_line + line, column + offset + if offset == 0 && before_space { 0 } else { space })
    }

    fn places(&self, range: &Range<usize>) -> Range<Position> {
        let (start, end) = (self.place(range.start, false), self.place(range.end, true));
        if end < start { end..end } else { start..end }
    }

    fn word(&self, index: usize) -> Option<Range<usize>> {
        let is_word = |c: &u32| char::from_u32(*c).is_some_and(|c| c.is_ascii_alphanumeric());
        self.chars.get(index).filter(|c| is_word(c))?;
        let start = index - self.chars[..index].iter().rev().take_while(|c| is_word(c)).count();
        let end = index + self.chars[index..].iter().take_while(|c| is_word(c)).count();
        Some(start..end)
    }

    fn breaks_in(&self, range: &Range<usize>) -> usize {
        self.line_of(range.end) - self.line_of(range.start)
    }

    fn text(&self, range: Range<usize>) -> String {
        self.chars[range].iter().filter_map(|c| char::from_u32(*c)).collect()
    }

    /// The range, grown to the start of its first line and the end of its last.
    fn whole_lines(&self, range: &Range<usize>) -> Range<usize> {
        let start = self.lines[self.line_of(range.start)].0;
        let end = self.lines.iter().map(|(start, ..)| *start).find(|start| range.end <= *start).unwrap_or(self.chars.len());
        start..end
    }
}

/// What kind of character stands beside a place, and how good that makes it as a boundary.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Lower,
    Upper,
    Digit,
    End,
    Other,
    Separator,
    Space,
    Break,
}

impl Kind {
    fn of(c: Option<u32>) -> Kind {
        match c.and_then(char::from_u32) {
            None => Kind::End,
            Some('\n') => Kind::Break,
            Some(' ' | '\t') => Kind::Space,
            Some('a'..='z') => Kind::Lower,
            Some('A'..='Z') => Kind::Upper,
            Some('0'..='9') => Kind::Digit,
            Some(',' | ';') => Kind::Separator,
            Some(_) => Kind::Other,
        }
    }

    fn score(self) -> u32 {
        match self {
            Kind::Lower | Kind::Upper | Kind::Digit => 0,
            Kind::End | Kind::Break => 10,
            Kind::Other => 2,
            Kind::Separator => 30,
            Kind::Space => 3,
        }
    }
}

impl Sequence for Slice {
    fn len(&self) -> usize {
        self.chars.len()
    }

    fn at(&self, index: usize) -> u32 {
        self.chars[index]
    }

    fn boundary(&self, index: usize) -> u32 {
        let before = Kind::of(index.checked_sub(1).and_then(|at| self.chars.get(at)).copied());
        let after = Kind::of(self.chars.get(index).copied());
        if before == Kind::Break {
            // A change rather begins with a line than ends with the break before it.
            return 150;
        }
        let differ = if before == after { 0 } else { 10 + u32::from(before == Kind::Lower && after == Kind::Upper) };
        differ + before.score() + after.score()
    }

    fn same(&self, x: usize, y: usize) -> bool {
        self.chars.get(x) == self.chars.get(y)
    }
}

// Matching.

/// Finds the best match with a table of all pairs, where runs of matches count more than single
/// ones. Takes time and room for every pair, so it is for short sequences.
fn by_table(a: &dyn Sequence, b: &dyn Sequence, clock: &Clock, score: impl Fn(usize, usize) -> f64) -> Vec<Run> {
    let (n, m) = (a.len(), b.len());
    if n == 0 || m == 0 {
        return everything(a, b);
    }
    #[derive(Clone, Copy, Default)]
    struct Cell {
        best: f64,
        /// How many pairs before this one were matched in a row.
        row: f64,
        /// 1: on from the one to the left, 2: from the one above, 3: a match.
        from: u8,
    }
    let mut cells = vec![Cell::default(); n * m];
    let at = |i: usize, j: usize| i * m + j;
    for i in 0..n {
        if clock.is_late() {
            return everything(a, b);
        }
        for j in 0..m {
            let left = if i == 0 { 0.0 } else { cells[at(i - 1, j)].best };
            let above = if j == 0 { 0.0 } else { cells[at(i, j - 1)].best };
            let corner = if i > 0 && j > 0 { cells[at(i - 1, j - 1)] } else { Cell::default() };
            let matched = if a.at(i) == b.at(j) { corner.best + if corner.from == 3 { corner.row } else { 0.0 } + score(i, j) } else { -1.0 };
            let best = left.max(above).max(matched);
            cells[at(i, j)] = if best == matched {
                Cell { best, row: corner.row + 1.0, from: 3 }
            } else {
                Cell { best, row: 0.0, from: if best == left { 1 } else { 2 } }
            };
        }
    }
    let mut out = Vec::new();
    let mut last = (n, m);
    let (mut i, mut j) = (n, m);
    while i > 0 && j > 0 {
        match cells[at(i - 1, j - 1)].from {
            3 => {
                if (i, j) != last {
                    out.push(Run::between((i, j), last));
                }
                (i, j) = (i - 1, j - 1);
                last = (i, j);
            }
            1 => i -= 1,
            _ => j -= 1,
        }
    }
    if last != (0, 0) {
        out.push(Run::between((0, 0), last));
    }
    out.reverse();
    out
}

fn everything(a: &dyn Sequence, b: &dyn Sequence) -> Vec<Run> {
    vec![Run { a: 0..a.len(), b: 0..b.len() }]
}

/// Myers' algorithm: the shortest way from one sequence to the other.
fn by_path(a: &dyn Sequence, b: &dyn Sequence, clock: &Clock) -> Vec<Run> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    if n == 0 || m == 0 {
        return everything(a, b);
    }
    /// A run of matches, and the one before it on the way.
    struct Snake {
        before: Option<usize>,
        x: usize,
        y: usize,
        length: usize,
    }
    let slide = |mut x: isize, mut y: isize| {
        while x < n && y < m && a.at(x as usize) == b.at(y as usize) {
            x += 1;
            y += 1;
        }
        x
    };
    let mut snakes: Vec<Snake> = Vec::new();
    // By diagonal: how far it was gone, and the last run of matches on the way there. Diagonals
    // below zero take the odd places.
    let slot = |k: isize| if k >= 0 { 2 * k as usize } else { (-2 * k - 1) as usize };
    let mut reached: Vec<(isize, Option<usize>)> = vec![(0, None); 64];
    let start = slide(0, 0);
    if start > 0 {
        snakes.push(Snake { before: None, x: 0, y: 0, length: start as usize });
    }
    reached[0] = (start, (start > 0).then_some(0));
    let mut end = 0;
    let mut d = 0;
    'search: while !(d == 0 && start == n && start == m) {
        d += 1;
        if clock.is_late() {
            return everything(a, b);
        }
        let (low, high) = (-d.min(m + d % 2), d.min(n + d % 2));
        let room = slot(low).max(slot(high)) + 2;
        if reached.len() < room {
            reached.resize(room * 2, (0, None));
        }
        for k in (low..=high).step_by(2) {
            let down = if k == high { -1 } else { reached[slot(k + 1)].0 };
            let right = if k == low { -1 } else { reached[slot(k - 1)].0 + 1 };
            let x = down.max(right).min(n);
            let y = x - k;
            if x > n || y > m {
                continue;
            }
            let to = slide(x, y);
            let mut last = if x == down { reached[slot(k + 1)].1 } else { reached[slot(k - 1)].1 };
            if to != x {
                snakes.push(Snake { before: last, x: x as usize, y: y as usize, length: (to - x) as usize });
                last = Some(snakes.len() - 1);
            }
            reached[slot(k)] = (to, last);
            if to == n && to - k == m {
                end = k;
                break 'search;
            }
        }
    }
    let mut out = Vec::new();
    let mut last = (n as usize, m as usize);
    let mut at = reached[slot(end)].1;
    loop {
        let snake = at.map(|at| &snakes[at]);
        let from = snake.map_or((0, 0), |s| (s.x + s.length, s.y + s.length));
        if from != last {
            out.push(Run::between(from, last));
        }
        let Some(snake) = snake else { break };
        last = (snake.x, snake.y);
        at = snake.before;
    }
    out.reverse();
    out
}

// Making it read well.

fn optimize(a: &dyn Sequence, b: &dyn Sequence, runs: &mut Vec<Run>) {
    join_by_moving(a, b, runs);
    join_by_moving(a, b, runs);
    move_to_boundaries(a, b, runs);
}

/// Moves runs where only one side has something as far to the left as they go, then to the right,
/// and joins those that meet: `{+,+}{+ Foo+}` becomes `{+, Foo+}`.
fn join_by_moving(a: &dyn Sequence, b: &dyn Sequence, runs: &mut Vec<Run>) {
    if runs.is_empty() {
        return;
    }
    let mut left: Vec<Run> = Vec::with_capacity(runs.len());
    for mut run in runs.drain(..) {
        if let Some(before) = left.last_mut()
            && (run.a.is_empty() || run.b.is_empty())
        {
            let room = run.a.start - before.a.end;
            let moves = (1..=room).take_while(|d| a.at(run.a.start - d) == a.at(run.a.end - d) && b.at(run.b.start - d) == b.at(run.b.end - d)).count();
            if moves == room {
                *before = Run { a: before.a.start..run.a.end - room, b: before.b.start..run.b.end - room };
                continue;
            }
            run = run.moved(-(moves as isize));
        }
        left.push(run);
    }
    for index in 0..left.len() {
        let mut run = left[index].clone();
        if let Some(next) = left.get(index + 1).filter(|_| run.a.is_empty() || run.b.is_empty()) {
            let room = next.a.start - run.a.end;
            let moves = (0..room).take_while(|d| a.same(run.a.start + d, run.a.end + d) && b.same(run.b.start + d, run.b.end + d)).count();
            if moves == room {
                left[index + 1] = Run { a: run.a.start + room..next.a.end, b: run.b.start + room..next.b.end };
                continue;
            }
            run = run.moved(moves as isize);
        }
        runs.push(run);
    }
}

/// Moves runs where only one side has something to where they begin and end best.
fn move_to_boundaries(a: &dyn Sequence, b: &dyn Sequence, runs: &mut [Run]) {
    for index in 0..runs.len() {
        // Those beside it stay apart.
        let from = index.checked_sub(1).map_or((0, 0), |i| (runs[i].a.end + 1, runs[i].b.end + 1));
        let to = runs.get(index + 1).map_or((a.len(), b.len()), |next| (next.a.start - 1, next.b.start - 1));
        let run = &runs[index];
        if run.a.is_empty() {
            runs[index] = best_place(run, a, b, from, to);
        } else if run.b.is_empty() {
            runs[index] = best_place(&run.swapped(), b, a, (from.1, from.0), (to.1, to.0)).swapped();
        }
    }
}

fn best_place(run: &Run, a: &dyn Sequence, b: &dyn Sequence, from: (usize, usize), to: (usize, usize)) -> Run {
    const FAR: usize = 100;
    let mut before = 0;
    while before + 1 < FAR && run.a.start > before + from.0 && run.b.start > before + from.1 && b.same(run.b.start - before - 1, run.b.end - before - 1) {
        before += 1;
    }
    let mut after = 0;
    while after < FAR && run.a.start + after < to.0 && run.b.end + after < to.1 && b.same(run.b.start + after, run.b.end + after) {
        after += 1;
    }
    let mut best = (0, None);
    for by in -(before as isize)..=after as isize {
        let moved = run.moved(by);
        let score = a.boundary(moved.a.start) + b.boundary(moved.b.start) + b.boundary(moved.b.end);
        if best.1.is_none_or(|b| score > b) {
            best = (by, Some(score));
        }
    }
    run.moved(best.0)
}

/// Joins changes of several lines with hardly anything between them, such as a closing bracket.
fn join_across_short_lines(old: &[Line], runs: &mut Vec<Run>) {
    let size = |run: &Run| run.a.len() + run.b.len();
    join_while(runs, |before, after| {
        let letters: usize = old[before.a.end..after.a.start].iter().map(|l| l.chars.iter().filter(|c| !c.is_whitespace()).count()).sum();
        letters <= 4 && (size(before) > 5 || size(after) > 5)
    });
}

/// Joins neighbors as long as `belong` says that some belong together.
fn join_while(runs: &mut Vec<Run>, belong: impl Fn(&Run, &Run) -> bool) {
    for _ in 0..11 {
        let mut joined: Vec<Run> = Vec::with_capacity(runs.len());
        let mut again = false;
        for run in runs.drain(..) {
            match joined.last_mut() {
                Some(before) if belong(before, &run) => {
                    *before = before.join(&run);
                    again = true;
                }
                _ => joined.push(run),
            }
        }
        *runs = joined;
        if !again {
            break;
        }
    }
}

// The characters of changed lines.

fn refine(old: &[Line], new: &[Line], run: &Run, trim: bool, clock: &Clock) -> Vec<Piece> {
    let (first, second) = part_of(old, new, run);
    let (a, b) = (Slice::new(old, &first, trim), Slice::new(new, &second, trim));
    let mut runs = if a.len() + b.len() < 500 { by_table(&a, &b, clock, |_, _| 1.0) } else { by_path(&a, &b, clock) };
    optimize(&a, &b, &mut runs);
    let mut runs = grow_to_words(&a, &b, runs);
    // Two characters between changes say nothing.
    let mut joined: Vec<Run> = Vec::with_capacity(runs.len());
    for run in runs.drain(..) {
        match joined.last_mut() {
            Some(before) if run.a.start - before.a.end <= 2 || run.b.start - before.b.end <= 2 => *before = before.join(&run),
            _ => joined.push(run),
        }
    }
    let mut runs = joined;
    join_across_short_text(&a, &b, &mut runs);
    runs.iter().map(|run| Piece { old: a.places(&run.a), new: b.places(&run.b) }).collect()
}

/// The parts of both texts that a run of lines stands for, line breaks included.
fn part_of(old: &[Line], new: &[Line], run: &Run) -> (Range<Position>, Range<Position>) {
    let end = |lines: &[Line], line: usize| Position::new(line, lines[line].len());
    if run.a.end < old.len() && run.b.end < new.len() {
        return (Position::new(run.a.start, 0)..Position::new(run.a.end, 0), Position::new(run.b.start, 0)..Position::new(run.b.end, 0));
    }
    if !run.a.is_empty() && !run.b.is_empty() {
        return (Position::new(run.a.start, 0)..end(old, run.a.end - 1), Position::new(run.b.start, 0)..end(new, run.b.end - 1));
    }
    // One side has nothing at the end of the text: the break before it is part of the change.
    let around = |lines: &[Line], range: &Range<usize>| end(lines, range.start.saturating_sub(1))..end(lines, range.end.saturating_sub(1));
    (around(old, &run.a), around(new, &run.b))
}

/// Takes whole words where most of one changed.
fn grow_to_words(a: &Slice, b: &Slice, runs: Vec<Run>) -> Vec<Run> {
    // What is the same on both sides, between the changes.
    let mut equal: VecDeque<Run> = VecDeque::with_capacity(runs.len() + 1);
    let mut from = (0, 0);
    for run in &runs {
        equal.push_back(Run::between(from, run.starts()));
        from = run.ends();
    }
    equal.push_back(Run::between(from, (a.len(), a.len() + from.1 - from.0)));

    let mut more: Vec<Run> = Vec::new();
    let mut done = (0, 0);
    let mut scan = |at: (usize, usize), within: &Run, equal: &mut VecDeque<Run>| {
        if at.0 < done.0 || at.1 < done.1 {
            return;
        }
        let (Some(first), Some(second)) = (a.word(at.0), b.word(at.1)) else { return };
        let mut word = Run { a: first, b: second };
        let size = |run: &Run| run.a.len() + run.b.len();
        let mut same = size(&word.common(within));
        // It may reach into what is the same after the next changes.
        while let Some(next) = equal.front() {
            if !overlap(&next.a, &word.a) && !overlap(&next.b, &word.b) {
                break;
            }
            let (Some(first), Some(second)) = (a.word(next.a.start), b.word(next.b.start)) else { break };
            let part = Run { a: first, b: second };
            same += size(&part.common(next));
            word = word.join(&part);
            if word.a.end < next.a.end {
                break;
            }
            equal.pop_front();
        }
        if same * 3 < size(&word) * 2 {
            more.push(word.clone());
        }
        done = word.ends();
    };
    while let Some(next) = equal.pop_front() {
        if next.a.is_empty() {
            continue;
        }
        scan(next.starts(), &next, &mut equal);
        scan((next.a.end - 1, next.b.end - 1), &next, &mut equal);
    }

    // Both lists in one, in order.
    let mut out: Vec<Run> = Vec::with_capacity(runs.len());
    let (mut runs, mut more) = (runs.into_iter().peekable(), more.into_iter().peekable());
    loop {
        let own = match (runs.peek(), more.peek()) {
            (Some(run), Some(word)) => run.a.start < word.a.start,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => break,
        };
        let Some(next) = (if own { runs.next() } else { more.next() }) else { break };
        match out.last_mut() {
            Some(last) if last.a.end >= next.a.start => *last = last.join(&next),
            _ => out.push(next),
        }
    }
    out
}

/// Joins long changes with little text between them on a line, and takes the few characters that
/// are left of a line at the ends of a long change.
fn join_across_short_text(a: &Slice, b: &Slice, runs: &mut Vec<Run>) {
    if runs.is_empty() {
        return;
    }
    const MOST: f64 = 2.0 * 40.0 + 50.0;
    let weight = |run: &Run| {
        let side = |slice: &Slice, range: &Range<usize>| ((slice.breaks_in(range) * 40 + range.len()) as f64).min(MOST).powf(1.5);
        (side(a, &run.a) + side(b, &run.b)).powf(1.5)
    };
    join_while(runs, |before, after| {
        let between = before.a.end..after.a.start;
        if a.breaks_in(&between) > 5 || between.len() > 500 {
            return false;
        }
        let text = a.text(between);
        let text = text.trim();
        text.encode_utf16().count() <= 20 && !text.contains('\n') && weight(before) + weight(after) > MOST.powf(1.5).powf(1.5) * 1.3
    });
    let mut out: Vec<Run> = Vec::with_capacity(runs.len());
    for (index, run) in runs.iter().enumerate() {
        let hardly = |text: &str| !text.is_empty() && text.trim().chars().count() <= 3 && run.a.len() + run.b.len() > 100;
        let around = a.whole_lines(&run.a);
        let mut grown = run.clone();
        if hardly(&a.text(around.start..run.a.start)) {
            let by = run.a.start - around.start;
            grown = Run { a: grown.a.start - by..grown.a.end, b: grown.b.start.saturating_sub(by)..grown.b.end };
        }
        if hardly(&a.text(run.a.end..around.end)) {
            let by = around.end - run.a.end;
            grown = Run { a: grown.a.start..grown.a.end + by, b: grown.b.start..grown.b.end + by };
        }
        let from = index.checked_sub(1).map_or((0, 0), |i| runs[i].ends());
        let to = runs.get(index + 1).map_or((usize::MAX, usize::MAX), Run::starts);
        let grown = grown.common(&Run::between(from, to));
        match out.last_mut() {
            Some(last) if last.ends() == grown.starts() => *last = last.join(&grown),
            _ => out.push(grown),
        }
    }
    *runs = out;
}

// Back to lines.

/// Sorts what changed by the lines it is in; what touches is one change.
fn by_lines(pieces: Vec<Piece>, old: &[Line], new: &[Line]) -> Vec<Change> {
    let touch = |x: &Range<usize>, y: &Range<usize>| x.start <= y.end && y.start <= x.end;
    let mut out: Vec<Change> = Vec::new();
    // The lines of the last piece alone decide whether the next one touches.
    let mut last: Option<Hunk> = None;
    for piece in pieces {
        let lines = lines_of(&piece, old, new);
        match out.last_mut().filter(|_| last.as_ref().is_some_and(|l| touch(&l.old, &lines.old) || touch(&l.new, &lines.new))) {
            Some(change) => {
                change.lines.old = change.lines.old.start.min(lines.old.start)..change.lines.old.end.max(lines.old.end);
                change.lines.new = change.lines.new.start.min(lines.new.start)..change.lines.new.end.max(lines.new.end);
                change.pieces.push(piece);
            }
            None => out.push(Change { lines: lines.clone(), pieces: vec![piece] }),
        }
        last = Some(lines);
    }
    out
}

/// The lines a piece changes. One that ends right at the start of a line does not change that, nor
/// does one change the line it begins at the end of.
fn lines_of(piece: &Piece, old: &[Line], new: &[Line]) -> Hunk {
    let (a, b) = (&piece.old, &piece.new);
    let mut last = 1;
    if b.end.column == 0 && a.end.column == 0 && a.start.line <= a.end.line && b.start.line <= b.end.line {
        last = 0;
    }
    let mut first = 0;
    if b.start.column >= new[b.start.line].len() && a.start.column >= old[a.start.line].len() && a.start.line < a.end.line + last && b.start.line < b.end.line + last {
        first = 1;
    }
    Hunk { old: a.start.line + first..a.end.line + last, new: b.start.line + first..b.end.line + last }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(old: &str, new: &str, trim: bool) -> Vec<Change> {
        changes(old, new, trim, Duration::from_secs(5)).0
    }

    /// Some of VS Code's own cases, with what it finds in them.
    #[test]
    fn the_original_finds_the_same() {
        let cases: serde_json::Value = serde_json::from_str(include_str!("../../tests/golden/comparisons.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let place = |range: &Range<Position>| format!("[{},{} -> {},{}]", range.start.line + 1, range.start.column + 1, range.end.line + 1, range.end.column + 1);
            let lines = |range: &Range<usize>| format!("[{},{})", range.start + 1, range.end + 1);
            let said: Vec<serde_json::Value> = found(case["old"].as_str().unwrap(), case["new"].as_str().unwrap(), case["trim"] == true)
                .iter()
                .map(|c| serde_json::json!([lines(&c.lines.old), lines(&c.lines.new), c.pieces.iter().map(|p| [place(&p.old), place(&p.new)]).collect::<Vec<_>>()]))
                .collect();
            assert_eq!(serde_json::Value::from(said), case["changes"], "{}", case["name"]);
        }
    }

    fn marked(text: &str, pieces: impl Iterator<Item = Range<Position>>) -> String {
        let lines: Vec<Vec<char>> = text.split('\n').map(|l| l.chars().collect()).collect();
        let offset = |p: Position| lines[..p.line].iter().map(|l| l.len() + 1).sum::<usize>() + p.column;
        let mut chars: Vec<String> = text.chars().map(String::from).chain([String::new()]).collect();
        for piece in pieces {
            let (from, to) = (offset(piece.start), offset(piece.end));
            chars[from].insert(0, '[');
            if to > from { chars[to - 1].push(']') } else { chars[from].insert(1, ']') }
        }
        chars.concat()
    }

    fn sides(old: &str, new: &str) -> (String, String) {
        let changes = found(old, new, true);
        let pieces: Vec<Piece> = changes.into_iter().flat_map(|c| c.pieces).collect();
        (marked(old, pieces.iter().map(|p| p.old.clone())), marked(new, pieces.iter().map(|p| p.new.clone())))
    }

    #[test]
    fn whole_words_are_marked() {
        assert_eq!(sides("import { Baz, Bar } from \"foo\";", "import { Baz, Bar, Foo } from \"foo\";"), ("import { Baz, Bar[] } from \"foo\";".into(), "import { Baz, Bar[, Foo] } from \"foo\";".into()));
        assert_eq!(sides("line number 20\n", "line twenty was changed\n"), ("line [number 20]\n".into(), "line [twenty was changed]\n".into()));
    }

    #[test]
    fn a_new_text_is_one_change() {
        let changes = found("", "a\nb\n", true);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].lines, Hunk { old: 0..1, new: 0..3 });
        assert!(found("", "", true).is_empty() && found("a\nb", "a\nb", true).is_empty());
    }

    #[test]
    fn space_around_lines_counts_when_it_is_to() {
        assert!(found("a\n  b\n", "a\nb \n", true).is_empty());
        let changes = found("a\n  b\n", "a\nb\n", false);
        assert_eq!(changes[0].lines, Hunk { old: 1..2, new: 1..2 });
        assert_eq!(changes[0].pieces[0].old, Position::new(1, 0)..Position::new(1, 2));
    }

    #[test]
    fn lines_at_the_end_come_with_the_break_before_them() {
        let changes = found("a", "a\nb", true);
        assert_eq!(changes[0].lines, Hunk { old: 1..1, new: 1..2 });
        let changes = found("a\nb\n", "a\n", true);
        assert_eq!(changes[0].lines, Hunk { old: 1..2, new: 1..1 });
    }

    #[test]
    fn long_texts_with_nothing_in_common_are_given_up_on() {
        let old: String = (0..20_000).map(|i| format!("a{i}\n")).collect();
        let new: String = (0..20_000).map(|i| format!("b{i}\n")).collect();
        let started = Instant::now();
        let (changes, done) = changes(&old, &new, true, Duration::from_millis(200));
        assert_eq!((changes.len(), done), (1, false));
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
