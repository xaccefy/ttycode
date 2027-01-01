//! What the list of completions looks like, with the details beside it.

use std::rc::Rc;
use std::time::Duration;

use serde_json::{Value, json};

use super::list::List;
use super::markdown::{Rich, Setting};
use super::outline::kind_icon;
use super::suggest::{Suggest, Suggestion, Told};
use super::{App, Area, Focus, Hit};
use crate::gfx::{Color, Ink, Painter, Pointer, Rect, editor_font, icons::codicon};
use crate::term::input::{Key, KeyEvent};

/// The least a list and its details can be made to be, and the width they begin with.
const NARROWEST: f32 = 220.0;
const WIDTH: f32 = 430.0;
const DOCS_WIDTH: f32 = 330.0;
/// Room that is left free at the edges of the window.
const MARGIN: (f32, f32) = (14.0, 22.0);

/// How the list is laid out, and the details of the item in focus.
#[derive(Default)]
pub struct Look {
    /// The details as they were laid out, for the item with this number.
    docs: Option<(usize, String, Rich)>,
    pub scroll: f32,
    /// The details have the keyboard.
    pub focused: bool,
    /// Shows the numbers behind the order instead.
    pub explain: bool,
    /// Where they were painted, inside of their borders.
    pub place: Rect,
    pub docs_place: Rect,
    /// Whether the list is above the line, and the details left of it.
    above: bool,
    west: bool,
    content: f32,
    /// The size the details were dragged to.
    docs_size: Option<(f32, f32)>,
}

impl Look {
    /// What stays when the list is made anew.
    pub fn carried(&self) -> Look {
        Look { explain: self.explain, docs_size: self.docs_size, above: self.above, ..Look::default() }
    }

    /// The details have changed.
    pub fn forget(&mut self) {
        self.docs = None;
    }

    pub fn text(&self) -> String {
        self.docs.as_ref().map(|(_, detail, rich)| [detail.as_str(), &rich.text()].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n")).unwrap_or_default()
    }

    /// Commands that scroll the details while they have the keyboard.
    pub fn command(&mut self, id: &str) -> bool {
        self.scroll = match id {
            "selectNextPageSuggestion" => self.scroll + 80.0,
            "selectPrevPageSuggestion" => self.scroll - 80.0,
            "selectFirstSuggestion" => 0.0,
            "selectLastSuggestion" => f32::MAX,
            _ => return false,
        };
        true
    }
}

/// The color a completion stands for, when that is what it is about.
fn shown_color(item: &Suggestion) -> Option<Color> {
    if item.kind != "color" {
        return None;
    }
    let documentation = item.documentation.as_ref().map_or("", |(text, _)| text.as_str());
    [item.label.as_str(), item.detail.as_str(), documentation].into_iter().find_map(|text| crate::theme::color::parse_hex(text.trim()).or_else(|| crate::lsp::inside::color::parse(text.trim())))
}

/// The detail in lines: as it is where it has some that are indented, else as wide as there is room.
fn detail_lines(p: &Painter<Hit>, detail: &str, ink: Ink, width: f32) -> Vec<String> {
    if detail.lines().skip(1).any(|line| line.starts_with([' ', '\t'])) {
        return detail.lines().map(|line| p.shorten(&line.replace('\t', "        "), ink.font, width).into_owned()).collect();
    }
    let mut out = Vec::new();
    let mut line = String::new();
    for c in detail.split_whitespace().collect::<Vec<_>>().join(" ").chars() {
        line.push(c);
        if p.measure(&line, ink.font) > width {
            line.pop();
            out.push(std::mem::take(&mut line));
            line.extend((c != ' ').then_some(c));
        }
    }
    out.extend((!line.is_empty()).then_some(line));
    out
}

impl App {
    fn suggest_size(&self) -> f32 {
        let own = self.config.number("editor.suggestFontSize") as f32;
        if own > 0.0 { own } else { self.config.number("editor.fontSize") as f32 }
    }

    fn suggest_row(&self) -> f32 {
        let own = self.config.number("editor.suggestLineHeight") as f32;
        if own > 0.0 { own.max(8.0) } else { super::code::line_height(&self.config, self.config.number("editor.fontSize") as f32).max(8.0) }
    }

