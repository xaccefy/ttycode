//! The menus that open over the window.

use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::quick::Action;
use super::{App, Focus, Hit};
use crate::gfx::{Ink, Painter, Pointer, Rect, icons::codicon};
use crate::keys::when::{Context, When};

#[derive(Clone)]
pub enum Entry {
    Separator,
    /// The name of the entries below it.
    Heading(String),
    Item { label: String, keys: String, action: Option<Action>, checked: bool, submenu: Vec<Entry>, icon: Option<(&'static str, &'static str)> },
}

impl Entry {
    /// An entry that runs a command, with the shortcut it has.
    pub fn command(app: &App, label: &str, id: &str) -> Entry {
        let id = id.to_string();
        let keys = app.keymap.lookup(&id, Some(app)).map(|b| crate::keys::chord_label(&b.chord)).unwrap_or_default();
        Entry::Item { label: label.to_string(), keys, action: Some(Rc::new(move |app| app.run(&id))), checked: false, submenu: Vec::new(), icon: None }
    }

    pub fn action(label: &str, action: impl Fn(&mut App) + 'static) -> Entry {
        Entry::Item { label: label.to_string(), keys: String::new(), action: Some(Rc::new(action)), checked: false, submenu: Vec::new(), icon: None }
    }

    pub fn submenu(label: &str, submenu: Vec<Entry>) -> Entry {
        Entry::Item { label: label.to_string(), keys: String::new(), action: None, checked: false, submenu, icon: None }
    }

    pub fn checked(self, on: bool) -> Entry {
        match self {
            Entry::Item { label, keys, action, submenu, icon, .. } => Entry::Item { label, keys, action, checked: on, submenu, icon },
            separator => separator,
        }
    }

    /// Shows another shortcut than the command has.
    pub fn keys(self, text: &str) -> Entry {
        match self {
            Entry::Item { label, action, checked, submenu, icon, .. } => Entry::Item { label, keys: text.to_string(), action, checked, submenu, icon },
            separator => separator,
        }
    }

    /// Gives it an icon and the name of its color.
    pub fn icon(self, name: &'static str, color: &'static str) -> Entry {
        match self {
            Entry::Item { label, keys, action, checked, submenu, .. } => Entry::Item { label, keys, action, checked, submenu, icon: Some((name, color)) },
            separator => separator,
        }
    }

    /// Shown grey, as something that cannot be done now.
    pub fn enabled(self, on: bool) -> Entry {
        match self {
            Entry::Item { label, keys, checked, submenu, icon, .. } if !on => Entry::Item { label, keys, action: None, checked, submenu: if submenu.is_empty() { submenu } else { Vec::new() }, icon },
            entry => entry,
        }
    }
}

pub struct Menu {
    /// What it is opened from: a point, or the mouse with a little room.
    from: Rect,
    pub entries: Vec<Entry>,
    pub focus: Option<usize>,
    /// The open submenu: the entry it belongs to and itself.
    pub child: Option<(usize, Box<Menu>)>,
    rect: Rect,
    /// Where each entry was painted.
    places: Vec<Rect>,
    /// Written in the font of the system.
    plain: bool,
    /// The point it is opened at is its right edge, or its lower one.
    from_right: bool,
    from_below: bool,
    /// How high the line is that it is opened below.
    parent: f32,
    /// It offers what can be done about code.
    actions: bool,
    /// A line below the entries, and what a click on it does.
    footer: Option<(&'static str, Action)>,
    /// The menu of the whole program, which casts no shadow and goes back to its button.
    main: bool,
    /// How far it is scrolled when not all entries fit, and how much there is to scroll.
    scroll: f32,
    hidden: f32,
    /// Whether the mouse has been in it.
    inside: bool,
    /// When the submenu under the mouse opens, and when the one that was left closes.
    opens: Option<Instant>,
    closes: Option<Instant>,
    /// It is the list of a select box and not a menu.
    select: Option<Select>,
}

struct Select {
    /// As wide as its box.
    width: f32,
    /// What is said below about the choice in focus, for each of them.
    details: Vec<String>,
    /// The choice that is marked as the default.
    default: Option<usize>,
}

const SELECT_ROW: f32 = 22.0;
const DETAIL_LINE: f32 = 18.2;

const MENU_ROW: f32 = 24.0;
const MENU_LINE: f32 = 11.0;
const FOOTER: f32 = 26.0;
/// What a menu leaves free of the height of the window.
const FREE: f32 = 35.0;
const OPEN_AFTER: Duration = Duration::from_millis(250);
const CLOSE_AFTER: Duration = Duration::from_millis(750);

/// Where something of a size goes that should come after a place, or else before it.
fn lay(room: f32, size: f32, after: f32, before: f32) -> f32 {
    if size <= room - after {
        after
    } else if size <= before {
        before - size
    } else {
        (room - size).max(0.0)
    }
}

/// Where a submenu goes: beside its entry, on the other side when there is no room, or over it.
fn lay_beside(window: (f32, f32), (w, h): (f32, f32), entry: Rect) -> (f32, f32) {
    let (mut top, mut tall) = (entry.y, entry.h);
    let mut x = lay(window.0, w, entry.right(), entry.x);
    if x >= entry.x && x < entry.right() {
        if entry.x + 10.0 + w <= window.0 {
            x = entry.x + 10.0;
        }
        (top, tall) = (top + 10.0, 0.0);
    }
    let mut y = lay(window.1, h, top, top);
    if y + h == top && y + tall + h <= window.1 {
        y += tall;
    }
    (x, y)
}

impl Menu {
    pub fn new(at: (f32, f32), entries: Vec<Entry>) -> Menu {
        Menu {
            from: Rect::new(at.0, at.1, 0.0, 0.0),
            entries,
            focus: None,
            child: None,
            rect: Rect::default(),
            places: Vec::new(),
            plain: false,
            from_right: false,
            from_below: false,
            parent: 0.0,
            actions: false,
            footer: None,
            main: false,
            scroll: 0.0,
            hidden: 0.0,
            inside: false,
            opens: None,
            closes: None,
            select: None,
        }
    }

