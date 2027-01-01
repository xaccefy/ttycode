//! Draws a document in a view: the text with its colors, and everything VS Code shows on it.

use std::ops::Range;
use std::time::Duration;

use super::list::{Bar, BarState, scrollbar};
use crate::config::Config;
use crate::editor::document::{Diagnostic, Document, Severity};
use crate::editor::view::{Metrics, View};
use crate::text::conflicts::{Conflict, Part};
use crate::gfx::{Color, Ink, Painter, Pointer, Rect, editor_font};
use crate::text::words::{self, Class};
use crate::text::{Position, char_width, leading_whitespace, visual_column};
use crate::theme::{FontStyle, Theme};
use unicode_width::UnicodeWidthChar;

/// The parts of an editor that react to the mouse.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Spot {
    Text,
    LineNumbers,
    /// The strip next to the text, with the arrows for folding.
    Folding,
    Glyphs,
    Scrollbar,
    HorizontalScrollbar,
    Minimap,
    /// A line held at the top while its block scrolls beneath.
    Sticky(usize),
    /// The bar of a changed line.
    Change(usize),
}

/// What the name at the cursor is in another place for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mention {
    /// It is only the same word.
    Text,
    Read,
    Write,
}

impl Mention {
    /// The end of the names of its colors.
    fn color(self) -> &'static str {
        match self {
            Mention::Text => "Text",
            Mention::Read => "",
            Mention::Write => "Strong",
        }
    }
}

pub struct Context<'a> {
    pub theme: &'a Theme,
    pub config: &'a Config,
    /// Whether typing goes here.
    pub focused: bool,
    /// Whether the text cursor shows, which blinks.
    pub caret: bool,
    /// Where the mouse is.
    pub mouse: (f32, f32),
    pub scrollbar: BarState,
    /// Places the search box found, and which of them is current.
    pub matches: &'a [Range<usize>],
    pub current_match: Option<usize>,
    /// The places of the name at the cursor.
    pub references: &'a [(Range<usize>, Mention)],
    /// What a box beside the text is about.
    pub about: Option<Range<usize>>,
    /// Whether what is like the selection has to be so in case, and has to be a whole word.
    pub alike: (bool, bool),
    /// A widget is open that takes the place of the plain editor, such as in a diff.
    pub plain: bool,
    /// Lines with a background of their own, as in a diff.
    pub line_colors: &'a dyn Fn(usize) -> Option<Color>,
    /// Characters with a background of their own. A place without characters gets a small bar.
    pub text_colors: &'a dyn Fn(usize) -> Vec<(Range<usize>, Color)>,
    /// Replaces the line number.
    pub numbers: Option<&'a dyn Fn(usize) -> String>,
    /// One side of a comparison: rows without text are filled with stripes, and beside the text
    /// there is room for a sign instead of the arrows for folding.
    pub hatched: bool,
    /// One of several texts below one another, whose columns are a little different.
    pub among: bool,
    /// Places a merge could not decide.
    pub conflicts: &'a [Conflict],
    /// Without room for the arrows for folding.
    pub tight: bool,
    /// Backgrounds of the text and of the numbers, where they are not those of an editor.
    pub back: Option<(Color, Color)>,
    /// The color of `matches`, likewise.
    pub marks: Option<Color>,
    /// Text about other files: which of its lines are links. Brackets stay plain in it.
    pub results: Option<&'a dyn Fn(usize) -> bool>,
}

/// The end of characters whose background goes on to the right edge.
pub const REST: usize = usize::MAX;

pub fn no_line_color(_: usize) -> Option<Color> {
    None
}

pub fn no_text_colors(_: usize) -> Vec<(Range<usize>, Color)> {
    Vec::new()
}

/// Where the parts of an editor are.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Geometry {
    pub rect: Rect,
    /// Left edge of the text at no horizontal scroll.
    pub text_x: f32,
    pub text_width: f32,
    pub numbers_x: f32,
    pub numbers_width: f32,
    /// The strip between the numbers and the text.
    pub strip_x: f32,
    pub line_height: f32,
    pub cell: f32,
    pub font_size: f32,
    pub minimap: f32,
    pub minimap_x: f32,
    pub padding: f32,
    /// Whether hints stand between the characters.
    pub hints: bool,
}

impl Geometry {
    /// The row at a height, as a number that may be past the last row.
    pub fn row_at(&self, view: &View, y: f32) -> f32 {
        view.map.row_at(y - self.rect.y + view.scroll_y - self.padding, self.line_height)
    }

    pub fn row_y(&self, view: &View, row: usize) -> f32 {
        self.rect.y + self.padding + view.map.top_of(row, self.line_height) - view.scroll_y
    }

    /// The offset nearest to a point.
    pub fn offset_at(&self, view: &View, document: &Document, x: f32, y: f32) -> usize {
        let (row, cell) = self.cell_at(view, x, y);
        if row >= view.map.row_count() {
            return document.buffer.len();
        }
        if !self.hints || document.inlay_hints.is_empty() {
            return view.at_cell(&document.buffer, row, cell, document.indent.tab);
        }
        // What stands before the point is counted out hint by hint.
        let buffer = &document.buffer;
        let shown = view.map.row(buffer, row);
        let start = buffer.line_start(shown.line);
        let (from, to) = (start + shown.start, start + shown.end);
        let mut hidden = 0;
        for hint in document.inlay_hints.iter().skip_while(|h| h.at < from).take_while(|h| h.at <= to) {
            let (_, place) = view.cell_of(buffer, buffer.position(hint.at), document.indent.tab);
            if cell <= place + hidden {
                break;
            }
            let width = hint_width(hint);
            if cell < place + hidden + width {
                return hint.at;
            }
            hidden += width;
        }
        view.at_cell(buffer, row, cell - hidden, document.indent.tab)
    }

    pub fn cell_at(&self, view: &View, x: f32, y: f32) -> (usize, usize) {
        let row = self.row_at(view, y).floor().max(0.0) as usize;
        let cell = ((x - self.text_x + view.scroll_x) / self.cell + 0.5).floor().max(0.0) as usize;
        (row, cell)
    }
}

/// The height of a line for a font size, as `editor.lineHeight` at 0 works it out.
pub fn line_height(config: &Config, size: f32) -> f32 {
    let wanted = config.number("editor.lineHeight") as f32;
    let ratio = if cfg!(target_os = "macos") { 1.5 } else { 1.35 };
    let height = if wanted == 0.0 {
        ratio * size
    } else if wanted < 8.0 {
        wanted * size
    } else {
        wanted
    };
    height.round().max(8.0)
}

/// The least number of digits there is room for beside the text.
pub fn least_digits(among: bool) -> f32 {
    if among { 5.0 } else { 3.0 }
}

#[allow(clippy::too_many_arguments)]
pub fn geometry<H>(p: &Painter<H>, rect: Rect, document: &Document, config: &Config, plain: bool, compared: bool, tight: bool, inside: bool, among: bool) -> Geometry {
    let font_size = (config.number("editor.fontSize") as f32).clamp(6.0, 100.0);
    let height = line_height(config, font_size);
    let cell = p.metrics(editor_font(font_size)).cell + config.number("editor.letterSpacing") as f32;
    // Text that is only read, as that of programs, has no numbers and more room before it.
    let bare = plain && tight;
    let numbers = config.line_numbers() != "off" && !bare;
    let glyphs = if config.bool("editor.glyphMargin") && (!plain || compared) { height } else { 0.0 };
    let digits = document.buffer.line_count().max(1).ilog10() as f32 + 1.0;
    let numbers_width = if numbers { (digits.max(least_digits(among)) * cell).round() } else { 0.0 };
    let folding = if config.bool("editor.folding") && !plain && !tight { 16.0 } else { 0.0 };
    // In a comparison there is room for the signs.
    let beside = if compared { if among { 10.0 } else { 15.0 } } else if bare { 20.0 } else { 10.0 + folding };
    let minimap = if config.bool("editor.minimap.enabled") && !plain && !compared && !tight && !inside { (rect.w * 0.09).clamp(30.0, 122.0).round() } else { 0.0 };
    let map_left = config.str("editor.minimap.side") == "left";
    let left = rect.x + if map_left { minimap } else { 0.0 };
    let strip_x = left + glyphs + numbers_width;
    let text_x = strip_x + beside;
    Geometry {
        rect,
        text_x,
        text_width: (rect.right() - text_x - if map_left { 0.0 } else { minimap }).max(cell),
        numbers_x: left + glyphs,
        numbers_width,
        strip_x,
        line_height: height,
        cell,
        font_size,
        minimap,
        minimap_x: if map_left { rect.x } else { rect.right() - minimap - 14.0 },
        padding: config.number("editor.padding.top") as f32,
        hints: !plain,
    }
}