    /// Whether the details show beside the list, which is remembered.
    pub fn details_shown(&self) -> bool {
        self.store.get("expandSuggestionDocs") == true
    }

    pub fn show_details(&mut self, on: bool) {
        self.remember("expandSuggestionDocs", if on { json!(true) } else { Value::Null });
        if !on && let Some(now) = &mut self.suggest.now {
            now.look.focused = false;
        }
    }

    pub fn paint_suggest(&mut self, p: &mut Painter<Hit>) {
        if self.focus != Focus::Editor {
            return self.close_suggest();
        }
        // A frame forgets when to wake, and one may be drawn before the time to ask has come.
        self.suggest_wake();
        let Some(mut suggest) = self.suggest.now.take() else {
            let anchor = self.pending_suggest().filter(|pending| self.says_loading(pending)).map(|s| s.anchor());
            if let Some((_, at)) = anchor {
                self.paint_suggest_message(p, at, "Loading...");
            }
            return;
        };
        if suggest.shown.is_empty() {
            self.paint_suggest_message(p, suggest.anchor().1, "No suggestions.");
        } else {
            self.paint_suggestions(p, &mut suggest);
        }
        self.suggest.now = Some(suggest);
    }

    /// Where the cell of a place in the active file is: its left edge, and the top of its row.
    fn cell_place(&self, at: usize) -> Option<(f32, f32, f32)> {
        let geometry = self.geometries.get(&self.active_group)?;
        let (view, document) = self.active()?;
        let position = document.buffer.position(at.min(document.buffer.len()));
        let (row, cell) = view.cell_of(&document.buffer, position, document.indent.tab);
        Some((geometry.text_x + cell as f32 * geometry.cell - view.scroll_x, geometry.row_y(view, row), geometry.line_height))
    }

    fn paint_box(&self, p: &mut Painter<Hit>, place: Rect, focused: bool) {
        p.shadow(place, 8.0, 8.0, 2.0, self.color("widget.shadow"));
        p.rounded(place, 8.0, self.color("editorSuggestWidget.background"));
        p.border(place, 8.0, p.hairline(), self.color(if focused { "focusBorder" } else { "editorSuggestWidget.border" }));
    }

    /// Says something in the place of the list.
    fn paint_suggest_message(&mut self, p: &mut Painter<Hit>, at: usize, text: &str) {
        let Some((x, top, line)) = self.cell_place(at) else { return };
        let row = self.suggest_row();
        let width = WIDTH / 2.0 + 2.0;
        let place = Rect::new(x.clamp(0.0, (p.size.0 - width).max(0.0)).round(), (top + line).round(), width, row + 4.0);
        self.paint_box(p, place, false);
        p.region(place, Hit::Scroll(Area::Suggest), Pointer::Default);
        let ink = Ink { font: editor_font(self.suggest_size()), color: self.color("editorSuggestWidget.foreground") };
        p.text(Rect::new(place.x + 23.0, place.y, width, place.h), text, ink);
    }

