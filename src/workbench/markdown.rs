//! Markdown: laid out once for a width, then painted anywhere. Hovers, descriptions of
//! extensions and the preview are made of it.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use super::groups::{Content, GroupId};
use super::{App, Area, Hit};
use crate::editor::DocumentId;
use crate::gfx::{Bitmap, Color, Font, Ink, Painter, Pointer, Rect, icons::codicon, reading_font, ui};
use crate::lang::Languages;
use crate::theme::{FontStyle, Theme};

#[derive(Debug, Clone, Default, PartialEq)]
struct Style {
    bold: bool,
    italic: bool,
    code: bool,
    strike: bool,
    link: Option<Rc<str>>,
}

#[derive(Debug, Clone, PartialEq)]
enum Span {
    Text(String, Style),
    Image { url: String, alt: String, link: Option<Rc<str>> },
    /// A codicon, written `$(name)`.
    Icon(char),
    Break,
}

#[derive(Debug, Clone, PartialEq)]
struct Entry {
    task: Option<bool>,
    blocks: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq)]
enum Block {
    Heading(u8, Vec<Span>),
    Paragraph(Vec<Span>),
    Code { language: String, text: String },
    List { first: Option<u64>, entries: Vec<Entry> },
    Quote(Vec<Block>),
    Table { align: Vec<Alignment>, rows: Vec<Vec<Vec<Span>>> },
    Rule,
}

/// A piece of the finished layout, measured from its top left corner.
#[derive(Clone)]
enum Piece {
    Text { x: f32, y: f32, height: f32, text: String, ink: Ink, link: Option<Rc<str>>, strike: bool, width: f32 },
    Fill { rect: Rect, color: Color, radius: f32 },
    Border { rect: Rect, color: Color, radius: f32 },
    Icon { x: f32, y: f32, height: f32, icon: char, color: Color },
    Image { rect: Rect, image: Rc<Bitmap>, link: Option<Rc<str>> },
}

/// What kind of page text is laid out for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// None: a small box, in the font of the interface.
    No,
    /// The preview of a file, and what extensions say of themselves.
    Preview,
    Extension,
}

/// Where and how text is laid out.
#[derive(Clone, Copy)]
pub struct Setting<'a> {
    pub theme: &'a Rc<Theme>,
    pub languages: &'a Languages,
    pub size: f32,
    /// Whether it is a whole page with air around things, in a font for reading.
    pub page: Page,
    pub images: &'a HashMap<String, Option<Rc<Bitmap>>>,
}

#[derive(Default)]
pub struct Rich {
    blocks: Vec<Block>,
    pieces: Vec<Piece>,
    laid_out: Option<(f32, f32, usize, usize)>,
    pub width: f32,
    pub height: f32,
    /// Images it wants and does not have.
    pub wanted: Vec<String>,
}

const CODE_TABS: &str = "    ";

impl Rich {
    pub fn new(text: &str) -> Rich {
        Rich { blocks: parse(text), ..Rich::default() }
    }

    /// Text without any markup.
    pub fn plain(text: &str) -> Rich {
        let mut spans = Vec::new();
        for (index, line) in text.lines().enumerate() {
            if index > 0 {
                spans.push(Span::Break);
            }
            spans.push(Span::Text(line.to_string(), Style::default()));
        }
        Rich { blocks: vec![Block::Paragraph(spans)], ..Rich::default() }
    }

