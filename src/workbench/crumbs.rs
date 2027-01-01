//! The path above a file: its folders, the file, and what the cursor is in.

use std::path::PathBuf;

use super::fileicons::paint_file_icon;
use super::groups::{Content, GroupId};
use super::{App, Focus, Hit};
use crate::editor::document::Origin;
use crate::gfx::{Ink, Painter, Pointer, Rect, icons::codicon};

/// A part of the path above a file.
struct Crumb {
    name: String,
    path: PathBuf,
    /// How deep a symbol is nested, and its kind; none for what stands for all of them.
    symbol: Option<(usize, Option<&'static str>)>,
}

impl App {
    /// Whether the active tab of a group has a path to show above it.
    pub fn has_crumbs(&self, id: GroupId) -> bool {
        let tab = self.groups.iter().find(|g| g.id == id).and_then(|g| g.tab());
        match tab.map(|t| &t.content) {
            // What was never saved is nowhere yet.
            Some(Content::Code(view)) => self.documents.get(&view.document).is_some_and(|d| !matches!(d.origin, Origin::Untitled(_))),
            // Nor are texts made up for a comparison.
            Some(Content::Diff(_)) => tab.and_then(|t| self.tab_path(t)).is_some(),
            Some(Content::Image(_) | Content::Binary(_)) => true,
            _ => false,
        }
    }

    /// What the path above a file is made of: folders, the file, and the symbols around the cursor.
    fn crumbs_of(&self, id: GroupId) -> Vec<Crumb> {
        let Some(tab) = self.groups.iter().find(|g| g.id == id).and_then(|g| g.tab()) else { return Vec::new() };
        let mut parts: Vec<Crumb> = Vec::new();
        match self.tab_path(tab) {
            Some(path) if self.config.str("breadcrumbs.filePath") != "off" => {
                let root = self.folders.iter().find(|f| path.starts_with(f)).cloned();
                let shown = root.as_ref().and_then(|r| path.strip_prefix(r).ok()).unwrap_or(&path).to_path_buf();
                let mut at = root.unwrap_or_default();
                for part in shown.components() {
                    at.push(part);
                    if !matches!(part, std::path::Component::RootDir) {
                        parts.push(Crumb { name: part.as_os_str().to_string_lossy().into_owned(), path: at.clone(), symbol: None });
                    }
                }
                if self.config.str("breadcrumbs.filePath") == "last" {
                    parts.drain(..parts.len().saturating_sub(1));
                }
            }
            Some(_) => {}
            None => parts.push(Crumb { name: self.tab_name(tab), path: PathBuf::new(), symbol: None }),
        }
        let mode = self.config.str("breadcrumbs.symbolPath");
        if id == self.active_group
            && mode != "off"
            && let Some((view, document)) = self.active()
            && self.outline.made_for.is_some_and(|(of, _)| of == document.id)
            && !self.outline.symbols.is_empty()
        {
            let mut symbols: Vec<Crumb> = self.symbols_at(view.head()).into_iter().enumerate().map(|(depth, s)| Crumb { name: s.name.clone(), path: PathBuf::new(), symbol: Some((depth, Some(s.kind))) }).collect();
            if mode == "last" {
                symbols.drain(..symbols.len().saturating_sub(1));
            }
            // Outside of all of them there is still something to choose from.
            if symbols.is_empty() {
                symbols.push(Crumb { name: "…".into(), path: PathBuf::new(), symbol: Some((0, None)) });
            }
            parts.extend(symbols);
        }
        parts
    }

    /// Draws the path in a line of its own below the tabs.
    pub fn paint_crumbs(&mut self, p: &mut Painter<Hit>, id: GroupId, rect: Rect) {
        let theme = self.theme.clone();
        p.fill(rect, theme.color("breadcrumb.background"));
        p.region(rect, Hit::Group(id), Pointer::Default);
        if rect.h > 22.0 {
            p.hline(rect.x, rect.bottom() - 1.0, rect.w, theme.color("editorWidget.border"));
        }
        let rect = Rect { h: 22.0, ..rect };
        self.paint_path(p, id, rect, false);
    }