    fn paint_suggestions(&mut self, p: &mut Painter<Hit>, suggest: &mut Suggest) {
        // It hangs from where the word began that is being completed.
        let Some((x, top, line)) = self.cell_place(self.active().map_or(0, |(view, _)| view.head())) else { return };
        let row = self.suggest_row();
        let status = if self.config.bool("editor.suggest.showStatusBar") { row } else { 0.0 };
        let size = self.store.get("suggestWidget.size");
        let kept = |key: &str| size[key].as_f64().map(|n| n as f32);
        let wanted = (kept("width").unwrap_or(WIDTH), kept("height").unwrap_or(status + 12.0 * row));
        let full = status + suggest.shown.len() as f32 * row;
        let width = wanted.0.clamp(NARROWEST, (p.size.0 - 2.0 - 2.0 * MARGIN.0).max(NARROWEST));
        // Below the line where there is room, else above it if there is more.
        let below = (p.size.1 - top - line - MARGIN.1 - 2.0).min(full);
        let above = (top - MARGIN.1 - 2.0).min(full);
        let height = wanted.1.clamp(row + status, below.max(above).max(row + status)).min(full);
        let up = height > below && above > below;
        let height = height.min(if up { above } else { below }).max(row + status);
        let x = x.min(p.size.0 - width - 2.0 - MARGIN.0).max(0.0).round();
        let y = if up { top - height - 2.0 } else { top + line };
        let place = Rect::new(x, y.round(), width + 2.0, height + 2.0);
        suggest.look.place = place;
        suggest.look.above = up;
        self.paint_box(p, place, false);
        p.region(place, Hit::Scroll(Area::Suggest), Pointer::Default);
        let inside = Rect::new(place.x + 1.0, place.y + 1.0, width, height - status);
        suggest.list.row = Some(row);
        suggest.list.layout(suggest.shown.len(), inside.h);
        let details = self.details_shown();
        let mut list = std::mem::take(&mut suggest.list);
        p.clipped(inside, |p| {
            for at in list.visible() {
                self.paint_suggestion(p, suggest, &list, at, inside, details);
            }
        });
        let bar = super::list::Bar { content: suggest.shown.len() as f32 * row, scroll: list.scroll, width: 10.0 };
        super::list::scrollbar(p, inside, &self.theme.clone(), bar, self.bar_state(inside, &Area::Suggest), Hit::Scrollbar(Area::Suggest));
        std::mem::swap(&mut suggest.list, &mut list);
        if status > 0.0 {
            self.paint_suggest_status(p, Rect::new(inside.x, inside.bottom(), inside.w, status));
        }
        self.sashes(p, place, "list", (up, !up, true, false));
        if details {
            self.paint_details(p, suggest);
        }
    }

    /// The edges a box can be dragged by: its top, bottom, right and left side.
    fn sashes(&self, p: &mut Painter<Hit>, place: Rect, name: &'static str, (north, south, east, west): (bool, bool, bool, bool)) {
        const EDGE: f32 = 4.0;
        let mut edge = |rect: Rect, side: &'static str, pointer: Pointer| p.region(rect, Hit::SuggestEdge(name, side), pointer);
        let (across, down) = (Rect::new(place.x, place.y - EDGE / 2.0, place.w, EDGE), Rect::new(place.x - EDGE / 2.0, place.y, EDGE, place.h));
        if north {
            edge(across, "n", Pointer::RowResize);
        }
        if south {
            edge(Rect { y: place.bottom() - EDGE / 2.0, ..across }, "s", Pointer::RowResize);
        }
        if east {
            edge(Rect { x: place.right() - EDGE / 2.0, ..down }, "e", Pointer::ColumnResize);
        }
        if west {
            edge(down, "w", Pointer::ColumnResize);
        }
        // The corners pull both ways.
        let corner = |x: f32, y: f32| Rect::new(x - EDGE, y - EDGE, 2.0 * EDGE, 2.0 * EDGE);
        for (on, side, x, y) in [(north && east, "ne", place.right(), place.y), (south && east, "se", place.right(), place.bottom()), (north && west, "nw", place.x, place.y), (south && west, "sw", place.x, place.bottom())] {
            if on {
                edge(corner(x, y), side, if matches!(side, "ne" | "sw") { Pointer::RisingResize } else { Pointer::FallingResize });
            }
        }
    }