    pub fn code(language: &str, text: &str) -> Rich {
        Rich { blocks: vec![Block::Code { language: language.into(), text: text.into() }], ..Rich::default() }
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// Lays everything out for a width, if that was not done for it before.
    pub fn layout<H>(&mut self, p: &Painter<H>, setting: Setting<'_>, width: f32) {
        let key = (width, setting.size, Rc::as_ptr(setting.theme) as usize, setting.images.values().filter(|i| i.is_some()).count());
        if self.laid_out == Some(key) {
            return;
        }
        self.laid_out = Some(key);
        let mut flow = Flow { p, setting, pieces: Vec::new(), y: 0.0, widest: 0.0, wanted: Vec::new() };
        flow.blocks(&self.blocks, 0.0, width, true);
        self.height = flow.y;
        self.width = flow.widest.min(width);
        self.wanted = flow.wanted;
        self.pieces = flow.pieces;
    }

    /// All that it says, without how it looks.
    pub fn text(&self) -> String {
        blocks_text(&self.blocks)
    }

    /// Where its last line ends, and how far down that begins.
    pub fn end(&self) -> (f32, f32) {
        self.pieces.iter().rev().find_map(|piece| if let Piece::Text { x, y, width, .. } = piece { Some((x + width, *y)) } else { None }).unwrap_or_default()
    }

    /// Paints it from `at` on. `link` is what a click on a link stands for.
    pub fn paint<H: Clone>(&self, p: &mut Painter<H>, at: (f32, f32), link: impl Fn(&str) -> H) {
        let clip = p.clip();
        let shows = |y: f32, height: f32| at.1 + y < clip.bottom() && at.1 + y + height > clip.y;
        for piece in &self.pieces {
            match piece {
                Piece::Text { x, y, height, text, ink, link: target, strike, width } if shows(*y, *height) => {
                    let place = Rect::new(at.0 + x, at.1 + y, *width + 1.0, *height);
                    p.text(place, text, *ink);
                    if *strike {
                        p.hline(place.x, (place.y + height / 2.0).round(), *width, ink.color);
                    }
                    if let Some(target) = target {
                        p.region_with(place, link(target), Pointer::Hand, Some(target.to_string()));
                    }
                }
                Piece::Fill { rect, color, radius } if shows(rect.y, rect.h) => p.rounded(Rect::new(at.0 + rect.x, at.1 + rect.y, rect.w, rect.h), *radius, *color),
                Piece::Border { rect, color, radius } if shows(rect.y, rect.h) => p.border(Rect::new(at.0 + rect.x, at.1 + rect.y, rect.w, rect.h), *radius, p.hairline(), *color),
                Piece::Icon { x, y, height, icon, color } if shows(*y, *height) => p.icon(Rect::new(at.0 + x, at.1 + y, 16.0, *height), *icon, 16.0, *color),
                Piece::Image { rect, image, link: target } if shows(rect.y, rect.h) => {
                    let place = Rect::new(at.0 + rect.x, at.1 + rect.y, rect.w, rect.h);
                    p.image(place, image);
                    if let Some(target) = target {
                        p.region_with(place, link(target), Pointer::Hand, Some(target.to_string()));
                    }
                }
                _ => {}
            }
        }
    }
}

fn spans_text(spans: &[Span]) -> String {
    let mut out = String::new();
    for span in spans {
        match span {
            Span::Text(text, _) => out.push_str(text),
            Span::Image { alt, .. } => out.push_str(alt),
            Span::Break => out.push('\n'),
            Span::Icon(_) => {}
        }
    }
    out
}

fn blocks_text(blocks: &[Block]) -> String {
    let parts: Vec<String> = blocks
        .iter()
        .map(|block| match block {
            Block::Heading(_, spans) | Block::Paragraph(spans) => spans_text(spans),
            Block::Code { text, .. } => text.trim_end().to_string(),
            Block::List { entries, .. } => entries.iter().map(|e| blocks_text(&e.blocks)).collect::<Vec<_>>().join("\n"),
            Block::Quote(blocks) => blocks_text(blocks),
            Block::Table { rows, .. } => rows.iter().map(|row| row.iter().map(|cell| spans_text(cell)).collect::<Vec<_>>().join("\t")).collect::<Vec<_>>().join("\n"),
            Block::Rule => String::new(),
        })
        .collect();
    parts.join("\n\n")
}

/// The bytes a line of code goes on at in a new row, when a row has so many columns: after a space
/// if there is one, and never at the very end.
fn code_breaks(row: &str, columns: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let (mut start, mut column) = (0, 0);
    let mut space = None;
    for (at, c) in row.char_indices() {
        if column >= columns && c != ' ' {
            start = space.filter(|s| *s > start).unwrap_or(at);
            out.push(start);
            column = row[start..at].chars().count();
        }
        column += 1;
        if c == ' ' {
            space = Some(at + 1);
        }
    }
    out
}

/// Places blocks one below the other.
struct Flow<'a, H> {
    p: &'a Painter<H>,
    setting: Setting<'a>,
    pieces: Vec<Piece>,
    y: f32,
    widest: f32,
    wanted: Vec<String>,
}