    /// The list that drops down from a box with choices, below `from` or else above it.
    pub fn of_select(from: Rect, entries: Vec<Entry>, details: Vec<String>, default: Option<usize>) -> Menu {
        Menu { from, select: Some(Select { width: from.w, details, default }), ..Menu::new((from.x, from.bottom()), entries) }
    }

    /// Opened where the mouse is.
    pub fn at_mouse(at: (f32, f32), entries: Vec<Entry>) -> Menu {
        Menu { from: Rect::new(at.0, at.1, 1.0, 2.0), ..Menu::new(at, entries) }
    }

    /// The menu of the whole program.
    pub fn main(mut self) -> Menu {
        self.main = true;
        self
    }

    /// Written in the font of the system.
    pub fn plain(mut self) -> Menu {
        self.plain = true;
        self
    }

    /// Opened to the left of its point.
    pub fn to_the_left(mut self) -> Menu {
        self.from_right = true;
        self
    }

    /// Offers what can be done about code, below a line that is `line` high. The first is in focus.
    pub fn of_actions(mut self, line: f32) -> Menu {
        self.actions = true;
        self.parent = line;
        self.focus = self.entries.iter().position(|e| matches!(e, Entry::Item { .. }));
        self
    }

    /// Adds a line below the entries that does something else.
    pub fn footer(mut self, label: &'static str, action: impl Fn(&mut App) + 'static) -> Menu {
        self.footer = Some((label, Rc::new(action)));
        self
    }

    /// Opened above its point.
    pub fn above(mut self) -> Menu {
        self.from_below = true;
        self
    }

    fn step(&mut self, down: bool) {
        let count = self.entries.len();
        let mut at = self.focus.map_or(if down { count - 1 } else { 0 }, |f| f);
        for _ in 0..count {
            at = if down { (at + 1) % count } else { (at + count - 1) % count };
            if matches!(&self.entries[at], Entry::Item { action, submenu, .. } if action.is_some() || !submenu.is_empty()) {
                break;
            }
        }
        self.focus = Some(at);
        self.child = None;
        (self.opens, self.closes) = (None, None);
        self.reveal();
    }

    /// Goes to the first entry, or to the last.
    fn edge(&mut self, last: bool) {
        self.focus = None;
        self.step(!last);
    }

    /// Scrolls to where the entry in focus shows.
    fn reveal(&mut self) {
        if let Some(place) = self.focus.and_then(|at| self.places.get(at)) {
            let mut inner = self.rect.inset(0.0, 5.0);
            if self.select.is_some() {
                inner = Rect::new(self.rect.x, self.rect.y + 1.0, self.rect.w, self.entries.len() as f32 * SELECT_ROW - self.hidden);
            }
            let over = (place.y - inner.y).min(0.0) + (place.bottom() - inner.bottom()).max(0.0);
            self.scroll = (self.scroll + over).clamp(0.0, self.hidden);
        }
    }

