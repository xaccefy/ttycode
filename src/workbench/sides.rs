//! Paints comparisons: both texts, what differs in them, the bars for lines that are left out, and
//! the buttons beside changes.

use std::ops::Range;

use super::diff::{BAR, Compared, Deed, DiffView, Marks, Region};
use super::groups::GroupId;
use super::list::BarState;
use super::{App, Area, Hit, code};
use crate::editor::Document;
use crate::editor::view::{Metrics, View};
use crate::gfx::{Color, Ink, Painter, Pointer, Rect, icons::codicon};
use crate::text::Position;
use crate::text::diff::Hunk;
use crate::theme::Theme;

/// The room for the buttons beside changes, and the strip that shows where all of them are.
const GUTTER: f32 = 35.0;
const OVERVIEW: f32 = 30.0;

/// Where a comparison is shown, and how.
#[derive(Clone, Copy)]
pub struct Look {
    pub group: GroupId,
    /// Which file of several.
    pub file: usize,
    /// One of several files: without scrollbars and the strip at the end, and with other columns.
    pub among: bool,
}

impl Look {
    fn hit(&self, deed: Deed) -> Hit {
        Hit::Diff(self.group, self.file, deed)
    }
}

/// Where the parts of a comparison are.
struct Parts {
    beside: bool,
    /// The older text, or in one column the numbers its lines had.
    old: Rect,
    new: Rect,
    /// The buttons.
    gutter: Rect,
    strip: Rect,
}

/// How wide the numbers of a text are.
pub fn numbers_width<H>(p: &Painter<H>, document: &Document, config: &crate::config::Config, among: bool) -> f32 {
    let size = (config.number("editor.fontSize") as f32).clamp(6.0, 100.0);
    let cell = p.metrics(crate::gfx::editor_font(size)).cell + config.number("editor.letterSpacing") as f32;
    if config.str("editor.lineNumbers") == "off" { 0.0 } else { ((document.buffer.line_count().max(1).ilog10() as f32 + 1.0).max(code::least_digits(among)) * cell).round() }
}

/// The row that the first line of a difference is in, the free ones above it left out.
fn row_after(view: &View, new: &Document, hunk: &Hunk) -> usize {
    if hunk.new.start < new.buffer.line_count() { view.map.row_of(Position::new(hunk.new.start, 0)) } else { view.map.row_count() }
}

/// Draws lines that are gone in the rows kept free above those that took their place.
#[allow(clippy::too_many_arguments)]
pub fn paint_gone(p: &mut Painter<Hit>, place: Rect, geometry: &code::Geometry, view: &View, old: &mut Document, new: &Document, hunks: &[Hunk], context: &code::Context<'_>, signs: bool) {
    let back = context.back.map_or(context.theme.color("editor.background"), |b| b.0);
    let color = context.theme.color("diffEditor.removedLineBackground");
    let margin = context.theme.get("diffEditorGutter.removedLineBackground");
    for hunk in hunks.iter().filter(|h| !h.old.is_empty()) {
        let below = row_after(view, new, hunk);
        for (index, line) in hunk.old.clone().enumerate() {
            let y = geometry.row_y(view, below - hunk.old.len() + index);
            if y + geometry.line_height < place.y || y > place.bottom() {
                continue;
            }
            old.highlight(line + 1, std::time::Duration::from_millis(8));
            p.clipped(place, |p| {
                let row = Rect::new(geometry.text_x, y, place.right() - geometry.text_x, geometry.line_height);
                p.fill(row, back);
                p.fill(row, color);
                if let Some(margin) = margin {
                    p.fill(Rect::new(place.x, y, geometry.text_x - place.x, geometry.line_height), margin);
                }
                p.clipped(row, |p| code::paint_line(p, old, line, y, context, geometry));
                if signs {
                    sign(p, geometry, y, "remove", context.theme);
                }
            });
        }
    }
}