impl<H> Flow<'_, H> {
    fn color(&self, id: &str) -> Color {
        self.setting.theme.color(id)
    }

    fn page(&self) -> bool {
        self.setting.page != Page::No
    }

    fn font(&self, size: f32) -> Font {
        if self.page() { reading_font(size) } else { ui(size) }
    }

    /// How high a line of text is.
    fn line(&self, size: f32) -> f32 {
        (size * if self.page() { 1.5 } else { 1.4 }).round()
    }

    fn gap(&self) -> f32 {
        if self.page() { 16.0 } else { 8.0 }
    }

    fn blocks(&mut self, blocks: &[Block], x: f32, width: f32, spaced: bool) {
        for (index, block) in blocks.iter().enumerate() {
            if index > 0 && spaced {
                self.y += self.gap();
            }
            self.block(block, x, width);
        }
    }

    fn block(&mut self, block: &Block, x: f32, width: f32) {
        let size = self.setting.size;
        let page = self.page();
        let ink = self.color(if page { "editor.foreground" } else { "editorHoverWidget.foreground" });
        match block {
            Block::Paragraph(spans) => self.spans(spans, x, width, self.font(size), ink, self.line(size), Alignment::Left),
            Block::Heading(level, spans) => {
                let scale = if page { [2.0, 1.5, 1.25, 1.0, 0.875, 0.85][usize::from(*level).clamp(1, 6) - 1] } else { [1.25, 1.15, 1.05, 1.0, 1.0, 1.0][usize::from(*level).clamp(1, 6) - 1] };
                let size = size * scale;
                if page && self.y > 0.0 {
                    self.y += 8.0;
                }
                self.spans(spans, x, width, self.font(size).weight(cpui_render::FontWeight(600)), ink, (size * 1.3).round(), Alignment::Left);
                if page && *level <= 2 {
                    self.y += (size * 0.3).round();
                    let color = self.setting.theme.get("textSeparator.foreground").unwrap_or(ink.alpha(ink.a * 0.18));
                    self.pieces.push(Piece::Fill { rect: Rect::new(x, self.y, width, 1.0), color, radius: 0.0 });
                    self.y += 1.0;
                }
            }
            Block::Rule => {
                let color = self.setting.theme.get("editorHoverWidget.border").filter(|_| !page).unwrap_or(ink.alpha(ink.a * 0.18));
                self.pieces.push(Piece::Fill { rect: Rect::new(x, self.y, width, 1.0), color, radius: 0.0 });
                self.y += 1.0;
            }
            Block::Quote(blocks) => {
                let top = self.y;
                self.blocks(blocks, x + 14.0, width - 14.0, true);
                let color = self.color("textBlockQuote.border");
                self.pieces.push(Piece::Fill { rect: Rect::new(x, top, 4.0, self.y - top), color, radius: 0.0 });
            }
            Block::Code { language, text } => self.code(language, text, x, width),
            Block::List { first, entries } => {
                let indent = if page { 32.0 } else { 20.0 };
                for (index, entry) in entries.iter().enumerate() {
                    if index > 0 {
                        self.y += 2.0;
                    }
                    let top = self.y;
                    let line = self.line(size);
                    let mark = match (entry.task, first) {
                        (Some(done), _) => {
                            let icon = codicon(if done { "check" } else { "circle-large" });
                            if done {
                                self.pieces.push(Piece::Icon { x: x + indent - 20.0, y: top, height: line, icon, color: ink });
                            }
                            self.pieces.push(Piece::Border { rect: Rect::new(x + indent - 19.0, top + (line - 13.0) / 2.0, 13.0, 13.0), color: self.color("checkbox.border"), radius: 3.0 });
                            String::new()
                        }
                        (None, Some(first)) => format!("{}.", first + index as u64),
                        (None, None) => "•".into(),
                    };
                    if !mark.is_empty() {
                        let font = self.font(size);
                        let wide = self.p.measure(&mark, font);
                        self.pieces.push(Piece::Text { x: x + indent - 6.0 - wide, y: top, height: line, text: mark, ink: Ink { font, color: ink }, link: None, strike: false, width: wide });
                    }
                    // Entries of a tight list lie close together.
                    self.blocks(&entry.blocks, x + indent, width - indent, true);
                    self.y = self.y.max(top + line);
                }
            }
            Block::Table { align, rows } => self.table(align, rows, x, width, ink),
        }
    }

    fn code(&mut self, language: &str, text: &str, x: f32, width: f32) {
        let page = self.page();
        let font = if page { ui(self.setting.size * 0.95) } else { crate::gfx::editor_font(self.setting.size) };
        let line = (font.size * 1.4).round();
        let pad = if page { (16.0, 12.0) } else { (0.0, 0.0) };
        let ink = self.color(if page { "editor.foreground" } else { "editorHoverWidget.foreground" });
        let top = self.y;
        let rows: Vec<&str> = text.trim_end_matches('\n').split('\n').collect();
        if page {
            let color = self.setting.theme.get("textCodeBlock.background").unwrap_or(ink.alpha(0.08));
            self.pieces.push(Piece::Fill { rect: Rect::new(x, top, width, rows.len() as f32 * line + pad.1 * 2.0), color, radius: 3.0 });
        }
        self.y += pad.1;
        let languages = self.setting.languages;
        let id = languages.by_name(language).map(|l| l.id.clone()).unwrap_or_else(|| language.to_string());
        let mut tokenizer = languages.grammar(&id).map(|g| crate::lang::tokenizer::Tokenizer::new(g, self.setting.theme.clone()));
        let mut state = tokenizer.as_ref().map(|t| t.start());
        for (index, row) in rows.iter().enumerate() {
            let row = row.replace('\t', CODE_TABS);
            let mut parts: Vec<(std::ops::Range<usize>, Color, bool, bool)> = Vec::new();
            if let (Some(tokenizer), Some(at)) = (&mut tokenizer, &mut state) {
                let (tokens, next) = tokenizer.line(&row, index == 0, at);
                *at = next;
                let mut from = 0;
                for token in tokens {
                    let style = token.font();
                    parts.push((from..token.end.min(row.len()), token.style.foreground.unwrap_or(ink), style.has(FontStyle::BOLD), style.has(FontStyle::ITALIC)));
                    from = token.end.min(row.len());
                }
            } else {
                parts.push((0..row.len(), ink, false, false));
            }
            // Long lines are broken between words.
            let cell = self.p.measure("0", font);
            let columns = ((width - pad.0 * 2.0) / cell + 0.01).floor().max(8.0) as usize;
            let mut breaks = code_breaks(&row, columns).into_iter().peekable();
            let mut column = 0;
            for (range, color, bold, italic) in parts {
                let mut from = range.start;
                let mut rest = &row[range];
                while !rest.is_empty() {
                    let cut = breaks.peek().filter(|b| **b - from <= rest.len()).map(|b| b - from);
                    let (now, later) = rest.split_at(cut.unwrap_or(rest.len()));
                    from += now.len();
                    let mut look = font;
                    if bold {
                        look = look.bold();
                    }
                    if italic {
                        look = look.italic();
                    }
                    let wide = self.p.measure(now, font);
                    let left = x + pad.0 + column as f32 * cell;
                    if !now.trim().is_empty() {
                        self.pieces.push(Piece::Text { x: left, y: self.y, height: line, text: now.to_string(), ink: Ink { font: look, color }, link: None, strike: false, width: wide });
                    }
                    self.widest = self.widest.max(left + wide + pad.0);
                    column += now.chars().count();
                    rest = later;
                    if cut.is_some() {
                        breaks.next();
                        column = 0;
                        self.y += line;
                    }
                }
            }
            self.y += line;
        }
        self.y += pad.1;
    }

    fn table(&mut self, align: &[Alignment], rows: &[Vec<Vec<Span>>], x: f32, width: f32, ink: Color) {
        let size = self.setting.size;
        let font = self.font(size);
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        if columns == 0 {
            return;
        }
        // Columns are as wide as what is in them, as far as there is room.
        let mut widths = vec![0.0f32; columns];
        for row in rows {
            for (at, cell) in row.iter().enumerate() {
                let wide: f32 = cell.iter().map(|s| if let Span::Text(text, _) = s { self.p.measure(text, font) } else { 16.0 }).sum();
                widths[at] = widths[at].max(wide + 26.0);
            }
        }
        let whole: f32 = widths.iter().sum();
        if whole > width {
            widths.iter_mut().for_each(|w| *w *= width / whole);
        }
        let border = ink.alpha(ink.a * 0.2);
        for (number, row) in rows.iter().enumerate() {
            let top = self.y;
            let mut bottom = top;
            let mut left = x;
            for (at, cell) in row.iter().enumerate() {
                self.y = top + 6.0;
                let look = if number == 0 { font.bold() } else { font };
                self.spans(cell, left + 13.0, widths[at] - 26.0 + 1.0, look, ink, (size * 1.5).round(), align.get(at).copied().unwrap_or(Alignment::Left));
                bottom = bottom.max(self.y + 6.0);
                left += widths[at];
            }
            self.pieces.push(Piece::Fill { rect: Rect::new(x, bottom, left - x, 1.0), color: if number == 0 { ink.alpha(ink.a * 0.5) } else { border }, radius: 0.0 });
            self.widest = self.widest.max(left);
            self.y = bottom + 1.0;
        }
    }

    /// Fills lines with words.
    #[allow(clippy::too_many_arguments)]
    fn spans(&mut self, spans: &[Span], x: f32, width: f32, font: Font, ink: Color, line: f32, align: Alignment) {
        let mut at = x;
        let mut height = line;
        let mut row: Vec<Piece> = Vec::new();
        let theme = self.setting.theme;
        let link_color = theme.color("textLink.foreground");
        // Beside code, what is code stands out less than in a page.
        let page = self.page();
        let (code_color, code_back) = if page { (theme.get("textPreformat.foreground").unwrap_or(ink), theme.get("textPreformat.background").unwrap_or(ink.alpha(0.1))) } else { (ink, theme.color("textCodeBlock.background")) };
        let around = if page { 2.0 } else { 0.4 * font.size };
        macro_rules! finish {
            ($last:expr) => {{
                let used = at - x;
                let shift = match align {
                    Alignment::Center => (width - used) / 2.0,
                    Alignment::Right => width - used,
                    _ => 0.0,
                }
                .max(0.0);
                for mut piece in row.drain(..) {
                    match &mut piece {
                        Piece::Text { x, height: h, .. } | Piece::Icon { x, height: h, .. } => {
                            *x += shift;
                            *h = height;
                        }
                        Piece::Fill { rect, .. } | Piece::Border { rect, .. } => {
                            rect.x += shift;
                            rect.y += (height - line) / 2.0;
                        }
                        Piece::Image { rect, .. } => {
                            rect.x += shift;
                            rect.y += height - rect.h - (line - font.size) / 2.0 * f32::from(height > rect.h + 1.0);
                        }
                    }
                    self.pieces.push(piece);
                }
                self.widest = self.widest.max(at + shift);
                self.y += height;
                at = x;
                height = line;
                let _ = $last;
            }};
        }
        for span in spans {
            match span {
                Span::Break => finish!(false),
                Span::Icon(icon) => {
                    if at + 18.0 > x + width && at > x {
                        finish!(false);
                    }
                    row.push(Piece::Icon { x: at, y: self.y, height: line, icon: *icon, color: ink });
                    at += 18.0;
                }
                Span::Image { url, alt, link } => match self.setting.images.get(url) {
                    Some(Some(image)) => {
                        let scale = (width / image.width.max(1) as f32).min(1.0);
                        let (w, h) = (image.width as f32 * scale, image.height as f32 * scale);
                        if at + w > x + width + 0.5 && at > x {
                            finish!(false);
                        }
                        row.push(Piece::Image { rect: Rect::new(at, self.y, w, h), image: image.clone(), link: link.clone() });
                        height = height.max(h);
                        at += w + 4.0;
                    }
                    other => {
                        if other.is_none() && !self.wanted.contains(url) {
                            self.wanted.push(url.clone());
                        }
                        if !alt.is_empty() {
                            let look = font.italic();
                            let text = if self.p.measure(alt, look) > width { alt.chars().take(40).collect() } else { alt.clone() };
                            let wide = self.p.measure(&text, look);
                            if at + wide > x + width && at > x {
                                finish!(false);
                            }
                            let color = if link.is_some() { link_color } else { ink.alpha(ink.a * 0.7) };
                            row.push(Piece::Text { x: at, y: self.y, height: line, text, ink: Ink { font: look, color }, link: link.clone(), strike: false, width: wide });
                            at += wide + 6.0;
                        }
                    }
                },
                Span::Text(text, style) => {
                    let mut look = if style.code { ui(font.size * if self.page() { 0.95 } else { 1.0 }) } else { font };
                    if style.bold {
                        look = look.bold();
                    }
                    if style.italic {
                        look = look.italic();
                    }
                    let color = if style.link.is_some() { link_color } else if style.code { code_color } else { ink };
                    let mut words = text.split_inclusive(' ').peekable();
                    let mut run = String::new();
                    let beside = if style.code && !page { around } else { 0.0 };
                    if beside > 0.0 && at > x && at + self.p.measure(text, look) + 2.0 * beside > x + width {
                        finish!(false);
                    }
                    at += beside;
                    let mut from = at;
                    while let Some(word) = words.next() {
                        let mut word = word;
                        loop {
                            let wide = self.p.measure(word.trim_end(), look);
                            if at + wide <= x + width + 0.5 {
                                break;
                            }
                            // It does not fit any more: what there is so far makes a line.
                            if !run.is_empty() {
                                let wide = self.p.measure(&run, look);
                                push(&mut row, std::mem::take(&mut run), from, self.y, line, look, color, style, wide, (code_back, around));
                                at = from + wide;
                            }
                            if at > x {
                                finish!(false);
                                from = at;
                                continue;
                            }
                            // A word longer than a line is cut.
                            let cut = word.char_indices().take_while(|(i, _)| self.p.measure(&word[..*i], look) <= width - look.size).last().map_or(word.len(), |(i, c)| i + c.len_utf8());
                            let (now, later) = word.split_at(cut.max(1).min(word.len()));
                            if later.is_empty() {
                                break;
                            }
                            let wide = self.p.measure(now, look);
                            push(&mut row, now.to_string(), at, self.y, line, look, color, style, wide, (code_back, around));
                            at += wide;
                            finish!(false);
                            from = at;
                            word = later;
                        }
                        // Lines do not begin with a space.
                        let word = if at == x && !style.code { word.trim_start() } else { word };
                        run.push_str(word);
                        at = from + self.p.measure(&run, look);
                        if words.peek().is_none() {
                            let wide = self.p.measure(&run, look);
                            push(&mut row, std::mem::take(&mut run), from, self.y, line, look, color, style, wide, (code_back, around));
                            at = from + wide + beside;
                        }
                    }
                }
            }
        }
        if !row.is_empty() || spans.is_empty() {
            finish!(true);
        }
        let _ = (at, height);
    }
}

