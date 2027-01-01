//! The tabs above the editors: how wide they are and in how many rows they stand, what they say,
//! and the buttons beside them.

use std::ops::Range;
use std::path::PathBuf;

use super::dragging::Landing;
use super::editors::file_name;
use super::fileicons::{Icon, paint_file_icon};
use super::groups::{Content, GroupId, Tab, TabId};
use super::multidiff::Source;
use super::{App, Hit, frame, labels};
use crate::editor::document::Origin;
use crate::gfx::{Color, Ink, Painter, Pointer, Rect, icons::codicon};

/// What is left of a pinned tab that only shows its icon, and of one that is made small.
const ICON_ONLY: f32 = 38.0;
const SHRUNK: f32 = 80.0;
/// The least a tab takes that is as wide as what it says.
const LEAST: f32 = 120.0;
/// The room for the button of a tab, and for an icon with the space after it.
const BUTTON: f32 = 28.0;
const ICON: f32 = 22.0;
/// Below the tabs there is always this much left for the editor.
const EDITOR: f32 = 70.0;

/// How dark the active tab is along its edges in light themes, in 255ths of black.
const ABOVE: [u8; 13] = [4, 4, 4, 3, 3, 3, 3, 2, 2, 2, 1, 1, 1];
const BESIDE: [u8; 5] = [2, 2, 1, 1, 1];

#[derive(Debug, Clone, Copy, PartialEq)]
enum Sizing {
    Fit,
    Shrink,
    Fixed,
}

/// What the settings say about how tabs look.
struct Style {
    sizing: Sizing,
    /// The least and the most a tab takes when all are to be as wide.
    fixed: (f32, f32),
    /// What pinned tabs shrink to.
    pinned: Option<f32>,
    height: f32,
    /// Buttons are at the left of the names.
    left: bool,
    close: bool,
    unpin: bool,
    icons: bool,
    highlight: bool,
    /// The width of the line between tabs.
    line: f32,
}

/// The least and the most room a tab takes. In between it gets as much as the others.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Room {
    least: f32,
    most: f32,
}

/// Divides the width of a row among its tabs.
fn divide(tabs: &[Room], width: f32) -> Vec<f32> {
    let mut out: Vec<Option<f32>> = tabs.iter().map(|t| (t.least >= t.most).then_some(t.least)).collect();
    while out.iter().any(Option::is_none) {
        let taken: f32 = out.iter().flatten().sum();
        let share = ((width - taken) / out.iter().filter(|w| w.is_none()).count() as f32).max(0.0);
        // What a tab must have beyond its share, or cannot use of it, is settled first; then the
        // rest is divided again.
        let over: f32 = tabs.iter().zip(&out).filter(|(_, w)| w.is_none()).map(|(t, _)| share.clamp(t.least, t.most) - share).sum();
        for (tab, own) in tabs.iter().zip(&mut out).filter(|(_, w)| w.is_none()) {
            let got = share.clamp(tab.least, tab.most);
            if over.abs() < 1e-3 || (over > 0.0 && got > share) || (over < 0.0 && got < share) {
                *own = Some(got);
            }
        }
    }
    out.into_iter().flatten().collect()
}

/// Puts tabs into rows. After the last one there is room for the buttons.
fn wrap(tabs: &[Room], width: f32, beside: f32) -> Vec<Range<usize>> {
    let mut rows = Vec::new();
    let (mut start, mut used) = (0, 0.0);
    for (at, tab) in tabs.iter().enumerate() {
        let need = tab.least + if at + 1 == tabs.len() { beside } else { 0.0 };
        if at > start && used + need > width + 0.01 {
            rows.push(start..at);
            (start, used) = (at, 0.0);
        }
        used += tab.least;
    }
    rows.push(start..tabs.len());
    rows
}

/// A tab as it is to be drawn.
struct Look {
    index: usize,
    name: String,
    folder: String,
    badge: String,
    /// What git and the problems of the file make of its color.
    color: Option<Color>,
    icon: Option<Icon>,
    preview: bool,
    pinned: bool,
    dirty: bool,
    path: Option<PathBuf>,
}

/// A button beside the tabs.
pub struct Tool {
    pub icon: &'static str,
    pub text: String,
    pub hit: Hit,
    /// It is switched on.
    pub on: bool,
    /// Shown for groups that are not in use, too.
    always: bool,
}

/// The program's own icons are smaller in tabs than anywhere else.
fn paint_tab_icon(p: &mut Painter<Hit>, spot: Rect, icon: &Icon) {
    match icon {
        Icon::Own(icon, color) => p.icon(Rect { x: spot.x + 3.0, w: 13.0, ..spot }, *icon, 13.0, *color),
        icon => paint_file_icon(p, spot, icon, 13.0, 1.0),
    }
}

/// Which of the tabs are in a row: those that are pinned can have one of their own.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    All,
    Pinned,
    Rest,
}

impl App {
    fn tab_style(&self, p: &Painter<Hit>) -> Style {
        let config = &self.config;
        let sizing = match config.str("workbench.editor.tabSizing") {
            "shrink" => Sizing::Shrink,
            "fixed" => Sizing::Fixed,
            _ => Sizing::Fit,
        };
        let least = (config.number("workbench.editor.tabSizingFixedMinWidth") as f32).max(38.0);
        let most = (config.number("workbench.editor.tabSizingFixedMaxWidth") as f32).max(least);
        Style {
            sizing,
            fixed: (least, most),
            pinned: match config.str("workbench.editor.pinnedTabSizing") {
                "compact" => Some(ICON_ONLY),
                "shrink" => Some(SHRUNK),
                _ => None,
            },
            height: self.tab_height(),
            left: config.str("workbench.editor.tabActionLocation") == "left",
            close: config.bool("workbench.editor.tabActionCloseVisibility"),
            unpin: config.bool("workbench.editor.tabActionUnpinVisibility"),
            icons: config.bool("workbench.editor.showIcons") && self.icons.has_files(),
            highlight: config.bool("workbench.editor.highlightModifiedTabs"),
            line: if self.tab_line().is_some() { p.hairline() } else { 0.0 },
        }
    }

    pub fn tab_height(&self) -> f32 {
        if self.config.str("window.density.editorTabHeight") == "compact" { 22.0 } else { frame::HEADER }
    }

    /// Whether every editor has a tab, only one shows, or none.
    pub fn tabs_shown(&self) -> &str {
        let setting = self.config.get(if self.in_zen() { "zenMode.showTabs" } else { "workbench.editor.showTabs" });
        // Before there were three ways it was yes or no.
        match setting.as_str() {
            Some(way @ ("single" | "none")) => way,
            None if setting.as_bool() == Some(false) => "single",
            _ => "multiple",
        }
    }

    /// The color of the line between tabs.
    fn tab_line(&self) -> Option<Color> {
        self.theme.get("tab.border").or(self.theme.get("contrastBorder"))
    }