/// A stretch of a row drawn in one style.
struct Run {
    cell: usize,
    text: String,
    color: Color,
    font: FontStyle,
    width: usize,
}

pub fn paint<H: Clone>(p: &mut Painter<H>, rect: Rect, view: &mut View, document: &mut Document, cx: &Context<'_>, hit: impl Fn(Spot) -> H) -> Geometry {
    let theme = cx.theme;
    let mut geometry = geometry(p, rect, document, cx.config, cx.plain, cx.hatched, cx.tight, cx.back.is_some(), cx.among);
    geometry.padding += view.room;
    let Geometry { line_height, cell, text_x, text_width, .. } = geometry;
    view.metrics = Metrics { line_height, cell, width: text_width, height: rect.h };
    view.layout(document, cx.config);
    view.follow_cursor(document, cx.config);
    // On whole pixels of the terminal, so that a line looks the same wherever it is scrolled to.
    view.scroll_y = p.snap(view.scroll_y.clamp(0.0, view.max_scroll(cx.config)));
    let rows = view.map.row_count();
    let first = view.first_row();
    let last = (view.map.row_at(view.scroll_y + rect.h, line_height).ceil().max(0.0) as usize + 1).min(rows);
    // The lines in sight have to be colored now; the rest can wait.
    let (from, to) = match geometry.minimap {
        map if map == 0.0 => (rect.x, rect.right() - 14.0),
        map if geometry.minimap_x == rect.x => (rect.x + map, rect.right() - 14.0),
        _ => (rect.x, geometry.minimap_x),
    };
    p.scrolls(Rect::new(from, rect.y, to - from, rect.h), view.scroll_y);
    let bottom = view.map.row(&document.buffer, last.saturating_sub(1)).line + 1;
    document.highlight(bottom, Duration::from_millis(12));

    p.clipped(rect, |p| {
        match cx.back {
            Some((text, numbers)) => {
                p.fill(rect, text);
                p.fill(Rect::new(rect.x, rect.y, text_x - rect.x, rect.h), numbers);
            }
            None => {
                if let Some(color) = theme.get("editor.background") {
                    p.fill(rect, color);
                }
            }
        }
        let text = Rect::new(text_x, rect.y, text_width, rect.h);
        p.region(rect, hit(Spot::Text), Pointer::Text);
        p.region(Rect::new(rect.x, rect.y, geometry.numbers_x - rect.x, rect.h), hit(Spot::Glyphs), Pointer::Default);
        p.region(Rect::new(geometry.numbers_x, rect.y, geometry.numbers_width, rect.h), hit(Spot::LineNumbers), Pointer::Default);
        p.region(Rect::new(geometry.strip_x, rect.y, text_x - geometry.strip_x, rect.h), hit(Spot::Folding), Pointer::Default);

        paint_line_highlight(p, view, document, cx, &geometry);
        // The line of the match the cursor is on stands out as a whole.
        if let Some(found) = cx.current_match.and_then(|index| cx.matches.get(index)).filter(|found| **found == view.selections.primary().range()) {
            let (first, last) = (view.map.row_of(document.buffer.position(found.start)), view.map.row_of(document.buffer.position(found.end)));
            let band = Rect::new(text_x, geometry.row_y(view, first), rect.right() - text_x, (last + 1 - first) as f32 * line_height);
            p.fill(band, cx.theme.color("editor.rangeHighlightBackground"));
        }
        if let Some(lit) = &view.lit {
            let (first, last) = (view.map.row_of(document.buffer.position(lit.start)), view.map.row_of(document.buffer.position(lit.end)));
            let band = Rect::new(geometry.text_x, geometry.row_y(view, first), geometry.rect.right() - geometry.text_x, (last + 1 - first) as f32 * geometry.line_height);
            p.fill(band, cx.theme.color("editor.rangeHighlightBackground"));
        }
        for row in first..last {
            let shown = view.map.row(&document.buffer, row);
            if let Some(color) = (cx.line_colors)(shown.line).filter(|_| !shown.spacer) {
                p.fill(Rect::new(text_x, geometry.row_y(view, row), rect.right() - text_x, line_height), color);
            }
        }
        paint_gutter(p, view, document, cx, &geometry, first..last, &hit);
        p.clipped(text, |p| {
            paint_rulers(p, view, cx, &geometry);
            if cx.config.bool("editor.guides.indentation") {
                paint_guides(p, view, document, cx, &geometry, first..last);
            }
            paint_pair_guides(p, view, document, cx, &geometry, first..last);
            paint_highlights(p, view, document, cx, &geometry, first..last);
            for row in first..last {
                if view.map.row(&document.buffer, row).spacer {
                    if cx.hatched {
                        let place = Rect::new(text_x, geometry.row_y(view, row), text_width, line_height);
                        // The pattern begins with the first of the rows that belong together.
                        let above = (first..row).rev().take_while(|r| view.map.row(&document.buffer, *r).spacer).count();
                        paint_hatching(p, place, place.y - above as f32 * line_height, theme.color("diffEditor.diagonalFill"));
                    }
                    continue;
                }
                paint_row(p, view, document, cx, &geometry, row);
            }
            paint_cursors(p, view, document, cx, &geometry);
        });
        if (!cx.plain || cx.hatched) && cx.config.bool("editor.stickyScroll.enabled") {
            paint_sticky(p, view, document, cx, &geometry, &hit);
        }
        if geometry.minimap > 0.0 {
            paint_minimap(p, view, document, cx, &geometry, hit(Spot::Minimap));
        }
        paint_overview(p, view, document, cx, &geometry);
        let content = view.max_scroll(cx.config) + rect.h;
        scrollbar(p, rect, theme, Bar { content, scroll: view.scroll_y, width: 14.0 }, cx.scrollbar, hit(Spot::Scrollbar));
        paint_horizontal(p, view, cx, &geometry, hit(Spot::HorizontalScrollbar));
        if view.scroll_y > 0.0
            && let Some(color) = theme.get("scrollbar.shadow").filter(|c| c.a > 0.0)
        {
            p.fill(Rect::new(rect.x, rect.y, rect.w, 1.0), color.alpha(color.a * 0.5));
        }
    });
    geometry
}

fn paint_line_highlight<H>(p: &mut Painter<H>, view: &View, document: &Document, cx: &Context<'_>, g: &Geometry) {
    let style = cx.config.str("editor.renderLineHighlight");
    if style == "none" || !view.selections.all_empty() || cx.plain && cx.results.is_none() || cx.back.is_some() {
        return;
    }
    for selection in view.selections.iter() {
        let row = view.map.row_of(document.buffer.position(selection.head));
        let y = g.row_y(view, row);
        let from = if matches!(style, "gutter" | "all") { g.rect.x } else { g.text_x };
        let to = if style == "gutter" { g.text_x } else { g.rect.right() };
        let place = Rect::new(from, y, to - from, g.line_height);
        match cx.theme.get("editor.lineHighlightBackground").filter(|c| c.a > 0.0) {
            Some(color) => p.fill(place, color),
            None => {
                if let Some(color) = cx.theme.get("editor.lineHighlightBorder") {
                    p.border(place, 0.0, 2.0, color);
                }
            }
        }
    }
}