#[allow(clippy::too_many_arguments)]
fn push(row: &mut Vec<Piece>, text: String, x: f32, y: f32, line: f32, font: Font, color: Color, style: &Style, width: f32, (back, around): (Color, f32)) {
    if text.is_empty() {
        return;
    }
    if style.code {
        let height = if around > 2.0 { line - 3.0 } else { (font.size * 1.35).round() };
        row.push(Piece::Fill { rect: Rect::new(x - around, y + ((line - height) / 2.0).round(), width + 2.0 * around, height), color: back, radius: 3.0 });
    }
    row.push(Piece::Text { x, y, height: line, text, ink: Ink { font, color }, link: style.link.clone(), strike: style.strike, width });
}

// Parsing.

/// Finds `$(icon)` in text, which VS Code allows in hovers and descriptions.
fn with_icons(text: &str, style: &Style, out: &mut Vec<Span>) {
    let mut rest = text;
    while let Some(at) = rest.find("$(") {
        let Some(end) = rest[at..].find(')') else { break };
        let name = rest[at + 2..at + end].split('~').next().unwrap_or_default();
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
            break;
        }
        if at > 0 {
            out.push(Span::Text(rest[..at].to_string(), style.clone()));
        }
        out.push(Span::Icon(codicon(name)));
        rest = &rest[at + end + 1..];
    }
    if !rest.is_empty() {
        out.push(Span::Text(rest.to_string(), style.clone()));
    }
}