    fn paint_suggestion(&self, p: &mut Painter<Hit>, suggest: &Suggest, list: &List, at: usize, inside: Rect, details: bool) {
        let theme = &self.theme;
        let line = list.rect(inside, at);
        let row = &suggest.shown[at];
        let item = &suggest.all[row.item];
        let focused = list.focus == Some(at);
        let hovered = self.hovered(line);
        let font = editor_font(self.suggest_size());
        let mut ink = Ink { font, color: theme.color("editorSuggestWidget.foreground") };
        let mut bright = theme.color("editorSuggestWidget.highlightForeground");
        if focused {
            p.rounded(line, 4.0, theme.color("editorSuggestWidget.selectedBackground"));
            if let Some(color) = theme.get("editorSuggestWidget.selectedForeground") {
                ink.color = color;
            }
            bright = theme.color("editorSuggestWidget.focusHighlightForeground");
        } else if hovered {
            p.rounded(line, 4.0, theme.color("list.hoverBackground"));
        }
        let mut left = line.x + 2.0;
        if self.config.bool("editor.suggest.showIcons") {
            let place = Rect::new(left, line.y, 16.0, line.h);
            let path = std::path::Path::new(&item.label);
            let file = match item.kind {
                "file" => self.icons.file(path, &self.languages.detect(path, "")),
                "folder" => self.icons.folder(path, false, false),
                _ => None,
            };
            if let Some(color) = shown_color(item) {
                let square = Rect::new(left + 4.0, line.y + (line.h - 10.0) / 2.0, 10.0, 10.0);
                p.fill(square, color);
                p.border(square, 0.0, p.hairline(), Color::hex(0));
            } else if let Some(icon) = file {
                super::fileicons::paint_file_icon(p, place, &icon, font.size, 1.0);
            } else {
                let (icon, color) = kind_icon(item.kind, theme);
                let color = if focused { theme.get("editorSuggestWidget.selectedIconForeground").unwrap_or(ink.color) } else { color };
                p.icon(place, codicon(icon), 16.0, color);
            }
            left += 20.0;
        }
        let label_ink = if item.deprecated { ink.fade(0.66) } else { ink };
        let label = Rect::new(left, line.y, line.right() - left - 10.0, line.h);
        let mut x = left + super::text_marked(p, label, &item.label.replace('\n', "⏎"), &row.marks, label_ink, bright);
        if item.deprecated {
            p.hline(left, (line.y + line.h / 2.0).round(), x - left, label_ink.color);
        }
        if !item.signature.is_empty() {
            x += p.text_fit(Rect::new(x, line.y, (line.right() - x - 10.0).max(0.0), line.h), &item.signature, ink.fade(0.6));
        }
        // What the server says apart shows always, the detail only on the row in focus.
        let more = focused && hovered && !details && item.has_details();
        let edge = line.right() - 10.0;
        let end = if more { edge - 26.0 } else { edge };
        let text = match (item.labelled, focused && !details) {
            _ if !self.config.bool("editor.suggest.showInlineDetails") => String::new(),
            (true, _) => item.qualifier.replace(['\r', '\n'], ""),
            (false, true) => item.detail.replace(['\r', '\n'], ""),
            _ => String::new(),
        };
        let small = Ink { font: editor_font(font.size * 0.85), color: ink.color };
        let room = end - x - 1.1 * small.font.size;
        if !text.is_empty() && room > 10.0 {
            let width = p.measure(&text, small.font).min(room);
            p.text_fit(Rect::new(end - width, line.y, width + 1.0, line.h), &text, small);
        }
        p.region(line, Hit::Suggestion(at), Pointer::Hand);
        if more {
            let place = Rect::new(edge - 18.0, line.y, 18.0, line.h);
            p.icon(place, codicon("chevron-right"), 14.0, ink.color);
            p.region_with(place, Hit::command("toggleSuggestionDetails"), Pointer::Hand, Some("Read More".into()));
        }
    }

    /// What can be done with the item in focus, below the list.
    fn paint_suggest_status(&self, p: &mut Painter<Hit>, place: Rect) {
        p.hline(place.x, place.y, place.w, self.color("editorSuggestWidget.border"));
        let ink = Ink::new(self.suggest_size() * 0.8, self.color("editorSuggestWidgetStatus.foreground"));
        let Some(item) = self.focused_suggestion() else { return };
        let language = self.active().map(|(_, d)| d.language.clone()).unwrap_or_default();
        let (first, second) = if self.config.str_for("editor.suggest.insertMode", &language) == "replace" { ("Replace", "Insert") } else { ("Insert", "Replace") };
        let mut deeds = vec![(first, "acceptSelectedSuggestion", " (Enter)")];
        if item.replaces_more() {
            deeds.push((second, "acceptAlternativeSelectedSuggestion", " (Shift+Enter)"));
        } else {
            deeds[0].0 = "Insert";
        }
        let mut x = place.x + 4.0;
        for (at, (name, command, keys)) in deeds.iter().enumerate() {
            let text = format!("{name}{keys}{}", if at + 1 < deeds.len() { ", " } else { "" });
            let rect = Rect::new(x, place.y, p.measure(&text, ink.font), place.h);
            p.text(rect, &text, ink);
            p.region(rect, Hit::command(command), Pointer::Hand);
            x = rect.right() + 4.0;
        }
        if item.has_details() || item.told != Told::All {
            let text = self.hint(if self.details_shown() { "Show Less" } else { "Show More" }, "toggleSuggestionDetails");
            let width = p.measure(&text, ink.font);
            let rect = Rect::new(place.right() - width - 4.0, place.y, width, place.h);
            p.text(rect, &text, ink);
            p.region(rect, Hit::command("toggleSuggestionDetails"), Pointer::Hand);
        }
    }