fn paint_gutter<H: Clone>(p: &mut Painter<H>, view: &View, document: &mut Document, cx: &Context<'_>, g: &Geometry, rows: Range<usize>, hit: &impl Fn(Spot) -> H) {
    let theme = cx.theme;
    let font = editor_font(g.font_size);
    let style = cx.config.line_numbers().to_string();
    let active: Vec<usize> = view.selections.iter().map(|s| document.buffer.line_of(s.head)).collect();
    let current = document.buffer.line_of(view.head());
    let count = document.buffer.line_count();
    let folds = document.folds();
    let strip = Rect::new(g.strip_x, g.rect.y, g.text_x - g.strip_x, g.rect.h);
    let over_gutter = Rect::new(g.rect.x, g.rect.y, g.text_x - g.rect.x, g.rect.h).contains(cx.mouse.0, cx.mouse.1);
    let folding = cx.config.bool("editor.folding") && !cx.plain && !cx.hatched && !cx.tight;
    let controls = cx.config.str("editor.showFoldingControls").to_string();
    for row in rows.clone() {
        let shown = view.map.row(&document.buffer, row);
        let y = g.row_y(view, row);
        if !shown.is_first() || shown.spacer {
            continue;
        }
        if g.numbers_width > 0.0 {
            let label = match (&cx.numbers, style.as_str()) {
                (Some(numbers), _) => numbers(shown.line),
                (None, "relative") if shown.line != current => view.map.row_of(Position::new(current, 0)).abs_diff(row).to_string(),
                (None, "interval") if shown.line != current && (shown.line + 1) % 10 != 0 => String::new(),
                _ => (shown.line + 1).to_string(),
            };
            let mut color = theme.color(if active.contains(&shown.line) && cx.numbers.is_none() { "editorLineNumber.activeForeground" } else { "editorLineNumber.foreground" });
            // The empty line after the last line break is hardly a line.
            if shown.line + 1 == count && document.buffer.line_len(shown.line) == 0 && cx.numbers.is_none() {
                let plain = theme.color("editorLineNumber.foreground");
                color = theme.get("editorLineNumber.dimmedForeground").unwrap_or(plain.alpha(plain.a * 0.4));
            }
            let width = label.chars().count() as f32 * g.cell;
            let baseline = p.baseline(y, g.line_height, font);
            p.cells((g.numbers_x + g.numbers_width - width, baseline), g.cell, &label, Ink { font, color }, false);
        }
        if folding && let Ok(at) = folds.binary_search_by_key(&shown.line, |f| f.start) {
            let folded = view.folded.contains(folds[at].start);
            if folded || controls == "always" || (controls != "never" && over_gutter) {
                let place = Rect::new(strip.right() - 25.0, y, 22.0, g.line_height);
                let name = if folded { "folding-collapsed" } else { "folding-expanded" };
                p.icon(place, crate::gfx::icons::codicon(name), 16.0, theme.get("editorGutter.foldingControlForeground").unwrap_or(theme.color("icon.foreground")));
            }
        }
        if view.folded.contains(shown.line) && cx.config.bool("editor.foldingHighlight") {
            p.fill(Rect::new(g.text_x, y, g.rect.right() - g.text_x, g.line_height), theme.color("editor.foldBackground"));
        }
    }
    if cx.plain || cx.hatched || cx.back.is_some() || cx.config.str("scm.diffDecorations") == "none" {
        return;
    }
    // Lines that differ from what git has.
    let hunks = document.changed_lines();
    let x = g.strip_x + 5.0;
    let back = theme.color("editor.background");
    for (index, hunk) in hunks.iter().enumerate() {
        let (start, end) = (view.map.row_of(Position::new(hunk.new.start, 0)), view.map.row_of(Position::new(hunk.new.end.max(1) - 1, usize::MAX >> 1)));
        if end + 1 < rows.start || start > rows.end {
            continue;
        }
        if hunk.new.is_empty() {
            // Lines were taken out here: an arrow between the two lines around the place.
            let y = if hunk.new.start == 0 { g.rect.y - view.scroll_y } else { g.row_y(view, view.map.row_of(Position::new(hunk.new.start - 1, usize::MAX >> 1)) + 1) };
            let color = theme.color("editorGutter.deletedBackground");
            p.polygon(&[(x, y - 4.0), (x + 4.0, y), (x, y + 4.0)], None, color);
            p.region(Rect::new(x - 2.0, y - 5.0, 9.0, 10.0), hit(Spot::Change(index)), Pointer::Hand);
            continue;
        }
        let place = Rect::new(x, g.row_y(view, start), 3.0, (end + 1 - start) as f32 * g.line_height);
        if hunk.old.is_empty() {
            p.fill(place, theme.color("editorGutter.addedBackground"));
        } else {
            p.stripes(place, theme.color("editorGutter.modifiedBackground"), back);
        }
        p.region(Rect::new(x - 2.0, place.y, 8.0, place.h), hit(Spot::Change(index)), Pointer::Hand);
    }
}

/// The level of indentation of each line, blank ones taking theirs from the lines around them.
fn indent_levels(document: &Document, lines: Range<usize>) -> Vec<usize> {
    let size = document.indent.size.max(1);
    let tab = document.indent.tab;
    let buffer = &document.buffer;
    let columns = |line: usize| -> Option<usize> {
        let text = buffer.line(line);
        let space = leading_whitespace(&text);
        (space.len() < text.len()).then(|| visual_column(space, usize::MAX, tab))
    };
    let reach = 500;
    let mut above: Option<usize> = (lines.start.saturating_sub(reach)..lines.start).rev().find_map(columns);
    let mut out = Vec::with_capacity(lines.len());
    let mut at = lines.start;
    while at < lines.end {
        if let Some(own) = columns(at) {
            above = Some(own);
            out.push(own.div_ceil(size));
            at += 1;
            continue;
        }
        let next = (at..buffer.line_count().min(at + reach)).find_map(|l| columns(l).map(|c| (l, c)));
        let end = next.map_or(lines.end, |(l, _)| l.min(lines.end));
        let level = match (above, next) {
            (Some(above), Some((_, below))) if above < below => 1 + above / size,
            (Some(above), Some((_, below))) if above == below => below.div_ceil(size),
            (Some(_), Some((_, below))) => if document.config.folding_off_side { below.div_ceil(size) } else { 1 + below / size },
            _ => 0,
        };
        out.extend(std::iter::repeat_n(level, end - at));
        at = end;
    }
    out
}

/// The lines around `line` that share the innermost block it is in, with the level of that block.
fn active_guide(levels: &[usize], first: usize, line: usize) -> Option<(Range<usize>, usize)> {
    let at = line.checked_sub(first).filter(|at| *at < levels.len())?;
    let own = levels[at];
    let (mut from, mut to, level) = if levels.get(at + 1) == Some(&(own + 1)) {
        // On the line that opens a block, the block is what counts.
        (at + 1, at + 1, own + 1)
    } else if at > 0 && levels[at - 1] == own + 1 {
        (at - 1, at - 1, own + 1)
    } else {
        (at, at, own)
    };
    if level == 0 {
        return None;
    }
    while from > 0 && levels[from - 1] >= level {
        from -= 1;
    }
    while to + 1 < levels.len() && levels[to + 1] >= level {
        to += 1;
    }
    Some((first + from..first + to + 1, level))
}

fn paint_guides<H>(p: &mut Painter<H>, view: &View, document: &Document, cx: &Context<'_>, g: &Geometry, rows: Range<usize>) {
    if rows.is_empty() {
        return;
    }
    let last = document.buffer.line_count();
    let lines = view.map.row(&document.buffer, rows.start).line.min(last - 1)..(view.map.row(&document.buffer, rows.end - 1).line + 1).min(last);
    // The active block may reach beyond what is in sight: look a little further.
    let wide = lines.start.saturating_sub(200)..(lines.end + 200).min(document.buffer.line_count());
    let levels = indent_levels(document, wide.clone());
    let active = cx
        .config
        .bool("editor.guides.highlightActiveIndentation")
        .then(|| active_guide(&levels, wide.start, document.buffer.line_of(view.head())))
        .flatten();
    let colors = |kind: &str| -> Vec<Color> { (1..=6).filter_map(|n| cx.theme.get(&format!("editorIndentGuide.{kind}{n}"))).filter(|c| c.a > 0.0).collect() };
    let (plain, bright) = (colors("background"), colors("activeBackground"));
    let step = document.indent.size.max(1) as f32 * g.cell;
    for row in rows {
        let shown = view.map.row(&document.buffer, row);
        let y = g.row_y(view, row);
        if shown.spacer {
            continue;
        }
        for level in 0..levels[shown.line - wide.start] {
            let x = g.text_x + level as f32 * step - view.scroll_x;
            let is_active = active.as_ref().is_some_and(|(lines, at)| lines.contains(&shown.line) && *at == level + 1);
            let palette = if is_active { &bright } else { &plain };
            if let Some(color) = palette.get(level % palette.len().max(1)) {
                let line = p.hairline();
                p.fill(Rect::new(p.snap(x), y, line, g.line_height), *color);
            }
        }
    }
}

/// Lines at the columns `editor.rulers` names, each as a number or with a color.
fn paint_rulers<H>(p: &mut Painter<H>, view: &View, cx: &Context<'_>, g: &Geometry) {
    for ruler in cx.config.get("editor.rulers").as_array().into_iter().flatten() {
        let Some(column) = ruler.as_f64().or(ruler["column"].as_f64()) else { continue };
        let own = ruler["color"].as_str().and_then(crate::theme::color::parse_hex);
        let x = g.text_x + column as f32 * g.cell - view.scroll_x;
        p.fill(Rect::new(p.snap(x), g.rect.y, p.hairline(), g.rect.h), own.unwrap_or(cx.theme.color("editorRuler.foreground")));
    }
}