fn attribute<'t>(tag: &'t str, name: &str) -> Option<&'t str> {
    let lower = tag.to_ascii_lowercase();
    let at = lower.match_indices(name).map(|(at, _)| at).find(|at| lower[..*at].ends_with([' ', '\n', '\t']) && lower[at + name.len()..].trim_start().starts_with('='))?;
    let rest = tag[at + name.len()..].trim_start().strip_prefix('=')?.trim_start();
    match rest.chars().next()? {
        quote @ ('"' | '\'') => rest[1..].split(quote).next(),
        _ => rest.split([' ', '>', '\n']).next(),
    }
}

/// Reads the little HTML that Markdown files contain: images, links, breaks and text.
fn html(text: &str, style: &mut Style, out: &mut Vec<Span>) {
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        plain_html(&rest[..at], style, out);
        if rest[at..].starts_with("<!--") {
            rest = rest[at..].find("-->").map_or("", |end| &rest[at + end + 3..]);
            continue;
        }
        let Some(end) = rest[at..].find('>') else {
            rest = "";
            break;
        };
        let tag = &rest[at + 1..at + end];
        let name = tag.trim_start_matches('/').split([' ', '/', '\n']).next().unwrap_or_default().to_ascii_lowercase();
        match (name.as_str(), tag.starts_with('/')) {
            ("img", _) => {
                if let Some(url) = attribute(tag, "src") {
                    out.push(Span::Image { url: url.to_string(), alt: attribute(tag, "alt").unwrap_or_default().to_string(), link: style.link.clone() });
                }
            }
            ("br", _) => out.push(Span::Break),
            ("a", false) => style.link = attribute(tag, "href").map(Rc::from),
            ("a", true) => style.link = None,
            ("b" | "strong", closing) => style.bold = !closing,
            ("i" | "em", closing) => style.italic = !closing,
            ("code" | "kbd", closing) => style.code = !closing,
            ("h1" | "h2" | "h3" | "h4", closing) => style.bold = !closing,
            ("li", false) => out.extend([Span::Break, Span::Text("• ".into(), Style::default())]),
            ("tr" | "p" | "div", true) if !out.is_empty() => out.push(Span::Break),
            ("td" | "th", true) => out.push(Span::Text("  ".into(), Style::default())),
            _ => {}
        }
        rest = &rest[at + end + 1..];
    }
    plain_html(rest, style, out);
}