    fn tab_looks(&self, at: usize) -> Vec<Look> {
        let group = &self.groups[at];
        let style = self.config.str("workbench.editor.pinnedTabSizing") == "compact";
        let (badges, colors) = (self.config.bool("workbench.editor.decorations.badges"), self.config.bool("workbench.editor.decorations.colors"));
        let (icons, numbers) = (self.config.bool("workbench.editor.showIcons"), self.config.bool("workbench.editor.showTabIndex"));
        let folders = self.tab_folders(at);
        let mut out = Vec::new();
        for (index, (tab, mut folder)) in group.tabs.iter().zip(folders).enumerate() {
            let path = self.tab_path(tab);
            let decoration = path.as_deref().and_then(|path| self.file_decoration(path, false));
            let icon = if icons { self.tab_icon(tab) } else { None };
            let mut name = self.tab_name(tab);
            let mut badge = decoration.as_ref().filter(|_| badges).map(|(b, _)| b.clone()).unwrap_or_default();
            if style && tab.pinned {
                // There is room for the icon, or for one letter.
                name = if icon.is_some() { String::new() } else { name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default() };
                (folder, badge) = (String::new(), String::new());
            } else if numbers {
                name = format!("{}: {name}", index + 1);
            }
            out.push(Look {
                index,
                name,
                folder,
                badge,
                color: decoration.filter(|_| colors).map(|(_, color)| color),
                icon,
                preview: tab.preview,
                pinned: tab.pinned,
                dirty: self.tab_dirty(tab),
                path,
            });
        }
        out
    }

    /// What is said beside the names of the tabs of a group.
    fn tab_folders(&self, at: usize) -> Vec<String> {
        let tabs = &self.groups[at].tabs;
        let format = self.config.str("workbench.editor.labelFormat");
        if matches!(format, "short" | "medium" | "long") {
            return tabs.iter().map(|t| self.tab_folder(t, format).unwrap_or_default()).collect();
        }
        let names: Vec<String> = tabs.iter().map(|t| self.tab_name(t)).collect();
        let folders: Vec<Option<String>> = tabs.iter().map(|t| self.tab_folder(t, "medium")).collect();
        let mut out = vec![String::new(); tabs.len()];
        for (at, name) in names.iter().enumerate() {
            let twins: Vec<usize> = (0..names.len()).filter(|other| names[*other] == *name && folders[*other].is_some()).collect();
            if twins.len() < 2 || twins[0] != at {
                continue;
            }
            // Folders of one name in different places are told apart by the whole path.
            let long: Vec<String> = twins.iter().map(|t| self.tab_folder(&tabs[*t], "long").unwrap_or_default()).collect();
            let medium: Vec<String> = twins.iter().map(|t| folders[*t].clone().unwrap_or_default()).collect();
            let clash = (0..twins.len()).any(|a| (0..a).any(|b| medium[a] == medium[b] && long[a] != long[b]));
            let chosen = if clash { long } else { medium };
            let mut single: Vec<String> = Vec::new();
            for folder in &chosen {
                if !single.contains(folder) {
                    single.push(folder.clone());
                }
            }
            if single.len() > 1 {
                let short = labels::shorten(&single);
                for (twin, folder) in twins.iter().zip(&chosen) {
                    out[*twin] = single.iter().position(|s| s == folder).map(|s| short[s].clone()).unwrap_or_default();
                }
            }
        }
        // One that goes by its first words always says which one it is.
        for (tab, said) in tabs.iter().zip(&mut out) {
            if let Some(own) = self.untitled_number(tab) {
                *said = own;
            }
        }
        out
    }

    /// "Untitled-1", for a tab of a text without a file that is called something else.
    pub fn untitled_number(&self, tab: &Tab) -> Option<String> {
        let Content::Code(view) = &tab.content else { return None };
        let document = self.documents.get(&view.document).filter(|d| matches!(d.origin, Origin::Untitled(_)))?;
        Some(document.name()).filter(|name| *name != self.tab_name(tab))
    }

    /// Where the file of a tab is: the name of its folder, the path to it from the workspace, or
    /// all of its path.
    pub fn tab_folder(&self, tab: &Tab, format: &str) -> Option<String> {
        if let Content::Code(view) = &tab.content && self.documents.get(&view.document).is_some_and(|d| matches!(d.origin, Origin::Untitled(_))) {
            return self.untitled_number(tab);
        }
        let path = self.tab_path(tab)?;
        let folder = path.parent()?;
        Some(match format {
            "short" => file_name(folder),
            "long" => self.files_label(folder),
            _ => self.relative_folder(folder),
        })
    }

    /// The path of a folder from the workspace, which is nothing for that itself.
    fn relative_folder(&self, folder: &std::path::Path) -> String {
        match self.folders.as_slice() {
            [only] if folder == only => String::new(),
            [_, _, ..] => {
                let Some(root) = self.folders.iter().find(|f| folder.starts_with(f)) else { return self.files_label(folder) };
                let rest = folder.strip_prefix(root).unwrap_or(folder).display().to_string();
                if rest.is_empty() { file_name(root) } else { format!("{} • {rest}", file_name(root)) }
            }
            _ => self.relative(folder),
        }
    }

    /// How wide a tab is, or may be.
    fn tab_room(&self, p: &Painter<Hit>, look: &Look, style: &Style) -> Room {
        if let Some(width) = style.pinned.filter(|_| look.pinned) {
            return Room { least: width, most: width };
        }
        if style.sizing == Sizing::Fixed {
            return Room { least: style.fixed.0, most: style.fixed.1 };
        }
        let apart = if style.sizing == Sizing::Shrink && !look.badge.is_empty() { 5.0 } else { 0.0 };
        let whole = self.label_width(p, look) + self.tab_sides(look, style).iter().sum::<f32>() + apart + style.line;
        match style.sizing {
            Sizing::Shrink => Room { least: SHRUNK, most: whole.max(SHRUNK) },
            _ => Room { least: whole.max(LEAST), most: whole.max(LEAST) },
        }
    }

    fn label_width(&self, p: &Painter<Hit>, look: &Look) -> f32 {
        let small = Ink::new(11.7, Color::hex(0)).font;
        let mut width = p.measure(&look.name, self.tab_ink(look).font) + if look.icon.is_some() { ICON } else { 0.0 } + if look.preview { 1.0 } else { 0.0 };
        if !look.folder.is_empty() {
            width += 5.85 + p.measure(&look.folder, small);
        }
        if !look.badge.is_empty() {
            width += 5.0 + p.measure(&look.badge, small);
        }
        width
    }

    fn tab_ink(&self, look: &Look) -> Ink {
        let ink = Ink::new(13.0, self.color("foreground"));
        if look.preview { ink.italic() } else { ink }
    }

    /// Whether a tab has a button that can be pressed.
    fn tab_button(look: &Look, style: &Style) -> bool {
        if look.pinned && style.unpin { true } else { style.close }
    }