/// Lines from opening brackets down to the ones that close them, in the color of the pair.
fn paint_pair_guides<H>(p: &mut Painter<H>, view: &View, document: &Document, cx: &Context<'_>, g: &Geometry, rows: Range<usize>) {
    let setting = cx.config.get("editor.guides.bracketPairs");
    let (all, active) = (setting == true, setting == true || setting == "active");
    if !active || rows.is_empty() || cx.plain {
        return;
    }
    let buffer = &document.buffer;
    let (tab, highlighter) = (document.indent.tab, &document.highlighter);
    let lines = view.map.row(buffer, rows.start).line..view.map.row(buffer, rows.end - 1).line + 1;
    let own = highlighter.enclosing(buffer, view.head()).map(|((open, _), (close, _))| (open, close));
    let mut pairs: Vec<((usize, usize), bool)> = Vec::new();
    if all {
        for line in lines.start.saturating_sub(300)..lines.end {
            for bracket in highlighter.line(line).into_iter().flat_map(|l| l.brackets.iter()).filter(|b| b.open && b.depth.is_some()) {
                let at = buffer.line_start(line) + bracket.column;
                if let Some((_, (close, _))) = highlighter.match_at(buffer, at)
                    && buffer.line_of(close) > line
                {
                    pairs.push(((at, close), false));
                }
            }
        }
    }
    pairs.retain(|(pair, _)| Some(*pair) != own);
    pairs.extend(own.map(|pair| (pair, true)));
    let palette = bracket_colors(cx.theme);
    if palette.is_empty() {
        return;
    }
    let column = |at: usize| {
        let position = buffer.position(at);
        visual_column(&buffer.line(position.line), position.column, tab)
    };
    for ((open, close), active) in pairs {
        let (from, to) = (buffer.line_of(open), buffer.line_of(close));
        if from >= to || to < lines.start || from >= lines.end {
            continue;
        }
        let depth = highlighter.line(from).and_then(|l| l.brackets.iter().find(|b| buffer.line_start(from) + b.column == open)).and_then(|b| b.depth).unwrap_or(0);
        let number = usize::from(depth) % palette.len();
        let kind = if active { "activeBackground" } else { "background" };
        let color = cx.theme.get(&format!("editorBracketPairGuide.{kind}{}", number + 1)).filter(|c| c.a > 0.0).unwrap_or(if active { palette[number] } else { palette[number].alpha(0.3) });
        // As far left as the least indented line between them.
        let inside = (from + 1..to.min(from + 2000)).filter_map(|l| {
            let text = buffer.line(l);
            let space = leading_whitespace(&text);
            (space.len() < text.len()).then(|| visual_column(space, usize::MAX, tab))
        });
        let at = inside.min().unwrap_or(usize::MAX).min(column(open)).min(column(close));
        let x = p.snap(g.text_x + at as f32 * g.cell - view.scroll_x);
        let line = p.hairline();
        for row in rows.clone() {
            let shown = view.map.row(buffer, row);
            if shown.line > from && shown.line < to && !shown.spacer {
                p.fill(Rect::new(x, g.row_y(view, row), line, g.line_height), color);
            }
        }
        if active {
            // The active pair is joined to its brackets by lines below them.
            for (place, line_of) in [(column(open), from), (column(close), to)] {
                if place > at && lines.contains(&line_of) {
                    let y = g.row_y(view, view.map.row_of(Position::new(line_of, 0))) + g.line_height;
                    p.fill(Rect::new(x, y - line, (place - at) as f32 * g.cell, line), color);
                }
            }
        }
    }
}

/// Draws a background behind a range of text, one piece for each row.
#[allow(clippy::too_many_arguments)]
fn paint_range<H>(
    p: &mut Painter<H>,
    view: &View,
    document: &Document,
    cx: &Context<'_>,
    g: &Geometry,
    rows: &Range<usize>,
    range: &Range<usize>,
    breaks: bool,
    mut draw: impl FnMut(&mut Painter<H>, Rect, usize),
) {
    let buffer = &document.buffer;
    let tab = document.indent.tab;
    let (start, end) = (buffer.position(range.start), buffer.position(range.end));
    let (first, from) = view.cell_of(buffer, start, tab);
    let (last, to) = view.cell_of(buffer, end, tab);
    // Hints between the characters push what comes after them to the right.
    let hints = |row: usize, at: usize| {
        let shown = view.map.row(buffer, row);
        let row_start = buffer.line_start(shown.line) + shown.start;
        hints_within(document, cx.config, row_start..at)
    };
    for row in first.max(rows.start)..(last + 1).min(rows.end) {
        let shown = view.map.row(buffer, row);
        let left = if row == first { from + hints(row, range.start + 1) } else { shown.indent };
        let right = if row == last {
            to + hints(row, range.end)
        } else {
            let part: String = buffer.line(shown.line).chars().skip(shown.start).take(shown.end - shown.start).collect();
            // A selected line break is one cell wide.
            let hidden = hints(row, buffer.line_start(shown.line) + shown.end + 1);
            shown.indent + visual_column(&part, usize::MAX, tab) + hidden + usize::from(breaks && !shown.continues)
        };
        if right > left || range.is_empty() {
            let x = g.text_x + left as f32 * g.cell - view.scroll_x;
            draw(p, Rect::new(x, g.row_y(view, row), (right - left) as f32 * g.cell, g.line_height), row);
        }
    }
}

/// Draws the backgrounds some characters of a line have.
fn paint_grounds<H>(p: &mut Painter<H>, view: &View, document: &Document, cx: &Context<'_>, g: &Geometry, rows: &Range<usize>, line: usize) {
    let (start, end) = (document.buffer.line_start(line), document.buffer.line_end(line));
    for (range, color) in (cx.text_colors)(line) {
        let place = (start + range.start).min(end)..if range.end == REST { end } else { (start + range.end).min(end) };
        let bar = range.is_empty();
        let mut last = None;
        // The bar for something that is gone stands a little before the place.
        let shift = if bar && color == cx.theme.color("diffEditor.removedTextBackground") { 1.0 } else { 0.0 };
        paint_range(p, view, document, cx, g, rows, &place, false, |p, r, row| {
            if bar {
                (0..2).for_each(|_| p.fill(Rect { x: r.x - shift, w: 3.0, ..r }, color));
            } else {
                p.fill(r, color);
            }
            last = Some((row, r.right()));
        });
        if range.end != REST {
            continue;
        }
        // On from the end of the text, which may have nothing in it that was drawn.
        let row = view.map.row_of(Position::new(line, usize::MAX >> 1));
        if rows.contains(&row) {
            let from = last.filter(|(at, _)| *at == row).map_or(g.text_x, |(_, x)| x).max(g.text_x);
            p.fill(Rect::new(from, g.row_y(view, row), (g.rect.right() - from).max(0.0), g.line_height), color);
        }
    }
}

