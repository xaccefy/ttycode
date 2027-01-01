//! Two versions of a text side by side, or one with what was taken out shown between its lines:
//! what differs, which lines are left out, and what is done with a change. `sides.rs` paints it.

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use super::documents::Show;
use super::groups::{Content, GroupId};
use super::input::Press;
use super::{App, Focus, Hit, code};
use crate::editor::lines::{Gap, Spacer};
use crate::editor::view::View;
use crate::editor::{Document, DocumentId};
use crate::term::input::MouseEvent;
use crate::text::compare::{self, Change, Piece};
use crate::text::diff::Hunk;
use crate::text::{Buffer, Position, Selection, Selections};

/// What is marked in lines, by line: characters, on to the edge if the line break changed as well,
/// or a place where something is only on the other side.
pub type Marks = HashMap<usize, Vec<Range<usize>>>;

/// The state of both texts, and whether space around lines was left out.
type Versions = (u64, u64, bool);

/// What differs, worked out once for each state of the two texts.
#[derive(Clone, Default)]
pub struct Compared {
    versions: Versions,
    pub changes: Rc<[Change]>,
    /// The same without what is inside of them.
    pub hunks: Rc<[Hunk]>,
    pub removed: Rc<Marks>,
    pub added: Rc<Marks>,
}

impl Compared {
    fn new(versions: Versions, mut changes: Vec<Change>, old: &Buffer, new: &Buffer) -> Compared {
        changes.iter_mut().flat_map(|c| &mut c.pieces).for_each(|p| take_line_break(p, old, new));
        // An answer to an earlier text may name lines that are gone.
        let inside = |c: &Change| c.lines.old.end <= old.line_count() && c.lines.new.end <= new.line_count();
        let changes: Rc<[Change]> = changes.into_iter().filter(inside).collect();
        let hunks = changes.iter().map(|c| c.lines.clone()).collect();
        let (removed, added) = marks(&changes);
        Compared { versions, changes, hunks, removed: Rc::new(removed), added: Rc::new(added) }
    }

    /// Compares two texts at once, unless this is the answer for them already.
    pub fn renew(&mut self, old: &Buffer, new: &Buffer, trim: bool) {
        let versions = (old.version, new.version, trim);
        if self.versions != versions {
            let (changes, _) = compare::changes(&old.plain(), &new.plain(), trim, Duration::from_millis(60));
            *self = Compared::new(versions, changes, old, new);
        }
    }
}

/// A piece that is whole lines on both sides goes on over the break after them.
fn take_line_break(piece: &mut Piece, old: &Buffer, new: &Buffer) {
    let whole = |range: &Range<Position>, text: &Buffer| range.start.column == 0 && range.end.line + 1 < text.line_count() && range.end.column == text.line_len(range.end.line);
    let some = piece.old.end.column != 0 || piece.new.end.column != 0;
    if some && whole(&piece.old, old) && whole(&piece.new, new) {
        piece.old.end = Position::new(piece.old.end.line + 1, 0);
        piece.new.end = Position::new(piece.new.end.line + 1, 0);
    }
}

/// Unchanged lines that are left out, but for some at both ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub old: usize,
    pub new: usize,
    pub count: usize,
    pub above: usize,
    pub below: usize,
}

impl Region {
    pub fn hidden(&self) -> usize {
        self.count - self.above - self.below
    }

    pub fn hidden_old(&self) -> Range<usize> {
        self.old + self.above..self.old + self.above + self.hidden()
    }

    pub fn hidden_new(&self) -> Range<usize> {
        self.new + self.above..self.new + self.above + self.hidden()
    }

    /// Shows some more lines at its upper end, or at the lower one.
    pub fn show_more(&mut self, lower: bool, count: usize) {
        let count = count.min(self.hidden());
        if lower { self.below += count } else { self.above += count }
    }

    /// Shows a line that is left out, with those between it and the nearer end.
    fn show(&mut self, line: usize) {
        let hidden = self.hidden_new();
        if hidden.contains(&line) {
            let (above, below) = (line + 1 - hidden.start, hidden.end - line);
            if above < below { self.above += above } else { self.below += below }
        }
    }
}

/// What can be pressed in a comparison.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Deed {
    /// The older text, if so, or the newer one.
    Text(bool, code::Spot),
    /// A button beside a change, or beside what is selected: stages it if so, and else takes it back.
    Button { change: Option<usize>, stage: bool },
    /// Lines that are left out: shows all of them, some more at one end, or leaves them out again.
    Unfold(usize),
    /// Their number, which does the same when it is pressed twice.
    Count(usize),
    More { region: usize, lower: bool },
    Fold(usize),
    /// Shows the line a symbol begins in.
    Reveal(usize),
    /// The line between both sides.
    Split,
    /// The head of a file among several, and its buttons.
    Head,
    Collapse,
    OpenFile,
    StageFile,
}

