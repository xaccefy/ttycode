//! Painting a terminal as xterm.js does it without a graphics card: text on a grid of cells, the
//! cursor, marks beside commands, the lines that stay at the top, and the ruler at the right.

use alacritty_terminal::grid::{Dimensions, Row};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::vte::ansi::{Color as Ansi, CursorShape, NamedColor};

use super::boxes;
use super::contrast::{Contrast, Rgb};
use super::integration::Ran;
use super::links::Link;
use super::screen::Screen;
use super::Terminal;
use crate::gfx::{Color, Font, FontWeight, Ink, Painter, Pointer, Rect, icons::codicon, terminal_font};
use crate::term::pty::PtySize;
use crate::workbench::list::{Bar, scrollbar};
use crate::workbench::{App, Area, Focus, Hit};

/// Room at the left for the marks of commands, and at the right for the scrollbar.
pub const GUTTER: f32 = 20.0;
pub const RULER: f32 = 14.0;

/// How text is set in terminals: the font, the size of a cell, and how far below the top of it
/// letters stand.
#[derive(Clone, Copy, PartialEq)]
pub struct Letters {
    font: Font,
    weights: (u16, u16),
    pub cell: (f32, f32),
    above: f32,
}

fn weight(value: &serde_json::Value, normal: u16) -> u16 {
    match value {
        serde_json::Value::Number(n) => n.as_u64().map_or(normal, |n| n.clamp(1, 1000) as u16),
        serde_json::Value::String(s) => match s.as_str() {
            "bold" => 700,
            "normal" => 400,
            other => other.parse().unwrap_or(normal),
        },
        _ => normal,
    }
}

fn rgb(color: Color) -> Rgb {
    [color.r, color.g, color.b].map(|c| (c * 255.0).round() as u8)
}

fn color([r, g, b]: Rgb) -> Color {
    Color::hex(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b))
}

/// A color laid over another.
fn over(top: Color, below: Color) -> Color {
    let mix = |t: f32, b: f32| t * top.a + b * (1.0 - top.a);
    Color { r: mix(top.r, below.r), g: mix(top.g, below.g), b: mix(top.b, below.b), a: top.a + below.a * (1.0 - top.a) }
}

/// The colors of one frame, and what decides about them.
struct Palette<'a> {
    all: Vec<Color>,
    letters: Letters,
    bright: bool,
    /// Without what shines through, as a selection is laid over everything behind the text.
    selected: Color,
    selected_text: Option<Color>,
    /// Found text, and the one gone to.
    found: (Color, Color),
    contrast: std::cell::RefMut<'a, Contrast>,
}

const FRONT: usize = NamedColor::Foreground as usize;
const BACK: usize = NamedColor::Background as usize;

/// How a cell looks once everything that has a say in it was asked.
#[derive(Clone, Copy, PartialEq)]
struct Look {
    ink: Ink,
    back: Option<Color>,
    /// The lines under and through it.
    lines: Flags,
    line: Color,
}

/// What lies over a cell.
#[derive(Clone, Copy, PartialEq, Default)]
struct Over {
    selected: bool,
    /// Found text, and whether it is the one gone to.
    found: Option<bool>,
    /// The mouse is on a link that can be followed.
    link: bool,
}

impl Palette<'_> {
    fn resolve(&self, color_of: Ansi, bold: bool) -> Color {
        let index = match color_of {
            Ansi::Spec(own) => return color([own.r, own.g, own.b]),
            Ansi::Indexed(i) => i as usize,
            Ansi::Named(named) => named as usize,
        };
        let index = if bold && self.bright && index < 8 { index + 8 } else { index };
        self.all[index.min(self.all.len() - 1)]
    }

    fn look(&mut self, cell: &Cell, over_it: Over) -> Look {
        let flags = cell.flags;
        let (bold, faint, inverse) = (flags.contains(Flags::BOLD), flags.contains(Flags::DIM), flags.contains(Flags::INVERSE));
        let (fore, behind) = if inverse { (cell.bg, cell.fg) } else { (cell.fg, cell.bg) };
        let is = |c: Ansi, index: usize| matches!(c, Ansi::Named(n) if n as usize == index);
        let mut back = if is(behind, BACK) { None } else { Some(self.resolve(behind, false)) };
        let mut text = self.resolve(fore, bold);
        // The original compares reversed text with its usual color, whatever it then is written in.
        let compared = if inverse && is(cell.bg, BACK) { self.all[FRONT] } else { text };
        let mut own = None;
        if let Some(current) = over_it.found {
            back = Some(if current { self.found.1 } else { self.found.0 });
        }
        if over_it.selected && over_it.found != Some(true) {
            back = Some(self.selected);
            own = self.selected_text;
        }
        text = own.unwrap_or(text);
        // Lines and blocks belong to what is behind the text.
        let drawn = matches!(cell.c, '\u{2500}'..='\u{259f}' | '\u{e0a4}'..='\u{e0d6}');
        let behind = rgb(back.unwrap_or(self.all[BACK]));
        let readable = if drawn { None } else { self.contrast.text(behind, rgb(own.unwrap_or(compared)), faint) };
        let shown = match readable {
            Some(other) => color(other),
            // What only looks readable by its usual color is made so by its own.
            None if compared != text && !drawn => self.contrast.text(behind, rgb(text), faint).map_or(text, color),
            None => text,
        };
        // Colors given in full are never made faint.
        let shown = if faint && readable.is_none() && !matches!(fore, Ansi::Spec(_)) { shown.alpha(shown.a * 0.5) } else { shown };
        let mut ink = Ink { font: self.letters.font, color: shown }.weight(if bold { self.letters.weights.1 } else { self.letters.weights.0 });
        if flags.contains(Flags::ITALIC) {
            ink = ink.italic();
        }
        let mut lines = flags & (Flags::ALL_UNDERLINES | Flags::STRIKEOUT);
        if cell.hyperlink().is_some() {
            lines = lines.difference(Flags::ALL_UNDERLINES) | Flags::DASHED_UNDERLINE;
        }
        if over_it.link {
            lines = Flags::UNDERLINE;
        }
        let line = cell.underline_color().map_or(shown, |c| self.resolve(c, bold));
        Look { ink, back, lines, line }
    }
}