    /// The wheel was turned over it. What belongs to an entry that moves away closes.
    fn wheel(&mut self, at: (f32, f32), by: f32) {
        if let Some((_, child)) = self.child.as_mut().filter(|(_, c)| c.contains(at.0, at.1)) {
            return child.wheel(at, by);
        }
        let to = (self.scroll + by).clamp(0.0, self.hidden);
        if to != self.scroll {
            self.scroll = to;
            self.child = None;
        }
    }

    fn open_child(&mut self) -> bool {
        let Some(focus) = self.focus else { return false };
        let Some(Entry::Item { submenu, .. }) = self.entries.get(focus) else { return false };
        if submenu.is_empty() {
            return false;
        }
        let place = self.places.get(focus).copied().unwrap_or_default();
        let mut child = Menu { plain: self.plain, ..Menu::new((0.0, 0.0), submenu.clone()) };
        // The whole entry, with the edge of the menu above it.
        child.from = Rect::new(self.rect.x + 1.0, place.y - 4.0, self.rect.w - 2.0, place.h + 8.0);
        self.child = Some((focus, Box::new(child)));
        (self.opens, self.closes) = (None, None);
        true
    }

    /// The deepest open menu.
    fn last(&mut self) -> &mut Menu {
        if self.child.is_some() { self.child.as_mut().map(|(_, m)| m.last()).expect("just checked") } else { self }
    }

    fn close_last(&mut self) -> bool {
        match &mut self.child {
            Some((_, child)) => {
                if !child.close_last() {
                    self.child = None;
                }
                true
            }
            None => false,
        }
    }

    /// The menu and entry under a point, the deepest first.
    fn find(&mut self, x: f32, y: f32) -> Option<(&mut Menu, usize)> {
        let inside = self.child.as_ref().is_some_and(|(_, c)| c.contains(x, y));
        if inside {
            return self.child.as_mut().and_then(|(_, c)| c.find(x, y));
        }
        let at = self.entry_at(x, y)?;
        Some((self, at))
    }

    fn entry_at(&self, x: f32, y: f32) -> Option<usize> {
        self.places.iter().position(|r| r.contains(x, y)).filter(|_| self.rect.contains(x, y))
    }

    /// The mouse moved: what is under it gets the focus, and submenus follow a little later.
    fn point(&mut self, x: f32, y: f32) {
        if let Some((_, child)) = &mut self.child {
            child.point(x, y);
            if child.contains(x, y) {
                return self.closes = None;
            }
        }
        let over = self.rect.contains(x, y);
        if !over && !std::mem::replace(&mut self.inside, over) {
            return;
        }
        self.inside = over;
        let at = self.entry_at(x, y);
        // The list of a select box keeps its choice, and what is said about it.
        if at == self.focus || at.is_none() && self.select.is_some() {
            return;
        }
        self.focus = at;
        self.opens = None;
        let now = Instant::now();
        let open = self.child.as_ref().map(|(of, _)| *of);
        if open.is_some() && open == at {
            self.closes = None;
        } else {
            self.closes = open.and(self.closes.or(Some(now + CLOSE_AFTER)));
            if at.is_some_and(|at| matches!(&self.entries[at], Entry::Item { submenu, .. } if !submenu.is_empty())) {
                self.opens = Some(now + OPEN_AFTER);
            }
        }
    }

    /// Opens and closes the submenus whose time has come, and tells when to look again.
    fn follow(&mut self, now: Instant) -> Option<Instant> {
        if self.opens.is_some_and(|at| at <= now) {
            self.open_child();
        }
        if self.closes.is_some_and(|at| at <= now) {
            (self.closes, self.child) = (None, None);
        }
        let below = self.child.as_mut().and_then(|(_, child)| child.follow(now));
        [self.opens, self.closes, below].into_iter().flatten().min()
    }

    fn contains(&self, x: f32, y: f32) -> bool {
        self.rect.contains(x, y) || self.child.as_ref().is_some_and(|(_, c)| c.contains(x, y))
    }