/// Writes the numbers that lines had before in a column beside them.
#[allow(clippy::too_many_arguments)]
pub fn paint_old_numbers(p: &mut Painter<Hit>, column: Rect, geometry: &code::Geometry, view: &View, old: &Document, new: &Document, hunks: &[Hunk], theme: &Theme, back: Color) {
    p.fill(column, back);
    let font = crate::gfx::editor_font(geometry.font_size);
    let plain = theme.color("editorLineNumber.foreground");
    let count = old.buffer.line_count();
    // The empty line after the last line break is hardly a line.
    let last = (count > 1 && old.buffer.line_len(count - 1) == 0).then(|| theme.get("editorLineNumber.dimmedForeground").unwrap_or(plain.alpha(plain.a * 0.4)));
    let write = |p: &mut Painter<Hit>, row: usize, line: usize| {
        let y = geometry.row_y(view, row);
        let label = (line + 1).to_string();
        let baseline = p.baseline(y, geometry.line_height, font);
        let color = last.filter(|_| line + 1 == count).unwrap_or(plain);
        p.cells((column.right() - label.len() as f32 * geometry.cell, baseline), geometry.cell, &label, Ink { font, color }, false);
    };
    p.clipped(column, |p| {
        let rows = view.first_row()..(geometry.row_at(view, column.bottom()).ceil().max(0.0) as usize + 1).min(view.map.row_count());
        for row in rows.clone() {
            let shown = view.map.row(&new.buffer, row);
            if shown.spacer || !shown.is_first() || hunks.iter().any(|h| h.new.contains(&shown.line)) {
                continue;
            }
            let before = hunks.iter().take_while(|h| h.new.end <= shown.line).last().map_or(0, |h| h.old.end as isize - h.new.end as isize);
            let line = (shown.line as isize + before).max(0) as usize;
            if line < count {
                write(p, row, line);
            }
        }
        for hunk in hunks {
            let below = row_after(view, new, hunk);
            for (index, line) in hunk.old.clone().enumerate() {
                let row = below - hunk.old.len() + index;
                if rows.contains(&row) {
                    write(p, row, line);
                }
            }
        }
    });
}

/// The plus or minus beside a changed line.
fn sign(p: &mut Painter<Hit>, g: &code::Geometry, y: f32, icon: &str, theme: &Theme) {
    let color = theme.color("icon.foreground");
    let width = (g.text_x - g.strip_x).min(11.0);
    p.icon(Rect::new(g.strip_x, y, width, g.line_height), codicon(icon), 11.0, color.alpha(color.a * 0.7));
}

/// The signs beside the changed lines of one text, and the color of their margin.
fn paint_signs(p: &mut Painter<Hit>, place: Rect, g: &code::Geometry, view: &View, document: &Document, theme: &Theme, added: bool, changed: &dyn Fn(usize) -> bool, signs: bool) {
    let margin = theme.get(if added { "diffEditorGutter.insertedLineBackground" } else { "diffEditorGutter.removedLineBackground" });
    if !signs && margin.is_none() {
        return;
    }
    let last = (g.row_at(view, place.bottom()).ceil().max(0.0) as usize + 1).min(view.map.row_count());
    p.clipped(place, |p| {
        for row in view.first_row()..last {
            let shown = view.map.row(&document.buffer, row);
            if shown.spacer || !changed(shown.line) {
                continue;
            }
            let y = g.row_y(view, row);
            if let Some(color) = margin {
                p.fill(Rect::new(place.x, y, g.text_x - place.x, g.line_height), color);
            }
            if signs && shown.is_first() {
                sign(p, g, y, if added { "add" } else { "remove" }, theme);
            }
        }
    });
}

impl App {
    /// Whether both texts stand side by side in a room of this width.
    fn is_beside(&self, width: f32) -> bool {
        let narrow = self.config.bool("diffEditor.useInlineViewWhenSpaceIsLimited") && width <= self.config.number("diffEditor.renderSideBySideInlineBreakpoint") as f32;
        self.config.bool("diffEditor.renderSideBySide") && !narrow
    }