fn plain_html(text: &str, style: &Style, out: &mut Vec<Span>) {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return;
    }
    let text = words.join(" ").replace("&nbsp;", " ").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'");
    out.push(Span::Text(text, style.clone()));
}

fn parse(text: &str) -> Vec<Block> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    // Front matter is no text.
    let text = match text.strip_prefix("---\n").and_then(|rest| rest.find("\n---\n").map(|end| &rest[end + 5..])) {
        Some(rest) => rest,
        None => text,
    };
    let mut events = Parser::new_ext(text, options);
    let mut out = Vec::new();
    while let Some(event) = events.next() {
        take(event, &mut events, &mut out);
    }
    out
}

fn take<'t>(event: Event<'t>, events: &mut Parser<'t>, out: &mut Vec<Block>) {
    match event {
        Event::Start(Tag::Paragraph) => {
            let spans = inline(events, |end| matches!(end, TagEnd::Paragraph));
            if !spans.is_empty() {
                out.push(Block::Paragraph(spans));
            }
        }
        Event::Start(Tag::Heading { level, .. }) => {
            let level = match level {
                HeadingLevel::H1 => 1,
                HeadingLevel::H2 => 2,
                HeadingLevel::H3 => 3,
                HeadingLevel::H4 => 4,
                HeadingLevel::H5 => 5,
                HeadingLevel::H6 => 6,
            };
            out.push(Block::Heading(level, inline(events, |end| matches!(end, TagEnd::Heading(_)))));
        }
        Event::Start(Tag::CodeBlock(kind)) => {
            let language = match kind {
                CodeBlockKind::Fenced(info) => info.split([' ', ',', '{']).next().unwrap_or_default().to_string(),
                CodeBlockKind::Indented => String::new(),
            };
            let mut text = String::new();
            for event in events.by_ref() {
                match event {
                    Event::Text(part) => text.push_str(&part),
                    Event::End(TagEnd::CodeBlock) => break,
                    _ => {}
                }
            }
            out.push(Block::Code { language, text });
        }
        Event::Start(Tag::BlockQuote(_)) => {
            let mut blocks = Vec::new();
            within(events, &mut blocks, |end| matches!(end, TagEnd::BlockQuote(_)));
            out.push(Block::Quote(blocks));
        }
        Event::Start(Tag::List(first)) => {
            let mut entries = Vec::new();
            while let Some(event) = events.next() {
                match event {
                    Event::Start(Tag::Item) => entries.push(entry(events)),
                    Event::End(TagEnd::List(_)) => break,
                    _ => {}
                }
            }
            out.push(Block::List { first, entries });
        }
        Event::Start(Tag::Table(align)) => {
            let mut rows = Vec::new();
            while let Some(event) = events.next() {
                match event {
                    Event::Start(Tag::TableHead | Tag::TableRow) => rows.push(Vec::new()),
                    Event::Start(Tag::TableCell) => {
                        let cell = inline(events, |end| matches!(end, TagEnd::TableCell));
                        if let Some(row) = rows.last_mut() {
                            row.push(cell);
                        }
                    }
                    Event::End(TagEnd::Table) => break,
                    _ => {}
                }
            }
            out.push(Block::Table { align, rows });
        }
        Event::Start(Tag::HtmlBlock) => {
            let mut text = String::new();
            for event in events.by_ref() {
                match event {
                    Event::Html(part) | Event::Text(part) => text.push_str(&part),
                    Event::End(TagEnd::HtmlBlock) => break,
                    _ => {}
                }
            }
            let mut spans = Vec::new();
            html(&text, &mut Style::default(), &mut spans);
            while spans.last() == Some(&Span::Break) {
                spans.pop();
            }
            if !spans.is_empty() {
                out.push(Block::Paragraph(spans));
            }
        }
        Event::Rule => out.push(Block::Rule),
        _ => {}
    }
}

/// Blocks up to the end of what they are in.
fn within<'t>(events: &mut Parser<'t>, out: &mut Vec<Block>, ends: impl Fn(&TagEnd) -> bool) {
    while let Some(event) = events.next() {
        match event {
            Event::End(end) if ends(&end) => break,
            event => take(event, events, out),
        }
    }
}

fn entry(events: &mut Parser<'_>) -> Entry {
    let mut out = Entry { task: None, blocks: Vec::new() };
    // The text of a tight list stands in the entry itself.
    let mut spans = Vec::new();
    let mut style = Style::default();
    while let Some(event) = events.next() {
        match event {
            Event::End(TagEnd::Item) => break,
            Event::TaskListMarker(done) => out.task = Some(done),
            Event::Start(Tag::Paragraph | Tag::Heading { .. } | Tag::CodeBlock(_) | Tag::BlockQuote(_) | Tag::List(_) | Tag::Table(_) | Tag::HtmlBlock) | Event::Rule => {
                if !spans.is_empty() {
                    out.blocks.push(Block::Paragraph(std::mem::take(&mut spans)));
                }
                take(event, events, &mut out.blocks);
            }
            event => inline_event(event, &mut style, &mut spans),
        }
    }
    if !spans.is_empty() {
        out.blocks.push(Block::Paragraph(spans));
    }
    out
}