    /// A list of what can be done about code: rows with small icons, under headings.
    fn paint_actions(&mut self, p: &mut Painter<Hit>, app: &App) {
        let ink = Ink::new(13.0, app.color("editorActionList.foreground"));
        let small = Ink::new(11.0, app.color("descriptionForeground"));
        let mut inner = 0.0f32;
        let mut height = 10.0;
        for (at, entry) in self.entries.iter().enumerate() {
            let text = match entry {
                Entry::Item { label, .. } => p.measure(label, ink.font) + 40.0,
                Entry::Heading(text) => p.measure(text, small.font) + 18.0,
                Entry::Separator => 0.0,
            };
            inner = inner.max(text);
            height += if matches!(entry, Entry::Separator) { 6.0 } else { MENU_ROW } + if at > 0 && matches!(entry, Entry::Heading(_)) { 2.0 } else { 0.0 };
        }
        if let Some((label, _)) = &self.footer {
            inner = inner.max(p.measure(label, small.font) + 20.0);
            height += FOOTER;
        }
        let width = (inner + 10.0).ceil().clamp(180.0, 640.0).min(p.size.0 - 4.0);
        let x = self.from.x.min(p.size.0 - width).max(0.0);
        // Above the line when there is no room below it.
        let y = if self.from.y + 2.0 + height > p.size.1 - 24.0 { (self.from.y - self.parent - height).max(0.0) } else { self.from.y + 2.0 };
        let rect = Rect::new(x.ceil(), y.round(), width, height);
        self.rect = rect;
        p.lifted(rect, 8.0);
        p.rounded(rect, 8.0, app.color("editorActionList.background"));
        p.border(rect, 8.0, p.hairline(), app.theme.get("editorWidget.border").unwrap_or(app.color("widget.border")));
        p.region(rect, Hit::Scroll(super::Area::Menu), Pointer::Default);
        self.places.clear();
        let mut top = rect.y + 5.0;
        for (index, entry) in self.entries.iter().enumerate() {
            let place = Rect::new(rect.x + 5.0, top, rect.w - 10.0, MENU_ROW);
            match entry {
                Entry::Separator => {
                    p.fill(Rect::new(place.x, top + 3.0, place.w, p.hairline()), app.color("menu.separatorBackground"));
                    self.places.push(Rect::new(place.x, top, 0.0, 0.0));
                    top += 6.0;
                }
                Entry::Heading(text) => {
                    if index > 0 {
                        top += 2.0;
                    }
                    p.text(Rect::new(place.x + 6.0, top, place.w, MENU_ROW), text, small);
                    self.places.push(Rect::new(place.x, top, 0.0, 0.0));
                    top += MENU_ROW;
                }
                Entry::Item { label, icon, action, .. } => {
                    let ink = if action.is_some() { ink } else { ink.color(app.color("disabledForeground")) };
                    if self.focus == Some(index) {
                        p.rounded(place, 3.0, app.color("list.hoverBackground"));
                    }
                    if let Some((name, color)) = icon {
                        let color = if color.is_empty() { ink.color } else { app.color(color) };
                        p.icon(Rect::new(place.x + 6.0, top, 12.0, MENU_ROW), codicon(name), 12.0, color);
                    }
                    p.text_fit(Rect::new(place.x + 24.0, top, place.w - 30.0, MENU_ROW), label, ink);
                    p.region(place, Hit::MenuItem(index), Pointer::Hand);
                    self.places.push(place);
                    top += MENU_ROW;
                }
            }
        }
        if let Some((label, _)) = &self.footer {
            let line = Rect::new(rect.x, rect.bottom() - FOOTER, rect.w, FOOTER);
            p.fill(Rect::new(line.x + 1.0, line.y, line.w - 2.0, p.hairline()), app.color("menu.separatorBackground"));
            let ink = if line.contains(app.mouse.0, app.mouse.1) { small.color(app.color("foreground")) } else { small };
            p.text(Rect::new(line.x + 11.0, line.y + 1.0, line.w, line.h - 1.0), label, ink);
            p.region(line, Hit::MenuItem(usize::MAX), Pointer::Hand);
        }
    }