fn paint_highlights<H>(p: &mut Painter<H>, view: &View, document: &mut Document, cx: &Context<'_>, g: &Geometry, rows: Range<usize>) {
    let theme = cx.theme;
    if rows.is_empty() {
        return;
    }
    let buffer = &document.buffer;
    let top = view.map.row(buffer, rows.start);
    let bottom = view.map.row(buffer, rows.end - 1);
    let sight = buffer.line_start(top.line) + top.start..buffer.line_start(bottom.line) + bottom.end + 1;
    let in_sight = |r: &Range<usize>| r.start < sight.end && r.end >= sight.start;
    for row in rows.clone() {
        let shown = view.map.row(buffer, row);
        if row > rows.start && !shown.is_first() || shown.spacer {
            continue;
        }
        paint_grounds(p, view, document, cx, g, &rows, shown.line);
    }
    // Other places of what the cursor is on.
    for (range, mention) in cx.references.iter().filter(|(r, _)| in_sight(r)) {
        let color = |end: &str| theme.get(&format!("editor.wordHighlight{}{end}", mention.color()));
        let (back, border) = (color("Background"), color("Border"));
        paint_range(p, view, document, cx, g, &rows, range, false, |p, r, _| {
            back.iter().for_each(|color| p.fill(r, *color));
            border.iter().for_each(|color| p.border(r, 0.0, 1.0, *color));
        });
    }
    for range in like_selection(view, document, cx, &sight) {
        let color = theme.color("editor.selectionHighlightBackground");
        // Without the keyboard it is there, but faint.
        let color = if cx.focused { color } else { color.alpha(color.a * 0.5) };
        let border = theme.get("editor.selectionHighlightBorder").filter(|_| cx.focused);
        paint_range(p, view, document, cx, g, &rows, &range, false, |p, r, _| {
            p.fill(r, color);
            border.iter().for_each(|color| p.border(r, 0.0, 1.0, *color));
        });
    }
    if let Some(range) = cx.about.as_ref().filter(|r| in_sight(r)) {
        paint_range(p, view, document, cx, g, &rows, range, false, |p, r, _| p.fill(r, theme.color("editor.hoverHighlightBackground")));
    }
    // What the search box found.
    for (index, range) in cx.matches.iter().enumerate().filter(|(_, r)| in_sight(r)) {
        let current = cx.current_match == Some(index);
        if let Some(color) = cx.marks {
            paint_range(p, view, document, cx, g, &rows, range, false, |p, r, _| p.fill(r, color));
            continue;
        }
        let color = theme.color(if current { "editor.findMatchBackground" } else { "editor.findMatchHighlightBackground" });
        let radius = if cx.results.is_some() { 0.0 } else { 3.0 };
        paint_range(p, view, document, cx, g, &rows, range, false, |p, r, _| p.rounded(r, radius, color));
        if let Some(border) = theme.get(if current { "editor.findMatchBorder" } else { "editor.findMatchHighlightBorder" }) {
            paint_range(p, view, document, cx, g, &rows, range, false, |p, r, _| p.border(r, 0.0, 1.0, border));
        }
    }
    // Places a snippet still wants filled in.
    if let Some(snippet) = &view.snippet {
        for (range, _) in snippet.all().filter(|(r, _)| in_sight(r)) {
            paint_range(p, view, document, cx, g, &rows, range, false, |p, r, _| p.fill(r, theme.color("editor.snippetTabstopHighlightBackground")));
        }
    }
    // The brackets at the cursors, or else around them.
    let brackets = cx.config.str("editor.matchBrackets").to_string();
    if cx.focused && brackets != "never" && !cx.plain {
        let of = |s: &crate::text::Selection| document.highlighter.match_at(buffer, s.head).or_else(|| if brackets == "near" { None } else { document.highlighter.enclosing(buffer, s.head) });
        let found: Vec<_> = view.selections.iter().filter(|s| s.is_empty()).take(100).filter_map(of).collect();
        for (at, length) in found.into_iter().flat_map(|(a, b)| [a, b]) {
            paint_range(p, view, document, cx, g, &rows, &(at..at + length), false, |p, r, _| {
                p.fill(r, theme.color("editorBracketMatch.background"));
                p.border(r, 0.0, 1.0, theme.color("editorBracketMatch.border"));
            });
        }
    }
    // What is selected, with its outer corners rounded.
    let color = theme.color(if cx.focused { "editor.selectionBackground" } else { "editor.inactiveSelectionBackground" });
    for selection in view.selections.iter().filter(|s| !s.is_empty() && in_sight(&s.range())) {
        let mut pieces: Vec<Rect> = Vec::new();
        paint_range(p, view, document, cx, g, &rows, &selection.range(), true, |_, r, _| pieces.push(r));
        for (index, piece) in pieces.iter().enumerate() {
            let before = index.checked_sub(1).map(|i| pieces[i]);
            let after = pieces.get(index + 1);
            let covers = |other: Option<&Rect>, x: f32| other.is_some_and(|o| o.x <= x + 0.1 && x <= o.right() + 0.1);
            let radius = |other: Option<&Rect>, x: f32| if covers(other, x) { 0.0 } else { 3.0 };
            let corners = [
                radius(before.as_ref(), piece.x),
                radius(before.as_ref(), piece.right()),
                radius(after, piece.right()),
                radius(after, piece.x),
            ];
            p.rounded_corners(*piece, corners, color);
        }
    }
}

/// The places in sight with the same text as what is selected.
fn like_selection(view: &View, document: &Document, cx: &Context<'_>, sight: &Range<usize>) -> Vec<Range<usize>> {
    let buffer = &document.buffer;
    let primary = view.selections.primary();
    if cx.plain || primary.is_empty() || !cx.config.bool("editor.selectionHighlight") || view.selections.len() > 200 {
        return Vec::new();
    }
    let most = cx.config.number("editor.selectionHighlightMaxLength") as usize;
    let lines = buffer.line_of(primary.start()) != buffer.line_of(primary.end());
    if most > 0 && primary.range().len() > most || lines && !cx.config.bool("editor.selectionHighlightMultiline") {
        return Vec::new();
    }
    let wanted = buffer.slice(primary.range());
    let (case, word) = cx.alike;
    let same = |text: &str| if case { text == wanted } else { text.to_lowercase() == wanted.to_lowercase() };
    if wanted.chars().all(|c| matches!(c, ' ' | '\t')) || !view.selections.iter().all(|s| s.range().len() == primary.range().len() && same(&buffer.slice(s.range()))) {
        return Vec::new();
    }
    let Ok(pattern) = super::find::pattern(&wanted, super::find::Options { case, word, regex: false }) else { return Vec::new() };
    let text = buffer.slice(sight.clone());
    let regular = |c: Option<char>| c.is_some_and(|c| words::classify(c, words::SEPARATORS) == Class::Regular);
    let (mut bytes, mut chars) = (0, sight.start);
    let mut out = Vec::new();
    for found in pattern.find_iter(&text) {
        chars += text[bytes..found.start()].chars().count();
        bytes = found.start();
        let range = chars..chars + found.as_str().chars().count();
        let part = word && (regular(buffer.char_before(range.start)) || regular(buffer.char_at(range.end)));
        let selected = view.selections.iter().any(|s| s.start() < range.end && range.start < s.end());
        if !part && !selected {
            out.push(range);
        }
    }
    out
}

/// Diagonal lines over room where the other side of a diff has something.
fn paint_hatching<H>(p: &mut Painter<H>, place: Rect, origin: f32, color: Color) {
    if color.a <= 0.0 {
        return;
    }
    p.clipped(place, |p| {
        // Stripes two pixels wide in every eight, which rise from left to right.
        let mut x = place.x + 6.5 - (place.bottom() - origin) - 8.0;
        while x < place.right() {
            if x + place.h > place.x - 2.0 {
                p.polygon(&[(x, place.bottom()), (x + place.h, place.y)], Some(std::f32::consts::SQRT_2), color);
            }
            x += 8.0;
        }
    });
}

/// Draws a line of another document in the place of a row, as an inline diff shows what was
/// deleted.
pub fn paint_line<H>(p: &mut Painter<H>, document: &mut Document, line: usize, y: f32, cx: &Context<'_>, g: &Geometry) {
    let mut view = View::new(document.id);
    view.metrics = Metrics { line_height: g.line_height, cell: g.cell, width: g.text_width, height: g.rect.h };
    view.layout(document, cx.config);
    document.highlight(line + 1, Duration::from_millis(12));
    let row = view.map.row_of(Position::new(line, 0));
    view.scroll_y = view.map.top_of(row, g.line_height) + g.padding - (y - g.rect.y);
    paint_grounds(p, &view, document, cx, g, &(row..row + 1), line);
    paint_row(p, &mut view, document, cx, g, row);
}

/// The colors brackets take turns in by how deep they are nested.
fn bracket_colors(theme: &Theme) -> Vec<Color> {
    (1..=6).filter_map(|n| theme.get(&format!("editorBracketHighlight.foreground{n}"))).filter(|c| c.a > 0.0).collect()
}

