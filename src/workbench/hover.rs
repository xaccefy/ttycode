//! What shows about the text under the mouse, and about the function being called.

use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::fixes::{Fix, Wanted};
use super::markdown::{Rich, Setting};
use super::{App, Area, Focus, Hit, code};
use crate::editor::DocumentId;
use crate::editor::document::Severity;
use crate::gfx::{Ink, Painter, Pointer, Rect, editor_font, icons::codicon, ui};
use crate::lsp;
use crate::term::input::{Key, KeyEvent};
use crate::text::words::{SEPARATORS, word_at};

/// The box above a word.
pub struct Hover {
    document: DocumentId,
    /// All that it is about, and where it was asked for.
    pub range: Range<usize>,
    at: usize,
    parts: Vec<Part>,
    round: u64,
    waiting: usize,
    /// Opened with the keyboard: it stays until a key is pressed.
    pub pinned: bool,
    scroll: f32,
    pub place: Rect,
    /// What can be done about the worst of the problems here, as far as that is known.
    problem: Option<(Range<usize>, Severity)>,
    fixes: Option<Vec<Fix>>,
    since: Instant,
    /// How near the mouse has come. As long as it comes nearer it may be on its way here.
    nearest: Option<f32>,
    /// What in it the keyboard is on.
    on: Stop,
}

/// One of the things there are to tell, each in a row of its own.
struct Part {
    text: Rich,
    /// Where a problem is from, said faintly after it, and a page about it.
    from: String,
    link: Option<String>,
    /// The server that told it and how much was asked of it, if it can tell more or less.
    source: Option<Source>,
}

#[derive(Clone, Copy)]
struct Source {
    client: u32,
    level: u32,
    more: bool,
}

impl Part {
    fn new(text: Rich) -> Part {
        Part { text, from: String::new(), link: None, source: None }
    }

    /// Whether it can tell more, and less.
    fn grows(&self) -> (bool, bool) {
        self.source.map_or((false, false), |s| (s.more, s.level > 0))
    }
}

/// The things in the box that Tab goes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    Whole,
    Part(usize),
    More(usize),
    Less(usize),
    Copy(usize),
    /// The row with what can be done, and each of these things.
    Bar,
    Action(usize),
}

#[derive(Default)]
pub struct Hovering {
    pub now: Option<Hover>,
    /// The place the mouse rests on, and since when.
    rest: Option<(DocumentId, usize, Instant)>,
    /// When to see whether the mouse has left for good.
    leaving: Option<Instant>,
    round: u64,
}

/// Something to do in the last row of the box; without a command it is only said.
struct Offer {
    label: String,
    command: &'static str,
}

/// The signatures of the function around the cursor.
pub struct Signature {
    list: Vec<Value>,
    active: usize,
    parameter: Option<u64>,
    at: usize,
    round: u64,
    docs: Option<(usize, Rich)>,
}

/// How far a point is from a rectangle.
fn distance((x, y): (f32, f32), to: Rect) -> f32 {
    let beside = (to.x - x).max(x - to.right()).max(0.0);
    let above = (to.y - y).max(y - to.bottom()).max(0.0);
    beside.hypot(above)
}

impl Hover {
    /// Whether the mouse is no farther away than it has been already, give or take a little.
    fn comes_nearer(&mut self, mouse: (f32, f32)) -> bool {
        const SLACK: f32 = 4.0;
        let now = distance(mouse, self.place);
        let before = self.nearest.replace(self.nearest.unwrap_or(now).min(now));
        before.is_some_and(|before| now <= before + SLACK)
    }

    fn stops(&self, offers: usize) -> Vec<Stop> {
        let mut out = vec![Stop::Whole];
        for (at, part) in self.parts.iter().enumerate() {
            out.push(Stop::Part(at));
            if part.grows() != (false, false) {
                out.extend([Stop::More(at), Stop::Less(at)]);
            }
            out.push(Stop::Copy(at));
        }
        if offers > 0 {
            out.push(Stop::Bar);
            out.extend((0..offers).map(Stop::Action));
        }
        out
    }
}

impl App {
    /// The mouse moved: finds out what it is on, and closes the box when it leaves.
    pub fn hover_moved(&mut self) {
        let wanted = match self.config.str("editor.hover.enabled") {
            // It takes the key that does not add cursors.
            "onKeyboardModifier" => if self.config.str("editor.multiCursorModifier") == "ctrlCmd" { self.held.alt } else { self.held.ctrl },
            "off" => false,
            "on" => true,
            _ => self.config.bool("editor.hover.enabled"),
        };
        if !wanted {
            return;
        }
        let (sticky, grace) = (self.config.bool("editor.hover.sticky"), self.config.number("editor.hover.hidingDelay").max(0.0) as u64);
        if let Some(hover) = &self.hover.now {
            if self.focus == Focus::Hover || sticky && (hover.pinned || hover.place.inset(3.0, 3.0).contains(self.mouse.0, self.mouse.1)) {
                (self.hover.leaving, self.hover.rest) = (None, None);
                return;
            }
            if sticky && grace > 0 {
                // It has a moment to get to the box, or back.
                if self.hover.leaving.is_none() {
                    self.hover.leaving = Some(Instant::now() + Duration::from_millis(grace));
                }
                return self.wake_in(Duration::from_millis(grace));
            }
        }
        self.follow_mouse();
    }