    fn paint_details(&mut self, p: &mut Painter<Hit>, suggest: &mut Suggest) {
        let Some(at) = suggest.list.focus.filter(|at| *at < suggest.shown.len()) else { return };
        let index = suggest.shown[at].item;
        let item = &suggest.all[index];
        let loading = match item.told {
            Told::Asked(since) if !suggest.look.explain => {
                let left = Duration::from_millis(250).saturating_sub(since.elapsed());
                if !left.is_zero() {
                    self.wake_in(left);
                }
                left.is_zero()
            }
            _ => false,
        };
        if !loading && !item.has_details() && !suggest.look.explain {
            return;
        }
        if suggest.look.docs.as_ref().is_none_or(|(of, ..)| *of != index) || loading {
            let (detail, rich) = if loading {
                ("Loading...".to_string(), Rich::default())
            } else if suggest.look.explain {
                let Some((detail, text)) = self.active().and_then(|(_, document)| suggest.explained(at, document)) else { return };
                (detail, Rich::new(&format!("```\n{text}```")))
            } else {
                let rich = match &item.documentation {
                    Some((documentation, true)) => Rich::new(documentation),
                    Some((documentation, false)) => Rich::plain(documentation),
                    None => Rich::default(),
                };
                (item.detail.clone(), rich)
            };
            suggest.look.docs = Some((index, detail, rich));
        }
        let look = &mut suggest.look;
        let place = look.place;
        let (size, line) = (self.suggest_size(), self.suggest_row());
        let (screen, theme) = (p.size, self.theme.clone());
        let ink = Ink::new(size, theme.color("editorSuggestWidget.foreground"));
        let faint = Ink { font: editor_font(size), ..ink }.fade(0.7);
        // Right of the list, else left, else below or above it.
        let wide = look.docs_size.map_or(DOCS_WIDTH, |(w, _)| w);
        let rooms = [screen.0 - (place.right() + 1.0 + MARGIN.0), place.x - 1.0 - MARGIN.0];
        let side = rooms.iter().position(|room| *room >= wide).or_else(|| (look.above || screen.1 - place.bottom() < 100.0).then(|| usize::from(rooms[1] > rooms[0])));
        let width = match side {
            Some(side) => wide.min(rooms[side]),
            None => place.w - 2.0,
        };
        let Some((_, detail, rich)) = look.docs.as_mut() else { return };
        let lines = detail_lines(p, detail, faint, width - 29.0);
        rich.layout(p, Setting { theme: &theme, languages: &self.languages, size, page: super::markdown::Page::No, images: &self.images }, width - 10.0);
        let head = if lines.is_empty() { 0.0 } else { lines.len() as f32 * line + if rich.is_empty() { 8.0 } else { 16.0 } };
        let content = head + if rich.is_empty() { 0.0 } else { rich.height + 8.0 };
        let wanted = look.docs_size.map_or(content, |(_, h)| h).max(2.0 * line);
        let wanted = if look.docs_size.is_none() { content.max(line + 8.0) } else { wanted };
        let down = screen.1 - place.y - 2.0 - MARGIN.1;
        let up = place.bottom() - 2.0 - MARGIN.1;
        let spot = match side {
            Some(side) => {
                let x = if side == 0 { place.right() - 1.0 } else { place.x - width - 1.0 };
                // Beside a list above the line the details grow upwards.
                let top = if look.above { wanted > up && down > up } else { wanted <= down || down >= up };
                let height = wanted.min(if top { down } else { up });
                let y = if top || height <= place.h - 2.0 { place.y } else { place.bottom() - height - 2.0 };
                Rect::new(x, y, width + 2.0, height + 2.0)
            }
            None => Rect::new(place.x, place.bottom() - 1.0, width + 2.0, wanted.min(screen.1 - place.bottom() - MARGIN.1).max(line) + 2.0),
        };
        look.docs_place = spot;
        look.west = side == Some(1);
        look.content = content;
        look.scroll = look.scroll.clamp(0.0, (content + 2.0 - spot.h).max(0.0));
        let (scroll, focused) = (look.scroll, look.focused);
        self.paint_box(p, spot, focused);
        p.region(spot, Hit::Scroll(Area::SuggestDocs), Pointer::Default);
        let inner = Rect::new(spot.x + 1.0, spot.y + 1.0, spot.w - 2.0, spot.h - 2.0);
        p.clipped(inner, |p| {
            let mut y = spot.y + 5.0 - scroll;
            for text in &lines {
                p.text(Rect::new(spot.x + 6.0, y, width - 29.0, line), text, faint);
                y += line;
            }
            rich.paint(p, (spot.x + 6.0, spot.y + 5.0 + if lines.is_empty() { 0.0 } else { lines.len() as f32 * line + 12.0 } - scroll), |url| Hit::Link(Rc::from(url)));
        });
        let bar = super::list::Bar { content, scroll, width: 10.0 };
        super::list::scrollbar(p, inner, &theme, bar, self.bar_state(inner, &Area::SuggestDocs), Hit::Scrollbar(Area::SuggestDocs));
        self.paint_action(p, Rect::new(spot.right() - 21.0, spot.y + 6.0, 18.0, 18.0), "close", ink.color, "Close", Hit::command("toggleSuggestionDetails"));
        let upwards = suggest.look.above && spot.bottom() == place.bottom();
        self.sashes(p, spot, "docs", (upwards, !upwards, side != Some(1), side == Some(1)));
    }