fn paint_row<H>(p: &mut Painter<H>, view: &mut View, document: &Document, cx: &Context<'_>, g: &Geometry, row: usize) {
    let theme = cx.theme;
    let buffer = &document.buffer;
    let shown = view.map.row(buffer, row);
    let line = buffer.line(shown.line);
    let tab = document.indent.tab;
    let y = g.row_y(view, row);
    let base = editor_font(g.font_size);
    let baseline = p.baseline(y, g.line_height, base);
    let plain = theme.color("editor.foreground");
    // The markers of a conflict have one color, whatever the language makes of them.
    let part = cx.conflicts.iter().find_map(|c| c.part(shown.line));
    let marker = matches!(part, Some(Part::CurrentHeader | Part::CommonHeader | Part::Middle | Part::IncomingHeader));
    let known = document.highlighter.line(shown.line).filter(|_| !marker);
    let start = buffer.line_start(shown.line);
    let end = start + buffer.line_len(shown.line);

    let color_brackets = cx.config.bool("editor.bracketPairColorization.enabled") && cx.results.is_none();
    let palette = if color_brackets { bracket_colors(theme) } else { Vec::new() };
    let unexpected = theme.color("editorBracketHighlight.unexpectedBracket.foreground");
    let mut brackets = known.map(|l| l.brackets.iter().copied()).into_iter().flatten().peekable();
    // Tokens a language server gave win over those of the grammar.
    let semantic: Vec<_> = if theme.semantic_highlighting && cx.config.str("editor.semanticHighlighting.enabled") != "false" {
        let from = document.semantic.partition_point(|t| t.range.end <= start);
        document.semantic[from..].iter().take_while(|t| t.range.start < end).collect()
    } else {
        Vec::new()
    };
    let faded: Vec<&Diagnostic> = document.diagnostics.iter().filter(|d| d.unnecessary && d.range.start < end && d.range.end > start).collect();
    let gone: Vec<&Diagnostic> = document.diagnostics.iter().filter(|d| d.deprecated && d.range.start < end && d.range.end > start).collect();
    let whitespace = cx.config.str("editor.renderWhitespace");
    let selected = |at: usize| view.selections.iter().any(|s| s.start() <= at && at < s.end());
    let trailing_from = line.trim_end_matches([' ', '\t']).chars().count();
    let leading_to = leading_whitespace(&line).chars().count();
    let controls = cx.config.bool("editor.renderControlCharacters");

    let first_cell = (view.scroll_x / g.cell).floor().max(0.0) as usize;
    let last_cell = first_cell + (g.text_width / g.cell).ceil() as usize + 2;
    let mut hints = document.inlay_hints.iter().filter(|h| start <= h.at && h.at <= end).peekable();
    let show_hints = !cx.plain;
    let mut runs: Vec<Run> = Vec::new();
    let mut spaces: Vec<(usize, char)> = Vec::new();
    let mut token = 0;
    let mut cell = 0usize;
    let mut column = 0usize;
    let push = |runs: &mut Vec<Run>, cell: usize, c: char, width: usize, color: Color, font: FontStyle| {
        match runs.last_mut() {
            Some(run) if run.color == color && run.font == font && run.cell + run.width == cell => {
                run.text.push(c);
                run.width += width;
            }
            _ => runs.push(Run { cell, text: c.to_string(), color, font, width }),
        }
    };
    let mut hint_boxes: Vec<(usize, String, Option<crate::editor::inline::Rgba>)> = Vec::new();
    for (byte, c) in line.char_indices() {
        if column == shown.start {
            cell = shown.indent;
        }
        if column >= shown.end {
            break;
        }
        while known.is_some_and(|l| l.tokens.get(token).is_some_and(|t| byte >= t.end)) {
            token += 1;
        }
        let width = char_width(c, if shown.is_first() { cell } else { cell - shown.indent.min(cell) }, tab);
        if column >= shown.start {
            while show_hints && hints.peek().is_some_and(|h| h.at == start + column) {
                if let Some(hint) = hints.next() {
                    let text = hint_text(hint);
                    let wide = hint_width(hint);
                    hint_boxes.push((cell, text, hint.color));
                    cell += wide;
                }
            }
            if cell > last_cell {
                break;
            }
            let mut color = plain;
            let mut font = FontStyle::NONE;
            if let Some(t) = known.and_then(|l| l.tokens.get(token)) {
                color = t.style.foreground.unwrap_or(plain);
                font = t.font();
            }
            if let Some(t) = semantic.iter().find(|t| t.range.contains(&(start + column))) {
                color = t.style.foreground.unwrap_or(color);
                font = t.style.font.unwrap_or(font);
            }
            while brackets.peek().is_some_and(|b| b.column + b.length <= column) {
                brackets.next();
            }
            if !palette.is_empty()
                && let Some(bracket) = brackets.peek().filter(|b| b.column <= column)
            {
                color = bracket.depth.map_or(unexpected, |d| palette[usize::from(d) % palette.len()]);
            }
            if faded.iter().any(|d| d.range.contains(&(start + column))) {
                color = color.alpha(color.a * theme.get("editorUnnecessaryCode.opacity").map_or(0.667, |c| c.a));
            }
            if gone.iter().any(|d| d.range.contains(&(start + column))) {
                font = FontStyle(font.0 | FontStyle::STRIKETHROUGH.0);
            }
            if cell + width >= first_cell {
                match c {
                    ' ' | '\t' => {
                        let shows = match whitespace {
                            "all" => true,
                            "boundary" => {
                                column < leading_to
                                    || column >= trailing_from
                                    || c == '\t'
                                    || line[byte + 1..].starts_with([' ', '\t'])
                                    || line[..byte].ends_with([' ', '\t'])
                            }
                            "trailing" => column >= trailing_from,
                            "none" => false,
                            _ => selected(start + column),
                        };
                        if shows {
                            spaces.push((cell, c));
                        }
                        // Underlines go on through spaces.
                        if font.has(FontStyle::UNDERLINE) || font.has(FontStyle::STRIKETHROUGH) {
                            push(&mut runs, cell, ' ', width, color, font);
                        }
                    }
                    c if c.is_control() => {
                        if controls {
                            let picture = char::from_u32(0x2400 + u32::from(c)).filter(|_| u32::from(c) < 0x20).unwrap_or('\u{2421}');
                            push(&mut runs, cell, picture, width, theme.color("editorWhitespace.foreground"), FontStyle::NONE);
                        }
                    }
                    _ => push(&mut runs, cell, c, width, color, font),
                }
            }
        }
        cell += width;
        column += 1;
    }
    while show_hints && !shown.continues && hints.peek().is_some_and(|h| h.at >= start + column) {
        if let Some(hint) = hints.next() {
            hint_boxes.push((cell + usize::from(hint.pad_left), hint.text.clone(), hint.color));
            cell += hint_width(hint);
        }
    }
    view.widest = view.widest.max(cell);

    let x_of = |cell: usize| g.text_x + cell as f32 * g.cell - view.scroll_x;
    for run in &runs {
        let mut font = base;
        if run.font.has(FontStyle::ITALIC) {
            font = font.italic();
        }
        if run.font.has(FontStyle::BOLD) {
            font = font.bold();
        }
        let ink = Ink { font, color: run.color };
        p.cells((x_of(run.cell), baseline), g.cell, &run.text, ink, cx.config.bool("editor.fontLigatures"));
        let width = run.width as f32 * g.cell;
        let line = p.hairline();
        if run.font.has(FontStyle::UNDERLINE) {
            p.fill(Rect::new(x_of(run.cell), p.snap(baseline + 2.0), width, line), run.color);
        }
        if run.font.has(FontStyle::STRIKETHROUGH) {
            p.fill(Rect::new(x_of(run.cell), p.snap(baseline - g.font_size * 0.3), width, line), run.color);
        }
    }
    let faint = theme.color("editorWhitespace.foreground");
    for (cell, c) in spaces {
        p.cells((x_of(cell), baseline), g.cell, if c == '\t' { "→" } else { "·" }, Ink { font: base, color: faint }, false);
    }
    if cx.config.bool("editor.links") {
        let whole = cx.results.filter(|linked| linked(shown.line)).map(|_| 0..line.chars().count());
        for range in crate::editor::inline::links(&line).into_iter().chain(whole) {
            let place = start + range.start..start + range.end;
            paint_range(p, view, document, cx, g, &(row..row + 1), &place, false, |p, r, _| {
                // In the color of the text it is under.
                let color = runs.iter().rev().find(|run| x_of(run.cell) <= r.x + 0.5).map_or(plain, |run| run.color);
                p.fill(Rect::new(r.x, p.snap(baseline + g.font_size * 0.3), r.w, p.hairline()), color);
            });
        }
    }
    for (cell, text, color) in hint_boxes {
        if let Some([r, green, b, a]) = color {
            // As high as small letters are wide: a box before the text that names the color.
            let em = g.font_size;
            let place = Rect::new(x_of(cell) + 0.2 * em, baseline - 0.8 * em, 0.8 * em, 0.8 * em);
            let light = !theme.kind.is_dark();
            p.fill(place, Color::hex(if light { 0x000000 } else { 0xeeeeee }));
            let inner = Rect::new(place.x + 0.1 * em, place.y + 0.1 * em, 0.6 * em, 0.6 * em);
            p.fill(inner, theme.color("editor.background").alpha(1.0));
            p.fill(inner, Color::hex(u32::from(r) << 16 | u32::from(green) << 8 | u32::from(b)).alpha(f32::from(a) / 255.0));
            continue;
        }
        let size = (g.font_size * 0.9).floor();
        let color = theme.color("editorInlayHint.foreground");
        // The smaller letters have some room on both sides; what keeps a hint apart is outside.
        let width = text.chars().map(|c| c.width().unwrap_or(0)).sum::<usize>() as f32 * g.cell;
        let place = Rect::new(x_of(cell) + g.cell * 0.1, y + 1.0, width - g.cell * 0.2, g.line_height - 2.0);
        p.rounded(place, 3.0, theme.color("editorInlayHint.background"));
        p.text_center(Rect::new(place.x, y, place.w, g.line_height), text.trim(), Ink { font: editor_font(size), color });
    }
    if let Some(note) = part.and_then(super::conflicts::note).filter(|_| !shown.continues) {
        p.cells((x_of(cell + 1), baseline), g.cell, note, Ink { font: base, color: theme.color("descriptionForeground") }, false);
        cell += 1 + note.len();
    }
    if view.folded.contains(shown.line) && !shown.continues {
        let x = x_of(cell) + g.cell * 0.5;
        let place = Rect::new(x, y, g.cell * 2.0, g.line_height);
        p.text(place, "⋯", Ink { font: base, color: theme.get("editorGutter.foldingControlForeground").unwrap_or(plain) });
    }
    if cx.config.bool("problems.decorations.enabled") {
        paint_problems(p, view, document, cx, g, row, start..end);
    }
}