    /// Goes by where the mouse is now: keeps the box, closes it, or begins to wait for another.
    fn follow_mouse(&mut self) {
        let (x, y) = self.mouse;
        let sticky = self.config.bool("editor.hover.sticky");
        let nearer = self.hover.now.as_mut().is_some_and(|hover| hover.comes_nearer((x, y))) && sticky;
        let over = match self.hit_at(x, y) {
            Some(Hit::Code(group, code::Spot::Text)) if self.pressed.is_none() && self.menu.is_none() && self.dialog.is_none() && self.quick.is_none() => self.offset_under(group, x, y),
            Some(Hit::Diff(group, file, super::diff::Deed::Text(old, code::Spot::Text))) if self.pressed.is_none() && self.menu.is_none() && self.dialog.is_none() && self.quick.is_none() => self.offset_in_comparison(group, file, old, x, y),
            _ => None,
        };
        match over {
            Some((id, at)) => {
                if self.hover.now.as_ref().is_some_and(|h| h.document == id && h.range.contains(&at)) {
                    return;
                }
                if !nearer {
                    self.hover.now = None;
                }
                if self.hover.rest.is_none_or(|(of, was, _)| of != id || was != at) {
                    self.hover.rest = Some((id, at, Instant::now()));
                }
                let delay = self.config.number("editor.hover.delay").max(0.0) as u64;
                self.wake_in(Duration::from_millis(delay));
            }
            None => {
                self.hover.rest = None;
                if !nearer {
                    self.hover.now = None;
                }
            }
        }
    }

    /// The character under a place of a group, when there is one.
    fn offset_under(&self, group: super::groups::GroupId, x: f32, y: f32) -> Option<(DocumentId, usize)> {
        let geometry = self.geometries.get(&group)?;
        let view = self.groups.iter().find(|g| g.id == group)?.tab()?.view()?;
        self.offset_at_point(view, geometry, x, y)
    }

    fn offset_in_comparison(&mut self, group: super::groups::GroupId, file: usize, old: bool, x: f32, y: f32) -> Option<(DocumentId, usize)> {
        let diff = self.comparison(group, file)?;
        let (geometry, id) = (diff.places[usize::from(!old)], if old { diff.original } else { diff.view.document });
        let view = std::mem::replace(if old { &mut diff.old } else { &mut diff.view }, crate::editor::View::new(id));
        let found = self.offset_at_point(&view, &geometry, x, y);
        if let Some(diff) = self.comparison(group, file) {
            *(if old { &mut diff.old } else { &mut diff.view }) = view;
        }
        found
    }

    fn offset_at_point(&self, view: &crate::editor::View, geometry: &code::Geometry, x: f32, y: f32) -> Option<(DocumentId, usize)> {
        let document = self.documents.get(&view.document)?;
        let row = geometry.row_at(view, y);
        if row < 0.0 || row as usize >= view.map.row_count() {
            return None;
        }
        let at = geometry.offset_at(view, document, x - geometry.cell / 2.0, y);
        let end = document.buffer.line_end(document.buffer.line_of(at));
        // Behind the end of a line there is nothing to tell about.
        let (_, cell) = geometry.cell_at(view, x, y);
        let (_, last) = view.cell_of(&document.buffer, document.buffer.position(end), document.indent.tab);
        (at < end && cell <= last).then_some((view.document, at))
    }

    /// Asks once the mouse has rested long enough. Called with every frame.
    pub fn hover_rested(&mut self) {
        if let Some(at) = self.hover.leaving {
            let now = Instant::now();
            if now < at {
                self.wake_in(at - now);
            } else {
                self.hover.leaving = None;
                if self.hover.now.is_some() && self.focus != Focus::Hover {
                    self.follow_mouse();
                    // The text it was about is painted already.
                    self.wake_in(Duration::from_millis(1));
                }
            }
        }
        let Some((id, at, since)) = self.hover.rest else { return };
        let delay = Duration::from_millis(self.config.number("editor.hover.delay").max(0.0) as u64);
        if since.elapsed() < delay {
            return self.wake_in(delay - since.elapsed());
        }
        self.hover.rest = None;
        self.ask_hover(id, at, false);
    }

    /// The text the box is about, if it is about this document.
    pub fn hover_range(&self, id: DocumentId) -> Option<Range<usize>> {
        self.hover.now.as_ref().filter(|h| h.document == id && !h.parts.is_empty()).map(|h| h.range.clone())
    }