/// Where the cells of a terminal are.
#[derive(Clone, Copy)]
struct Grid {
    place: Rect,
    cell: (f32, f32),
    above: f32,
}

impl Grid {
    fn x(&self, column: usize) -> f32 {
        self.place.x + column as f32 * self.cell.0
    }

    fn y(&self, row: f32) -> f32 {
        self.place.y + row * self.cell.1
    }
}

/// Letters that are read from right to left, and have to be drawn together.
fn leftward(c: char) -> bool {
    matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefe}')
}

/// Letters that change with what stands beside them.
fn joined(c: char) -> bool {
    matches!(c, '\u{900}'..='\u{dff}' | '\u{1000}'..='\u{109f}' | '\u{1780}'..='\u{17ff}')
}

fn flag(c: char) -> bool {
    matches!(c, '\u{1f1e6}'..='\u{1f1ff}')
}

/// Paints a row of the grid, `row` of them below the top.
fn paint_row(p: &mut Painter<Hit>, colors: &mut Palette<'_>, grid: Grid, row: f32, cells: &Row<Cell>, columns: usize, over_it: &dyn Fn(usize) -> Over) {
    let is_spacer = |cell: &Cell| cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER);
    // Neighbors that look the same are drawn together.
    let mut spans: Vec<(usize, usize, Look)> = Vec::new();
    let mut last: Option<(usize, Over)> = None;
    let mut column = 0;
    while column < columns {
        let cell = &cells[Column(column)];
        let width = if cell.flags.contains(Flags::WIDE_CHAR) { 2.min(columns - column) } else { 1 };
        let above = over_it(column);
        let same = last.is_some_and(|(before, over_before)| {
            let other = &cells[Column(before)];
            over_before == above && other.fg == cell.fg && other.bg == cell.bg && other.flags.difference(Flags::WIDE_CHAR | Flags::WRAPLINE) == cell.flags.difference(Flags::WIDE_CHAR | Flags::WRAPLINE) && other.extra.is_none() && cell.extra.is_none() && !matches!(other.c, '\u{2500}'..='\u{259f}' | '\u{e0a4}'..='\u{e0d6}') && !matches!(cell.c, '\u{2500}'..='\u{259f}' | '\u{e0a4}'..='\u{e0d6}')
        });
        match spans.last_mut() {
            Some(span) if same => span.1 = column + width,
            _ => {
                let look = colors.look(cell, above);
                match spans.last_mut() {
                    Some(span) if span.2 == look => span.1 = column + width,
                    _ => spans.push((column, column + width, look)),
                }
            }
        }
        last = Some((column, above));
        column += width;
    }
    let y = grid.y(row);
    for (from, to, look) in &spans {
        if let Some(back) = look.back {
            let left = p.snap(grid.x(*from));
            p.fill(Rect::new(left, y, p.snap(grid.x(*to)) - left, grid.cell.1), back);
        }
    }
    let baseline = y + grid.above;
    let blank = |column: usize| column < columns && cells[Column(column)].c == ' ' && cells[Column(column)].extra.is_none();
    for (from, to, look) in &spans {
        let mut text = String::new();
        let mut begins = *from;
        let mut at = *from;
        let flush = |p: &mut Painter<Hit>, text: &mut String, begins: usize| {
            if !text.is_empty() {
                p.cells((grid.x(begins), baseline), grid.cell.0, text.trim_end(), look.ink, false);
                text.clear();
            }
        };
        while at < *to {
            let cell = &cells[Column(at)];
            let c = if cell.c == '\t' || cell.flags.contains(Flags::HIDDEN) { ' ' } else { cell.c };
            let marks = cell.zerowidth().unwrap_or_default();
            let width = if cell.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
            if is_spacer(cell) {
                text.push(' ');
                at += 1;
                continue;
            }
            // Most of what there is.
            if marks.is_empty() && width == 1 && (c < '\u{590}' || matches!(c, '\u{1e00}'..='\u{1fff}' | '\u{2010}'..='\u{2027}')) {
                text.push(c);
                at += 1;
                continue;
            }
            flush(p, &mut text, begins);
            let start = at;
            at += width;
            if matches!(c, '\u{2500}'..='\u{259f}') && marks.is_empty() {
                while boxes::joins(c) && at < *to && cells[Column(at)].c == c {
                    at += 1;
                }
                let (left, right) = (p.snap(grid.x(start)), p.snap(grid.x(at)));
                let size = look.ink.font.size;
                let one = boxes::Cell { rect: Rect::new(left, y, right - left, grid.cell.1), middle: (grid.x(start) + grid.cell.0 / 2.0, baseline - size * 0.37), line: size * 0.1 };
                if let Some(found) = boxes::boxes(c, &one) {
                    found.into_iter().for_each(|b| p.fill(b, look.ink.color));
                } else if let Some(points) = boxes::curve(c, &one) {
                    p.polygon(&points, Some(one.line), look.ink.color);
                } else {
                    p.unit((grid.x(start), baseline), grid.cell.0, (1, 0), c.encode_utf8(&mut [0; 4]), look.ink);
                }
                begins = at;
                continue;
            }
            text.push(c);
            text.extend(marks);
            let mut spare = 0;
            if leftward(c) {
                // Up to the last such letter, with what is between.
                let end = (start..*to).rev().find(|i| leftward(cells[Column(*i)].c)).unwrap_or(start) + 1;
                for column in at..end {
                    let next = &cells[Column(column)];
                    text.push(next.c);
                    text.extend(next.zerowidth().unwrap_or_default());
                }
                at = end.max(at);
            } else if joined(c) {
                while at < *to && joined(cells[Column(at)].c) {
                    text.push(cells[Column(at)].c);
                    text.extend(cells[Column(at)].zerowidth().unwrap_or_default());
                    at += 1;
                }
            } else {
                // Pictures made of several, which take the cells of all but are as wide as one.
                loop {
                    let Some(next) = (at < *to).then(|| &cells[Column(at)]) else { break };
                    let goes_on = text.ends_with('\u{200d}') || matches!(next.c, '\u{1f3fb}'..='\u{1f3ff}') || flag(c) && flag(next.c) && text.chars().count() == 1;
                    if !goes_on {
                        break;
                    }
                    text.push(next.c);
                    text.extend(next.zerowidth().unwrap_or_default());
                    at += if next.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
                }
                spare = usize::from(at - start == 1 && blank(at));
            }
            // What is asked to look like a picture is as wide as one, if there is room for it.
            let picture = usize::from(text.ends_with('\u{fe0f}') && spare > 0);
            let cells_taken = if leftward(c) || joined(c) { at - start } else { (at - start).min(2) + picture };
            p.unit((grid.x(start), baseline), grid.cell.0, (cells_taken, spare - picture), &text, look.ink);
            text.clear();
            begins = at;
        }
        flush(p, &mut text, begins);
        if !look.lines.is_empty() {
            paint_lines(p, look, (grid.x(*from), grid.x(*to)), baseline);
        }
    }
}