pub fn hint_text(hint: &crate::editor::document::InlayHint) -> String {
    if hint.color.is_some() {
        return "  ".into();
    }
    format!("{}{}{}", if hint.pad_left { " " } else { "" }, hint.text, if hint.pad_right { " " } else { "" })
}

/// How many cells a hint takes.
pub fn hint_width(hint: &crate::editor::document::InlayHint) -> usize {
    hint_text(hint).chars().map(|c| c.width().unwrap_or(0)).sum()
}

pub fn severity_color(severity: Severity) -> &'static str {
    match severity {
        Severity::Error => "editorError.foreground",
        Severity::Warning => "editorWarning.foreground",
        Severity::Info => "editorInfo.foreground",
        Severity::Hint => "editorHint.foreground",
    }
}

fn paint_problems<H>(p: &mut Painter<H>, view: &View, document: &Document, cx: &Context<'_>, g: &Geometry, row: usize, line: Range<usize>) {
    let theme = cx.theme;
    let mut found: Vec<&Diagnostic> = document.diagnostics.iter().filter(|d| d.range.start <= line.end && d.range.end >= line.start).collect();
    // The worst ones are drawn last, on top.
    found.sort_by_key(|d| std::cmp::Reverse(d.severity));
    for problem in found {
        if problem.unnecessary || problem.deprecated {
            continue;
        }
        let mut range = problem.range.clone();
        if range.is_empty() {
            // Something has to show: the word there, or one character.
            range = words::word_at(&document.buffer, range.start, words::SEPARATORS).unwrap_or(range.start..range.start + 1);
        }
        let color = theme.color(severity_color(problem.severity));
        paint_range(p, view, document, cx, g, &(row..row + 1), &range, false, |p, r, _| {
            let width = r.w.max(g.cell);
            if problem.severity == Severity::Hint {
                for dot in 0..3 {
                    p.fill(Rect::new(r.x + dot as f32 * 4.0, r.bottom() - 2.0, 1.5, 1.5), color);
                }
            } else {
                p.wave(r.x, r.x + width, r.bottom() - 2.0, color);
            }
        });
    }
}

fn paint_cursors<H>(p: &mut Painter<H>, view: &View, document: &Document, cx: &Context<'_>, g: &Geometry) {
    // The output can be read along with a cursor, the older side of a comparison has none.
    if document.read_only && cx.plain && !cx.tight {
        return;
    }
    let color = cx.theme.color("editorCursor.foreground");
    let style = cx.config.str(if cx.config.overtype { "editor.overtypeCursorStyle" } else { "editor.cursorStyle" });
    for (index, selection) in view.selections.iter().enumerate() {
        let position = document.buffer.position(selection.head);
        let (row, cell) = view.cell_of(&document.buffer, position, document.indent.tab);
        let cell = cell + hints_before(document, cx.config, selection.head);
        let (x, y) = (g.text_x + cell as f32 * g.cell - view.scroll_x, g.row_y(view, row));
        let under = document.buffer.char_at(selection.head).filter(|c| *c != '\n');
        let wide = under.map_or(1, |c| c.width().unwrap_or(1).max(1)) as f32 * g.cell;
        let place = match style {
            "block" | "block-outline" => Rect::new(x, y, wide, g.line_height),
            "underline" => Rect::new(x, y + g.line_height - 2.0, wide, 2.0),
            "underline-thin" => Rect::new(x, y + g.line_height - 1.0, wide, 1.0),
            "line-thin" => Rect::new(x, y, 1.0, g.line_height),
            _ => {
                let width = cx.config.number("editor.cursorWidth") as f32;
                Rect::new(x, y, if width > 0.0 { width.min(g.cell) } else { 2.0 }, g.line_height)
            }
        };
        let place = Rect::new(p.snap(place.x), place.y, place.w, place.h);
        if index == view.selections.primary_index() && cx.focused {
            p.caret = Some(place);
        }
        if !cx.focused || !cx.caret {
            continue;
        }
        if style == "block-outline" {
            p.border(place, 0.0, 1.0, color);
            continue;
        }
        p.fill(place, color);
        if style == "block"
            && let Some(c) = under
        {
            let font = editor_font(g.font_size);
            let baseline = p.baseline(y, g.line_height, font);
            let ink = cx.theme.get("editorCursor.background").unwrap_or(cx.theme.color("editor.background").alpha(1.0));
            p.cells((x, baseline), g.cell, &c.to_string(), Ink { font, color: ink }, false);
        }
    }
}

/// Cells of the hints shown before a place on its line.
pub fn hints_before(document: &Document, config: &Config, at: usize) -> usize {
    let start = document.buffer.line_start(document.buffer.line_of(at));
    hints_within(document, config, start..at)
}

/// Cells of the hints at the characters of a range.
fn hints_within(document: &Document, config: &Config, range: Range<usize>) -> usize {
    let _ = config;
    if document.inlay_hints.is_empty() {
        return 0;
    }
    let first = document.inlay_hints.partition_point(|h| h.at < range.start);
    document.inlay_hints[first..].iter().take_while(|h| h.at < range.end).map(hint_width).sum()
}

/// The lines whose blocks reach past the top of the view, outermost first, and how far the last of
/// them is pushed up by the end of its block.
pub fn sticky_lines(view: &View, document: &mut Document, config: &Config) -> (Vec<usize>, f32) {
    let most = (config.number("editor.stickyScroll.maxLineCount") as usize).min(((view.metrics.height * 0.4) / view.metrics.line_height) as usize);
    let height = view.metrics.line_height;
    let folds = document.folds();
    let mut out: Vec<usize> = Vec::new();
    let mut push = 0.0;
    for fold in folds.iter() {
        if out.len() >= most {
            break;
        }
        let depth = out.len() as f32;
        if view.folded.is_hidden(fold.start) || view.folded.contains(fold.start) {
            continue;
        }
        let top = view.map.top_of(view.map.row_of(Position::new(fold.start, 0)), height) - view.scroll_y;
        if top > view.metrics.height {
            break;
        }
        let bottom = view.map.top_of(view.map.row_of(Position::new(fold.end, 0)), height) + height - view.scroll_y;
        let (own_top, own_bottom) = (depth * height, (depth + 1.0) * height);
        if own_top > bottom - height && own_top <= bottom {
            out.push(fold.start);
            push = bottom - own_bottom;
            break;
        }
        if own_bottom > top + height && own_bottom <= bottom {
            out.push(fold.start);
        }
    }
    (out, push.min(0.0))
}

fn paint_sticky<H: Clone>(p: &mut Painter<H>, view: &mut View, document: &mut Document, cx: &Context<'_>, g: &Geometry, hit: &impl Fn(Spot) -> H) {
    let (lines, push) = sticky_lines(view, document, cx.config);
    if lines.is_empty() {
        return;
    }
    let theme = cx.theme;
    let height = lines.len() as f32 * g.line_height + push;
    let left = if g.minimap_x > g.rect.x { g.rect.x } else { g.rect.x + g.minimap };
    let place = Rect::new(left, g.rect.y, g.rect.w - 14.0 - g.minimap, height);
    let back = theme.get("editorStickyScroll.background").unwrap_or(theme.color("editor.background"));
    p.shadow(place, 0.0, 3.0, 2.0, theme.get("editorStickyScroll.shadow").unwrap_or(theme.color("scrollbar.shadow")));
    p.fill(place, back);
    p.clipped(place, |p| {
        for (index, line) in lines.iter().enumerate().rev() {
            let y = g.rect.y + index as f32 * g.line_height + if index + 1 == lines.len() { push } else { 0.0 };
            let row = Rect::new(place.x, y, place.w, g.line_height);
            // The last one slides under the others while its block ends.
            p.fill(row, back);
            if row.contains(cx.mouse.0, cx.mouse.1) || view.stuck == Some(index) {
                p.fill(row, theme.color("editorStickyScrollHover.background"));
            }
            p.region(row, hit(Spot::Sticky(*line)), Pointer::Hand);
            // The line as it is drawn anywhere else, at another height and not scrolled sideways.
            let at = view.map.row_of(Position::new(*line, 0));
            let (scroll_x, scroll_y) = (view.scroll_x, view.scroll_y);
            view.scroll_x = 0.0;
            view.scroll_y = view.map.top_of(at, g.line_height) + g.padding - (y - g.rect.y);
            p.clipped(Rect::new(g.text_x, y, place.right() - g.text_x, g.line_height), |p| paint_row(p, view, document, cx, g, at));
            (view.scroll_x, view.scroll_y) = (scroll_x, scroll_y);
            let label = (line + 1).to_string();
            let font = editor_font(g.font_size);
            let baseline = p.baseline(y, g.line_height, font);
            let x = g.numbers_x + g.numbers_width - label.len() as f32 * g.cell;
            if g.numbers_width > 0.0 {
                p.cells((x, baseline), g.cell, &label, Ink { font, color: theme.color("editorLineNumber.foreground") }, false);
            }
        }
    });
    if let Some(color) = theme.get("editorStickyScroll.border") {
        p.hline(place.x, place.bottom(), place.w, color);
    }
}