    pub fn ask_hover(&mut self, id: DocumentId, at: usize, pinned: bool) {
        let Some(document) = self.documents.get(&id) else { return };
        let mut range = word_at(&document.buffer, at, SEPARATORS).unwrap_or(at..at + 1);
        let mut parts = Vec::new();
        let here = |d: &&crate::editor::document::Diagnostic| d.range.start <= at && (at < d.range.end.max(d.range.start + 1) || pinned && at == d.range.end);
        let mut problems: Vec<_> = document.diagnostics.iter().filter(here).collect();
        problems.sort_by_key(|d| std::cmp::Reverse(d.severity));
        for problem in &problems {
            let from = match (problem.source.is_empty(), problem.code.is_empty()) {
                (true, true) => String::new(),
                (false, true) => problem.source.clone(),
                (true, false) => format!("({})", problem.code),
                (false, false) => format!("{}({})", problem.source, problem.code),
            };
            parts.push(Part { from, link: problem.code_link.clone(), ..Part::new(Rich::plain(&problem.message)) });
            range = range.start.min(problem.range.start)..range.end.max(problem.range.end);
        }
        let problem = problems.last().map(|d| (d.range.clone(), d.severity));
        let writable = !document.read_only;
        self.hover.round += 1;
        let round = self.hover.round;
        let position = lsp::position(&document.buffer, at);
        let hover = Hover { document: id, range, at, parts, round, waiting: 0, pinned, scroll: 0.0, place: Rect::default(), problem: problem.clone(), fixes: (!writable).then(Vec::new), since: Instant::now(), nearest: None, on: Stop::Whole };
        self.hover.now = Some(hover);
        self.hover.leaving = None;
        if let Some((range, _)) = problem.filter(|_| writable) {
            self.ask_fixes(id, range, Wanted::kind("quickfix"), false, move |app, fixes| {
                if let Some(hover) = app.hover.now.as_mut().filter(|h| h.round == round) {
                    hover.fixes = Some(fixes);
                }
            });
        }
        for client in self.servers_of(id) {
            if !self.services.clients.iter().any(|c| c.id == client && c.ready && c.can("hoverProvider")) {
                continue;
            }
            if let Some(hover) = &mut self.hover.now {
                hover.waiting += 1;
            }
            self.ask_client(client, id, "textDocument/hover", json!({"position": position}), move |app, found| {
                let Some(document) = app.documents.get(&id) else { return };
                let Some(hover) = app.hover.now.as_mut().filter(|h| h.round == round) else { return };
                hover.waiting -= 1;
                if found["range"].is_object() {
                    let own = lsp::offsets(&document.buffer, &found["range"]);
                    hover.range = if hover.problem.is_some() { hover.range.start.min(own.start)..hover.range.end.max(own.end) } else { own };
                }
                let told = contents(&found["contents"]);
                let source = (told.len() == 1).then_some(Source { client, level: 0, more: found["canIncreaseVerbosity"] == true });
                // A line in it divides what it tells from where that is from.
                hover.parts.extend(told.iter().map(|text| Part { source, ..Part::new(Rich::new(text)) }));
                if hover.parts.is_empty() && hover.waiting == 0 {
                    app.hover.now = None;
                }
            });
        }
        if self.hover.now.as_ref().is_some_and(|h| h.parts.is_empty() && h.waiting == 0) {
            self.hover.now = None;
        }
    }

    /// Has a part tell more, or less.
    fn grow_hover(&mut self, index: usize, more: bool) {
        let Some(hover) = &self.hover.now else { return };
        let (id, round, at) = (hover.document, hover.round, hover.at);
        let Some(source) = hover.parts.get(index).filter(|p| if more { p.grows().0 } else { p.grows().1 }).and_then(|p| p.source) else { return };
        let Some(document) = self.documents.get(&id) else { return };
        let level = if more { source.level + 1 } else { source.level - 1 };
        let params = json!({"position": lsp::position(&document.buffer, at), "verbosityLevel": level});
        self.ask_client(source.client, id, "textDocument/hover", params, move |app, found| {
            let Some(hover) = app.hover.now.as_mut().filter(|h| h.round == round) else { return };
            let told = contents(&found["contents"]);
            if let (Some(part), Some(text)) = (hover.parts.get_mut(index), told.first()) {
                part.text = Rich::new(text);
                part.source = Some(Source { level, more: found["canIncreaseVerbosity"] == true, ..source });
            }
        });
    }

    pub fn close_hover(&mut self) {
        (self.hover.now, self.hover.rest, self.hover.leaving) = (None, None, None);
        if self.focus == Focus::Hover {
            self.focus_editor();
        }
    }