    /// What can be scrolled in the details: how much there is, and how far it is.
    pub fn suggest_docs_bar(&self) -> Option<super::list::Bar> {
        let look = &self.suggest.now.as_ref()?.look;
        Some(super::list::Bar { content: look.content, scroll: look.scroll, width: 10.0 })
    }

    pub fn scroll_suggest(&mut self, docs: bool, by: f32) {
        if let Some(suggest) = &mut self.suggest.now {
            if docs { suggest.look.scroll = (suggest.look.scroll + by).max(0.0) } else { suggest.list.scroll_by(by) }
        }
    }

    /// How large the list or its details are, for dragging one of their edges.
    pub fn suggest_extent(&self, name: &str) -> Vec<f32> {
        let Some(suggest) = &self.suggest.now else { return Vec::new() };
        let place = if name == "docs" { suggest.look.docs_place } else { suggest.look.place };
        vec![place.w - 2.0, place.h - 2.0]
    }

    /// An edge was dragged so far from where it was when the box had this size.
    pub fn drag_suggest(&mut self, name: &str, side: &str, was: &[f32], (dx, dy): (f32, f32)) {
        let &[width, height] = was else { return };
        let row = self.suggest_row();
        let grown = |side_a: char, side_b: char, size: f32, by: f32| if side.contains(side_a) { size + by } else if side.contains(side_b) { size - by } else { size };
        let (width, height) = (grown('e', 'w', width, dx).max(NARROWEST), grown('s', 'n', height, dy).max(row));
        if name == "docs" {
            if let Some(suggest) = &mut self.suggest.now {
                suggest.look.docs_size = Some((width, height.max(2.0 * row)));
            }
            return;
        }
        // Only the side that was dragged is kept; a list of few rows says nothing about others.
        let mut size = self.store.get("suggestWidget.size").clone();
        if !size.is_object() {
            size = json!({});
        }
        if side.contains(['e', 'w']) {
            size["width"] = json!(width);
        }
        if side.contains(['n', 's']) {
            size["height"] = json!(height.max(row * 4.3).ceil());
        }
        self.store.set("suggestWidget.size", size);
    }

    /// A key while the details have the keyboard: most give it back to the text. True when it was
    /// for them.
    pub fn details_key(&mut self, event: &KeyEvent) -> bool {
        let Some(suggest) = self.suggest.now.as_mut().filter(|s| s.look.focused) else { return false };
        let command = match event.key {
            Key::PageDown => "selectNextPageSuggestion",
            Key::PageUp => "selectPrevPageSuggestion",
            Key::Home => "selectFirstSuggestion",
            Key::End => "selectLastSuggestion",
            Key::Char('c') if event.mods.ctrl => {
                return self.suggest_command("suggestWidgetCopy");
            }
            _ => {
                suggest.look.focused = false;
                return false;
            }
        };
        suggest.look.command(command)
    }
}