fn paint_minimap<H>(p: &mut Painter<H>, view: &View, document: &Document, cx: &Context<'_>, g: &Geometry, hit: H) {
    let theme = cx.theme;
    let place = Rect::new(g.minimap_x, g.rect.y, g.minimap, g.rect.h);
    p.fill(place, theme.get("minimap.background").unwrap_or(theme.color("editor.background")));
    p.region(place, hit, Pointer::Default);
    let step = 2.0f32;
    let rows = view.map.row_count() as f32;
    let shown = place.h / step;
    // A long file scrolls along, slower than the text does.
    let progress = view.scroll_y / view.max_scroll(cx.config).max(1.0);
    let first = ((rows - shown).max(0.0) * progress).floor() as usize;
    let last = ((first as f32 + shown).ceil() as usize).min(view.map.row_count());
    let slider = Rect::new(place.x, place.y + (view.map.row_at(view.scroll_y, g.line_height) - first as f32) * step, place.w, g.rect.h / g.line_height * step);
    if place.contains(cx.mouse.0, cx.mouse.1) || cx.scrollbar != BarState::Hidden {
        p.fill(slider, theme.color("minimapSlider.background"));
    }
    p.clipped(place, |p| {
        for row in first..last {
            let shown = view.map.row(&document.buffer, row);
            let Some(known) = document.highlighter.line(shown.line) else { continue };
            let line = document.buffer.line(shown.line);
            let y = place.y + (row - first) as f32 * step;
            let mut from = 0;
            let mut cell = shown.indent;
            for token in known.tokens.iter() {
                let end = token.end.min(line.len());
                let color = token.style.foreground.unwrap_or(theme.color("editor.foreground"));
                for part in line[from..end].split_inclusive(char::is_whitespace) {
                    let word = part.trim_end();
                    if !word.is_empty() && (cell as f32) < place.w {
                        p.fill(Rect::new(place.x + 2.0 + cell as f32, y, word.chars().count() as f32, step - 0.5), color.alpha(color.a * 0.55));
                    }
                    cell += part.chars().fold(0, |at, c| at + char_width(c, at, document.indent.tab));
                }
                from = end;
            }
        }
    });
}

fn paint_overview<H>(p: &mut Painter<H>, view: &View, document: &mut Document, cx: &Context<'_>, g: &Geometry) {
    if cx.plain {
        return;
    }
    let theme = cx.theme;
    let place = Rect::new(g.rect.right() - 14.0, g.rect.y, 14.0, g.rect.h);
    if cx.config.bool("editor.overviewRulerBorder")
        && let Some(color) = theme.get("editorOverviewRuler.border").filter(|c| c.a > 0.0)
    {
        p.fill(Rect::new(place.x, place.y, 1.0, place.h), color);
    }
    // Heights go by the whole scrolled height, as the slider's do.
    let whole = (view.max_scroll(cx.config) + g.rect.h).max(g.rect.h);
    let scale = g.rect.h / whole;
    let y_of = |row: usize| place.y + view.map.top_of(row, g.line_height) * scale;
    let mark = |p: &mut Painter<H>, from: usize, to: usize, lane: (f32, f32), color: Color| {
        let top = p.snap(y_of(from));
        let height = ((to + 1 - from) as f32 * g.line_height * scale).max(6.0);
        p.fill(Rect::new(place.x + lane.0, top, lane.1, height), color);
    };
    let (left, center, right, full) = ((1.0, 4.0), (5.0, 4.0), (9.0, 5.0), (1.0, 13.0));
    let row = |document: &Document, at: usize| view.map.row_of(document.buffer.position(at));
    let hunks = if cx.hatched { std::rc::Rc::from([]) } else { document.changed_lines() };
    for hunk in hunks.iter() {
        let kind = if hunk.new.is_empty() { "deleted" } else if hunk.old.is_empty() { "added" } else { "modified" };
        let color = theme.color(&format!("editorOverviewRuler.{kind}Foreground"));
        let (from, to) = (view.map.row_of(Position::new(hunk.new.start, 0)), view.map.row_of(Position::new(hunk.new.end.max(hunk.new.start + 1) - 1, 0)));
        mark(p, from, to, left, color);
    }
    for (lines, name) in cx.conflicts.iter().flat_map(super::conflicts::strips) {
        let at = |line: usize| view.map.row_of(Position::new(line, 0));
        mark(p, at(lines.start), at(lines.end - 1), full, theme.color(name));
    }
    let found = theme.color(if cx.marks.is_some() { "editorOverviewRuler.wordHighlightForeground" } else { "editorOverviewRuler.findMatchForeground" });
    for range in cx.matches.iter().take(2000) {
        let at = row(document, range.start);
        mark(p, at, at, center, found);
    }
    for (range, mention) in cx.references {
        let at = row(document, range.start);
        mark(p, at, at, center, theme.color(&format!("editorOverviewRuler.wordHighlight{}Foreground", mention.color())));
    }
    let mut problems: Vec<&Diagnostic> = document.diagnostics.iter().filter(|d| d.severity <= Severity::Info && !d.unnecessary).collect();
    problems.sort_by_key(|d| std::cmp::Reverse(d.severity));
    for problem in problems {
        let name = match problem.severity {
            Severity::Error => "editorOverviewRuler.errorForeground",
            Severity::Warning => "editorOverviewRuler.warningForeground",
            _ => "editorOverviewRuler.infoForeground",
        };
        let at = row(document, problem.range.start);
        mark(p, at, at, right, theme.color(name));
    }
    if let Some(lit) = &view.lit {
        mark(p, row(document, lit.start), row(document, lit.end), full, theme.color("editorOverviewRuler.rangeHighlightForeground"));
    }
    let color = theme.color("editorCursor.foreground");
    let color = color.alpha(color.a * 0.7);
    for selection in view.selections.iter() {
        let top = p.snap(y_of(row(document, selection.head)));
        p.fill(Rect::new(place.x + full.0, top, full.1, 2.0), color);
    }
}

fn paint_horizontal<H>(p: &mut Painter<H>, view: &View, cx: &Context<'_>, g: &Geometry, hit: H) {
    let content = view.widest as f32 * g.cell + 4.0 * g.cell;
    if content <= g.text_width || cx.scrollbar == BarState::Hidden {
        return;
    }
    let track = Rect::new(g.text_x, g.rect.bottom() - 12.0, g.text_width - 14.0, 12.0);
    let size = (track.w * track.w / content).max(20.0);
    let x = track.x + (view.scroll_x / (content - g.text_width).max(1.0)).min(1.0) * (track.w - size);
    p.region(track, hit, Pointer::Default);
    p.fill(Rect::new(x, track.y, size, track.h), cx.theme.color("scrollbarSlider.background"));
}

/// The farthest a view scrolls sideways.
pub fn max_scroll_x(view: &View) -> f32 {
    ((view.widest as f32 + 4.0) * view.metrics.cell - view.metrics.width + 14.0).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::document::sample;

    #[test]
    fn blank_lines_take_part_in_the_blocks_around_them() {
        let document = sample("a {\n    b {\n\n        c\n\n    }\n\n    d\n}\n\ne\n", "rust");
        let mut document = document;
        document.indent = crate::text::Indent::default();
        assert_eq!(indent_levels(&document, 0..11), [0, 1, 2, 2, 2, 1, 1, 1, 0, 0, 0]);
        let levels = indent_levels(&document, 0..11);
        assert_eq!(active_guide(&levels, 0, 3), Some((2..5, 2)));
        assert_eq!(active_guide(&levels, 0, 0), Some((1..8, 1)));
        assert_eq!(active_guide(&levels, 0, 7), Some((1..8, 1)));
        assert_eq!(active_guide(&levels, 0, 9), None);
    }
}