    fn paint_select(&mut self, p: &mut Painter<Hit>, app: &App) {
        let Some(select) = &self.select else { return };
        let ink = Ink::new(13.0, app.color("menu.foreground"));
        let width = select.width;
        let said = self.focus.and_then(|at| select.details.get(at)).map(|text| wrap(p, text, ink, width - 14.0)).unwrap_or_default();
        let below = if said.is_empty() { 0.0 } else { 11.0 + (said.len() as f32 * DETAIL_LINE).ceil() };
        let all = self.entries.len() as f32 * SELECT_ROW;
        let (top, bottom) = (self.from.y, self.from.bottom());
        // As many rows as there is room for on the better side of the box.
        let under = p.size.1 - bottom - 22.0;
        let over = under < all + below + 2.0 && top > under;
        let room = if over { top } else { under };
        let shown = all.min(((room - below - 2.0) / SELECT_ROW).floor().max(3.0) * SELECT_ROW);
        let height = shown + below + 2.0;
        let rect = Rect::new(self.from.x.round(), if over { top - height } else { bottom }.round(), width, height);
        self.rect = rect;
        self.hidden = all - shown;
        self.scroll = self.scroll.clamp(0.0, self.hidden);
        p.lifted(rect, 8.0);
        p.shadow(rect, 8.0, 12.0, 0.0, app.color("widget.shadow"));
        p.rounded(rect, 8.0, app.color("menu.background"));
        p.region(rect, Hit::Scroll(super::Area::Menu), Pointer::Default);
        let list = Rect::new(rect.x + 1.0, rect.y + 1.0, rect.w - 2.0, shown);
        self.places.clear();
        p.clipped(list, |p| {
            for (index, entry) in self.entries.iter().enumerate() {
                let place = Rect::new(list.x, list.y - self.scroll + index as f32 * SELECT_ROW, list.w, SELECT_ROW);
                let Entry::Item { label, .. } = entry else { continue };
                if self.focus == Some(index) {
                    p.fill(place, app.color("list.focusBackground"));
                }
                p.text_fit(Rect::new(place.x + 8.0, place.y, place.w - 16.0, place.h), label, ink);
                if select.default == Some(index) {
                    p.text_right(Rect { w: place.w - 10.0, ..place }, "default", ink);
                }
                // What is scrolled out of sight is not to be clicked.
                let seen = if place.y < list.y - 1.0 || place.bottom() > list.bottom() + 1.0 { Rect::default() } else { place };
                p.region(seen, Hit::MenuItem(index), Pointer::Hand);
                self.places.push(place);
            }
        });
        let border = app.theme.get("editorWidget.border").unwrap_or(app.color("widget.border"));
        if !said.is_empty() {
            p.hline(list.x, list.bottom(), list.w, border);
            for (number, line) in said.iter().enumerate() {
                p.text(Rect::new(list.x + 6.0, list.bottom() + 6.0 + number as f32 * DETAIL_LINE, list.w - 12.0, DETAIL_LINE), line, ink);
            }
        }
        p.border(rect, 8.0, p.hairline(), border);
    }

    fn paint(&mut self, p: &mut Painter<Hit>, app: &App, depth: usize) {
        if self.select.is_some() {
            return self.paint_select(p, app);
        }
        if self.actions {
            return self.paint_actions(p, app);
        }
        const EDGE: f32 = 5.0;
        const SIDE: f32 = 26.0;
        let color = app.color("menu.foreground");
        let ink = if self.plain { Ink { font: crate::gfx::reading_font(13.0), color } } else { Ink::new(13.0, color) };
        let faint = ink.color(app.color("disabledForeground"));
        // A label and a shortcut have the same room on either side.
        let mut inner = 0.0f32;
        let mut height = 2.0 * EDGE;
        for entry in &self.entries {
            match entry {
                Entry::Separator => height += MENU_LINE,
                Entry::Heading(_) => height += MENU_ROW,
                Entry::Item { label, keys, submenu, .. } => {
                    let right = if !submenu.is_empty() || keys.is_empty() { 0.0 } else { p.measure(keys, ink.font) + 2.0 * SIDE };
                    inner = inner.max(p.measure(label, ink.font) + 2.0 * SIDE + right + if submenu.is_empty() { 0.0 } else { 57.6 });
                    height += MENU_ROW;
                }
            }
        }
        let (w, h) = p.size;
        let width = (inner + 10.0).round().max(162.0).min(w);
        let most = (h - FREE - if self.main { self.from.y } else { 0.0 }).max(MENU_ROW + 2.0 * EDGE);
        let all = height;
        let height = height.min(most);
        self.hidden = all - height;
        self.scroll = self.scroll.clamp(0.0, self.hidden);
        let from = self.from;
        let (x, y) = if depth > 0 {
            lay_beside(p.size, (width, height), from)
        } else {
            let x = if self.from_right { from.right() - width } else { lay(w, width, from.x, from.right()) };
            let y = if self.from_below { from.y - height } else { lay(h, height, from.bottom(), from.y) };
            (x, y)
        };
        let rect = Rect::new(x.clamp(0.0, (w - width).max(0.0)).round(), y.max(0.0).round(), width, height);
        self.rect = rect;
        if !self.main {
            p.lifted(rect, 8.0);
            p.shadow(rect, 8.0, 12.0, 0.0, app.color("widget.shadow"));
        }
        p.rounded(rect, 8.0, app.color("menu.background"));
        p.region(rect, Hit::Scroll(super::Area::Menu), Pointer::Default);
        p.clipped(rect.inset(0.0, 1.0), |p| self.paint_entries(p, app, depth, (ink, faint)));
        if self.hidden > 0.0 {
            let track = rect.h - 2.0;
            let size = (track * rect.h / all).max(20.0);
            let bar = Rect::new(rect.right() - 8.0, rect.y + 1.0 + (track - size) * self.scroll / self.hidden, 7.0, size);
            p.fill(bar, app.color("scrollbarSlider.background"));
        }
        p.border(rect, 8.0, p.hairline(), app.theme.get("menu.border").unwrap_or(app.color("widget.border")));
        if let Some((_, child)) = &mut self.child {
            child.paint(p, app, depth + 1);
        }
    }