    /// Gives the box the keyboard: its only row, or else all of it.
    pub fn enter_hover(&mut self) {
        let offers = self.hover_offers().len();
        if let Some(hover) = &mut self.hover.now {
            hover.on = if hover.parts.len() == 1 && offers == 0 { Stop::Part(0) } else { Stop::Whole };
            self.focus = Focus::Hover;
        }
    }

    pub fn hover_key(&mut self, event: &KeyEvent) {
        let offers = self.hover_offers().len();
        let Some(hover) = &mut self.hover.now else { return self.focus_editor() };
        match event.key {
            Key::Tab => {
                let stops = hover.stops(offers);
                let at = stops.iter().position(|s| *s == hover.on).unwrap_or(0);
                hover.on = stops[(at + if event.mods.shift { stops.len() - 1 } else { 1 }) % stops.len()];
            }
            Key::Enter | Key::Char(' ') => {
                let on = hover.on;
                match on {
                    Stop::More(at) => self.hover_tool(at, "more"),
                    Stop::Less(at) => self.hover_tool(at, "less"),
                    Stop::Copy(at) => self.hover_tool(at, "copy"),
                    Stop::Action(at) => {
                        if let Some(offer) = self.hover_offers().get(at) {
                            self.hover_action(offer.command);
                        }
                    }
                    Stop::Whole | Stop::Part(_) | Stop::Bar => {}
                }
            }
            Key::Escape => self.close_hover(),
            _ => {}
        }
    }

    /// A small button of a part was pressed.
    pub fn hover_tool(&mut self, index: usize, tool: &str) {
        match tool {
            "more" | "less" => self.grow_hover(index, tool == "more"),
            _ => {
                let text = self.hover.now.as_ref().and_then(|h| h.parts.get(index)).map(|p| p.text.text());
                if let Some(text) = text {
                    self.clipboard.write_text(&text);
                }
            }
        }
    }

    /// Makes the part in focus, or all of them, tell more or less.
    pub fn grow_focused(&mut self, more: bool) {
        let Some(hover) = &self.hover.now else { return };
        let own = match hover.on {
            Stop::Part(at) | Stop::More(at) | Stop::Less(at) | Stop::Copy(at) if self.focus == Focus::Hover => at..at + 1,
            _ => 0..hover.parts.len(),
        };
        own.for_each(|at| self.grow_hover(at, more));
    }

    /// What the last row of the box offers.
    fn hover_offers(&self) -> Vec<Offer> {
        let Some(hover) = &self.hover.now else { return Vec::new() };
        let Some((_, severity)) = &hover.problem else { return Vec::new() };
        let mut out = Vec::new();
        if *severity != Severity::Hint {
            out.push(Offer { label: self.hint("View Problem", "editor.action.marker.next"), command: "editor.action.marker.next" });
        }
        let said = |label: &str| Offer { label: label.into(), command: "" };
        match &hover.fixes {
            Some(fixes) if fixes.is_empty() => out.push(said("No quick fixes available")),
            Some(_) => out.push(Offer { label: self.hint("Quick Fix...", "editor.action.quickFix"), command: "editor.action.quickFix" }),
            None if hover.since.elapsed() > Duration::from_millis(200) => out.push(said("Checking for quick fixes...")),
            None => out.push(said("\u{a0}")),
        }
        out
    }