    fn parts(&self, p: &Painter<Hit>, body: Rect, diff: &DiffView, old: &Document, new: &Document, look: &Look) -> Parts {
        let beside = self.is_beside(body.w);
        let strip = if look.among { 0.0 } else { OVERVIEW.min(body.w) };
        let room = body.w - strip;
        let gutter = if (!new.read_only || diff.stages) && self.config.bool("diffEditor.renderGutterMenu") { GUTTER } else { 0.0 };
        let strip = Rect::new(body.right() - strip, body.y, strip, body.h);
        if beside {
            let half = (room * diff.split).floor().clamp(100.0f32.min(room / 2.0), (room - 100.0).max(room / 2.0));
            return Parts {
                beside,
                old: Rect::new(body.x, body.y, half - gutter, body.h),
                new: Rect::new(body.x + half, body.y, room - half, body.h),
                gutter: Rect::new(body.x + half - gutter, body.y, gutter, body.h),
                strip,
            };
        }
        let numbers = numbers_width(p, old, &self.config, look.among);
        Parts {
            beside,
            old: Rect::new(body.x + gutter, body.y, numbers, body.h),
            new: Rect::new(body.x + gutter + numbers, body.y, room - gutter - numbers, body.h),
            gutter: Rect::new(body.x, body.y, gutter, body.h),
            strip,
        }
    }

    pub fn paint_diff(&mut self, p: &mut Painter<Hit>, id: GroupId, body: Rect, diff: &mut DiffView) {
        let look = Look { group: id, file: 0, among: false };
        self.paint_comparison(p, body, diff, &look);
        let geometry = diff.place();
        self.geometries.insert(id, geometry);
        if self.active_group == id && self.find.open {
            let place = if diff.on_old && geometry.rect.w < 100.0 { diff.places[1].rect } else { geometry.rect };
            self.paint_find(p, place);
        }
    }

    /// The height of a comparison as a whole, once what differs is known, in a room of a width.
    pub fn comparison_height(&mut self, p: &Painter<Hit>, width: f32, diff: &mut DiffView, look: &Look) -> Option<f32> {
        let (old, new) = self.take_pair(diff)?;
        self.keep_compared(diff, &old, &new);
        let ready = diff.is_ready(&old, &new, self.config.bool("diffEditor.ignoreTrimWhitespace"));
        let parts = self.parts(p, Rect::new(0.0, 0.0, width, 100.0), diff, &old, &new, look);
        self.lay_out(p, diff, &old, &new, &parts, look);
        let height = diff.view.map.height(diff.view.metrics.line_height).max(if parts.beside { diff.old.map.height(diff.view.metrics.line_height) } else { 0.0 });
        self.documents.insert(old.id, old);
        self.documents.insert(new.id, new);
        let around = self.config.number("editor.padding.top") + self.config.number("editor.padding.bottom");
        ready.then_some(height + around as f32)
    }

    /// Takes both texts out, so that painting can use the rest of the application. They have to be
    /// put back.
    fn take_pair(&mut self, diff: &DiffView) -> Option<(Document, Document)> {
        let old = self.documents.remove(&diff.original)?;
        match self.documents.remove(&diff.view.document) {
            Some(new) => Some((old, new)),
            None => {
                self.documents.insert(old.id, old);
                None
            }
        }
    }

    /// Brings the rows of both texts in line, for the room there is for them.
    fn lay_out(&self, p: &Painter<Hit>, diff: &mut DiffView, old: &Document, new: &Document, parts: &Parts, look: &Look) {
        let sizes = |place: Rect, document: &Document| code::geometry(p, place, document, &self.config, false, true, false, false, look.among);
        (diff.old.bounded, diff.view.bounded) = (look.among, look.among);
        for (place, view, document) in [(parts.old, &mut diff.old, old), (parts.new, &mut diff.view, new)] {
            let g = sizes(place, document);
            view.metrics = Metrics { line_height: g.line_height, cell: g.cell, width: g.text_width, height: place.h };
        }
        diff.arrange(old, new, &self.config, parts.beside);
        diff.old.layout(old, &self.config);
        diff.view.layout(new, &self.config);
    }