    fn paint_entries(&mut self, p: &mut Painter<Hit>, app: &App, depth: usize, (ink, faint): (Ink, Ink)) {
        const SIDE: f32 = 26.0;
        let rect = self.rect;
        self.places.clear();
        let mut top = rect.y + 5.0 - self.scroll;
        for (index, entry) in self.entries.iter().enumerate() {
            let Entry::Item { label, keys, action, checked, submenu, .. } = entry else {
                p.fill(Rect::new(rect.x + 1.0, top + 5.0, rect.w - 2.0, p.hairline()), app.color("menu.separatorBackground"));
                self.places.push(Rect::new(rect.x, top, 0.0, 0.0));
                top += MENU_LINE;
                continue;
            };
            let place = Rect::new(rect.x + 5.0, top, rect.w - 10.0, MENU_ROW);
            let enabled = action.is_some() || !submenu.is_empty();
            let focused = enabled && self.focus == Some(index);
            let ink = if enabled { ink } else { faint };
            let side = if focused { ink } else { ink.fade(0.7) };
            if focused {
                p.rounded(place, 6.0, app.color("list.hoverBackground"));
            }
            if *checked {
                p.icon(Rect::new(place.x, top, SIDE, MENU_ROW), codicon("check"), 13.0, ink.color);
            }
            // As a browser centers a line that is as high as its letters.
            let line = Rect::new(place.x, top + 5.5, place.w, 13.0);
            p.text(Rect { x: place.x + SIDE, ..line }, label, ink);
            if !submenu.is_empty() {
                p.icon(Rect::new(place.right() - 25.0, top, 16.0, MENU_ROW), codicon("chevron-right"), 16.0, if focused { ink } else { ink.color(app.color("icon.foreground")) }.fade(0.7).color);
            } else {
                p.text_right(Rect { w: place.w - SIDE, ..line }, keys, side);
            }
            p.region(place, Hit::MenuItem(depth * 1000 + index), Pointer::Hand);
            self.places.push(place);
            top += MENU_ROW;
        }
    }
}

impl App {
    pub fn open_menu(&mut self, menu: Menu) {
        self.close_popups();
        if !menu.entries.is_empty() {
            self.keep_focus();
            self.menu = Some(menu);
            if self.focus != Focus::Menu {
                self.menu_from = self.focus;
            }
            self.focus = Focus::Menu;
        }
    }

    /// Remembers where the keyboard is, to go back there after a menu.
    fn keep_focus(&mut self) {
        if !matches!(self.focus, Focus::Menu | Focus::MenuButton) {
            self.menu_from = self.focus;
        }
    }

    pub fn close_menu(&mut self) {
        if self.menu.take().is_some() && self.focus == Focus::Menu {
            // The editor may have another page by now, with a field of its own.
            self.focus = if self.menu_from == Focus::Editor { self.editor_focus() } else { self.menu_from };
        }
    }

    /// Goes to the button of the main menu with the keyboard, and back again.
    pub fn focus_menu_button(&mut self) {
        if self.focus == Focus::MenuButton {
            self.focus = self.menu_from;
        } else {
            self.keep_focus();
            self.focus = Focus::MenuButton;
        }
    }