    pub fn paint_hover(&mut self, p: &mut Painter<Hit>) {
        self.hover_rested();
        let offers = self.hover_offers();
        let Some(mut hover) = self.hover.now.take() else { return };
        if hover.parts.is_empty() {
            self.hover.now = Some(hover);
            return;
        }
        if hover.fixes.is_none() && hover.problem.is_some() {
            self.wake_in(Duration::from_millis(210));
        }
        let group = self.groups.iter().find(|g| g.tab().and_then(|t| t.view()).is_some_and(|v| v.document == hover.document)).map(|g| g.id);
        let Some((geometry, group)) = group.and_then(|g| Some((self.geometries.get(&g).copied()?, g))) else { return };
        let Some(view) = self.groups.iter().find(|g| g.id == group).and_then(|g| g.tab()).and_then(|t| t.view()) else { return };
        let Some(document) = self.documents.get(&hover.document) else { return };
        let buffer = &document.buffer;
        // At the beginning of what it is about, as far as that is on the line it was asked for.
        let from = hover.range.start.max(buffer.line_start(buffer.line_of(hover.at.min(buffer.len()))));
        let (row, cell) = view.cell_of(buffer, buffer.position(from.min(buffer.len())), document.indent.tab);
        let cell = cell + code::hints_before(document, &self.config, from);
        let top = geometry.row_y(view, row);
        let theme = self.theme.clone();
        let size = self.config.number("editor.fontSize") as f32;
        let most = (geometry.rect.w * 0.66).max(750.0).min(p.size.0 - 14.0);
        let setting = Setting { theme: &theme, languages: &self.languages, size, page: super::markdown::Page::No, images: &self.images };
        // Every row has room for a button at its right, and some for two at the left.
        const BUTTON: f32 = 20.0;
        const GROW: f32 = 23.0;
        let faint = Ink::new(size, theme.color("editorHoverWidget.foreground")).fade(0.6);
        let mut height = 0.0;
        let mut width: f32 = 0.0;
        for (index, part) in hover.parts.iter_mut().enumerate() {
            let left = if part.grows() == (false, false) { 0.0 } else { GROW };
            part.text.layout(p, setting, most - 16.0 - BUTTON - left);
            height += part.text.height + 8.0 + if index > 0 { 1.0 } else { 0.0 };
            let from = if part.from.is_empty() { 0.0 } else { part.text.end().0 + 6.0 + p.measure(&part.from, faint.font) };
            width = width.max(left + part.text.width.max(from).ceil() + 16.0 + BUTTON);
        }
        let foot = Ink::new(12.0, theme.color("textLink.foreground"));
        let below: f32 = offers.iter().map(|o| p.measure(&o.label, foot.font) + if o.command.is_empty() { 0.0 } else { 16.0 }).sum();
        let footer = if offers.is_empty() { 0.0 } else { 23.0 };
        let shown = (height + footer).min((geometry.rect.h / 4.0).max(250.0));
        let wide = width.max(if offers.is_empty() { 0.0 } else { below + 16.0 }) + 4.0;
        // Right above the line where it fits, as VS Code has it, or else below.
        let tall = shown + 2.0;
        let above = self.config.bool("editor.hover.above");
        let (over, under) = (top - tall, top + geometry.line_height);
        let y = if above && over >= 30.0 || !above && under + tall > p.size.1 { over } else { under };
        let x = (geometry.text_x + cell as f32 * geometry.cell - view.scroll_x).clamp(0.0, (p.size.0 - wide - 14.0).max(0.0));
        let place = Rect::new(x.round(), y.round(), wide.round(), tall.round());
        hover.place = place;
        p.lifted(place, 8.0);
        p.rounded(place, 8.0, theme.color("editorHoverWidget.background"));
        let border = theme.color("editorHoverWidget.border");
        p.border(place, 8.0, p.hairline(), border);
        p.region(place, Hit::Scroll(Area::Hover), Pointer::Text);
        let whole = place.inset(1.0, 1.0);
        let inside = Rect { h: whole.h - footer, ..whole };
        hover.scroll = hover.scroll.clamp(0.0, (height - inside.h).max(0.0));
        let on = (self.focus == Focus::Hover).then_some(hover.on);
        let outline = theme.color("focusBorder");
        p.clipped(inside, |p| {
            let mut y = inside.y - hover.scroll;
            for (index, part) in hover.parts.iter().enumerate() {
                let start = y;
                if index > 0 {
                    p.hline(inside.x, y, inside.w, border.alpha(border.a * 0.5));
                    y += 1.0;
                }
                let row = Rect::new(inside.x, start, inside.w, part.text.height + 8.0 + y - start);
                let (more, less) = part.grows();
                let left = if more || less { GROW } else { 0.0 };
                if left > 0.0 {
                    p.fill(Rect::new(row.x + GROW - 1.0, y, 1.0, row.bottom() - y), border);
                    // Its buttons stay in sight while the text scrolls.
                    let low = row.bottom().min(inside.bottom()).max(y + 22.0);
                    for (at, (can, icon, tip, command)) in [(more, "add-small", "Increase Hover Verbosity", "more"), (less, "remove-small", "Decrease Hover Verbosity", "less")].into_iter().enumerate() {
                        let spot = Rect::new(row.x + 5.0, low - 22.0 + at as f32 * 11.0, 12.0, 11.0);
                        let color = if can { theme.color("textLink.foreground") } else { theme.color("icon.foreground") };
                        p.icon(spot, codicon(icon), 11.0, if can { color } else { color.alpha(color.a * 0.6) });
                        p.region_with(spot, if can { Hit::HoverTool(index, command) } else { Hit::Nothing }, if can { Pointer::Hand } else { Pointer::Default }, Some(tip.into()));
                        if on == Some(if at == 0 { Stop::More(index) } else { Stop::Less(index) }) {
                            p.border(spot, 0.0, 1.0, outline);
                        }
                    }
                }
                part.text.paint(p, (row.x + left + 8.0, y + 4.0), |url| Hit::Link(Rc::from(url)));
                if !part.from.is_empty() {
                    let (x, line) = part.text.end();
                    let spot = Rect::new(row.x + 8.0 + x + 6.0, y + 4.0 + line, p.measure(&part.from, faint.font), 18.0);
                    p.text(spot, &part.from, faint);
                    if let Some(link) = &part.link {
                        p.hline(spot.x, spot.bottom() - 2.0, spot.w, faint.color);
                        p.region_with(spot, Hit::Link(Rc::from(link.as_str())), Pointer::Hand, Some(link.clone()));
                    }
                }
                let within = matches!(on, Some(Stop::Part(at) | Stop::More(at) | Stop::Less(at) | Stop::Copy(at)) if at == index);
                let button = Rect::new(row.right() - 28.0, y + 4.0, 24.0, 20.0);
                p.region_with(button, Hit::HoverTool(index, "copy"), Pointer::Hand, Some("Copy".into()));
                if within || self.hovered(row) {
                    if self.hovered(button) {
                        p.rounded(button, 3.0, theme.color("toolbar.hoverBackground"));
                    }
                    p.icon(button, codicon("copy"), 16.0, theme.color("icon.foreground"));
                }
                if on == Some(Stop::Copy(index)) {
                    p.border(button, 3.0, 1.0, outline);
                }
                if on == Some(Stop::Part(index)) {
                    p.border(row, 8.0, 1.0, outline);
                }
                y = row.bottom();
            }
        });
        let bar = super::list::Bar { content: height, scroll: hover.scroll, width: 10.0 };
        super::list::scrollbar(p, inside, &theme, bar, self.bar_state(inside, &Area::Hover), Hit::Scrollbar(Area::Hover));
        if on == Some(Stop::Whole) {
            p.border(whole, 8.0, 1.0, outline);
        }
        if !offers.is_empty() {
            let line = Rect::new(inside.x, inside.bottom(), inside.w, 23.0);
            p.clipped(line, |p| {
                // Its lower corners are those of the box.
                p.rounded(Rect { y: line.y - 8.0, h: line.h + 8.0, ..line }, 7.0, theme.color("editorHoverWidget.statusBarBackground"));
                p.hline(line.x, line.y, line.w, border.alpha(border.a * 0.5));
            });
            let mut x = line.x + 8.0;
            for (index, offer) in offers.iter().enumerate() {
                let width = p.measure(&offer.label, foot.font);
                let spot = Rect::new(x, line.y + 1.0, width, 22.0);
                if offer.command.is_empty() {
                    p.text(spot, &offer.label, foot.color(theme.color("editorHoverWidget.foreground")));
                    x += width;
                } else {
                    p.text(spot, &offer.label, foot);
                    p.region(spot, Hit::HoverAction(offer.command), Pointer::Hand);
                    x += width + 16.0;
                }
                if on == Some(Stop::Action(index)) {
                    p.border(Rect::new(spot.x, spot.y + 3.0, spot.w, 16.0), 0.0, 1.0, outline);
                }
            }
            if on == Some(Stop::Bar) {
                p.border(line, 8.0, 1.0, outline);
            }
        }
        self.hover.now = Some(hover);
    }