/// Lines under and through text, where a browser puts them.
fn paint_lines(p: &mut Painter<Hit>, look: &Look, (from, to): (f32, f32), baseline: f32) {
    let size = look.ink.font.size;
    let thick = (size / 10.0).max(1.0);
    let line = thick.floor();
    let top = baseline + 1.0;
    let full = |p: &mut Painter<Hit>, y: f32, color: Color| p.fill(Rect::new(p.snap(from), y, p.snap(to) - p.snap(from), line), color);
    // Broken lines are as thick as they are meant to be, others whole pixels.
    let broken = |p: &mut Painter<Hit>, on: f32, off: f32| {
        let (left, right) = (from.floor(), to.floor());
        let gaps = ((right - left - on) / (on + off)).round().max(1.0);
        let step = (right - left - on) / gaps;
        for index in 0..=gaps as usize {
            p.fill(Rect::new(left + index as f32 * step, top + line / 2.0 - thick / 2.0, on, thick), look.line);
        }
    };
    let lines = look.lines;
    if lines.contains(Flags::UNDERCURL) {
        // Two bends of a curve make one wave.
        let (middle, half, reach) = (top + line * 2.0, 4.0, 6.0);
        let mut points = Vec::new();
        let mut x = from;
        while x < to {
            points.extend((0..8).map(|step| {
                let t = step as f32 / 8.0;
                let u = 1.0 - t;
                (x + 3.0 * u * u * t * half + 3.0 * u * t * t * half + t * t * t * half * 2.0, middle + 3.0 * u * u * t * reach - 3.0 * u * t * t * reach)
            }));
            x += half * 2.0;
        }
        points.push((x, middle));
        p.clipped(Rect::new(from, top - 1.0, to - from, 6.0), |p| p.polygon(&points, Some(line), look.line));
    } else if lines.contains(Flags::DOTTED_UNDERLINE) {
        broken(p, line, line);
    } else if lines.contains(Flags::DASHED_UNDERLINE) {
        broken(p, line * 3.0, line * 2.0);
    } else if lines.intersects(Flags::ALL_UNDERLINES) {
        full(p, top, look.line);
        if lines.contains(Flags::DOUBLE_UNDERLINE) {
            full(p, top + line * 2.0, look.line);
        }
    }
    if lines.contains(Flags::STRIKEOUT) {
        full(p, (baseline - size * 0.345).round(), look.ink.color);
    }
}