fn inline(events: &mut Parser<'_>, ends: impl Fn(&TagEnd) -> bool) -> Vec<Span> {
    let mut out = Vec::new();
    let mut style = Style::default();
    for event in events.by_ref() {
        match event {
            Event::End(end) if ends(&end) => break,
            event => inline_event(event, &mut style, &mut out),
        }
    }
    out
}

fn inline_event(event: Event<'_>, style: &mut Style, out: &mut Vec<Span>) {
    match event {
        Event::Text(text) => match out.last_mut() {
            // The text of an image is what stands in for it.
            Some(Span::Image { alt, .. }) if alt == "\0" => *alt = text.to_string(),
            _ => with_icons(&text, style, out),
        },
        Event::Code(text) => out.push(Span::Text(text.to_string(), Style { code: true, ..style.clone() })),
        Event::SoftBreak => out.push(Span::Text(" ".into(), style.clone())),
        Event::HardBreak => out.push(Span::Break),
        Event::Start(Tag::Strong) => style.bold = true,
        Event::End(TagEnd::Strong) => style.bold = false,
        Event::Start(Tag::Emphasis) => style.italic = true,
        Event::End(TagEnd::Emphasis) => style.italic = false,
        Event::Start(Tag::Strikethrough) => style.strike = true,
        Event::End(TagEnd::Strikethrough) => style.strike = false,
        Event::Start(Tag::Link { dest_url, .. }) => style.link = Some(Rc::from(&*dest_url)),
        Event::End(TagEnd::Link) => style.link = None,
        Event::Start(Tag::Image { dest_url, .. }) => out.push(Span::Image { url: dest_url.to_string(), alt: "\0".into(), link: style.link.clone() }),
        Event::End(TagEnd::Image) => {
            if let Some(Span::Image { alt, .. }) = out.last_mut().filter(|s| matches!(s, Span::Image { alt, .. } if alt == "\0")) {
                alt.clear();
            }
        }
        Event::InlineHtml(text) => html(&text, style, out),
        _ => {}
    }
}

/// The widest an image in a page is kept.
pub const PAGE_IMAGE: u32 = 1200;
/// The same for icons in lists.
pub const ICON_IMAGE: u32 = 128;

// The preview.

pub struct Preview {
    pub document: DocumentId,
    rich: Rich,
    version: Option<u64>,
    scroll: f32,
    shown: f32,
}

impl App {
    /// Opens a preview of the active document, in its place or beside it.
    pub fn show_preview(&mut self, beside: bool) {
        let Some((_, document)) = self.active() else { return };
        let id = document.id;
        let open = self.groups.iter().find_map(|g| g.tabs.iter().position(|t| matches!(&t.content, Content::Markdown(p) if p.document == id)).map(|at| (g.id, at)));
        if let Some((group, at)) = open {
            self.activate_group(group);
            self.group_mut().activate(at);
            return self.focus_editor();
        }
        let preview = Preview { document: id, rich: Rich::default(), version: None, scroll: 0.0, shown: 0.0 };
        self.open_content(Content::Markdown(Box::new(preview)), &super::documents::Show { beside, ..Default::default() });
    }

    pub fn paint_markdown(&mut self, p: &mut Painter<Hit>, id: GroupId, body: Rect, preview: &mut Preview) {
        p.fill(body, self.color("editor.background"));
        p.region(body, Hit::Page(id, usize::MAX), Pointer::Default);
        let Some(document) = self.documents.get(&preview.document) else { return };
        if preview.version != Some(document.buffer.version) {
            preview.version = Some(document.buffer.version);
            preview.rich = Rich::new(&document.buffer.plain());
        }
        let folder = document.path().and_then(|p| p.parent()).map(|p| p.display().to_string());
        let width = (body.w - 52.0).clamp(80.0, 980.0);
        let theme = self.theme.clone();
        preview.rich.layout(p, Setting { theme: &theme, languages: &self.languages, size: 14.0, page: Page::Preview, images: &self.images }, width);
        self.want_images(&preview.rich.wanted.clone(), folder.as_deref(), PAGE_IMAGE);
        preview.shown = body.h;
        preview.scroll = preview.scroll.clamp(0.0, (preview.rich.height + 60.0 - body.h).max(0.0));
        p.clipped(body, |p| preview.rich.paint(p, (body.x + 26.0, body.y + 20.0 - preview.scroll), |url| Hit::Link(Rc::from(url))));
        let state = self.bar_state(body, &Area::Page(id));
        let bar = super::list::Bar { content: preview.rich.height + 60.0, scroll: preview.scroll, width: 14.0 };
        super::list::scrollbar(p, body, &theme, bar, state, Hit::Scrollbar(Area::Page(id)));
    }

    /// Fetches images that are to be shown, each once.
    pub fn want_images(&mut self, urls: &[String], base: Option<&str>, most: u32) {
        for url in urls {
            if self.images.contains_key(url) {
                continue;
            }
            self.images.insert(url.clone(), None);
            let address = if url.starts_with("http://") || url.starts_with("https://") {
                url.clone()
            } else {
                match base {
                    Some(base) if base.starts_with("http") => format!("{}/{}", base.trim_end_matches('/'), url.trim_start_matches("./")),
                    Some(base) => std::path::Path::new(base).join(url).display().to_string(),
                    None => continue,
                }
            };
            let (key, files) = (url.clone(), self.files.clone());
            self.spawn(
                move || {
                    let bytes = if address.starts_with("http") { crate::web::get(&address, Duration::from_secs(15), 8 << 20).ok()? } else { files.read(std::path::Path::new(&address)).ok()? };
                    super::image::decode(&bytes, most)
                },
                move |app, image| {
                    if let Some(image) = image {
                        app.images.insert(key, Some(Rc::new(image)));
                    }
                },
            );
        }
    }