    pub fn scroll_hover(&mut self, by: f32) {
        if let Some(hover) = &mut self.hover.now {
            hover.scroll += by;
        }
    }

    /// Does what the last row of the box offers.
    pub fn hover_action(&mut self, command: &str) {
        if command.is_empty() {
            return;
        }
        let place = self.regions.iter().rev().find(|r| matches!(&r.hit, Hit::HoverAction(c) if *c == command)).map(|r| r.rect);
        let Some(mut hover) = self.hover.now.take() else { return };
        self.close_hover();
        self.focus_editor();
        if let (Some(fixes), Some(place)) = (hover.fixes.take().filter(|_| command == "editor.action.quickFix"), place) {
            return self.show_fixes(fixes, Some((place.x, place.bottom())), false);
        }
        // The problem it is about, and no other near it.
        let problem = hover.problem.and_then(|(range, severity)| self.documents.get(&hover.document)?.diagnostics.iter().find(|d| d.range == range && d.severity == severity).cloned());
        if let Some(problem) = problem {
            self.go_to_problem(problem);
        }
    }

    // Signatures.

    pub fn ask_signature(&mut self, trigger: Option<char>) {
        let Some((view, document)) = self.active() else { return };
        let (id, head) = (document.id, view.head());
        let position = lsp::position(&document.buffer, head);
        let again = self.signature.is_some();
        let context = match trigger {
            Some(c) => json!({"triggerKind": 2, "triggerCharacter": c.to_string(), "isRetrigger": again}),
            None => json!({"triggerKind": if again { 3 } else { 1 }, "isRetrigger": again}),
        };
        self.signature_round += 1;
        let round = self.signature_round;
        let asked = self.ask_server(id, "signatureHelpProvider", "textDocument/signatureHelp", json!({"position": position, "context": context}), move |app, found| {
            if app.signature_round != round {
                return;
            }
            let list = found["signatures"].as_array().cloned().unwrap_or_default();
            if list.is_empty() {
                app.signature = None;
                return;
            }
            let active = found["activeSignature"].as_u64().unwrap_or(0) as usize;
            app.signature = Some(Signature { active: active.min(list.len() - 1), parameter: found["activeParameter"].as_u64(), list, at: head, round, docs: None });
        });
        if !asked {
            self.signature = None;
        }
    }