/// The line that stays in sight of a command while its output goes by.
#[derive(Clone, Copy)]
struct Stuck {
    /// Its first line that shows, and how many do.
    from: usize,
    count: usize,
    cut: bool,
    /// How far what comes next has pushed it up already.
    pushed: usize,
    line: usize,
}

impl App {
    /// A color by its number: the 256 of xterm, then foreground, background and cursor.
    pub fn terminal_color(&self, index: usize) -> Color {
        const NAMES: [&str; 16] = [
            "terminal.ansiBlack", "terminal.ansiRed", "terminal.ansiGreen", "terminal.ansiYellow", "terminal.ansiBlue", "terminal.ansiMagenta", "terminal.ansiCyan", "terminal.ansiWhite",
            "terminal.ansiBrightBlack", "terminal.ansiBrightRed", "terminal.ansiBrightGreen", "terminal.ansiBrightYellow", "terminal.ansiBrightBlue", "terminal.ansiBrightMagenta", "terminal.ansiBrightCyan", "terminal.ansiBrightWhite",
        ];
        match index {
            0..=15 => self.color(NAMES[index]),
            16..=231 => {
                let index = index - 16;
                let level = |v: usize| if v == 0 { 0 } else { 55 + 40 * v as u32 };
                Color::hex(level(index / 36) << 16 | level(index / 6 % 6) << 8 | level(index % 6))
            }
            232..=255 => {
                let v = 8 + 10 * (index as u32 - 232);
                Color::hex(v << 16 | v << 8 | v)
            }
            BACK => self.theme.get("terminal.background").unwrap_or_else(|| self.color("panel.background")),
            i if i == NamedColor::Cursor as usize => self.theme.get("terminalCursor.foreground").unwrap_or_else(|| self.color("terminal.foreground")),
            i if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&i) => {
                let color = self.terminal_color(i - NamedColor::DimBlack as usize);
                color.alpha(color.a * 0.5)
            }
            _ => self.color("terminal.foreground"),
        }
    }

    /// The font and the size of a cell, as xterm.js measures it in Chromium: whole pixels above
    /// and below the baseline, and the part of a row that is left over goes below.
    pub fn terminal_letters(&self, p: &Painter<Hit>) -> Letters {
        let font = terminal_font((self.config.number("terminal.integrated.fontSize") as f32).clamp(6.0, 100.0));
        let metrics = p.metrics(font);
        let letters = ((metrics.ascent.round() + metrics.descent.round()) * p.scale).ceil();
        let height = (letters * self.config.number("terminal.integrated.lineHeight").max(1.0) as f32).floor() / p.scale;
        let width = metrics.cell + (self.config.number("terminal.integrated.letterSpacing") as f32).clamp(-5.0, 100.0).round() / p.scale;
        let above = ((height - letters / p.scale) / 2.0 * p.scale + 0.5).floor() / p.scale + metrics.ascent.round();
        let weights = (weight(self.config.get("terminal.integrated.fontWeight"), 400), weight(self.config.get("terminal.integrated.fontWeightBold"), 700));
        Letters { font: font.weight(FontWeight(400)), weights, cell: (width.max(1.0), height.max(1.0)), above }
    }

    /// Paints a terminal into its part of the window, and tells it how large that is.
    pub(super) fn paint_terminal(&mut self, p: &mut Painter<Hit>, id: u32, rect: Rect, from_top: bool) {
        let letters = self.terminal_letters(p);
        let cell = letters.cell;
        let Some(terminal) = self.terminals.get_mut(id) else { return };
        let (fixed_columns, fixed_rows) = terminal.fixed;
        let shown_columns = ((rect.w - GUTTER - RULER) / cell.0).floor().max(1.0);
        let columns = fixed_columns.map_or(shown_columns, f32::from).max(2.0);
        let rows = fixed_rows.map_or((rect.h / cell.1).floor(), f32::from).max(1.0);
        // Sizes that are set do not follow the window, which shows a part of it then.
        let wide = fixed_columns.is_some() && columns > shown_columns;
        let rows = if wide && fixed_rows.is_none() { ((rect.h - 16.0) / cell.1).floor().max(1.0) } else { rows };
        let height = rows * cell.1;
        terminal.sideways = if wide { terminal.sideways.clamp(0.0, (columns * cell.0 + GUTTER + RULER + 6.0 - rect.w).max(0.0)) } else { 0.0 };
        let top = if from_top || fixed_rows.is_some() || wide { rect.y } else { rect.bottom() - height };
        let place = Rect::new(rect.x + GUTTER - terminal.sideways, top, columns * cell.0, height);
        terminal.place = place;
        terminal.cell = cell;
        terminal.resize(PtySize { columns: columns as u16, rows: rows as u16, cell: ((cell.0 * p.scale).round() as u16, (cell.1 * p.scale) as u16) });
        terminal.shared.stale.store(false, std::sync::atomic::Ordering::Release);

        let active = self.terminals.active == Some(id);
        let focused = active && self.focus == Focus::Terminal && self.window_focused;
        let hovered = self.hovered(rect) && self.menu.is_none() && self.pressed.is_none() && self.hit_at(self.mouse.0, self.mouse.1).is_none_or(|h| h.area() == Some(Area::Terminal(id)));
        let link = if hovered { self.link_under(id) } else { None };
        let state = self.bar_state(rect, &Area::Terminal(id));
        let decorations = self.config.str("terminal.integrated.shellIntegration.decorationsEnabled").to_string();
        let (gutter, ruler) = (matches!(decorations.as_str(), "both" | "gutter" | ""), matches!(decorations.as_str(), "both" | "overviewRuler" | ""));
        let theme = self.theme.clone();
        let mouse = self.mouse;
        let (found, current) = if self.terminals.find.open && active { (self.terminals.find.found.clone(), self.terminals.find.current) } else { (Vec::new(), None) };
        let cursor_shape = if focused { None } else { Some(self.config.str("terminal.integrated.cursorStyleInactive").to_string()) };
        let cursor_width = (self.config.number("terminal.integrated.cursorWidth") as f32).max(1.0);
        let steady = self.last_key.elapsed().as_millis();
        let guide = self.config.bool("terminal.integrated.shellIntegration.showCommandGuide").then(|| self.terminals.guide(id, mouse, rect)).flatten();
        let flash = self.terminals.flash.filter(|(own, ..)| *own == id);
        p.region(rect, Hit::Terminal(id), Pointer::Text);

        let mut contrast = self.terminals.contrast.borrow_mut();
        contrast.want(self.config.number("terminal.integrated.minimumContrastRatio").clamp(1.0, 21.0));
        let mut all: Vec<Color> = (0..269).map(|i| self.terminal_color(i)).collect();
        if self.terminals.in_editor(id) && theme.get("terminal.background").is_none() {
            all[BACK] = theme.color("editor.background");
        }
        let Some(terminal) = self.terminals.get(id) else { return };
        let screen = terminal.screen();
        for (index, own) in all.iter_mut().enumerate() {
            if let Some(set) = screen.colors()[index] {
                *own = color([set.r, set.g, set.b]);
            }
        }
        let ground = all[BACK].alpha(1.0);
        if all[BACK] != theme.color("panel.background") || self.terminals.in_editor(id) {
            p.fill(rect, all[BACK]);
        }
        let selected = theme.color(if focused { "terminal.selectionBackground" } else { "terminal.inactiveSelectionBackground" });
        let mut colors = Palette {
            letters,
            bright: self.config.bool("terminal.integrated.drawBoldTextInBrightColors"),
            selected: over(selected, ground),
            selected_text: theme.get("terminal.selectionForeground"),
            found: (over(theme.color("terminal.findMatchHighlightBackground"), ground), theme.color("terminal.findMatchBackground").alpha(1.0)),
            all,
            contrast,
        };
        let grid = Grid { place, cell, above: letters.above };
        let alternate = screen.alternate();
        let offset = screen.grid().display_offset() as i32;
        let (history, count) = (if alternate { 0 } else { screen.grid().history_size() }, screen.grid().screen_lines());
        let columns = screen.grid().columns();
        let top_number = screen.top();
        let selection = screen.selection.as_ref().and_then(|s| s.to_range(&screen.term));
        let cursor = screen.grid().cursor.point;
        let cursor = Point::new(cursor.line, Column(cursor.column.0.min(columns - 1)));
        p.clipped(rect, |p| {
            for row in 0..count {
                let line = Line(row as i32 - offset);
                let marked: Vec<(std::ops::Range<usize>, bool)> = found.iter().enumerate().filter_map(|(index, place)| Some((place.cells(top_number + row, columns)?, current == Some(index)))).collect();
                let on_link: Option<std::ops::Range<usize>> = link.as_ref().filter(|(_, under, _)| *under).and_then(|(cells, ..)| cells.cells(top_number + row, columns));
                let over_it = |column: usize| Over {
                    selected: selection.is_some_and(|s| s.contains(Point::new(line, Column(column)))),
                    found: marked.iter().filter(|(cells, _)| cells.contains(&column)).map(|(_, current)| *current).max(),
                    link: on_link.as_ref().is_some_and(|cells| cells.contains(&column)),
                };
                paint_row(p, &mut colors, grid, row as f32, &screen.grid()[line], columns, &over_it);
            }
            let row = cursor.line.0 + offset;
            let style = screen.cursor_style();
            let hidden = !screen.mode().contains(TermMode::SHOW_CURSOR);
            if !hidden && row >= 0 && (row as usize) < count {
                let under = &screen.grid()[cursor];
                let cells = if under.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
                let ink = colors.all[NamedColor::Cursor as usize];
                let (left, right) = (p.snap(grid.x(cursor.column.0)), p.snap(grid.x(cursor.column.0 + cells)));
                let whole = Rect::new(left, grid.y(row as f32), right - left, cell.1);
                // It stands still while something is typed, and after five minutes for good.
                let off = focused && style.blinking && steady < 300_000 && steady % 1000 >= 500;
                let shape = match cursor_shape.as_deref() {
                    None => match style.shape {
                        CursorShape::Beam => "line",
                        CursorShape::Underline => "underline",
                        CursorShape::Hidden => "none",
                        _ => "block",
                    },
                    Some(shape) => shape,
                };
                match shape {
                    _ if off => {}
                    "none" => {}
                    "outline" => p.border(whole, 0.0, p.hairline(), ink),
                    "line" => p.fill(Rect { w: cursor_width, ..whole }, ink),
                    "underline" => p.fill(Rect::new(left, whole.bottom() - 1.0, whole.w, 1.0), ink),
                    _ => {
                        p.fill(whole, ink);
                        let text = theme.get("terminalCursor.background").unwrap_or(ground);
                        let mut own: String = under.c.to_string();
                        own.extend(under.zerowidth().unwrap_or_default());
                        p.unit((grid.x(cursor.column.0), grid.y(row as f32) + grid.above), cell.0, (cells, 0), &own, Ink { font: letters.font, color: text });
                    }
                }
                if focused {
                    p.caret = Some(whole);
                }
            }
        });
        if let Some((cells, under, what)) = &link {
            let ctrl = self.config.str("editor.multiCursorModifier") != "ctrlCmd";
            for row in 0..count {
                let Some(part) = cells.cells(top_number + row, columns) else { continue };
                let spot = Rect::new(grid.x(part.start), grid.y(row as f32), (part.len()) as f32 * cell.0, cell.1);
                let said = (!matches!(what, Link::Word(_))).then(|| format!("{} ({} + click)", what.said(), if ctrl { "ctrl" } else { "alt" }));
                let held = *under && (self.held.ctrl || self.held.alt);
                p.region_with(spot, Hit::Terminal(id), if held { Pointer::Hand } else { Pointer::Text }, said);
            }
        }
        let spot = |number: usize| number.checked_sub(top_number).filter(|row| *row < count).map(|row| Rect::new(rect.x + 3.0, grid.y(row as f32), 16.0, cell.1));
        let mut stuck = None;
        if !alternate {
            if let Some((from, to)) = guide.filter(|_| gutter) {
                let (from, to) = (from.max(top_number), to.min(top_number + count));
                if from < to {
                    p.fill(Rect::new(rect.x + 3.0, grid.y((from - top_number) as f32), 3.0, (to - from) as f32 * cell.1), theme.color("terminalCommandGuide.foreground"));
                }
            }
            if gutter {
                for ran in &screen.marks.ran {
                    let Some(place) = spot(ran.line) else { continue };
                    let (icon, name) = look_of(ran);
                    if ran.end.is_some() && ran.code.is_some() {
                        if self.hovered(place) && self.menu.is_none() {
                            p.rounded(Rect::new(place.x, place.y + (place.h - 16.0) / 2.0, 16.0, 16.0), 5.0, theme.color("toolbar.hoverBackground"));
                        }
                        p.region_with(place, Hit::Mark(id, ran.line), Pointer::Hand, Some(said_of(ran)));
                    }
                    p.icon(place, codicon(icon), 16.0, theme.color(name));
                }
                if let Some(place) = screen.marks.waiting.and_then(|w| w.input).and_then(|(line, _)| spot(line)) {
                    p.icon(place, codicon("circle"), 16.0, theme.color("terminalCommandDecoration.defaultBackground"));
                }
            }
            if let Some((_, from, lines, since)) = flash {
                paint_flash(p, rect, &grid, (from, lines), top_number, count, since.elapsed().as_millis() < 350, theme.color("focusBorder"));
            }
            stuck = self.stuck_command(&screen, count);
        }
        if let Some(stuck) = stuck {
            // A little higher than the first row, over which it lies.
            let shown = stuck.count.saturating_sub(stuck.pushed) as f32 * cell.1;
            let bar = Rect::new(rect.x, top - 3.0, rect.w - RULER, shown + 1.0);
            let whole = Rect::new(bar.x, bar.y - stuck.pushed as f32 * cell.1, bar.w, stuck.count as f32 * cell.1);
            p.shadow(Rect::new(bar.x, bar.y - 6.0, bar.w, bar.h + 5.0), 0.0, 2.0, 3.0, theme.color("scrollbar.shadow"));
            let hovered = self.hovered(bar) && self.menu.is_none();
            let ground = if hovered { theme.get("terminalStickyScrollHover.background") } else { theme.get("terminalStickyScroll.background") }.unwrap_or(ground);
            p.clipped(Rect::new(rect.x, bar.y, rect.w, bar.h), |p| {
                p.fill(bar, ground);
                if let Some(border) = theme.get("terminalStickyScroll.border") {
                    p.hline(bar.x, bar.bottom() - 1.0, bar.w, border);
                }
                let before = std::mem::replace(&mut colors.all[BACK], ground);
                let raised = Grid { place: Rect { y: whole.y, ..grid.place }, ..grid };
                for row in 0..stuck.count {
                    let Some(line) = screen.line_numbered(stuck.from + row) else { continue };
                    let cells = &screen.grid()[line];
                    paint_row(p, &mut colors, raised, row as f32, cells, columns, &|_| Over::default());
                    if stuck.cut && row + 1 == stuck.count {
                        let end = (0..columns).rev().find(|c| cells[Column(*c)].c != ' ').map_or(0, |c| c + 1);
                        p.cells((raised.x(end + 1), raised.y(row as f32) + raised.above), cell.0, "…", Ink { font: letters.font, color: colors.all[FRONT] }, false);
                    }
                }
                colors.all[BACK] = before;
            });
            let keys = |command: &str| self.keymap.label(command).map(|k| format!(" ({k})")).unwrap_or_default();
            let said = format!(
                "Navigate to Command\nScroll to Previous Command{}\nScroll to Next Command{}",
                keys("workbench.action.terminal.scrollToPreviousCommand"),
                keys("workbench.action.terminal.scrollToNextCommand")
            );
            p.region_with(bar, Hit::Stuck(id, stuck.line), Pointer::Hand, Some(said));
        }
        if ruler && !alternate {
            // Commands at the left and the right, what was found in the middle.
            let track = Rect::new(rect.right() - RULER, top, RULER, height);
            let lines = (history + count) as f32;
            let first = top_number as f32 - (history as i32 - offset) as f32;
            let mark = |p: &mut Painter<Hit>, number: usize, (x, w): (f32, f32), size: f32, color: Color| {
                let y = ((track.h - 1.0) * ((number as f32 - first) / lines) - size / 2.0).round();
                p.fill(Rect::new(track.x + x, track.y + y, w, size).intersect(track), color);
            };
            p.vline(track.x, track.y, track.h, theme.color("terminalOverviewRuler.border"));
            p.hline(track.x, track.y, track.w, theme.color("terminalOverviewRuler.border"));
            let size = (track.h / lines).clamp(6.0, 12.0).round();
            for ran in &screen.marks.ran {
                let (_, name) = look_of(ran);
                let failed = ran.code.is_some_and(|c| c != 0);
                mark(p, ran.line, if failed { (10.0, 4.0) } else { (1.0, 4.0) }, size, theme.color(name));
            }
            if let Some((line, _)) = screen.marks.waiting.and_then(|w| w.input) {
                mark(p, line, (1.0, 4.0), size, theme.color("terminalCommandDecoration.defaultBackground"));
            }
            if let Some((_, line, ..)) = flash {
                mark(p, line, (1.0, 13.0), 2.0, theme.color("terminalOverviewRuler.cursorForeground"));
            }
            for (index, place) in found.iter().enumerate() {
                let name = if current == Some(index) { "terminalOverviewRuler.cursorForeground" } else { "terminalOverviewRuler.findMatchForeground" };
                mark(p, place.start.0, (5.0, 5.0), size, theme.color(name));
            }
        }
        let bar = Bar { content: (history + count) as f32 * cell.1, scroll: (history as i32 - offset).max(0) as f32 * cell.1, width: RULER };
        let blinks = screen.cursor_style().blinking && focused;
        drop(screen);
        drop(colors);
        scrollbar(p, Rect::new(rect.x, top, rect.w, height), &theme, bar, state, Hit::Scrollbar(Area::Terminal(id)));
        if wide {
            let track = Rect::new(rect.x, rect.bottom() - 10.0, rect.w - RULER, 10.0);
            let content = columns as f32 * cell.0 + GUTTER + RULER + 6.0;
            let slider = Rect::new(track.x + track.w * place_of(self.terminals.get(id), content), track.y, track.w * (rect.w / content).min(1.0), track.h);
            if hovered || self.pressed.as_ref().is_some_and(|p| p.hit == Hit::TerminalAction(id, "sideways")) {
                p.fill(slider, theme.color("scrollbarSlider.background"));
            }
            p.region(track, Hit::TerminalAction(id, "sideways"), Pointer::Default);
        }
        if blinks {
            self.wake_in(std::time::Duration::from_millis(500 - (steady % 500) as u64));
        }
        self.terminals.link = link.map(|(cells, _, what)| (id, cells, what));
    }

    /// The command whose output is at the top, if its own line is not in sight any more.
    fn stuck_command(&self, screen: &Screen, count: usize) -> Option<Stuck> {
        if !self.config.bool("terminal.integrated.stickyScroll.enabled") {
            return None;
        }
        let top = screen.top();
        let ran = screen.marks.at(top)?;
        let ignored = self.config.get("terminal.integrated.stickyScroll.ignoredCommands").as_array();
        if ignored.into_iter().flatten().filter_map(|c| c.as_str()).any(|c| c.eq_ignore_ascii_case(ran.text.trim())) || top <= ran.prompt || screen.line_numbered(ran.line).is_none() {
            return None;
        }
        // Programs such as `less` do not fill another screen, but write at the bottom.
        let grid = screen.grid();
        if ran.end.is_none() && grid.display_offset() == 0 && grid.cursor.point.line.0 as usize + 1 == count {
            let row = &grid[grid.cursor.point.line];
            let text: String = (0..grid.columns().min(5)).map(|c| row[Column(c)].c).collect();
            let column = grid.cursor.point.column.0;
            if column == 1 && text.starts_with(':') || column == 5 && text == "(END)" {
                return None;
            }
        }
        let most = (self.config.number("terminal.integrated.stickyScroll.maxLineCount") as usize).min((count as f32 * 0.4).floor() as usize);
        let head = ran.head();
        let skipped = ran.end.map_or(0, |end| (top + 1).saturating_sub(end));
        let lines = head.min(most).checked_sub(skipped).filter(|l| *l > 0)?;
        let last = ran.end.map(|end| end.min(screen.number(grid.cursor.point.line)));
        let pushed = last.map_or(0, |last| (top + lines).saturating_sub(last)).min(lines);
        (pushed < lines).then_some(Stuck { from: ran.prompt + skipped, count: lines, cut: lines < head, pushed, line: ran.line })
    }

    /// The measure of the scrollbar of a terminal.
    pub fn terminal_bar(&self, id: u32) -> Option<Bar> {
        let terminal = self.terminals.get(id)?;
        let screen = terminal.screen();
        let (history, count) = (screen.grid().history_size(), screen.grid().screen_lines());
        let offset = screen.grid().display_offset();
        Some(Bar { content: (history + count) as f32 * terminal.cell.1, scroll: (history - offset) as f32 * terminal.cell.1, width: RULER })
    }
}