    /// The room to the left and right of what a tab says.
    fn tab_sides(&self, look: &Look, style: &Style) -> [f32; 2] {
        let flexible = style.sizing != Sizing::Fit || style.pinned.is_some() && look.pinned;
        if !Self::tab_button(look, style) {
            let left = if flexible && style.icons { 5.0 } else { 10.0 };
            // What was changed is marked even where there are no buttons.
            let mark = look.dirty && !style.highlight;
            return [left, if mark { BUTTON } else if flexible { 5.0 } else { 10.0 }];
        }
        match (style.left, flexible) {
            (true, false) => [BUTTON, 10.0],
            (true, true) => [BUTTON, 5.0],
            (false, false) => [10.0, BUTTON],
            (false, true) => [if style.icons { 5.0 } else { 10.0 }, 5.0 + BUTTON],
        }
    }

    /// Draws the tabs at the top of a group, and returns how high they are.
    pub fn paint_tabs(&mut self, p: &mut Painter<Hit>, id: GroupId, room: Rect) -> f32 {
        let Some(at) = self.groups.iter().position(|g| g.id == id) else { return 0.0 };
        let looks = self.tab_looks(at);
        let style = self.tab_style(p);
        let pinned = looks.iter().filter(|l| l.pinned).count();
        let tools = self.group_tools(id);
        if !self.config.bool("workbench.editor.pinnedTabsOnSeparateRow") || pinned == 0 || pinned == looks.len() {
            return self.paint_bar(p, at, room, &looks, &style, Part::All, tools);
        }
        let first = self.paint_bar(p, at, room, &looks[..pinned], &style, Part::Pinned, Vec::new());
        let rest = Rect::new(room.x, room.y + first, room.w, room.h - first);
        first + self.paint_bar(p, at, rest, &looks[pinned..], &style, Part::Rest, tools)
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_bar(&mut self, p: &mut Painter<Hit>, at: usize, room: Rect, looks: &[Look], style: &Style, part: Part, tools: Vec<Tool>) -> f32 {
        let id = self.groups[at].id;
        let tools_width = if tools.is_empty() { 0.0 } else { tools.len() as f32 * 26.0 + 12.0 };
        let mut rooms: Vec<Room> = looks.iter().map(|l| self.tab_room(p, l, style)).collect();
        // Closing one after the other, the buttons stay below the mouse.
        let over = Rect::new(room.x, room.y, room.w, style.height).contains(self.mouse.0, self.mouse.1);
        if !over || style.sizing != Sizing::Fixed {
            self.groups[at].held_width = None;
        } else if let Some(width) = self.groups[at].held_width {
            rooms.iter_mut().for_each(|r| *r = Room { least: width, most: width });
        }
        let last = rooms.last().map_or(0.0, |r| r.least);
        let width = (room.w - tools_width).max(0.0);
        let mut widths = divide(&rooms, width);
        let mut rows = vec![0..looks.len()];
        let mut wrapped = false;
        if self.config.bool("workbench.editor.wrapTabs") && widths.iter().sum::<f32>() > width + 0.5 && last + tools_width - room.w <= 1.0 {
            let found = wrap(&rooms, room.w, tools_width);
            if found.len() as f32 * style.height <= room.h - EDITOR {
                wrapped = true;
                widths = found.iter().flat_map(|row| self.widths_of_row(&rooms[row.clone()], row.end == looks.len(), room.w, tools_width, style)).collect();
                rows = found;
            }
        }
        let height = rows.len() as f32 * style.height;
        let whole = Rect::new(room.x, room.y, room.w, height);
        let theme = self.theme.clone();
        p.fill(whole, theme.color("editorGroupHeader.tabsBackground"));
        p.region(whole, Hit::Tabs(id), Pointer::Default);
        let strip = Rect::new(room.x, room.y, if wrapped { room.w } else { width }, height);
        let total: f32 = widths.iter().sum();
        // Pinned tabs that are made small stay where they are, unless the others had no room left.
        let mut fixed = if wrapped { 0.0 } else { looks.iter().zip(&widths).filter(|(l, _)| l.pinned && style.pinned.is_some()).map(|(_, w)| w).sum::<f32>() };
        if strip.w - fixed < LEAST {
            fixed = 0.0;
        }
        let scroll = if wrapped { 0.0 } else { self.scroll_tabs(at, looks, &widths, strip.w, fixed, part) };
        let active = self.groups[at].active;
        let mut x = room.x;
        let mut places = Vec::with_capacity(looks.len());
        for (number, row) in rows.iter().enumerate() {
            if number > 0 {
                x = room.x;
            }
            for index in row.clone() {
                let still = fixed > 0.0 && looks[index].pinned;
                let left = if still { x } else { x - scroll };
                places.push((Rect::new(left, room.y + number as f32 * style.height, widths[index], style.height), still));
                x += widths[index];
            }
        }
        let moving = Rect::new(strip.x + fixed, strip.y, strip.w - fixed, strip.h);
        // Those that scroll go below those that do not.
        for still in [false, true] {
            p.clipped(if still { strip } else { moving }, |p| {
                for (index, (look, (place, own))) in looks.iter().zip(&places).enumerate() {
                    if *own != still || place.right() < strip.x || place.x > strip.right() {
                        continue;
                    }
                    let ends = rows.iter().any(|r| r.end == index + 1) && wrapped && index + 1 < looks.len();
                    self.paint_tab(p, at, *place, look, style, look.index == active, ends);
                }
            });
        }
        let line = p.hairline();
        if wrapped && let Some(color) = theme.get("tab.border") {
            rows.iter().enumerate().for_each(|(number, _)| p.hline(whole.x, whole.y + (number + 1) as f32 * style.height - line, whole.w, color));
        }
        let below = theme.get("editorGroupHeader.tabsBorder").or(theme.get("tab.border").or(theme.get("contrastBorder")).filter(|_| theme.kind.is_contrast()));
        if let Some(color) = below {
            p.hline(whole.x, whole.bottom() - line, whole.w, color);
        }
        // The line under the active tab lies over that under all of them.
        if part != Part::Pinned && let Some((place, still)) = looks.iter().position(|l| l.index == active).map(|i| places[i]) {
            let color = theme.get(if self.active_group == id { "tab.activeBorder" } else { "tab.unfocusedActiveBorder" });
            if let Some(color) = color {
                p.clipped(if still { strip } else { moving }, |p| p.fill(Rect::new(place.x, place.bottom() - 1.0, place.w - style.line, 1.0), color));
            }
        }
        if let Some(Landing::Between { group, mark, .. }) = self.landing().filter(|_| !looks.is_empty())
            && group == id
            && mark.y >= whole.y
            && mark.y < whole.bottom()
        {
            p.clipped(strip, |p| p.fill(mark, theme.color("tab.dragAndDropBorder")));
        }
        self.paint_tabs_slider(p, at, strip, total, scroll, part);
        self.paint_tools(p, Rect::new(whole.right() - tools_width, whole.bottom() - style.height, tools_width, style.height), tools);
        height
    }

    /// The widths of the tabs of one of several rows: all but the last row are filled.
    fn widths_of_row(&self, rooms: &[Room], last_row: bool, width: f32, beside: f32, style: &Style) -> Vec<f32> {
        let mut widths = divide(rooms, if last_row { width - beside } else { width });
        let left = width - widths.iter().sum::<f32>();
        if !last_row && style.sizing == Sizing::Fit && left > 0.0 && let Some(last) = widths.last_mut() {
            *last += left;
        }
        widths
    }

    /// How far the tabs are scrolled, with the active one brought into sight where that is wanted.
    fn scroll_tabs(&mut self, at: usize, looks: &[Look], widths: &[f32], room: f32, fixed: f32, part: Part) -> f32 {
        let group = &mut self.groups[at];
        let total: f32 = widths.iter().sum();
        let own = looks.iter().position(|l| l.index == group.active);
        if part == Part::Pinned {
            // This row has no scrolling of its own: it shows the active tab if that is in it.
            let left: f32 = own.map_or(0.0, |own| widths[..own].iter().sum());
            let width = own.map_or(0.0, |own| widths[own]);
            return (left + width - room).clamp(0.0, (total - room).max(0.0));
        }
        let extent = (room, total);
        let changed = std::mem::replace(&mut group.extent, extent) != extent;
        let wanted = std::mem::take(&mut group.reveal_tab) || changed && !std::mem::take(&mut group.closing);
        group.closing = false;
        if let Some(own) = own.filter(|own| wanted && !(looks[*own].pinned && fixed > 0.0)) {
            let left = widths[..own].iter().sum::<f32>() - fixed;
            let room = room - fixed;
            if widths[own] <= room && group.scroll + room < left + widths[own] {
                group.scroll = left + widths[own] - room;
            } else if group.scroll > left || widths[own] > room {
                group.scroll = left;
            }
        }
        group.scroll = group.scroll.clamp(0.0, (total - room).max(0.0));
        group.scroll
    }

    /// The slider below tabs there is not enough room for.
    fn paint_tabs_slider(&self, p: &mut Painter<Hit>, at: usize, strip: Rect, total: f32, scroll: f32, part: Part) {
        let id = self.groups[at].id;
        let shows = self.config.str("workbench.editor.titleScrollbarVisibility");
        if total <= strip.w + 0.5 || shows == "hidden" || part == Part::Pinned {
            return;
        }
        let thick = if self.config.str("workbench.editor.titleScrollbarSizing") == "large" { 10.0 } else { 3.0 };
        let size = (strip.w * strip.w / total).max(20.0).min(strip.w);
        let track = Rect::new(strip.x, strip.bottom() - thick, strip.w, thick);
        let place = Rect::new(p.snap(strip.x + scroll / (total - strip.w) * (strip.w - size)), track.y, p.snap(size), thick);
        let dragged = self.pressed.as_ref().is_some_and(|press| press.hit == Hit::TabsSlider(id));
        if !dragged && !self.hovered(strip) && shows != "visible" {
            return;
        }
        let color = if dragged { "scrollbarSlider.activeBackground" } else if self.hovered(place) { "scrollbarSlider.hoverBackground" } else { "scrollbarSlider.background" };
        p.fill(place, self.color(color));
        p.region(place, Hit::TabsSlider(id), Pointer::Default);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_tab(&self, p: &mut Painter<Hit>, at: usize, place: Rect, look: &Look, style: &Style, on: bool, ends_row: bool) {
        let group = &self.groups[at];
        let theme = &self.theme;
        let focused = self.active_group == group.id;
        let chosen = on || group.selected.contains(&group.tabs[look.index].id);
        let hovered = self.hovered(place) && self.menu.is_none();
        let light = self.casts_shadows();
        let state = match (on, focused) {
            (true, true) => "active",
            (true, false) => "unfocusedActive",
            (false, true) => "inactive",
            (false, false) => "unfocusedInactive",
        };
        let of_mouse = |what: &str| theme.get(&format!("tab.{}{what}", if focused { "hover" } else { "unfocusedHover" })).filter(|_| hovered && !chosen);
        let multi = chosen && !on && focused;
        let back = of_mouse("Background").unwrap_or_else(|| theme.color(&if multi { "tab.selectedBackground".to_string() } else { format!("tab.{state}Background") }));
        let color = of_mouse("Foreground").unwrap_or_else(|| theme.color(&if multi { "tab.selectedForeground".to_string() } else { format!("tab.{state}Foreground") }));
        // The line at the right end, which the last tab of a row does without.
        let line = if ends_row { 0.0 } else { style.line };
        let inner = Rect::new(place.x, place.y, place.w - line, place.h);
        if hovered && !on && light {
            p.shadow(place, 0.0, 4.0, 0.0, Color::hex(0).alpha(0.08));
        }
        p.fill(place, back);
        if on && light {
            frame::shade(p, inner, super::groups::Side::Up, &ABOVE);
            frame::shade(p, inner, super::groups::Side::Left, &BESIDE);
            frame::shade(p, inner, super::groups::Side::Right, &BESIDE);
        }
        if line > 0.0 {
            let pinned = group.tabs.iter().filter(|t| t.pinned).count();
            let last_pinned = look.pinned && look.index + 1 == pinned && pinned != group.tabs.len();
            let color = theme.get("tab.lastPinnedBorder").filter(|_| last_pinned).or(self.tab_line());
            p.vline(place.right() - line, place.y, place.h, color.unwrap_or(back));
        }
        self.paint_tab_label(p, inner, look, style, Ink { color: look.color.unwrap_or(color), ..self.tab_ink(look) }, back, hovered);
        let above = if look.dirty && style.highlight {
            let kind = match state {
                "active" => "activeModifiedBorder",
                "inactive" => "inactiveModifiedBorder",
                "unfocusedActive" => "unfocusedActiveModifiedBorder",
                _ => "unfocusedInactiveModifiedBorder",
            };
            theme.get(&format!("tab.{kind}")).map(|c| (c, 2.0))
        } else if on {
            theme.get(if focused { "tab.activeBorderTop" } else { "tab.unfocusedActiveBorderTop" }).or(theme.get("tab.selectedBorderTop").filter(|_| theme.kind.is_contrast())).map(|c| (c, 1.0))
        } else if chosen {
            theme.get("tab.selectedBorderTop").map(|c| (c, 1.0))
        } else {
            None
        };
        if let Some((color, thick)) = above {
            p.fill(Rect::new(inner.x, inner.y, inner.w, thick), color);
        }
        if let Some(color) = theme.get(if focused { "tab.hoverBorder" } else { "tab.unfocusedHoverBorder" }).filter(|_| hovered) {
            p.fill(Rect::new(inner.x, inner.bottom() - 1.0, inner.w, 1.0), color);
        }
        if let Some(color) = theme.get("contrastActiveBorder").filter(|_| on || hovered || chosen) {
            let ring = inner.inset(4.0, 4.0);
            if on && focused { p.border(ring, 0.0, p.hairline(), color) } else { p.dashed_border(ring, color) }
        }
        let tooltip = self.tab_tooltip(&group.tabs[look.index], look);
        p.region_with(place, Hit::Tab(group.id, look.index), Pointer::Hand, Some(tooltip));
        self.paint_tab_button(p, group.id, inner, look, style, (on, focused, hovered), color);
    }

    /// The icon, the name and what is said beside it.
    #[allow(clippy::too_many_arguments)]
    fn paint_tab_label(&self, p: &mut Painter<Hit>, inner: Rect, look: &Look, style: &Style, ink: Ink, back: Color, hovered: bool) {
        let small_tab = style.pinned.is_some() && look.pinned;
        let flexible = style.sizing != Sizing::Fit || small_tab;
        let [left, right] = self.tab_sides(look, style);
        let only_icon = small_tab && style.pinned == Some(ICON_ONLY);
        let mut x = inner.x + if only_icon { 10.0 } else { left };
        if let Some(icon) = &look.icon {
            paint_tab_icon(p, Rect::new(x, inner.y, 16.0, inner.h), icon);
            x += ICON;
        } else if only_icon {
            // A single letter stands in the middle of what the padding leaves.
            let width = p.measure(&look.name, ink.font);
            p.text(Rect::new(x + (inner.right() - x - width) / 2.0, inner.y, width, inner.h), &look.name, ink);
            return;
        }
        // The button only takes room from a tab that can shrink while it shows.
        let button = hovered || look.dirty || look.pinned || !Self::tab_button(look, style) || style.left;
        let end = inner.right() - match flexible {
            false => right,
            true if style.left || !Self::tab_button(look, style) => right - 5.0,
            true if button => BUTTON,
            true => 0.0,
        };
        let small = Ink::new(11.7, ink.color);
        let label = Rect::new(x, inner.y, (end - x).max(0.0), inner.h);
        let badge = if look.badge.is_empty() { 0.0 } else { 5.0 + p.measure(&look.badge, small.font) };
        p.clipped(if flexible { label } else { Rect { w: label.w + 2.0, ..label } }, |p| {
            let mut used = p.text(label, &look.name, ink) + if look.preview { 1.0 } else { 0.0 };
            if !look.folder.is_empty() {
                let faint = small.fade(if self.theme.kind.is_dark() { 0.7 } else { 0.95 });
                used += 5.85 + p.text(Rect { x: label.x + used + 5.85, ..label }, &look.folder, faint);
            }
            // What the tab has more than its name keeps the badge at the end of it.
            let from = if flexible { label.x + used } else { (label.x + used).max(label.right() - badge) };
            p.text(Rect { x: from + 5.0, ..label }, &look.badge, small.fade(0.75));
        });
        if flexible {
            // What does not fit fades out.
            for step in 0..5 {
                p.fill(Rect::new(label.right() - 5.0 + step as f32, inner.y + 1.0, 1.0, inner.h - 2.0), back.alpha(back.a * (step as f32 + 0.5) / 5.0));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_tab_button(&self, p: &mut Painter<Hit>, id: GroupId, inner: Rect, look: &Look, style: &Style, (on, focused, hovered): (bool, bool, bool), color: Color) {
        if style.pinned == Some(ICON_ONLY) && look.pinned {
            return;
        }
        let real = Self::tab_button(look, style);
        let unpin = look.pinned && (style.unpin || !real);
        let flexible = style.sizing != Sizing::Fit || style.pinned.is_some() && look.pinned;
        // Without buttons what was changed is still marked, unless a line above the tab does that.
        if !real && (!look.dirty || style.highlight) {
            return;
        }
        let shown = hovered || look.dirty || unpin && real || on && !(flexible && !style.left);
        if !shown {
            return;
        }
        let left = if style.left { inner.x } else { inner.right() - BUTTON };
        let place = Rect::new(left + 4.0, inner.y + (inner.h - 20.0) / 2.0, 20.0, 20.0);
        let over = real && self.hovered(place) && self.menu.is_none();
        if over {
            p.rounded(place, 6.0, self.color("toolbar.hoverBackground"));
        }
        let icon = match (look.dirty && !over, unpin) {
            (true, true) => "pinned-dirty",
            (true, false) => "circle-filled",
            (false, true) => "pinned",
            (false, false) => "close",
        };
        let ink = if focused { color } else { self.color("icon.foreground").alpha(self.color("icon.foreground").a * 0.5) };
        p.icon(place, codicon(icon), 16.0, ink);
        if real {
            let text = if unpin { self.hint("Unpin", "workbench.action.unpinEditor") } else { self.hint("Close", "workbench.action.closeActiveEditor") };
            p.region_with(place, Hit::TabClose(id, look.index), Pointer::Hand, Some(text));
        }
    }

    /// The whole path of a file, and what there is to know about it.
    fn tab_tooltip(&self, tab: &Tab, look: &Look) -> String {
        match &look.path {
            Some(path) => {
                let mut out = self.files_label(path);
                if look.preview {
                    out += " (preview)";
                }
                self.file_states(path).iter().for_each(|state| out += &format!(" • {state}"));
                out
            }
            None => match self.tab_folder(tab, "long") {
                Some(folder) => format!("{} • {folder}", self.tab_name(tab)),
                None => self.tab_name(tab),
            },
        }
    }

    // The buttons beside the tabs.

    /// The buttons a group shows: all of them for the one in use.
    fn group_tools(&self, id: GroupId) -> Vec<Tool> {
        if self.config.str("workbench.editor.editorActionsLocation") != "default" && !self.config.str("workbench.editor.editorActionsLocation").is_empty() {
            return Vec::new();
        }
        let all = self.active_group == id || self.config.bool("workbench.editor.alwaysShowEditorActions");
        self.editor_tools(id).into_iter().filter(|t| all || t.always).collect()
    }

    /// Everything that can be done with the active tab of a group with a button.
    pub fn editor_tools(&self, id: GroupId) -> Vec<Tool> {
        let mut out: Vec<Tool> = Vec::new();
        let Some(group) = self.groups.iter().find(|g| g.id == id) else { return out };
        let Some(tab) = group.tab() else { return out };
        let mut add = |icon, text: &str, command: &'static str, on: bool, always: bool| {
            out.push(Tool { icon, text: self.hint(text, command), hit: Hit::GroupCommand(id, command), on, always });
        };
        let git = !self.scm.repositories.is_empty() && self.config.bool("git.enabled");
        match &tab.content {
            Content::Diff(_) => {
                if git && self.tab_path(tab).is_some() {
                    add("go-to-file", "Open File", "git.openFile", false, false);
                }
                add("arrow-up", "Previous Change", "workbench.action.compareEditor.previousChange", false, false);
                add("arrow-down", "Next Change", "workbench.action.compareEditor.nextChange", false, false);
                add("whitespace", "Show Leading/Trailing Whitespace Differences", "toggle.diff.ignoreTrimWhitespace", !self.config.bool("diffEditor.ignoreTrimWhitespace"), false);
                add("map", "Toggle Collapse Unchanged Regions", "diffEditor.toggleCollapseUnchangedRegions", self.config.bool("diffEditor.hideUnchangedRegions.enabled"), false);
            }
            Content::Multi(multi) => {
                let stash = matches!(multi.source, Source::Stash { .. });
                if stash {
                    add("git-stash-apply", "Apply Stash", "git.stashApplyEditor", false, false);
                }
                add("arrow-up", "Go to Previous Change", "multiDiffEditor.goToPreviousChange", false, false);
                if stash {
                    add("trash", "Drop Stash", "git.stashDropEditor", false, false);
                }
                add("arrow-down", "Go to Next Change", "multiDiffEditor.goToNextChange", false, false);
                if multi.all_collapsed() {
                    add("expand-all", "Expand All Diffs", "multiDiffEditor.expandAll", false, false);
                } else {
                    add("collapse-all", "Collapse All Diffs", "multiDiffEditor.collapseAll", false, false);
                }
            }
            Content::Found(_) => add("refresh", "Search Again", "rerunSearchEditorSearch", false, false),
            Content::Keybindings(_) => add("go-to-file", "Open Keyboard Shortcuts (JSON)", "workbench.action.openGlobalKeybindingsFile", false, false),
            Content::Markdown(_) => add("file-code", "Show Source", "markdown.showSource", false, false),
            Content::Code(view) if self.documents.get(&view.document).is_some_and(|d| self.conflict_links(d) && !d.conflicts().is_empty()) => {
                add("arrow-up", "Previous Conflict", "merge-conflict.previous", false, false);
                add("arrow-down", "Next Conflict", "merge-conflict.next", false, false);
                if git && self.tab_path(tab).is_some_and(|p| self.known_to_git(&p)) {
                    add("compare-changes", "Open Changes", "git.openChange", false, false);
                }
            }
            Content::Code(_) if git && self.tab_path(tab).is_some_and(|p| self.known_to_git(&p)) => add("compare-changes", "Open Changes", "git.openChange", false, false),
            _ => {}
        }
        if let Some(document) = tab.view().and_then(|v| self.documents.get(&v.document))
            && document.language == "markdown"
        {
            add("open-preview", "Open Preview to the Side", "markdown.showPreviewToSide", false, false);
            add("preview", "Open as Preview", "markdown.reopenAsPreview", false, false);
        }
        if self.maximized == Some(id) {
            add("screen-full", "Unmaximize Group", "workbench.action.toggleMaximizeEditorGroup", false, false);
        }
        if self.config.str("workbench.editor.openSideBySideDirection") == "down" {
            add("split-vertical", "Split Editor Down", "workbench.action.splitEditor", false, false);
        } else {
            add("split-horizontal", "Split Editor Right", "workbench.action.splitEditor", false, false);
        }
        if group.locked {
            add("lock", "Unlock Group", "workbench.action.unlockEditorGroup", true, true);
        }
        if self.tabs_shown() == "single" {
            // Without tabs the button to close one is here.
            let dirty = self.tab_dirty(tab);
            if tab.pinned {
                add(if dirty { "pinned-dirty" } else { "pinned" }, "Unpin", "workbench.action.unpinEditor", false, false);
            } else {
                add(if dirty { "close-dirty" } else { "close" }, "Close", "workbench.action.closeActiveEditor", false, true);
            }
        }
        out.push(Tool { icon: "ellipsis", text: "More Actions...".into(), hit: Hit::GroupCommand(id, "ttycode.editorMenu"), on: false, always: true });
        // What the buttons do with Alt held is said below.
        for tool in &mut out {
            if let Hit::GroupCommand(_, command) = &tool.hit
                && let Some((text, _)) = self.with_alt(command)
            {
                tool.text.push_str(&format!("\n[Alt] {text}"));
            }
        }
        out
    }

    /// What a button beside the tabs does while Alt is held, and the command for that.
    pub fn with_alt(&self, command: &str) -> Option<(&'static str, &'static str)> {
        let down = self.config.str("workbench.editor.openSideBySideDirection") == "down";
        Some(match command {
            "workbench.action.splitEditor" if down => ("Split Editor Right", "workbench.action.splitEditorRight"),
            "workbench.action.splitEditor" => ("Split Editor Down", "workbench.action.splitEditorDown"),
            "markdown.showPreviewToSide" => ("Open Preview", "markdown.showPreview"),
            "git.stashApplyEditor" => ("Pop Stash", "git.stashPopEditor"),
            "workbench.action.closeActiveEditor" => ("Close All", "workbench.action.closeEditorsInGroup"),
            "workbench.action.unpinEditor" => ("Close", "workbench.action.closeActiveEditor"),
            _ => return None,
        })
    }

    /// Draws buttons from the left end of a place, each as high as that.
    pub fn paint_tools(&self, p: &mut Painter<Hit>, place: Rect, tools: Vec<Tool>) {
        let mut x = place.x + 4.0;
        let ink = self.color("icon.foreground");
        for tool in tools {
            let spot = Rect::new(x, place.y + (place.h - 22.0) / 2.0, 22.0, 22.0);
            if tool.on {
                p.rounded(spot, 6.0, self.color("actionBar.toggledBackground"));
            }
            self.paint_action(p, spot, tool.icon, ink, &tool.text, tool.hit);
            x += 26.0;
        }
    }

    // One tab for all.

    /// Draws the one tab that shows where there is only room wanted for one, and returns how high
    /// it is.
    pub fn paint_single_tab(&mut self, p: &mut Painter<Hit>, id: GroupId, room: Rect) -> f32 {
        let height = self.tab_height();
        let Some(at) = self.groups.iter().position(|g| g.id == id) else { return 0.0 };
        let index = self.groups[at].active;
        let Some(look) = self.tab_looks(at).into_iter().nth(index) else { return 0.0 };
        let theme = self.theme.clone();
        let focused = self.active_group == id;
        let whole = Rect::new(room.x, room.y, room.w, height);
        p.fill(whole, theme.color("editorGroupHeader.noTabsBackground"));
        p.region(whole, Hit::Tabs(id), Pointer::Hand);
        let tools = self.group_tools(id);
        let tools_width = if tools.is_empty() { 0.0 } else { tools.len() as f32 * 26.0 + 8.0 };
        let crumbs = focused && self.config.bool("breadcrumbs.enabled") && self.has_crumbs(id);
        let color = theme.color(if focused { "tab.activeForeground" } else { "tab.unfocusedActiveForeground" });
        let ink = Ink { color: look.color.unwrap_or(color), ..self.tab_ink(&look) };
        let small = Ink::new(11.7, ink.color);
        let mut x = whole.x + 20.0;
        let label = Rect::new(whole.x, whole.y, whole.w - tools_width, height);
        let tooltip = self.tab_tooltip(&self.groups[at].tabs[index], &look);
        p.clipped(label, |p| {
            if let Some(icon) = &look.icon {
                paint_tab_icon(p, Rect::new(x, whole.y, 16.0, height), icon);
                x += ICON;
            }
            let from = x;
            x += p.text(Rect::new(x, whole.y, whole.w, height), &look.name, ink);
            // The path says it already where it is shown.
            let format = self.config.str("workbench.editor.labelFormat");
            let folder = if crumbs || !focused && !matches!(format, "short" | "medium" | "long") { None } else { self.tab_folder(&self.groups[at].tabs[index], format) };
            if let Some(folder) = folder.filter(|f| !f.is_empty()) {
                x += 5.85 + p.text(Rect::new(x + 5.85, whole.y, whole.w, height), &folder, small.fade(if theme.kind.is_dark() { 0.7 } else { 0.95 }));
            }
            if !look.badge.is_empty() {
                x += 5.0 + p.text(Rect::new(x + 5.0, whole.y, whole.w, height), &look.badge, small.fade(0.75));
            }
            p.region_with(Rect::new(from, whole.y, x - from, height), Hit::SingleTab(id), Pointer::Hand, Some(tooltip));
        });
        if crumbs {
            let from = x + 5.85;
            self.paint_crumbs_inline(p, id, Rect::new(from, whole.y, (label.right() - from).max(0.0), height), look.preview);
        }
        let place = Rect::new(whole.right() - tools_width - 4.0, whole.y, tools_width, height);
        self.paint_tools(p, place, tools);
        height
    }
}

/// How far a wheel has to be turned between two tabs, in time: some send many small steps.
const NEXT_TAB: std::time::Duration = std::time::Duration::from_millis(100);

impl App {
    // What the mouse does.

    /// Goes to a tab. With Ctrl or Shift held others stay chosen beside it.
    pub fn press_tab(&mut self, id: GroupId, index: usize, count: u32) {
        let mods = self.mods;
        self.activate_group(id);
        let group = self.group_mut();
        let Some(tab) = group.tabs.get(index) else { return };
        let (own, preview) = (tab.id, tab.preview);
        let active = group.tab().map(|t| t.id);
        if mods.ctrl || mods.meta {
            if group.selected.contains(&own) {
                group.selected.retain(|s| *s != own);
            } else if active != Some(own) {
                let before = std::mem::take(&mut group.selected);
                group.go_to(index);
                group.selected = before.into_iter().chain(active).filter(|s| *s != own).collect();
            } else if let Some(next) = group.recent.iter().rev().find(|r| group.selected.contains(r)).copied().and_then(|r| group.find(r)) {
                // The active one is let go: the one used before it takes its place.
                group.go_to(next);
            }
        } else if mods.shift {
            let from = group.anchor.and_then(|a| group.find(a)).filter(|a| *a == group.active || group.selected.contains(&group.tabs[*a].id)).unwrap_or(group.active);
            let range: Vec<TabId> = group.tabs[from.min(index)..=from.max(index)].iter().map(|t| t.id).collect();
            group.anchor = Some(group.tabs[from].id);
            group.go_to(index);
            group.selected = range.into_iter().filter(|t| *t != own).collect();
        } else if group.selected.contains(&own) {
            // They may be about to be dragged together.
            let before = std::mem::take(&mut group.selected);
            group.go_to(index);
            group.selected = before.into_iter().chain(active).filter(|s| *s != own).collect();
            group.anchor = Some(own);
        } else {
            group.activate(index);
            group.anchor = Some(own);
        }
        if count == 2 {
            if preview {
                self.group_mut().tabs[index].preview = false;
            } else {
                match self.config.str("workbench.editor.doubleClickTabToToggleEditorGroupSizes") {
                    "maximize" => self.run("workbench.action.toggleMaximizeEditorGroup"),
                    "off" => {}
                    _ if self.groups.len() > 1 => self.run("workbench.action.toggleEditorWidths"),
                    _ => {}
                }
            }
        }
        self.focus_editor();
        self.tab_shown();
    }

    /// The button of a tab closes it, or lets it go if it is pinned.
    pub fn press_tab_button(&mut self, id: GroupId, index: usize) {
        let pinned = self.group_by_id(id).and_then(|g| g.tabs.get(index)).is_some_and(|t| t.pinned);
        if pinned && self.config.bool("workbench.editor.tabActionUnpinVisibility") {
            if let Some(group) = self.group_by_id(id) {
                group.pin(index, false);
            }
            return;
        }
        self.close_tab_in_place(id, index);
    }

    /// The middle button closes a tab, unless it is pinned.
    pub fn close_tab_by_mouse(&mut self, id: GroupId, index: usize) {
        let pinned = self.group_by_id(id).and_then(|g| g.tabs.get(index)).is_some_and(|t| t.pinned);
        if !pinned || !matches!(self.config.str("workbench.editor.preventPinnedEditorClose"), "keyboardAndMouse" | "mouse") {
            self.close_tab_in_place(id, index);
        }
    }

    /// Closes a tab without moving the others, so that the next can be closed with another click.
    fn close_tab_in_place(&mut self, id: GroupId, index: usize) {
        let own = self.regions.iter().find(|r| r.hit == Hit::Tab(id, index)).map(|r| r.rect.w);
        let fixed = self.config.str("workbench.editor.tabSizing") == "fixed";
        self.close_tab(id, index);
        if let Some(group) = self.group_by_id(id) {
            group.held_width = own.filter(|_| fixed && index < group.tabs.len());
            group.reveal_tab = false;
            group.closing = true;
        }
    }

    pub fn new_tab_at_end(&mut self) {
        let end = self.group().tabs.len();
        self.new_untitled("", None);
        let now = self.group().active;
        self.group_mut().shift(now, end);
    }

    /// Whether the wheel goes through the tabs instead of scrolling them; if so it does.
    pub fn wheel_tabs(&mut self, id: GroupId, step: i32) -> bool {
        let switches = self.config.bool("workbench.editor.scrollToSwitchTabs");
        if switches == self.mods.shift || step == 0 {
            return false;
        }
        let count = self.group_by_id(id).map_or(0, |g| g.tabs.len());
        if count < 2 {
            return false;
        }
        if self.wheeled.is_some_and(|at| at.elapsed() < NEXT_TAB) {
            return true;
        }
        self.wheeled = Some(std::time::Instant::now());
        let now = self.group_by_id(id).map_or(0, |g| g.active) as i32 + step.signum();
        if (0..count as i32).contains(&now) {
            self.activate_group(id);
            self.group_mut().activate(now as usize);
            self.focus_editor();
            self.tab_shown();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::term::input::{Button, Mods, MouseKind};
    use crate::workbench::tests::{Stage, app};

    #[test]
    fn closing_with_the_mouse_leaves_the_next_button_in_its_place() {
        let mut app = app();
        app.config.set_user(serde_json::json!({"workbench.editor.tabSizing": "fixed"}));
        (0..12).for_each(|_| {
            app.new_untitled("", None);
        });
        app.group_mut().activate(0);
        let mut stage = Stage::new(app);
        let group = stage.app.active_group;
        // They share the room, and still are as wide when one of them is gone.
        let before = stage.place(&Hit::Tab(group, 1));
        assert!(before.w < 100.0);
        stage.mouse(MouseKind::Move, stage.at(&Hit::Tab(group, 1)), Mods::NONE);
        stage.click(&Hit::TabClose(group, 1));
        assert_eq!(stage.app.group().tabs.len(), 11);
        assert_eq!(stage.place(&Hit::Tab(group, 1)), before);
        // Away from the tabs they spread out again.
        stage.mouse(MouseKind::Move, (800.0, 500.0), Mods::NONE);
        assert!(stage.place(&Hit::Tab(group, 1)).w > before.w);
    }

    #[test]
    fn pinned_tabs_are_not_closed_by_accident() {
        let mut app = app();
        (0..2).for_each(|_| {
            app.new_untitled("", None);
        });
        app.group_mut().pin(0, true);
        let mut stage = Stage::new(app);
        let group = stage.app.active_group;
        stage.mouse(MouseKind::Press(Button::Middle), stage.at(&Hit::Tab(group, 0)), Mods::NONE);
        assert_eq!(stage.tabs(), [["Untitled-1*", "Untitled-2"]]);
        // Its button lets it go, and another click closes it.
        stage.click(&Hit::TabClose(group, 0));
        assert_eq!(stage.tabs(), [["Untitled-1", "Untitled-2"]]);
        stage.mouse(MouseKind::Press(Button::Middle), stage.at(&Hit::Tab(group, 0)), Mods::NONE);
        assert_eq!(stage.tabs(), [["Untitled-2"]]);
    }

    #[test]
    fn untitled_ones_say_their_number_and_are_counted() {
        let mut app = app();
        app.new_untitled("hello there", None);
        app.new_untitled("hello there", None);
        app.new_untitled("", None);
        assert_eq!(app.tab_folders(0), ["Untitled-1", "Untitled-2", ""]);
        let explorer = crate::workbench::parts::Container::View(crate::workbench::Viewlet::Explorer);
        // Texts without a file are never saved by themselves.
        app.config.set_user(serde_json::json!({"files.autoSave": "afterDelay"}));
        assert_eq!(app.view_badge(explorer), Some("2".into()));
    }

    #[test]
    fn rows_of_open_editors_are_dragged_to_their_place() {
        let mut app = app();
        (1..4).for_each(|n| {
            app.new_untitled(&n.to_string(), None);
        });
        app.run("workbench.explorer.openEditorsView.focus");
        let mut stage = Stage::new(app);
        let row = |index| Hit::Row(crate::workbench::Area::OpenEditors, index);
        let first = stage.place(&row(0));
        stage.drag(&row(2), (first.x + 40.0, first.y + 2.0), Mods::NONE);
        assert_eq!(stage.tabs(), [["3", "1", "2"]]);
        // Sorted by name the rows have no places to be dragged to.
        stage.app.config.set_user(serde_json::json!({"explorer.openEditors.sortOrder": "alphabetical"}));
        stage.draw();
        assert_eq!((0..3).map(|i| stage.app.open_editor_row(i).unwrap().label).collect::<Vec<_>>(), ["1", "2", "3"]);
        let first = stage.place(&row(0));
        stage.drag(&row(2), (first.x + 40.0, first.y + 2.0), Mods::NONE);
        assert_eq!(stage.tabs(), [["3", "1", "2"]]);
        // A pinned one comes first, and shows it.
        stage.app.group_mut().pin(2, true);
        stage.app.config.set_user(serde_json::json!({}));
        stage.draw();
        assert_eq!(stage.app.open_editor_row(0).unwrap().label, "2");
        stage.place(&Hit::RowAction(crate::workbench::Area::OpenEditors, 0, "close"));
    }

    #[test]
    fn files_of_one_name_show_where_they_are() {
        let mut app = app();
        app.folders = vec!["/p".into()];
        for path in ["/p/a/mod.rs", "/p/b/mod.rs", "/p/mod.rs", "/p/lib.rs"] {
            app.open_content(Content::Binary(path.into()), &super::super::documents::Show::default());
        }
        assert_eq!(app.tab_folders(0), ["a", "b", "./", ""]);
        app.config.set_user(serde_json::json!({"workbench.editor.labelFormat": "medium"}));
        assert_eq!(app.tab_folders(0), ["a", "b", "", ""]);
        app.config.set_user(serde_json::json!({"workbench.editor.labelFormat": "long"}));
        assert_eq!(app.tab_folders(0), ["/p/a", "/p/b", "/p", "/p"]);
    }

    fn rooms(list: &[(f32, f32)]) -> Vec<Room> {
        list.iter().map(|(least, most)| Room { least: *least, most: *most }).collect()
    }

    #[test]
    fn tabs_that_shrink_share_what_there_is() {
        // As wide as they want to be where there is room for all.
        assert_eq!(divide(&rooms(&[(80.0, 150.0), (80.0, 120.0)]), 400.0), [150.0, 120.0]);
        // The short one keeps its width, and the others share the rest.
        assert_eq!(divide(&rooms(&[(80.0, 300.0), (80.0, 100.0), (80.0, 300.0)]), 400.0), [150.0, 100.0, 150.0]);
        // None is smaller than the least, though there is no room for them.
        assert_eq!(divide(&rooms(&[(80.0, 300.0), (80.0, 300.0)]), 100.0), [80.0, 80.0]);
        assert_eq!(divide(&rooms(&[(38.0, 38.0), (50.0, 160.0), (50.0, 160.0)]), 238.0), [38.0, 100.0, 100.0]);
        assert!(divide(&[], 100.0).is_empty());
    }

    #[test]
    fn tabs_go_on_in_the_next_row() {
        let tabs = rooms(&[(120.0, 120.0), (150.0, 150.0), (120.0, 120.0), (120.0, 120.0)]);
        assert_eq!(wrap(&tabs, 300.0, 70.0), [0..2, 2..3, 3..4], "the last one needs room for the buttons");
        assert_eq!(wrap(&tabs, 300.0, 20.0), [0..2, 2..4]);
        assert_eq!(wrap(&tabs, 1000.0, 20.0), [0..4]);
        assert_eq!(wrap(&tabs, 100.0, 0.0), [0..1, 1..2, 2..3, 3..4]);
    }
}