    /// Paints both texts of a comparison. Where it is one of several files the views are scrolled
    /// to what is in sight already.
    pub fn paint_comparison(&mut self, p: &mut Painter<Hit>, body: Rect, diff: &mut DiffView, look: &Look) {
        let Some((mut old, mut new)) = self.take_pair(diff) else { return };
        self.keep_compared(diff, &old, &new);
        let parts = self.parts(p, body, diff, &old, &new, look);
        self.lay_out(p, diff, &old, &new, &parts, look);
        let ready = !look.among && diff.is_ready(&old, &new, self.config.bool("diffEditor.ignoreTrimWhitespace"));
        if let Some(lines) = diff.center.take_if(|_| ready) {
            // As the original does it: the middle of the change in the middle of the view.
            let height = diff.view.metrics.line_height;
            let top = |line: usize| diff.view.map.top_of(diff.view.map.row_of(Position::new(line.min(new.buffer.line_count() - 1), 0)), height);
            let middle = (top(lines.start) + top(lines.end.max(lines.start + 1) - 1) + height) / 2.0;
            diff.view.scroll_y = (middle - body.h / 2.0).clamp(0.0, diff.view.max_scroll(&self.config));
        }
        if !parts.beside {
            diff.on_old = false;
        } else if !look.among {
            // The side with the keyboard leads, and the other follows.
            let (lead, follow, document) = if diff.on_old { (&mut diff.old, &mut diff.view, &old) } else { (&mut diff.view, &mut diff.old, &new) };
            lead.follow_cursor(document, &self.config);
            lead.scroll_y = lead.scroll_y.clamp(0.0, lead.max_scroll(&self.config));
            (follow.scroll_x, follow.scroll_y, follow.reveal) = (lead.scroll_x, lead.scroll_y, None);
        }
        let found = diff.found.clone();
        self.paint_texts(p, &parts, diff, &mut old, &mut new, &found, look);
        if look.among || self.config.bool("diffEditor.hideUnchangedRegions.enabled") {
            self.paint_bars(p, &parts, diff, look);
        }
        self.paint_buttons(p, &parts, diff, &new, &found, look);
        if !look.among {
            self.paint_overview_strip(p, &parts, diff, &new, &found, look);
        }
        self.documents.insert(old.id, old);
        self.documents.insert(new.id, new);
        self.want_symbols_of(diff);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_texts(&mut self, p: &mut Painter<Hit>, parts: &Parts, diff: &mut DiffView, old: &mut Document, new: &mut Document, found: &Compared, look: &Look) {
        let theme = self.theme.clone();
        let (group, active) = (look.group, self.active_group == look.group);
        // Among several files only one has the keyboard.
        let here = active && self.current_file(group).is_none_or(|file| file == look.file);
        let focused = here && self.focus == super::Focus::Editor && self.window_focused;
        let caret = self.caret_shows();
        let mouse = if self.menu.is_some() || self.dialog.is_some() { (-1.0, -1.0) } else { self.mouse };
        let signs = self.config.bool("diffEditor.renderIndicators");
        let (new_lines, old_lines) = (theme.color("diffEditor.insertedLineBackground"), theme.color("diffEditor.removedLineBackground"));
        let (new_text, old_text) = (theme.color("diffEditor.insertedTextBackground"), theme.color("diffEditor.removedTextBackground"));
        let hunks = &found.hunks;
        let in_new = |line: usize| hunks.iter().any(|h| h.new.contains(&line));
        let in_old = |line: usize| hunks.iter().any(|h| h.old.contains(&line));
        let new_line_colors = |line: usize| in_new(line).then_some(new_lines);
        let old_line_colors = |line: usize| in_old(line).then_some(old_lines);
        let marked = |marks: &Marks, line: usize, color: Color| marks.get(&line).into_iter().flatten().map(|r| (r.clone(), color)).collect::<Vec<(Range<usize>, Color)>>();
        let new_text_colors = |line: usize| marked(&found.added, line, new_text);
        let old_text_colors = |line: usize| marked(&found.removed, line, old_text);
        let looked_for = if here && self.find.open { self.find.matches(if diff.on_old { old } else { new }) } else { std::rc::Rc::from([]) };
        let occurrences = self.occurrences_in(if diff.on_old { old } else { new }, here);
        let about = self.hover_range(if diff.on_old { old.id } else { new.id }).filter(|_| here);
        let bar = |place: Rect| if look.among { BarState::Hidden } else { self.bar_state(place, &Area::Editor(group)) };
        let mut context = code::Context {
            theme: &theme,
            config: &self.config,
            focused: focused && !diff.on_old,
            caret,
            mouse,
            scrollbar: bar(parts.new),
            matches: if diff.on_old { &[] } else { &looked_for },
            current_match: if here { self.find.current } else { None },
            references: if diff.on_old { &[] } else { &occurrences },
            about: about.clone().filter(|_| !diff.on_old),
            alike: (self.find.options.case, self.find.options.word),
            plain: false,
            line_colors: &new_line_colors,
            text_colors: &new_text_colors,
            numbers: None,
            hatched: true,
            among: look.among,
            conflicts: &[],
            tight: false,
            back: None,
            marks: None,
            results: None,
        };
        let geometry = code::paint(p, parts.new, &mut diff.view, new, &context, |spot| look.hit(Deed::Text(false, spot)));
        paint_signs(p, parts.new, &geometry, &diff.view, new, &theme, true, &in_new, signs);
        diff.places[1] = geometry;
        context.line_colors = &old_line_colors;
        context.text_colors = &old_text_colors;
        if parts.beside {
            context.focused = focused && diff.on_old;
            context.scrollbar = bar(parts.old);
            context.matches = if diff.on_old { &looked_for } else { &[] };
            context.references = if diff.on_old { &occurrences } else { &[] };
            context.about = about.filter(|_| diff.on_old);
            let geometry = code::paint(p, parts.old, &mut diff.old, old, &context, |spot| look.hit(Deed::Text(true, spot)));
            paint_signs(p, parts.old, &geometry, &diff.old, old, &theme, false, &in_old, signs);
            diff.places[0] = geometry;
            // Both scroll as one.
            let widest = diff.old.widest.max(diff.view.widest);
            (diff.old.widest, diff.view.widest) = (widest, widest);
        } else {
            diff.on_old = false;
            (context.focused, context.matches, context.references, context.about) = (false, &[], &[], None);
            paint_gone(p, parts.new, &geometry, &diff.view, old, new, hunks, &context, signs);
            paint_old_numbers(p, parts.old, &geometry, &diff.view, old, new, hunks, &theme, theme.color("editor.background"));
            p.region(parts.old, Hit::Scroll(Area::Editor(group)), Pointer::Default);
            diff.places[0] = code::Geometry { rect: parts.old, ..geometry };
        }
    }

    /// The bars that stand for lines that are left out.
    fn paint_bars(&self, p: &mut Painter<Hit>, parts: &Parts, diff: &DiffView, look: &Look) {
        let theme = &self.theme;
        let (back, ink) = (theme.color("diffEditor.unchangedRegionBackground"), Ink::new(13.0, theme.color("diffEditor.unchangedRegionForeground")));
        let g = diff.places[1];
        let mut number = 0;
        for (index, region) in diff.regions.iter().enumerate() {
            if region.hidden() == 0 {
                self.paint_fold_again(p, parts, diff, index, region, look);
                continue;
            }
            let top = parts.new.y + g.padding + diff.view.map.gap_top(number, g.line_height) - diff.view.scroll_y;
            number += 1;
            if top + BAR < parts.new.y - 10.0 || top > parts.new.bottom() + 10.0 {
                continue;
            }
            let says = if region.hidden() == 1 { "1 hidden lines".to_string() } else { format!("{} hidden lines", region.hidden()) };
            let hidden = region.hidden_new();
            // Those that begin in these lines and go on after them, the longest first.
            let mut symbols: Vec<(String, &'static str, Range<usize>)> = diff.symbols.iter().filter(|(.., lines)| hidden.contains(&lines.start) && !hidden.contains(&lines.end)).cloned().collect();
            symbols.sort_by_key(|(.., lines)| std::cmp::Reverse(lines.len()));
            for (place, own) in [(parts.old, diff.places[0]), (parts.new, g)] {
                let bar = Rect::new(place.x, top, place.w, BAR);
                p.clipped(place, |p| {
                    p.fill(bar, back);
                    let shadow = theme.color("diffEditor.unchangedRegionShadow");
                    p.fill(Rect::new(bar.x, bar.y, bar.w, 1.0), shadow.alpha(shadow.a * 0.35));
                    p.fill(Rect::new(bar.x, bar.bottom() - 1.0, bar.w, 1.0), shadow.alpha(shadow.a * 0.35));
                    p.region(bar, Hit::Scroll(Area::Editor(look.group)), Pointer::Default);
                    if parts.beside || place == parts.new {
                        self.paint_bar_text(p, bar, &own, index, &says, &symbols, ink, look);
                    }
                    // Its edges show more when they are pressed or dragged.
                    for (lower, y) in [(false, bar.y - 6.0), (true, bar.y + 18.0)] {
                        let edge = Rect::new(bar.x, y, bar.w, 10.0);
                        let deed = Deed::More { region: index, lower };
                        let held = self.pressed.as_ref().is_some_and(|p| p.hit == look.hit(deed));
                        if held || self.hovered(edge) && self.pressed.is_none() {
                            p.fill(Rect::new(bar.x, y + 4.0, bar.w, 4.0), theme.color("focusBorder"));
                        }
                        let says = if lower { "Click or drag to show more below" } else { "Click or drag to show more above" };
                        p.region_with(edge, look.hit(deed), Pointer::RowResize, Some(says.into()));
                    }
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_bar_text(&self, p: &mut Painter<Hit>, bar: Rect, g: &code::Geometry, index: usize, says: &str, symbols: &[(String, &'static str, Range<usize>)], ink: Ink, look: &Look) {
        let theme = &self.theme;
        let link = theme.color("editorLink.activeForeground");
        let margin = Rect::new(bar.x, bar.y, g.text_x - bar.x, bar.h);
        let button = Rect::new(margin.x + (margin.w - 16.0) / 2.0, bar.y + 4.0, 16.0, 16.0);
        p.icon(button, codicon("unfold"), 16.0, if self.hovered(button) { link } else { theme.color("icon.foreground") });
        p.region_with(button, look.hit(Deed::Unfold(index)), Pointer::Hand, Some("Show Unchanged Region".into()));
        let mut x = g.text_x;
        let line = |x: f32, w: f32| Rect::new(x, bar.y, w, bar.h);
        x += p.text(line(x, bar.w), says, ink);
        p.region_with(line(g.text_x, x - g.text_x), look.hit(Deed::Count(index)), Pointer::Default, Some("Double click to unfold".into()));
        if symbols.is_empty() {
            return;
        }
        x += p.text(line(x, bar.w), "\u{a0}\u{a0}|\u{a0}\u{a0}", ink);
        for (at, (name, kind, lines)) in symbols.iter().enumerate() {
            let from = x;
            let place = line(from, 16.0 + p.measure(&format!("\u{a0}{name}"), ink.font));
            let ink = if self.hovered(place) { ink.color(link) } else { ink };
            p.icon(line(x, 16.0), codicon(super::outline::kind_icon(kind, theme).0), 16.0, ink.color);
            x += 16.0 + p.measure("\u{a0}", ink.font);
            x += p.text(line(x, bar.w), name, ink);
            p.region(place, look.hit(Deed::Reveal(lines.start)), Pointer::Hand);
            if at + 1 < symbols.len() {
                p.icon(line(x, 16.0), codicon("chevron-right"), 16.0, ink.color);
                x += 16.0;
            }
        }
    }

    /// A sign in the margin of lines that were left out and all show now: leaves them out again.
    fn paint_fold_again(&self, p: &mut Painter<Hit>, parts: &Parts, diff: &DiffView, index: usize, region: &Region, look: &Look) {
        for (place, g, view, line) in [(parts.old, diff.places[0], &diff.old, region.old), (parts.new, diff.places[1], &diff.view, region.new)] {
            if !parts.beside && place == parts.old {
                continue;
            }
            let y = g.row_y(view, view.map.row_of(Position::new(line, 0)));
            let spot = Rect::new(place.x, y, (g.numbers_x - place.x).max(16.0), g.line_height);
            if y + g.line_height < place.y || y > place.bottom() {
                continue;
            }
            p.clipped(place, |p| {
                p.icon(spot, codicon("fold"), 16.0, self.color("editorLineNumber.foreground"));
                p.region_with(spot, look.hit(Deed::Fold(index)), Pointer::Hand, Some("Fold Unchanged Region".into()));
            });
        }
    }

    /// The rows lines take, with those kept free above and below them. None at all where lines are
    /// only gone.
    fn rows_of(view: &View, new: &Document, lines: &Range<usize>) -> Range<usize> {
        let below = |line: usize| if line == 0 { 0 } else { view.map.row_of(Position::new(line - 1, usize::MAX >> 1)) + 1 };
        let from = below(lines.start);
        if lines.is_empty() {
            return from..from;
        }
        from..if lines.end < new.buffer.line_count() { below(lines.end) } else { view.map.row_count() }
    }

    /// The buttons beside changes. They show for the change with the cursor, and for all under the
    /// mouse; what is selected gets its own.
    fn paint_buttons(&self, p: &mut Painter<Hit>, parts: &Parts, diff: &DiffView, new: &Document, found: &Compared, look: &Look) {
        let strip = parts.gutter;
        if strip.w <= 0.0 {
            return;
        }
        let theme = &self.theme;
        p.fill(strip, theme.color("editor.background"));
        p.region(strip, Hit::Scroll(Area::Editor(look.group)), Pointer::Default);
        let g = diff.places[1];
        let all = self.hovered(strip);
        let cursor = new.buffer.line_of(diff.view.head().min(new.buffer.len()));
        // What each is about: the rows, which change, and whether it shows in any case.
        let items: Vec<(Range<usize>, Option<usize>, bool)> = match diff.selected(&new.buffer) {
            Some((_, lines)) => vec![(Self::rows_of(&diff.view, new, &lines), None, true)],
            None => found.hunks.iter().enumerate().map(|(at, h)| (Self::rows_of(&diff.view, new, &h.new), Some(at), h.new.contains(&cursor))).collect(),
        };
        let mut kinds: Vec<(&'static str, bool)> = Vec::new();
        if !new.read_only {
            kinds.push((if parts.beside { "arrow-right" } else { "discard" }, false));
        }
        if diff.stages {
            kinds.push(("add", true));
        }
        let height = kinds.len() as f32 * 18.0 + 1.0;
        p.clipped(strip, |p| {
            for (rows, change, _) in items.into_iter().filter(|(.., always)| *always || all) {
                let end = rows.end.max(rows.start);
                let (top, bottom) = (g.row_y(&diff.view, rows.start), if end > rows.start { g.row_y(&diff.view, end - 1) + g.line_height } else { g.row_y(&diff.view, rows.start) });
                if bottom < strip.y - height || top > strip.bottom() + height {
                    continue;
                }
                // In the middle of the change, and in sight as long as that is.
                let mut y = (top + bottom - height) / 2.0;
                let (low, high) = (top + height, bottom - 2.0 * height);
                if low < high {
                    y = y.max(strip.y + height).min(strip.bottom() - 2.0 * height).clamp(low, high);
                }
                p.fill(Rect::new(strip.x + 17.0, top, 2.0, bottom - top), theme.color("menu.separatorBackground"));
                let place = Rect::new(strip.x + 7.0, y, 20.0, height);
                p.rounded(place, 4.0, theme.color("editorGutter.itemBackground"));
                for (at, (icon, stage)) in kinds.iter().enumerate() {
                    let spot = Rect::new(place.x, y + at as f32 * 18.0, 20.0, 18.0);
                    if self.hovered(spot) {
                        p.rounded(spot, 6.0, theme.color("toolbar.hoverBackground"));
                    }
                    p.icon(spot, codicon(icon), 16.0, theme.color("editorGutter.itemGlyphForeground"));
                    let says = match (change.is_some(), stage) {
                        (true, false) => "Revert Block",
                        (true, true) => "Stage Block",
                        (false, false) => "Revert Selection",
                        (false, true) => "Stage Selection",
                    };
                    p.region_with(spot, look.hit(Deed::Button { change, stage: *stage }), Pointer::Hand, Some(says.into()));
                }
            }
        });
        if parts.beside {
            // The line between both sides can be moved.
            let line = Rect::new(strip.x - 2.0, strip.y, 4.0, strip.h);
            let held = self.pressed.as_ref().is_some_and(|p| p.hit == look.hit(Deed::Split));
            if held || self.hovered(line) && self.pressed.is_none() {
                p.fill(line, theme.get("sash.hoverBorder").unwrap_or(theme.color("focusBorder")));
            }
            p.region(line, look.hit(Deed::Split), Pointer::ColumnResize);
        }
    }

    /// Where the changes are in the whole of it, and which part shows.
    fn paint_overview_strip(&self, p: &mut Painter<Hit>, parts: &Parts, diff: &DiffView, new: &Document, found: &Compared, look: &Look) {
        let theme = &self.theme;
        let (strip, g) = (parts.strip, diff.places[1]);
        let whole = (diff.view.max_scroll(&self.config) + strip.h).max(strip.h);
        let scale = strip.h / whole;
        let strong = |id: &str, own: &str| {
            theme.get(own).unwrap_or_else(|| {
                let color = theme.color(id);
                color.alpha((color.a * 2.0).min(1.0))
            })
        };
        let gone = strong("diffEditor.removedTextBackground", "diffEditorOverview.removedForeground");
        let added = strong("diffEditor.insertedTextBackground", "diffEditorOverview.insertedForeground");
        for hunk in found.hunks.iter() {
            let rows = Self::rows_of(&diff.view, new, &hunk.new);
            // In one column what was added stands below what is gone.
            let below = if parts.beside { rows.start } else { rows.start + hunk.old.len() };
            for (lane, lines, color, row) in [(0.0, &hunk.old, gone, rows.start), (1.0, &hunk.new, added, below)] {
                let y = p.snap(strip.y + diff.view.map.top_of(row, g.line_height) * scale);
                if !lines.is_empty() {
                    let height = (lines.len() as f32 * g.line_height * scale).max(4.0).round();
                    p.fill(Rect::new(strip.x + lane * strip.w / 2.0, y, strip.w / 2.0, height), color);
                }
            }
        }
        if whole > strip.h {
            p.fill(Rect::new(strip.x, p.snap(strip.y + diff.view.scroll_y * scale), strip.w, (strip.h * scale).round()), theme.color("scrollbarSlider.background"));
        }
        p.region(strip, look.hit(Deed::Text(false, code::Spot::Scrollbar)), Pointer::Default);
    }
}