fn place_of(terminal: Option<&Terminal>, content: f32) -> f32 {
    terminal.map_or(0.0, |t| t.sideways / content)
}

/// Shows where one was brought to: a line at the left, and for a moment a frame around it.
#[allow(clippy::too_many_arguments)]
fn paint_flash(p: &mut Painter<Hit>, rect: Rect, grid: &Grid, (from, lines): (usize, usize), top: usize, count: usize, framed: bool, color: Color) {
    let (first, last) = (from.max(top), (from + lines).min(top + count));
    if first >= last {
        return;
    }
    let place = Rect::new(rect.x, grid.y((first - top) as f32), rect.w - RULER, (last - first) as f32 * grid.cell.1);
    p.fill(Rect { w: 5.0, ..place }, color);
    if framed {
        p.border(place, 0.0, 1.0, color);
    }
}

/// The mark of a command, and the color it has.
fn look_of(ran: &Ran) -> (&'static str, &'static str) {
    match (ran.end, ran.code) {
        (Some(_), Some(0)) => ("circle-filled", "terminalCommandDecoration.successBackground"),
        (Some(_), Some(_)) => ("error-small", "terminalCommandDecoration.errorBackground"),
        _ => ("circle", "terminalCommandDecoration.defaultBackground"),
    }
}

/// What the mark of a command says when the mouse is on it.
fn said_of(ran: &Ran) -> String {
    let ago = super::elapsed(crate::workbench::now_ms().saturating_sub(ran.at));
    let took = ran.took.map(super::lasted);
    let failed = ran.code.filter(|c| *c != 0);
    let what = match (took, failed) {
        (Some(took), Some(code)) => format!("Command executed {ago}, took {took} and failed (Exit Code {code})"),
        (Some(took), None) => format!("Command executed {ago} and took {took}"),
        (None, Some(code)) => format!("Command executed {ago} and failed (Exit Code {code})"),
        (None, None) => format!("Command executed {ago} now"),
    };
    format!("Show Command Actions\n\n{what}")
}