    /// The cursor moved: the arguments may be others now, or it left them.
    pub fn signature_follow(&mut self) {
        let Some(signature) = &self.signature else { return };
        let Some((view, document)) = self.active() else {
            self.signature = None;
            return;
        };
        let head = view.head();
        if document.buffer.line_of(head).abs_diff(document.buffer.line_of(signature.at.min(document.buffer.len()))) > 20 {
            self.signature = None;
        } else if head != signature.at {
            self.ask_signature(None);
        }
    }

    pub fn signature_command(&mut self, id: &str) -> bool {
        if id == "editor.action.triggerParameterHints" {
            self.ask_signature(None);
            return true;
        }
        let cycle = self.config.bool("editor.parameterHints.cycle");
        let Some(signature) = &mut self.signature else { return false };
        let count = signature.list.len();
        // Without cycling, going past an end closes the box.
        match id {
            "closeParameterHints" => self.signature = None,
            "showNextParameterHint" if !cycle && signature.active + 1 >= count => self.signature = None,
            "showPrevParameterHint" if !cycle && signature.active == 0 => self.signature = None,
            "showNextParameterHint" => signature.active = (signature.active + 1) % count,
            "showPrevParameterHint" => signature.active = (signature.active + count - 1) % count,
            _ => return false,
        }
        true
    }

    pub fn has_signatures(&self) -> usize {
        self.signature.as_ref().map_or(0, |s| s.list.len())
    }

    pub fn paint_signature(&mut self, p: &mut Painter<Hit>) {
        let Some(mut signature) = self.signature.take() else { return };
        if self.focus != Focus::Editor {
            return;
        }
        let _ = signature.round;
        let Some(geometry) = self.geometries.get(&self.active_group).copied() else { return };
        let Some((view, document)) = self.active() else { return };
        let position = document.buffer.position(view.head());
        let (row, cell) = view.cell_of(&document.buffer, position, document.indent.tab);
        let top = geometry.row_y(view, row);
        let theme = self.theme.clone();
        let one = &signature.list[signature.active];
        let label = one["label"].as_str().unwrap_or_default().to_string();
        let number = one["activeParameter"].as_u64().or(signature.parameter).unwrap_or(0) as usize;
        let parameter = &one["parameters"][number];
        // The parameter being written is given by its place in the label, or by its text.
        let span = match &parameter["label"] {
            Value::Array(both) => {
                let units: Vec<usize> = both.iter().filter_map(|n| n.as_u64().map(|n| n as usize)).collect();
                let byte = |unit: usize| {
                    let mut at = 0;
                    label.char_indices().find(|(_, c)| { let here = at >= unit; at += c.len_utf16(); here }).map_or(label.len(), |(i, _)| i)
                };
                if units.len() == 2 { byte(units[0])..byte(units[1]) } else { 0..0 }
            }
            Value::String(text) => label.find(text.as_str()).map_or(0..0, |at| at..at + text.len()),
            _ => 0..0,
        };
        let docs = |value: &Value| match value {
            Value::String(text) => escape(text),
            value => value["value"].as_str().unwrap_or_default().to_string(),
        };
        if signature.docs.as_ref().is_none_or(|(of, _)| *of != signature.active * 1000 + number) {
            let mut text = docs(&parameter["documentation"]);
            let whole = docs(&one["documentation"]);
            if !text.is_empty() && !whole.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(&whole);
            signature.docs = Some((signature.active * 1000 + number, Rich::new(&text)));
        }
        let several = signature.list.len() > 1;
        let left = if several { 26.0 } else { 0.0 };
        let most = 440.0f32.min(p.size.0 - 40.0);
        let font = editor_font(self.config.number("editor.fontSize") as f32);
        let line = geometry.line_height;
        // The label is broken into lines as wide as the box.
        let per_line = ((most - left - 10.0) / p.measure("0", font)).floor().max(10.0) as usize;
        let chars: Vec<(usize, char)> = label.char_indices().collect();
        let lines: Vec<std::ops::Range<usize>> = chars.chunks(per_line).map(|c| c[0].0..c[c.len() - 1].0 + c[c.len() - 1].1.len_utf8()).collect();
        let setting = Setting { theme: &theme, languages: &self.languages, size: font.size, page: super::markdown::Page::No, images: &self.images };
        let mut docs_height = 0.0;
        let mut width = lines.iter().map(|l| p.measure(&label[l.clone()], font)).fold(0.0, f32::max) + 10.0;
        if let Some((_, rich)) = signature.docs.as_mut().filter(|(_, r)| !r.is_empty()) {
            rich.layout(p, setting, most - left - 15.0);
            docs_height = rich.height.min(200.0) + 16.0;
            width = width.max(rich.width + 15.0);
        }
        let wide = width + left + 2.0;
        let tall = (lines.len() as f32 * line + 8.0 + docs_height).max(if several { 40.0 } else { 0.0 }) + 2.0;
        let x = (geometry.text_x + cell as f32 * geometry.cell - view.scroll_x - left).clamp(4.0, (p.size.0 - wide - 4.0).max(4.0));
        let y = if top - tall > 30.0 { top - tall } else { top + geometry.line_height };
        let place = Rect::new(x.ceil(), y.round(), wide.round(), tall.round());
        p.lifted(place, 8.0);
        p.rounded(place, 8.0, theme.color("editorHoverWidget.background"));
        let border = theme.color("editorHoverWidget.border");
        p.border(place, 8.0, p.hairline(), border);
        p.region(place, Hit::Nothing, Pointer::Default);
        let ink = Ink { font, color: theme.color("editorHoverWidget.foreground") };
        if several {
            p.vline(place.x + left, place.y + 1.0, place.h - 2.0, border.alpha(border.a * 0.5));
            let count = format!("{}/{}", signature.active + 1, signature.list.len());
            self.paint_action(p, Rect::new(place.x + 3.0, place.y + 2.0, 20.0, 13.0), "chevron-up", ink.color, "", Hit::command("showPrevParameterHint"));
            p.text_center(Rect::new(place.x + 1.0, place.y + 14.0, left - 1.0, 12.0), &count, Ink { font: ui(10.0), ..ink });
            self.paint_action(p, Rect::new(place.x + 3.0, place.y + 25.0, 20.0, 13.0), "chevron-down", ink.color, "", Hit::command("showNextParameterHint"));
        }
        let from = place.x + left + 6.0;
        let mut y = place.y + 5.0;
        let bright = theme.color("editorHoverWidget.highlightForeground");
        for range in &lines {
            let mut x = from;
            for (part, on) in [(range.start..span.start.clamp(range.start, range.end), false), (span.start.clamp(range.start, range.end)..span.end.clamp(range.start, range.end), true), (span.end.clamp(range.start, range.end)..range.end, false)] {
                let look = if on { Ink { font: font.bold(), color: bright } } else { ink };
                let text = &label[part];
                p.text(Rect::new(x, y, wide, line), text, look);
                x += p.measure(text, font);
            }
            y += line;
        }
        if docs_height > 0.0
            && let Some((_, rich)) = &signature.docs
        {
            y += 4.0;
            p.hline(place.x + left + 1.0, y, place.w - left - 2.0, border.alpha(border.a * 0.5));
            p.clipped(Rect::new(from, y + 1.0, place.w - left - 8.0, docs_height - 2.0), |p| rich.paint(p, (from, y + 8.0), |url| Hit::Link(Rc::from(url))));
        }
        self.signature = Some(signature);
    }
}