    /// Lets go of the images of pages that were closed. Pages that are open ask for theirs again.
    pub fn forget_images(&mut self) {
        self.images.retain(|_, image| image.as_ref().is_some_and(|i| i.width <= ICON_IMAGE));
        crate::release_memory();
    }

    /// Follows a link in a page.
    pub fn follow(&mut self, url: &str) {
        if let Some(command) = url.strip_prefix("command:") {
            let id = command.split('?').next().unwrap_or(command).to_string();
            return self.run(&id);
        }
        if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:") {
            return self.open_url(url);
        }
        // Anything else is a file, seen from the one the link is in.
        let path = url.strip_prefix("file://").unwrap_or(url).split('#').next().unwrap_or_default();
        if path.is_empty() {
            return;
        }
        let folder = match self.group().tab().map(|t| &t.content) {
            Some(Content::Markdown(preview)) => self.documents.get(&preview.document).and_then(|d| d.path()?.parent().map(|p| p.to_path_buf())),
            _ => self.active_path().and_then(|p| p.parent().map(|p| p.to_path_buf())),
        };
        let path = folder.unwrap_or_else(|| self.root()).join(path);
        self.open(&path, super::documents::Show::default());
    }
}

impl Preview {
    pub fn scroll_by(&mut self, by: f32) {
        self.scroll = (self.scroll + by).max(0.0);
    }

    pub fn bar(&self) -> super::list::Bar {
        super::list::Bar { content: self.rich.height + 60.0, scroll: self.scroll, width: 14.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_is_broken_between_words() {
        let broken = |row: &str, columns: usize| {
            let mut from = 0;
            let mut out: Vec<&str> = code_breaks(row, columns).into_iter().map(|at| std::mem::replace(&mut from, at)..at).map(|r| &row[r]).collect();
            out.push(&row[from..]);
            out.join("|")
        };
        assert_eq!(broken("let a = 1;", 10), "let a = 1;");
        assert_eq!(broken("one two three", 8), "one two |three");
        assert_eq!(broken("one two  three", 7), "one two  |three", "spaces hang over the edge");
        assert_eq!(broken("a abcdefghij k", 6), "a |abcdef|ghij k");
        assert_eq!(broken("ééé ööö", 4), "ééé |ööö");
    }

    fn texts(blocks: &[Block]) -> String {
        fn spans(spans: &[Span]) -> String {
            spans
                .iter()
                .map(|s| match s {
                    Span::Text(text, style) => {
                        let mut text = text.clone();
                        if style.code {
                            text = format!("`{text}`");
                        }
                        if style.bold {
                            text = format!("**{text}**");
                        }
                        if let Some(link) = &style.link {
                            text = format!("[{text}]({link})");
                        }
                        text
                    }
                    Span::Image { url, alt, .. } => format!("!{alt}:{url}"),
                    Span::Icon(_) => "$".into(),
                    Span::Break => "/".into(),
                })
                .collect()
        }
        blocks
            .iter()
            .map(|b| match b {
                Block::Heading(n, s) => format!("h{n}({})", spans(s)),
                Block::Paragraph(s) => format!("p({})", spans(s)),
                Block::Code { language, text } => format!("code[{language}]({})", text.trim_end()),
                Block::List { first, entries } => format!("list{}({})", first.map_or(String::new(), |f| f.to_string()), entries.iter().map(|e| format!("{}{}", e.task.map_or("", |t| if t { "x " } else { "- " }), texts(&e.blocks))).collect::<Vec<_>>().join(";")),
                Block::Quote(b) => format!("quote({})", texts(b)),
                Block::Table { rows, .. } => format!("table({})", rows.iter().map(|r| r.iter().map(|c| spans(c)).collect::<Vec<_>>().join("|")).collect::<Vec<_>>().join(";")),
                Block::Rule => "rule".into(),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn markdown_is_read() {
        let read = |text: &str| texts(&parse(text));
        assert_eq!(read("# A *b*\n\ntext `c` **d** [e](f)"), "h1(A b) p(text `c` **d** [e](f))");
        assert_eq!(read("- a\n- b\n  1. c\n\n---\n> q"), "list(p(a);p(b) list1(p(c))) rule quote(p(q))");
        assert_eq!(read("- [x] done\n- [ ] not"), "list(x p(done);- p(not))");
        assert_eq!(read("```rust\nfn a() {}\n```"), "code[rust](fn a() {})");
        assert_eq!(read("|a|b|\n|-|-|\n|1|2|"), "table(a|b;1|2)");
        assert_eq!(read("$(check) ok ![alt](x.png)"), "p($ ok !alt:x.png)");
        assert_eq!(read("<p align=\"center\"><a href=\"u\"><img src='i.png' alt=\"A\"></a><br>hi <b>x</b></p>\n"), "p(!A:i.png/hi**x**)");
        assert_eq!(read("---\ntitle: x\n---\n\ntext"), "p(text)");
    }
}