    /// Draws the path beside the name of a file, where there is only one tab.
    pub fn paint_crumbs_inline(&mut self, p: &mut Painter<Hit>, id: GroupId, rect: Rect, italic: bool) {
        let theme = self.theme.clone();
        let mut ink = Ink::new(11.7, theme.color("breadcrumb.foreground"));
        if italic {
            ink = ink.italic();
        }
        let parts = self.crumbs_of(id);
        let icons = self.config.bool("breadcrumbs.icons");
        p.clipped(rect, |p| {
            let mut x = rect.x;
            for (index, crumb) in parts.into_iter().enumerate() {
                let start = x;
                if index > 0 {
                    x += p.text(Rect::new(x, rect.y, 10.0, rect.h), "/", ink);
                }
                if let Some((_, Some(kind))) = crumb.symbol.filter(|_| icons) {
                    let (icon, color) = super::outline::kind_icon(kind, &theme);
                    p.icon(Rect::new(x + 1.0, rect.y, 14.4, rect.h), codicon(icon), 14.4, color);
                    x += 18.0;
                }
                let width = p.measure(&crumb.name, ink.font);
                self.paint_crumb(p, id, Rect::new(start, rect.y, x + width - start, rect.h), x, index, crumb, ink);
                x += width;
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_crumb(&self, p: &mut Painter<Hit>, id: GroupId, place: Rect, text: f32, index: usize, crumb: Crumb, ink: Ink) {
        let chosen = self.focus == Focus::Crumbs && id == self.active_group && self.crumb == index;
        let color = if chosen || self.hovered(place) && self.menu.is_none() { self.color("breadcrumb.focusForeground") } else { ink.color };
        p.text(Rect { x: text, ..place }, &crumb.name, ink.color(color));
        if chosen {
            // As the underline of a link.
            let line = p.baseline(place.y, place.h, ink.font) + 2.0;
            p.hline(text, line, place.right() - text, color);
        }
        match crumb.symbol {
            Some((depth, _)) => p.region(place, Hit::CrumbSymbol(id, depth), Pointer::Hand),
            None if !crumb.path.as_os_str().is_empty() => p.region(place, Hit::Crumb(id, crumb.path), Pointer::Hand),
            None => {}
        }
    }

    fn paint_path(&mut self, p: &mut Painter<Hit>, id: GroupId, rect: Rect, italic: bool) {
        let theme = self.theme.clone();
        let Some(tab) = self.groups.iter().find(|g| g.id == id).and_then(|g| g.tab()) else { return };
        let mut ink = Ink::new(13.0, theme.color("breadcrumb.foreground"));
        if italic {
            ink = ink.italic();
        }
        let icon = self.tab_icon(tab);
        let icons = self.config.bool("breadcrumbs.icons");
        let parts = self.crumbs_of(id);
        let file_at = parts.iter().rposition(|c| c.symbol.is_none());
        let last = parts.len().saturating_sub(1);
        let before = |index: usize, crumb: &Crumb| match crumb.symbol {
            Some((_, kind)) => if icons && kind.is_some() { 19.0 } else { 0.0 },
            None => if file_at == Some(index) && icons && icon.is_some() { 22.0 } else { 0.0 },
        };
        let whole: f32 = 16.0 + parts.iter().enumerate().map(|(i, c)| before(i, c) + p.measure(&c.name, ink.font) + if i == last { 8.0 } else { 16.0 }).sum::<f32>();
        // The end is what counts where there is no room for all.
        let mut x = rect.x + 16.0 - (whole - rect.w).max(0.0);
        p.clipped(rect, |p| {
            for (index, crumb) in parts.into_iter().enumerate() {
                let start = x;
                x += before(index, &crumb);
                match crumb.symbol {
                    Some((_, Some(kind))) if x > start => {
                        let (icon, color) = super::outline::kind_icon(kind, &theme);
                        p.icon(Rect::new(start, rect.y, 16.0, rect.h), codicon(icon), 16.0, color);
                    }
                    None if x > start => {
                        if let Some(icon) = &icon {
                            paint_file_icon(p, Rect::new(start, rect.y, 16.0, rect.h), icon, 13.0, 1.0);
                        }
                    }
                    _ => {}
                }
                let width = p.measure(&crumb.name, ink.font);
                self.paint_crumb(p, id, Rect::new(start, rect.y, x + width - start, rect.h), x, index, crumb, ink);
                x += width;
                if index != last {
                    p.icon(Rect::new(x, rect.y, 16.0, rect.h), codicon("chevron-right"), 16.0, ink.color);
                    x += 16.0;
                }
            }
        });
    }

    /// Offers what stands beside a part of the path.
    fn pick_crumb(&mut self, index: usize) {
        let Some(crumb) = self.crumbs_of(self.active_group).into_iter().nth(index) else { return };
        match crumb.symbol {
            Some((depth, _)) => self.pick_symbol_beside(depth),
            None => self.pick_beside(&crumb.path),
        }
    }

    pub fn crumbs_command(&mut self, id: &str) -> bool {
        let Some(name) = id.strip_prefix("breadcrumbs.") else { return false };
        let count = self.crumbs_of(self.active_group).len();
        match name {
            "toggleToOn" | "focus" | "focusAndSelect" if count > 0 => {
                if !self.config.bool("breadcrumbs.enabled") {
                    self.write_setting("breadcrumbs.enabled", serde_json::json!(true));
                }
                self.focus = Focus::Crumbs;
                self.crumb = count - 1;
                if name != "focus" {
                    self.pick_crumb(count - 1);
                }
            }
            "focusNext" | "focusNextWithPicker" => self.crumb = (self.crumb + 1).min(count.saturating_sub(1)),
            "focusPrevious" | "focusPreviousWithPicker" => self.crumb = self.crumb.saturating_sub(1),
            "selectFocused" => self.pick_crumb(self.crumb),
            "revealFocused" | "revealFocusedFromTreeAside" => {
                let crumb = self.crumbs_of(self.active_group).into_iter().nth(self.crumb);
                match crumb {
                    Some(Crumb { symbol: Some((depth, _)), .. }) => {
                        let symbol = self.active().map(|(view, _)| view.head()).and_then(|head| self.symbols_at(head).into_iter().nth(depth));
                        if let Some(symbol) = symbol {
                            self.go_to_offset(symbol.name_range.start);
                        }
                    }
                    Some(crumb) if !crumb.path.as_os_str().is_empty() => {
                        self.show_viewlet(super::Viewlet::Explorer, true);
                        self.reveal_in_explorer(&crumb.path);
                    }
                    _ => {}
                }
            }
            "selectEditor" => self.focus_editor(),
            _ => return false,
        }
        true
    }
}