/// Keeps text from being read as Markdown.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for (index, line) in text.lines().enumerate() {
        if index > 0 {
            out.push_str("  \n");
        }
        // Spaces at the start would make it code.
        let trimmed = line.trim_start_matches(' ');
        out.extend(std::iter::repeat_n('\u{a0}', line.len() - trimmed.len()));
        for c in trimmed.chars() {
            if matches!(c, '\\' | '`' | '*' | '_' | '{' | '}' | '[' | ']' | '<' | '>' | '(' | ')' | '#' | '+' | '-' | '.' | '!' | '|' | '~') {
                out.push('\\');
            }
            out.push(c);
        }
    }
    out
}

/// The texts of a hover, in any of the forms the protocol has had for them.
fn contents(value: &Value) -> Vec<String> {
    match value {
        Value::String(text) if !text.trim().is_empty() => vec![text.clone()],
        Value::Array(all) => all.iter().flat_map(contents).collect(),
        Value::Object(_) => {
            let text = value["value"].as_str().unwrap_or_default();
            if text.trim().is_empty() {
                return Vec::new();
            }
            match (value["language"].as_str(), value["kind"].as_str()) {
                (Some(language), _) => vec![format!("```{language}\n{text}\n```")],
                (None, Some("plaintext")) => vec![escape(text)],
                _ => vec![text.to_string()],
            }
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hovers_come_in_many_forms() {
        assert_eq!(contents(&json!("a")), ["a"]);
        assert_eq!(contents(&json!({"kind": "markdown", "value": "*a*"})), ["*a*"]);
        assert_eq!(contents(&json!({"kind": "plaintext", "value": "a*b"})), ["a\\*b"]);
        assert_eq!(contents(&json!([{"language": "rust", "value": "fn a()"}, "text", ""])), ["```rust\nfn a()\n```", "text"]);
        assert!(contents(&Value::Null).is_empty());
    }
}