pub struct DiffView {
    pub title: String,
    pub original: DocumentId,
    /// The newer text, which can be edited.
    pub view: View,
    /// The older one, which scrolls along.
    pub old: View,
    /// The keyboard goes to the older text.
    pub on_old: bool,
    pub found: Compared,
    /// What is being compared on another thread.
    asked: Option<Versions>,
    /// Goes to the first change once it is known.
    fresh: bool,
    /// The older text is what git has staged, so that parts of the newer one can be staged.
    pub stages: bool,
    /// Leaves out unchanged lines whatever the settings say.
    pub hides: bool,
    /// The versions of a file that are compared, where it is about those.
    pub versions: (Option<crate::git::Version>, Option<crate::git::Version>),
    pub regions: Vec<Region>,
    /// The part of the width the older side has.
    pub split: f32,
    /// What was selected in both texts when they were last painted.
    seen: Option<(Selections, Selections)>,
    /// Lines of the newer text to put in the middle with the next frame.
    pub center: Option<Range<usize>>,
    /// Where both texts were painted, the older first.
    pub places: [code::Geometry; 2],
    /// The symbols of the newer text, with the lines they begin and end in, and the state of the
    /// text they were asked for.
    pub symbols: Rc<[(String, &'static str, Range<usize>)]>,
    symbols_of: Option<u64>,
}

/// Which characters are marked, on the older side and on the newer one.
fn marks(changes: &[Change]) -> (Marks, Marks) {
    let (mut removed, mut added) = (Marks::new(), Marks::new());
    for change in changes {
        // Lines that are on one side only are marked as a whole.
        if change.lines.old.is_empty() || change.lines.new.is_empty() {
            change.lines.old.clone().for_each(|line| removed.entry(line).or_default().push(0..code::REST));
            change.lines.new.clone().for_each(|line| added.entry(line).or_default().push(0..code::REST));
            continue;
        }
        for piece in &change.pieces {
            for (range, lines, out) in [(&piece.old, &change.lines.old, &mut removed), (&piece.new, &change.lines.new, &mut added)] {
                if !lines.contains(&range.start.line) {
                    continue;
                }
                for line in range.start.line..=range.end.line {
                    let from = if line == range.start.line { range.start.column } else { 0 };
                    let to = if line == range.end.line { range.end.column } else { code::REST };
                    if from < to || range.is_empty() {
                        out.entry(line).or_default().push(from..to);
                    }
                }
            }
        }
    }
    (removed, added)
}

/// The unchanged lines between changes, where there are enough to leave some out.
fn regions(hunks: &[Hunk], old: usize, new: usize, least: usize, around: usize) -> Vec<Region> {
    let mut out = Vec::new();
    let (mut from_old, mut from_new) = (0, 0);
    for next in hunks.iter().map(Some).chain([None]) {
        let (end_old, after) = next.map_or((old, (old, new)), |h| (h.old.start, (h.old.end, h.new.end)));
        let count = end_old - from_old;
        // Some lines stay beside a change, but not at the ends of the text.
        let above = if from_old == 0 && from_new == 0 { 0 } else { around };
        let below = if next.is_none() { 0 } else { around };
        if count >= above + below + least && count > 0 && !(above + below == 0) {
            out.push(Region { old: from_old + above, new: from_new + above, count: count - above - below, above: 0, below: 0 });
        }
        (from_old, from_new) = after;
    }
    out
}

/// Goes on with what was left out before: lines that showed go on showing. The older text stays
/// the same while the newer one is worked on, so its lines tell which those are.
fn carry_over(fresh: Vec<Region>, before: &[Region]) -> Vec<Region> {
    let mut out = Vec::new();
    for region in fresh {
        let end = region.old + region.count;
        let hidden: Vec<Range<usize>> = before.iter().map(Region::hidden_old).map(|h| h.start.max(region.old)..h.end.min(end)).filter(|h| h.start < h.end).collect();
        if hidden.is_empty() {
            out.push(Region { above: region.count, ..region });
            continue;
        }
        let mut from = region.old;
        for (index, range) in hidden.iter().enumerate() {
            // The last takes all that is left, and the others what is up to the next.
            let to = if index + 1 == hidden.len() { end } else { range.end };
            out.push(Region { old: from, new: region.new + from - region.old, count: to - from, above: range.start - from, below: to - range.end });
            from = to;
        }
    }
    out
}

/// Empty rows that bring what belongs together to the same height on both sides. `rows` tells how
/// many rows a line of the older text takes, and one of the newer.
fn align(changes: &[Change], old: &Buffer, new: &Buffer, rows: (&dyn Fn(usize) -> usize, &dyn Fn(usize) -> usize), wrapped: bool) -> (Vec<Spacer>, Vec<Spacer>) {
    let (mut left, mut right) = (Vec::new(), Vec::new());
    let mut level = |old: Range<usize>, new: Range<usize>| {
        let (end_old, end_new) = (old.end, new.end);
        let (a, b): (usize, usize) = (old.map(rows.0).sum(), new.map(rows.1).sum());
        if a < b {
            left.push(Spacer { line: end_old, rows: b - a });
        } else if b < a {
            right.push(Spacer { line: end_new, rows: a - b });
        }
    };
    let mut last = (0, 0);
    let same = |from: (usize, usize), until: usize, level: &mut dyn FnMut(Range<usize>, Range<usize>)| {
        // Lines that are the same may still be wrapped at other places.
        if wrapped {
            (from.0..until).zip(from.1..).for_each(|(a, b)| level(a..a + 1, b..b + 1));
        }
    };
    for change in changes {
        let (lines, mut at) = (&change.lines, (change.lines.old.start, change.lines.new.start));
        same(last, at.0, &mut level);
        let mut first = true;
        let mut until = |to: (usize, usize), force: bool, level: &mut dyn FnMut(Range<usize>, Range<usize>)| {
            if to.0 < at.0 || to.1 < at.1 || !std::mem::take(&mut first) && !force && (to.0 == at.0 || to.1 == at.1) {
                return;
            }
            level(at.0..to.0, at.1..to.1);
            at = to;
        };
        for piece in &change.pieces {
            // Lines that changed in part stand beside each other.
            if piece.old.start.column > 0 && piece.new.start.column > 0 {
                until((piece.old.start.line, piece.new.start.line), false, &mut level);
            }
            if piece.old.end.line < old.line_count() && piece.old.end.column < old.line_len(piece.old.end.line) {
                until((piece.old.end.line, piece.new.end.line), false, &mut level);
            }
        }
        until((lines.old.end, lines.new.end), true, &mut level);
        last = (lines.old.end, lines.new.end);
    }
    same(last, old.line_count().min(last.0 + new.line_count().saturating_sub(last.1)), &mut level);
    (left, right)
}

impl DiffView {
    pub fn new(title: String, original: DocumentId, modified: DocumentId) -> DiffView {
        DiffView {
            title,
            original,
            view: View::new(modified),
            old: View::new(original),
            on_old: false,
            found: Compared { versions: (u64::MAX, u64::MAX, false), ..Compared::default() },
            asked: None,
            fresh: true,
            stages: false,
            hides: false,
            versions: (None, None),
            regions: Vec::new(),
            split: 0.5,
            seen: None,
            center: None,
            places: Default::default(),
            symbols: Rc::from([]),
            symbols_of: None,
        }
    }

    /// Leaves the cursor where it is once it is known what differs.
    pub fn stay(&mut self) {
        self.fresh = false;
    }

    pub fn hunks(&self) -> Rc<[Hunk]> {
        self.found.hunks.clone()
    }

    /// Whether both texts were compared as they are now.
    pub fn is_ready(&self, old: &Document, new: &Document, trim: bool) -> bool {
        self.found.versions == (old.buffer.version, new.buffer.version, trim)
    }

    /// The text the keyboard goes to.
    pub fn side(&self) -> &View {
        if self.on_old { &self.old } else { &self.view }
    }

    pub fn side_mut(&mut self) -> &mut View {
        if self.on_old { &mut self.old } else { &mut self.view }
    }

    pub fn place(&self) -> code::Geometry {
        self.places[usize::from(!self.on_old)]
    }

    /// Takes over what was found, and what is left out by it.
    fn take(&mut self, found: Compared, old: &Document, new: &Document, config: &crate::config::Config) {
        let before = std::mem::replace(&mut self.found, found);
        let number = |name: &str| config.number(&format!("diffEditor.hideUnchangedRegions.{name}")).max(0.0) as usize;
        let (count_old, count_new) = (old.buffer.line_count(), new.buffer.line_count());
        let mut fresh = regions(&self.found.hunks, count_old, count_new, number("minimumLineCount").max(1), number("contextLineCount"));
        if before.versions.0 == self.found.versions.0 {
            fresh = carry_over(fresh, &self.regions);
        }
        self.regions = if self.found.hunks.is_empty() { Vec::new() } else { fresh };
        if std::mem::take(&mut self.fresh) {
            self.go_to(0, new);
        }
    }

    /// Puts the cursor on a change, and that in the middle.
    pub fn go_to(&mut self, change: usize, new: &Document) {
        let Some(hunk) = self.found.hunks.get(change) else { return };
        let line = hunk.new.start.min(new.buffer.line_count() - 1);
        self.on_old = false;
        self.view.select(Selections::single(Selection::caret(new.buffer.line_start(line))));
        self.view.reveal = None;
        self.center = Some(hunk.new.start..hunk.new.end + 1);
    }

    /// The change after the cursor or before it, around the ends.
    pub fn next_change(&self, forward: bool, new: &Document) -> Option<usize> {
        let line = new.buffer.line_of(self.view.head().min(new.buffer.len()));
        let hunks = &self.found.hunks;
        if hunks.is_empty() {
            return None;
        }
        if !forward {
            return hunks.iter().rposition(|h| h.new.start < line).or(Some(hunks.len() - 1));
        }
        let end = line + 1 == new.buffer.line_count();
        hunks.iter().position(|h| h.new.start > line).filter(|_| !end).or(Some(0))
    }

    /// Whether unchanged lines are left out.
    pub fn leaves_out(&self, config: &crate::config::Config) -> bool {
        self.hides || config.bool("diffEditor.hideUnchangedRegions.enabled")
    }

    /// Shows what the cursor moved into.
    fn show_selected(&mut self, old: &Document, new: &Document) {
        let now = (self.old.selections.clone(), self.view.selections.clone());
        let Some(before) = self.seen.replace(now) else { return };
        if self.found.hunks.is_empty() {
            return;
        }
        let line = |document: &Document, at: usize| document.buffer.line_of(at.min(document.buffer.len()));
        if before.1 != self.view.selections {
            for at in self.view.selections.iter().flat_map(|s| [s.start(), s.end()]) {
                let line = line(new, at);
                self.regions.iter_mut().for_each(|r| r.show(line));
            }
        }
        if before.0 != self.old.selections {
            for at in self.old.selections.iter().flat_map(|s| [s.start(), s.end()]) {
                let line = line(old, at);
                self.regions.iter_mut().filter(|r| r.hidden_old().contains(&line)).for_each(|r| r.show(line - r.old + r.new));
            }
        }
    }

    /// Takes notice of what was selected, without showing it if it is left out.
    pub fn forget_selected(&mut self) {
        self.seen = None;
    }

    /// Brings the rows of both texts in line: what is left out, and what stands beside what. The
    /// sizes of the parts for the texts have to be in the views.
    pub fn arrange(&mut self, old: &Document, new: &Document, config: &crate::config::Config, beside: bool) {
        self.show_selected(old, new);
        let hidden: Vec<Region> = if self.leaves_out(config) { self.regions.iter().copied().filter(|r| r.hidden() > 0).collect() } else { Vec::new() };
        let ranges = |of: fn(&Region) -> Range<usize>| -> Rc<[Range<usize>]> { hidden.iter().map(of).collect() };
        let gaps = |of: fn(&Region) -> Range<usize>| -> Rc<[Gap]> { hidden.iter().map(|r| Gap { line: of(r).start, height: BAR, close: false }).collect() };
        (self.old.map.hidden, self.old.map.gaps) = (Some(ranges(Region::hidden_old)), Some(gaps(Region::hidden_old)));
        (self.view.map.hidden, self.view.map.gaps) = (Some(ranges(Region::hidden_new)), Some(gaps(Region::hidden_new)));
        let wrap = match config.str("diffEditor.wordWrap") {
            "on" => Some(true),
            "off" => Some(false),
            _ => self.view.wrap,
        };
        (self.view.wrap, self.old.wrap) = (wrap, if beside { wrap } else { Some(false) });
        if !beside {
            // What is gone stands above what took its place.
            self.old.map.spacers = None;
            self.view.map.spacers = Some(self.found.hunks.iter().map(|h| Spacer { line: h.new.start, rows: h.old.len() }).filter(|s| s.rows > 0).collect());
            return;
        }
        let wrapped = self.view.wrapping(new, config).width.is_some();
        if wrapped {
            // Where lines are wrapped has to be known first.
            self.old.layout(old, config);
            self.view.layout(new, config);
        }
        let (left, right) = {
            let of = |view: &View, line: usize| if wrapped { view.map.rows_of(line) } else { 1 };
            align(&self.found.changes, &old.buffer, &new.buffer, (&|line| of(&self.old, line), &|line| of(&self.view, line)), wrapped)
        };
        self.old.map.spacers = Some(left.into());
        self.view.map.spacers = Some(right.into());
    }

    /// The pieces of changes that what is selected in the newer text touches, and the lines around
    /// them.
    pub fn selected(&self, new: &Buffer) -> Option<(Vec<Piece>, Range<usize>)> {
        let chosen: Vec<Range<Position>> = self.view.selections.iter().filter(|s| !s.is_empty()).map(|s| new.position(s.start())..new.position(s.end())).collect();
        if chosen.is_empty() {
            return None;
        }
        // Something that is only gone is touched where it was.
        let touches = |p: &Range<Position>| chosen.iter().any(|c| c.start < p.end && p.start < c.end || p.is_empty() && c.start <= p.start && p.start <= c.end);
        let mut lines: Option<Range<usize>> = None;
        let mut pieces = Vec::new();
        for change in self.found.changes.iter() {
            let own: Vec<Piece> = change.pieces.iter().filter(|p| touches(&p.new)).cloned().collect();
            if !own.is_empty() {
                let of = &change.lines.new;
                lines = Some(lines.map_or(of.clone(), |l| l.start.min(of.start)..l.end.max(of.end)));
                pieces.extend(own);
            }
        }
        lines.map(|lines| (pieces, lines))
    }
}

/// The height of the bar that stands for lines that are left out.
pub const BAR: f32 = 24.0;

/// Texts with more lines than this in all are compared on another thread.
const SHORT: usize = 1700;

/// `text` with some pieces of it replaced by what stands in their place in `other`. `of` picks the
/// part of a piece that is in `text`, and the one in `other`.
fn with_pieces(text: &Buffer, other: &Buffer, pieces: &[Piece], of: fn(&Piece) -> (&Range<Position>, &Range<Position>)) -> String {
    let mut out = String::new();
    let mut at = 0;
    for piece in pieces {
        let (gone, put) = of(piece);
        let (from, to) = (text.offset(gone.start), text.offset(gone.end));
        out.push_str(&text.slice(at..from.max(at)));
        out.push_str(&other.slice(other.offset(put.start)..other.offset(put.end)));
        at = to.max(at);
    }
    out + &text.slice(at..text.len())
}

/// Lines of a text, with their line breaks; those at the end of the text come with the break before
/// them, so that whole lines can be taken out and put in anywhere.
pub fn with_lines(old: &str, new: &str, hunks: &[Hunk], revert: bool) -> String {
    let (old, new) = (crate::text::diff::split_lines(old), crate::text::diff::split_lines(new));
    // Either the old text with some new parts, or the new text with some old parts.
    let (whole, parts) = if revert { (&new, &old) } else { (&old, &new) };
    let mut lines: Vec<&str> = Vec::with_capacity(whole.len());
    let mut at = 0;
    for hunk in hunks {
        let (gone, put) = if revert { (&hunk.new, &hunk.old) } else { (&hunk.old, &hunk.new) };
        lines.extend(&whole[at..gone.start.max(at)]);
        lines.extend(&parts[put.clone()]);
        at = gone.end;
    }
    lines.extend(&whole[at..]);
    lines.join("\n")
}

impl App {
    /// A comparison that shows: that of a tab, or that of one file in it.
    pub fn comparison(&mut self, group: GroupId, file: usize) -> Option<&mut DiffView> {
        match &mut self.group_by_id(group)?.tab_mut()?.content {
            Content::Diff(diff) => Some(diff),
            Content::Multi(multi) => multi.diff_mut(file),
            _ => None,
        }
    }

    /// The comparison the keyboard is in, and which file it is about.
    fn current(&self) -> Option<(usize, &DiffView)> {
        match &self.group().tab()?.content {
            Content::Diff(diff) => Some((0, diff)),
            Content::Multi(multi) => multi.current(),
            _ => None,
        }
    }

    /// Sees to it that what differs is known for the texts as they are, now or in a moment.
    pub fn keep_compared(&mut self, diff: &mut DiffView, old: &Document, new: &Document) {
        let versions = (old.buffer.version, new.buffer.version, self.config.bool("diffEditor.ignoreTrimWhitespace"));
        if diff.found.versions == versions || diff.asked == Some(versions) {
            return;
        }
        let (a, b) = (old.buffer.plain(), new.buffer.plain());
        if old.buffer.line_count() + new.buffer.line_count() < SHORT {
            let (changes, done) = compare::changes(&a, &b, versions.2, Duration::from_millis(40));
            if done {
                diff.asked = None;
                return diff.take(Compared::new(versions, changes, &old.buffer, &new.buffer), old, new, &self.config);
            }
        }
        diff.asked = Some(versions);
        let patience = Duration::from_millis(self.config.number("diffEditor.maxComputationTime").max(0.0) as u64);
        let patience = if patience.is_zero() { Duration::from_secs(600) } else { patience };
        let ids = (old.id, new.id);
        self.spawn(move || compare::changes(&a, &b, versions.2, patience).0, move |app, changes| app.found_changes(ids, versions, changes));
    }

    /// Asks for the symbols of the newer text, which are named where lines are left out.
    pub fn want_symbols_of(&mut self, diff: &mut DiffView) {
        let id = diff.view.document;
        fn walk(symbols: &[super::outline::Symbol], buffer: &Buffer, out: &mut Vec<(String, &'static str, Range<usize>)>) {
            for symbol in symbols {
                let line = |at: usize| buffer.line_of(at.min(buffer.len()));
                out.push((symbol.name.clone(), symbol.kind, line(symbol.range.start)..line(symbol.range.end)));
                walk(&symbol.children, buffer, out);
            }
        }
        let flat = move |app: &App, symbols: &[super::outline::Symbol]| -> Rc<[(String, &'static str, Range<usize>)]> {
            let mut out = Vec::new();
            if let Some(document) = app.documents.get(&id) {
                walk(symbols, &document.buffer, &mut out);
            }
            out.into()
        };
        let Some(version) = self.documents.get(&id).map(|d| d.buffer.version) else { return };
        if diff.symbols_of == Some(version) || diff.regions.iter().all(|r| r.hidden() == 0) || !diff.leaves_out(&self.config) {
            return;
        }
        diff.symbols_of = Some(version);
        let known = self.ask_symbols(id, move |app, symbols| {
            let found = flat(app, &symbols);
            app.comparisons().filter(|d| d.view.document == id).for_each(|d| d.symbols = found.clone());
        });
        if let Some(symbols) = known {
            diff.symbols = flat(self, &symbols);
        }
    }

    /// All comparisons in all tabs.
    fn comparisons(&mut self) -> impl Iterator<Item = &mut DiffView> {
        self.groups.iter_mut().flat_map(|g| &mut g.tabs).flat_map(|t| match &mut t.content {
            Content::Diff(diff) => vec![&mut **diff],
            Content::Multi(multi) => multi.diffs().collect(),
            _ => Vec::new(),
        })
    }

    /// Another thread found out what differs between two texts.
    fn found_changes(&mut self, ids: (DocumentId, DocumentId), versions: Versions, changes: Vec<Change>) {
        let (Some(old), Some(new)) = (self.documents.get(&ids.0), self.documents.get(&ids.1)) else { return };
        let found = Compared::new(versions, changes, &old.buffer, &new.buffer);
        let tabs = self.groups.iter_mut().flat_map(|g| &mut g.tabs);
        let all = tabs.flat_map(|t| match &mut t.content {
            Content::Diff(diff) => vec![&mut **diff],
            Content::Multi(multi) => multi.diffs().collect(),
            _ => Vec::new(),
        });
        for diff in all.filter(|d| (d.original, d.view.document) == ids && d.asked == Some(versions)) {
            diff.asked = None;
            diff.take(found.clone(), old, new, &self.config);
        }
    }

    /// Shows how two files differ.
    pub fn compare(&mut self, left: &Path, right: &Path) {
        let Some(old) = self.document_for(left) else { return };
        let Some(new) = self.document_for(right) else { return };
        // A text without a file is called by what its tab says.
        let name = |app: &App, id: &DocumentId, path: &Path| match app.documents.get(id) {
            Some(document) if document.path().is_none() => app.document_name(document),
            _ => super::editors::file_name(path),
        };
        let title = format!("{} ↔ {}", name(self, &old, left), name(self, &new, right));
        self.open_content(Content::Diff(Box::new(DiffView::new(title, old, new))), &Show::default());
    }

    /// Shows what was changed in a file since it was saved.
    pub fn compare_with_saved(&mut self, path: &Path) {
        let Some(new) = self.document_at(path) else { return };
        let text = self.files.read(path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let name = super::editors::file_name(path);
        let old = self.virtual_document(&format!("{name} (saved)"), path, &text);
        self.open_content(Content::Diff(Box::new(DiffView::new(format!("{name} (in file) ↔ {name}"), old, new))), &Show::default());
    }

    /// Shows how a file differs from the text on the clipboard.
    pub fn compare_with_clipboard(&mut self) {
        let Some((id, name, path)) = self.active().map(|(_, d)| (d.id, d.name(), d.path().map(Path::to_path_buf).unwrap_or_else(|| d.name().into()))) else { return };
        let text = self.clipboard.read_text();
        let old = self.virtual_document("Clipboard", &path, &text);
        self.open_content(Content::Diff(Box::new(DiffView::new(format!("Clipboard ↔ {name}"), old, id))), &Show::default());
    }

    /// The document of a file, read if it is not open.
    pub fn document_for(&mut self, path: &Path) -> Option<DocumentId> {
        use crate::editor::document::{Opened, Origin};
        use crate::text::encoding::{Encoding, decode};
        if let Some(id) = self.document_at(path) {
            return Some(id);
        }
        if let Some(name) = path.to_str().and_then(|p| p.strip_prefix(super::openeditors::UNTITLED)) {
            return self.documents.values().find(|d| d.path().is_none() && d.name() == name).map(|d| d.id);
        }
        match self.files.read(path) {
            Ok(bytes) => {
                let (text, encoding) = decode(&bytes, Encoding::Utf8);
                let modified = self.files.meta(path).ok().and_then(|m| m.modified);
                Some(self.add_document(Opened { origin: Origin::File(path.to_path_buf()), text, encoding, modified, language: None }))
            }
            Err(error) => {
                self.error(&format!("Unable to open '{}': {error}", self.relative(path)));
                None
            }
        }
    }

    // What the mouse does.

    /// Goes to one of the texts of a comparison.
    pub fn enter_side(&mut self, group: GroupId, file: usize, old: bool) {
        self.activate_group(group);
        if let Some(multi) = self.multi_mut() {
            multi.active = Some(file);
        }
        let Some(diff) = self.comparison(group, file) else { return };
        diff.on_old = old;
        let place = diff.place();
        self.geometries.insert(group, place);
    }

    pub fn press_diff(&mut self, group: GroupId, file: usize, deed: Deed, count: u32, event: MouseEvent, press: &mut Press) {
        match deed {
            Deed::Text(old, spot) => {
                self.enter_side(group, file, old);
                press.hit = Hit::Code(group, spot);
                return self.press_code(group, spot, count, event, press);
            }
            Deed::Button { change, stage } => self.use_change(group, file, change, stage),
            Deed::Head | Deed::Collapse | Deed::OpenFile | Deed::StageFile => return self.press_file(group, file, deed),
            _ => {}
        }
        let Some(diff) = self.comparison(group, file) else { return };
        match deed {
            Deed::Unfold(at) | Deed::Count(at) if deed == Deed::Unfold(at) || count == 2 => {
                if let Some(region) = diff.regions.get_mut(at) {
                    region.above += region.hidden();
                }
            }
            Deed::Fold(at) => {
                if let Some(region) = diff.regions.get_mut(at) {
                    (region.above, region.below) = (0, 0);
                }
            }
            Deed::Reveal(line) => {
                if let Some(region) = diff.regions.iter_mut().find(|r| r.hidden_new().contains(&line)) {
                    region.below = region.new + region.count - line;
                }
            }
            Deed::More { region, lower } => press.offset = diff.regions.get(region).map_or(0.0, |r| if lower { r.below } else { r.above } as f32),
            Deed::Split if count == 2 => diff.split = 0.5,
            Deed::Split => press.offset = diff.split,
            _ => {}
        }
        self.activate_group(group);
        self.focus = Focus::Editor;
    }

    pub fn drag_diff(&mut self, group: GroupId, file: usize, deed: Deed, press: &Press) {
        let (x, y) = self.mouse;
        let Some(diff) = self.comparison(group, file) else { return };
        let place = diff.places[1];
        match deed {
            Deed::More { region, lower } => {
                let by = ((y - press.at.1) / place.line_height.max(1.0)).round();
                let Some(region) = diff.regions.get_mut(region) else { return };
                let to = (press.offset + if lower { -by } else { by }).max(0.0) as usize;
                if lower {
                    // What is below the bar stays where it is.
                    let before = region.below;
                    region.below = to.min(region.count - region.above);
                    let more = region.below as f32 - before as f32;
                    self.scroll(super::Area::Editor(group), 0.0, more * place.line_height);
                } else {
                    region.above = to.min(region.count - region.below);
                }
            }
            Deed::Split => {
                let width = place.rect.right() - diff.places[0].rect.x;
                diff.split = (press.offset + (x - press.at.0) / width.max(1.0)).clamp(0.05, 0.95);
            }
            _ => {}
        }
    }

    /// The button was let go: without being dragged, the edge of what is left out shows some more.
    pub fn release_diff(&mut self, group: GroupId, file: usize, deed: Deed, dragged: bool) {
        let Deed::More { region, lower } = deed else { return };
        if dragged {
            return;
        }
        let count = self.config.number("diffEditor.hideUnchangedRegions.revealLineCount").max(1.0) as usize;
        let Some(diff) = self.comparison(group, file) else { return };
        let height = diff.places[1].line_height;
        let Some(region) = diff.regions.get_mut(region) else { return };
        let before = region.below;
        region.show_more(lower, count);
        let more = (region.below - before) as f32;
        self.scroll(super::Area::Editor(group), 0.0, more * height);
    }

    // Taking changes back, and staging them.

    /// Takes a change back or stages it; without a number, what is selected.
    pub fn use_change(&mut self, group: GroupId, file: usize, change: Option<usize>, stage: bool) {
        self.activate_group(group);
        let Some(diff) = self.comparison(group, file) else { return };
        let (ids, found) = ((diff.original, diff.view.document), diff.found.clone());
        let Some(new) = self.documents.get(&ids.1) else { return };
        let path = new.path().map(Path::to_path_buf).unwrap_or_default();
        let Some(old) = self.documents.get(&ids.0) else { return };
        let text = match change {
            Some(at) => {
                let Some(hunk) = found.hunks.get(at) else { return };
                with_lines(&old.buffer.plain(), &new.buffer.plain(), std::slice::from_ref(hunk), !stage)
            }
            None => {
                let Some((_, diff)) = self.current() else { return };
                let Some((pieces, _)) = diff.selected(&new.buffer) else { return };
                if stage { with_pieces(&old.buffer, &new.buffer, &pieces, |p| (&p.old, &p.new)) } else { with_pieces(&new.buffer, &old.buffer, &pieces, |p| (&p.new, &p.old)) }
            }
        };
        if stage { self.stage_text(&path, ids.1, &text) } else { self.replace_text(ids.1, &text) }
    }

    /// Changes a document to another text, in one step that can be undone.
    pub fn replace_text(&mut self, id: DocumentId, text: &str) {
        let Some(document) = self.documents.get_mut(&id) else { return };
        let edits = document.buffer.edits_to(text);
        document.buffer.break_undo();
        let before = Selections::default();
        document.edit(edits, crate::text::EditKind::Other, &before, |_| Selections::default());
        document.buffer.break_undo();
        self.document_changed(id, None);
    }

    // Commands.

    /// Goes to the next or the previous difference.
    pub fn go_to_change(&mut self, forward: bool) {
        let group = self.active_group;
        let Some(id) = self.comparison(group, 0).map(|d| d.view.document) else { return };
        let Some(document) = self.documents.remove(&id) else { return };
        if let Some(diff) = self.comparison(group, 0)
            && let Some(change) = diff.next_change(forward, &document)
        {
            diff.go_to(change, &document);
        }
        self.documents.insert(id, document);
        self.focus_editor();
    }

    /// Runs a command of comparisons. False when `id` is not one.
    pub fn diff_command(&mut self, id: &str) -> bool {
        let group = self.active_group;
        let Some(file) = self.current().map(|(file, _)| file) else { return false };
        let side = |app: &mut App, old: bool| {
            app.enter_side(group, file, old);
            app.focus = Focus::Editor;
        };
        match id {
            "workbench.action.compareEditor.nextChange" => self.go_to_change(true),
            "workbench.action.compareEditor.previousChange" => self.go_to_change(false),
            "workbench.action.compareEditor.focusPrimarySide" => side(self, false),
            "workbench.action.compareEditor.focusSecondarySide" => side(self, true),
            "workbench.action.compareEditor.focusOtherSide" => {
                let old = self.current().is_some_and(|(_, d)| d.on_old);
                side(self, !old);
            }
            "diffEditor.switchSide" => self.switch_side(group, file),
            "workbench.action.compareEditor.swapSides" => self.swap_sides(),
            "workbench.action.compareEditor.openSide" => {
                let Some((_, diff)) = self.current() else { return true };
                let (document, at) = (diff.side().document, diff.side().head());
                self.open_document(document, &Show::default());
                self.go_to_offset(at);
            }
            "diffEditor.toggleCollapseUnchangedRegions" => {
                let on = !self.config.bool("diffEditor.hideUnchangedRegions.enabled");
                self.write_setting("diffEditor.hideUnchangedRegions.enabled", serde_json::json!(on));
            }
            "diffEditor.toggleUseInlineViewWhenSpaceIsLimited" => {
                let on = !self.config.bool("diffEditor.useInlineViewWhenSpaceIsLimited");
                self.write_setting("diffEditor.useInlineViewWhenSpaceIsLimited", serde_json::json!(on));
            }
            "diffEditor.collapseAllUnchangedRegions" | "diffEditor.showAllUnchangedRegions" => {
                let all = id.contains("show");
                let Some(diff) = self.comparison(group, file) else { return true };
                for region in &mut diff.regions {
                    (region.above, region.below) = (if all { region.count } else { 0 }, 0);
                }
                diff.forget_selected();
            }
            "diffEditor.revert" => {
                let Some((_, diff)) = self.current() else { return true };
                let Some(new) = self.documents.get(&diff.view.document) else { return true };
                if new.read_only || diff.on_old {
                    return true;
                }
                // What is selected, or the change the cursor is in.
                if diff.selected(&new.buffer).is_some() {
                    self.use_change(group, file, None, false);
                } else {
                    let line = new.buffer.line_of(diff.view.head());
                    let at = diff.found.hunks.iter().position(|h| h.new.contains(&line) || h.new.is_empty() && h.new.start == line);
                    if at.is_some() {
                        self.use_change(group, file, at, false);
                    }
                }
            }
            _ => return false,
        }
        true
    }

    /// Goes to the same place on the other side.
    fn switch_side(&mut self, group: GroupId, file: usize) {
        let Some((_, diff)) = self.current() else { return };
        let (Some(old), Some(new)) = (self.documents.get(&diff.original), self.documents.get(&diff.view.document)) else { return };
        let (from, to) = if diff.on_old { (old, new) } else { (new, old) };
        let there = |at: usize| {
            let mut place = from.buffer.position(at);
            for piece in diff.found.changes.iter().flat_map(|c| &c.pieces) {
                let (own, other) = if diff.on_old { (&piece.old, &piece.new) } else { (&piece.new, &piece.old) };
                let place_now = from.buffer.position(at);
                if own.start > place_now {
                    break;
                }
                if place_now < own.end {
                    place = other.start;
                    break;
                }
                // As far behind the end of the change as here.
                let column = if place_now.line == own.end.line { place_now.column - own.end.column + other.end.column } else { place_now.column };
                place = Position::new(place_now.line - own.end.line + other.end.line, column);
            }
            to.buffer.offset(place)
        };
        let selections = Selections::single(Selection::new(there(diff.side().selections.primary().anchor), there(diff.side().head())));
        let old = !diff.on_old;
        self.enter_side(group, file, old);
        if let Some(diff) = self.comparison(group, file) {
            diff.side_mut().select(selections);
        }
    }

    /// The older text becomes the newer one.
    fn swap_sides(&mut self) {
        let Some(Content::Diff(diff)) = self.group_mut().tab_mut().map(|t| &mut t.content) else { return };
        let title = match diff.title.split_once(" ↔ ") {
            Some((left, right)) => format!("{right} ↔ {left}"),
            None => diff.title.clone(),
        };
        **diff = DiffView::new(title, diff.view.document, diff.original);
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(old: &str, new: &str) -> Vec<Change> {
        compare::changes(old, new, true, Duration::from_secs(5)).0
    }

    #[test]
    fn marks_go_on_to_the_edge_where_a_line_break_changed() {
        let changes = found("a\nline number 90\nline number 91\nb\n", "a\nline ninety was changed\nb\n");
        let (removed, added) = marks(&changes);
        assert_eq!((removed[&1].as_slice(), removed[&2].as_slice()), ([5..code::REST].as_slice(), [0..14].as_slice()));
        assert_eq!(added[&1], [5..23]);
        // Lines that are only on one side are marked as a whole, and a place where something is gone.
        let (_, added) = marks(&found("a\nb\n", "a\nnew\nb\n"));
        assert_eq!(added[&1], [0..code::REST]);
        let (_, added) = marks(&found("one, two three\n", "one three\n"));
        assert_eq!(added[&0], [3..3]);
    }

    #[test]
    fn whole_lines_are_marked_to_the_edge() {
        let (old, new) = (Buffer::new("a\nfrom here\nline 31\nb\n"), Buffer::new("a\nfrom there\nand more\nb\n"));
        let compared = Compared::new((0, 0, false), found(&old.plain(), &new.plain()), &old, &new);
        assert_eq!((compared.removed[&2].as_slice(), compared.added[&2].as_slice()), ([0..code::REST].as_slice(), [0..code::REST].as_slice()));
    }

    fn hunk(old: Range<usize>, new: Range<usize>) -> Hunk {
        Hunk { old, new }
    }

    #[test]
    fn unchanged_lines_are_left_out_but_for_some_around_changes() {
        let all = regions(&[hunk(19..20, 19..20), hunk(89..91, 89..90)], 121, 120, 3, 3);
        assert_eq!(all.iter().map(|r| (r.old, r.new, r.count)).collect::<Vec<_>>(), [(0, 0, 16), (23, 23, 63), (94, 93, 27)]);
        // Too few of them stay.
        assert_eq!(regions(&[hunk(5..6, 5..6)], 9, 9, 3, 3), []);
        assert_eq!(regions(&[hunk(6..7, 6..7)], 9, 9, 3, 3).len(), 1);
    }

    #[test]
    fn what_showed_goes_on_showing() {
        let mut before = regions(&[hunk(20..21, 20..21)], 100, 100, 3, 3);
        before[0].show_more(false, 5);
        before[1].show(30);
        // A line was written at the start: the rest moved down by one.
        let after = carry_over(regions(&[hunk(0..0, 0..1), hunk(20..21, 21..22)], 100, 101, 3, 3), &before);
        assert_eq!(after.iter().map(Region::hidden_old).collect::<Vec<_>>(), [5..17, 31..100]);
        assert_eq!(after[1].hidden_new(), 32..101);
        // In the middle of what is left out something changed: two parts of it stay so.
        let after = carry_over(regions(&[hunk(20..21, 20..21), hunk(60..61, 60..61)], 100, 100, 3, 3), &before);
        assert_eq!(after.iter().map(Region::hidden_old).collect::<Vec<_>>(), [5..17, 31..57, 64..100]);
    }

    #[test]
    fn lines_that_changed_in_part_stand_beside_each_other() {
        let (old, new) = ("a\nfoo(one);\nb\n", "a\nlet x = 1;\nlet y = 2;\nfoo(one, two);\nb\n");
        let changes = found(old, new);
        let (a, b) = (Buffer::new(old), Buffer::new(new));
        let one: &dyn Fn(usize) -> usize = &|_| 1;
        let (left, right) = align(&changes, &a, &b, (one, one), false);
        assert_eq!((left, right), (vec![Spacer { line: 1, rows: 2 }], vec![]));
        // Wrapped lines take as much room as on the other side.
        let two: &dyn Fn(usize) -> usize = &|line| if line == 0 { 2 } else { 1 };
        let (left, right) = align(&found("a\nb\n", "a\nb\n"), &Buffer::new("a\nb\n"), &Buffer::new("a\nb\n"), (one, two), true);
        assert_eq!((left, right), (vec![Spacer { line: 1, rows: 1 }], vec![]));
    }

    #[test]
    fn single_changes_are_taken_back_or_over() {
        let (old, new) = ("a\nb\nc\nd\n", "a\nB\nc\nd\ne\n");
        let hunks: Vec<Hunk> = found(old, new).into_iter().map(|c| c.lines).collect();
        assert_eq!(with_lines(old, new, &hunks[..1], false), "a\nB\nc\nd\n");
        assert_eq!(with_lines(old, new, &hunks[..1], true), "a\nb\nc\nd\ne\n");
        assert_eq!(with_lines(old, new, &hunks[1..], false), "a\nb\nc\nd\ne\n");
        assert_eq!(with_lines(old, new, &hunks, true), old);
        // Pieces of a line, too.
        let (old, new) = (Buffer::new("let a = 1, b = 2;"), Buffer::new("let x = 1, y = 2;"));
        let pieces: Vec<Piece> = found(&old.plain(), &new.plain()).into_iter().flat_map(|c| c.pieces).collect();
        assert_eq!(pieces.len(), 2);
        assert_eq!(with_pieces(&old, &new, &pieces[..1], |p| (&p.old, &p.new)), "let x = 1, b = 2;");
    }
}