    pub fn menu_button_key(&mut self, key: crate::term::input::Key) {
        use crate::term::input::Key;
        match key {
            Key::Enter | Key::Char(' ') | Key::Right => {
                self.main_menu();
                if let Some(menu) = &mut self.menu {
                    menu.edge(false);
                }
            }
            Key::Escape => self.focus = self.menu_from,
            _ => {}
        }
    }

    /// Handles a key while a menu is open.
    pub fn menu_key(&mut self, key: crate::term::input::Key) {
        use crate::term::input::Key;
        let Some(menu) = &mut self.menu else { return };
        match key {
            Key::Down => menu.last().step(true),
            Key::Up => menu.last().step(false),
            Key::Home | Key::PageUp => menu.last().edge(false),
            Key::End | Key::PageDown => menu.last().edge(true),
            Key::Right => {
                let last = menu.last();
                if last.open_child() {
                    last.last().step(true);
                }
            }
            Key::Left => {
                menu.close_last();
            }
            Key::Enter | Key::Char(' ') => {
                let last = menu.last();
                if let Some(focus) = last.focus
                    && !last.open_child()
                    && let Some(Entry::Item { action: Some(action), .. }) = last.entries.get(focus)
                {
                    let action = action.clone();
                    self.close_menu();
                    action(self);
                }
            }
            Key::Escape => {
                let main = menu.main;
                if !menu.close_last() {
                    self.close_menu();
                    if main {
                        self.focus = Focus::MenuButton;
                    }
                }
            }
            _ => {}
        }
    }

    pub fn menu_hover(&mut self) {
        let (x, y) = self.mouse;
        if let Some(menu) = &mut self.menu {
            menu.point(x, y);
        }
    }

    pub fn menu_wheel(&mut self, by: f32) {
        if let Some(menu) = &mut self.menu {
            menu.wheel(self.mouse, by);
        }
    }

    pub fn menu_click(&mut self) {
        let (x, y) = self.mouse;
        let Some(menu) = &mut self.menu else { return };
        if !menu.contains(x, y) {
            return self.close_menu();
        }
        let below = menu.rect.bottom() - y <= FOOTER;
        if let Some((_, action)) = menu.footer.clone().filter(|_| below) {
            self.close_menu();
            return action(self);
        }
        let Some((menu, at)) = menu.find(x, y) else { return };
        if matches!(menu.entries.get(at), Some(Entry::Item { submenu, .. }) if !submenu.is_empty()) {
            menu.focus = Some(at);
            if menu.child.as_ref().is_none_or(|(of, _)| *of != at) && menu.open_child() {
                menu.last().step(true);
            }
        } else if let Some(Entry::Item { action: Some(action), .. }) = menu.entries.get(at) {
            let action = action.clone();
            self.close_menu();
            action(self);
        }
    }

    pub fn paint_menu(&mut self, p: &mut Painter<Hit>) {
        if let Some(mut menu) = self.menu.take() {
            // Anywhere else closes the menu and does nothing more.
            p.region(p.bounds(), Hit::Nothing, Pointer::Default);
            let now = Instant::now();
            if let Some(at) = menu.follow(now) {
                self.wake_in(at.saturating_duration_since(now) + Duration::from_millis(2));
            }
            menu.paint(p, self, 0);
            self.menu = Some(menu);
        }
    }

    /// Entries of a menu contributed for a place, such as `explorer/context`, that fit now.
    pub fn entries_for(&self, items: &[(&str, &str, &str)]) -> Vec<Entry> {
        let mut out = Vec::new();
        for (label, command, when) in items {
            if label.is_empty() {
                if !matches!(out.last(), None | Some(Entry::Separator)) {
                    out.push(Entry::Separator);
                }
                continue;
            }
            if When::parse(when).holds(self as &dyn Context) {
                out.push(Entry::command(self, label, command));
            }
        }
        while matches!(out.last(), Some(Entry::Separator)) {
            out.pop();
        }
        out
    }
}

pub fn severity_icon(severity: &str) -> (&'static str, &'static str) {
    match severity {
        "error" => ("error", "notificationsErrorIcon.foreground"),
        "warning" => ("warning", "notificationsWarningIcon.foreground"),
        _ => ("info", "notificationsInfoIcon.foreground"),
    }
}

/// Breaks text into lines no wider than `width`.
pub fn wrap<H>(p: &Painter<H>, text: &str, ink: Ink, width: f32) -> Vec<String> {
    wrap_at(p, text, ink, width).into_iter().map(|line| text[line].to_string()).collect()
}

/// The parts of a text that are on each line when none is wider than `width`.
pub fn wrap_at<H>(p: &Painter<H>, text: &str, ink: Ink, width: f32) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    if text.is_empty() {
        return out;
    }
    let wide = |part: &str| p.measure(part, ink.font);
    let mut base = 0;
    for paragraph in text.split('\n') {
        let (mut start, mut end) = (base, base);
        for word in paragraph.split_inclusive(' ') {
            if end > start && wide(&text[start..end]) + wide(word.trim_end()) > width {
                out.push(start..start + text[start..end].trim_end().len());
                start = end;
            }
            // A word too long for a line of its own is cut.
            let mut from = end;
            end += word.len();
            while wide(text[from..end].trim_end()) > width {
                let rest = &text[from..end];
                let count = rest.char_indices().take_while(|(at, _)| wide(&rest[..*at]) < width - ink.font.size).last().map_or(1, |(at, c)| at + c.len_utf8());
                out.push(from..from + count);
                from += count;
                start = from;
            }
        }
        out.push(start..start + text[start..end].trim_end().len());
        base += paragraph.len() + 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workbench::tests::Stage;

    fn entry(label: &str) -> Entry {
        Entry::action(label, |_| {})
    }

    #[test]
    fn a_menu_goes_where_there_is_room() {
        assert_eq!(lay(500.0, 100.0, 52.0, 50.0), 52.0);
        assert_eq!(lay(500.0, 100.0, 452.0, 450.0), 350.0, "before the mouse");
        assert_eq!(lay(500.0, 480.0, 252.0, 250.0), 20.0, "over it");
    }

    #[test]
    fn a_submenu_goes_beside_its_entry() {
        let entry = Rect::new(101.0, 46.0, 198.0, 32.0);
        assert_eq!(lay_beside((1000.0, 500.0), (150.0, 200.0), entry), (299.0, 46.0));
        assert_eq!(lay_beside((400.0, 500.0), (100.0, 200.0), entry), (299.0, 46.0));
        let low = Rect { y: 450.0, ..entry };
        assert_eq!(lay_beside((1000.0, 500.0), (150.0, 200.0), low), (299.0, 282.0), "its lower edge at that of the entry");
        assert_eq!(lay_beside((320.0, 500.0), (150.0, 200.0), entry), (111.0, 56.0), "over the menu");
    }

    #[test]
    fn a_long_menu_scrolls_to_what_is_in_focus() {
        let mut stage = Stage::new(crate::workbench::tests::app());
        let count = 80;
        stage.app.open_menu(Menu::new((100.0, 0.0), (0..count).map(|n| entry(&format!("Entry {n}"))).collect()));
        stage.draw();
        let menu = stage.app.menu.as_ref().expect("open");
        assert!(menu.rect.h <= stage.app.size.1 - FREE && menu.hidden > 0.0);
        stage.app.menu_key(crate::term::input::Key::End);
        stage.draw();
        let menu = stage.app.menu.as_ref().expect("open");
        assert_eq!((menu.focus, menu.scroll), (Some(count - 1), menu.hidden));
        assert!(menu.places[count - 1].bottom() <= menu.rect.bottom());
    }

    #[test]
    fn a_submenu_opens_when_the_mouse_rests_and_the_focus_returns() {
        let mut stage = Stage::new(crate::workbench::tests::app());
        stage.app.focus = Focus::StatusBar;
        stage.app.open_menu(Menu::new((100.0, 50.0), vec![Entry::submenu("More", vec![entry("Inner")]), entry("Other")]));
        stage.draw();
        let menu = stage.app.menu.as_mut().expect("open");
        let (first, second) = (menu.places[0], menu.places[1]);
        menu.point(first.x + 5.0, first.y + 5.0);
        assert!(menu.child.is_none() && menu.opens.is_some());
        menu.follow(Instant::now() + OPEN_AFTER * 2);
        assert!(menu.child.is_some());
        menu.point(second.x + 5.0, second.y + 5.0);
        assert!(menu.child.is_some(), "it stays for a moment");
        menu.follow(Instant::now() + CLOSE_AFTER * 2);
        assert!(menu.child.is_none());
        stage.app.menu_key(crate::term::input::Key::Escape);
        assert_eq!(stage.app.focus, Focus::StatusBar);
    }
}
