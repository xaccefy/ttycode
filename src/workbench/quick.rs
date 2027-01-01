//! The box at the top of the window: files, commands, symbols, and choices of every kind.

use std::rc::Rc;

use super::App;
use super::field::Field;
use super::fuzzy::{self, Matches};
use super::list::List;
use crate::gfx::{Color, Ink, Painter, Pointer, Rect, icons::codicon, ui};

/// What choosing an item does.
pub type Action = Rc<dyn Fn(&mut App)>;

/// A small button at the end of an item.
#[derive(Clone)]
pub struct Button {
    icon: &'static str,
    tooltip: String,
    action: Action,
}

impl Button {
    pub fn new(icon: &'static str, tooltip: impl Into<String>, action: impl Fn(&mut App) + 'static) -> Button {
        Button { icon, tooltip: tooltip.into(), action: Rc::new(action) }
    }
}

#[derive(Clone, Default)]
pub struct Item {
    pub label: String,
    pub description: String,
    /// A second line.
    pub detail: String,
    pub icon: Option<(char, Option<Color>)>,
    pub file_icon: Option<super::fileicons::Icon>,
    pub keys: Vec<String>,
    /// A heading above this item.
    pub heading: Option<String>,
    pub in_label: Matches,
    pub in_description: Matches,
    pub action: Option<Action>,
    /// Shown whatever is typed, as an offer to create something new.
    pub always: bool,
    /// Shown once something is typed, with that beside it.
    pub echo: bool,
    /// It stands for a folder in a list of files.
    pub folder: bool,
    pub buttons: Vec<Button>,
    /// An icon after the name.
    pub mark: Option<&'static str>,
    /// The part of the text it stands for, and where the cursor goes. The text shows it while the
    /// item is in focus.
    pub place: Option<(std::ops::Range<usize>, usize)>,
}

impl Item {
    pub fn new(label: impl Into<String>, action: impl Fn(&mut App) + 'static) -> Item {
        Item { label: label.into(), action: Some(Rc::new(action)), ..Item::default() }
    }

    pub fn describe(mut self, text: impl Into<String>) -> Item {
        self.description = text.into();
        self
    }

    pub fn detail(mut self, text: impl Into<String>) -> Item {
        self.detail = text.into();
        self
    }

    pub fn icon(mut self, name: &str) -> Item {
        self.icon = Some((codicon(name), None));
        self
    }

    pub fn heading(mut self, text: impl Into<String>) -> Item {
        self.heading = Some(text.into());
        self
    }

    /// Something said in the place of items, that cannot be chosen.
    pub fn note(text: impl Into<String>) -> Item {
        Item { label: text.into(), ..Item::default() }
    }

    pub fn at(mut self, part: std::ops::Range<usize>, cursor: usize) -> Item {
        self.place = Some((part, cursor));
        self
    }

    pub fn button(mut self, icon: &'static str, tooltip: impl Into<String>, action: impl Fn(&mut App) + 'static) -> Item {
        self.buttons.push(Button::new(icon, tooltip, action));
        self
    }
}

/// How the keys of a shortcut look where that differs from the pickers.
#[derive(Default)]
pub struct KeysLook<'a> {
    pub color: Option<Color>,
    /// The color of the plus signs.
    pub plus: Option<Color>,
    /// Which of the keys stand out.
    pub lit: &'a [usize],
}

/// What the box is for.
#[derive(Clone)]
pub enum Kind {
    /// Files, commands and symbols, told apart by what the text begins with.
    Anything,
    /// One of a fixed list.
    Pick,
    /// The path of a file or folder.
    Files,
    /// A text of one's own.
    Prompt { accept: Rc<dyn Fn(&mut App, &str)>, check: Rc<dyn Fn(&App, &str) -> Option<Remark>> },
}

/// Something said about a text while it is typed.
#[derive(Debug, Clone, PartialEq)]
pub enum Remark {
    /// It cannot be taken.
    Wrong(String),
    /// Something to know, no more.
    Note(String),
}

const CONFIRM: &str = "Press 'Enter' to confirm your input or 'Escape' to cancel";

pub struct Quick {
    pub kind: Kind,
    pub field: Field,
    pub placeholder: String,
    pub title: Option<String>,
    /// What is offered, before the text narrows it down.
    pub all: Vec<Item>,
    pub items: Vec<Item>,
    pub list: List,
    /// Said below the text: what it is for, or what is wrong with it.
    pub message: Option<String>,
    /// What it is for.
    pub remark: Option<Remark>,
    /// Offers come after what was found once something is typed.
    pub offers_last: bool,
    /// Small buttons beside the title.
    pub tools: Vec<Button>,
    /// Buttons beside the text: one that takes it, and one that does not.
    pub ok: Option<String>,
    pub no: Option<String>,
    /// What is listed when a file is chosen.
    pub files: Option<Box<super::filedialog::FileDialog>>,
    /// The dialog that asked something, and what a yes leads to.
    pub behind: Option<(Box<Quick>, Action)>,
    pub busy: bool,
    /// Called when another item gets the focus, to try it out.
    pub on_focus: Option<Rc<dyn Fn(&mut App, usize)>>,
    pub on_cancel: Option<Action>,
    /// A press elsewhere does not close it.
    pub stays: bool,
    last_focus: Option<String>,
    /// Where the text was scrolled to before places in it were shown.
    pub before: Option<(f32, f32)>,
    /// It has no text and stays open while things are chosen: makes the items anew.
    pub fixed: Option<Rc<dyn Fn(&App) -> Vec<Item>>>,
    /// What had the keyboard before.
    from: super::Focus,
    /// Counts searches, so that late answers to an old text are dropped.
    pub round: u64,
}

impl Quick {
    pub fn new(kind: Kind, placeholder: &str) -> Quick {
        Quick {
            kind,
            field: Field::default(),
            placeholder: placeholder.to_string(),
            title: None,
            all: Vec::new(),
            items: Vec::new(),
            list: List::default(),
            message: None,
            remark: None,
            offers_last: false,
            tools: Vec::new(),
            ok: None,
            no: None,
            files: None,
            behind: None,
            busy: false,
            on_focus: None,
            on_cancel: None,
            stays: false,
            last_focus: None,
            before: None,
            fixed: None,
            from: super::Focus::Editor,
            round: 0,
        }
    }

    pub fn pick(placeholder: &str, items: Vec<Item>) -> Quick {
        let mut quick = Quick::new(Kind::Pick, placeholder);
        quick.all = items;
        quick.filter();
        quick
    }

    /// Narrows the fixed list down to what matches the text.
    pub fn filter(&mut self) {
        self.items = matching(self.all.clone(), self.field.text());
        if self.offers_last && !self.field.text().is_empty() {
            let (mut offers, mut found): (Vec<Item>, Vec<Item>) = std::mem::take(&mut self.items).into_iter().partition(|i| i.always);
            if !found.is_empty() && let Some(first) = offers.first_mut() {
                first.heading = Some(String::new());
            }
            found.append(&mut offers);
            self.items = found;
        }
        self.list.count = self.items.len();
        self.list.focus = (!self.items.is_empty()).then_some(0);
        self.list.scroll = 0.0;
    }

    pub fn show(&mut self, items: Vec<Item>) {
        self.items = items;
        self.busy = false;
        self.list.count = self.items.len();
        self.list.focus = (!self.items.is_empty()).then_some(0);
        self.list.scroll = 0.0;
    }
}

/// The items a text matches, each heading before the first that is left below it.
pub fn matching(items: Vec<Item>, text: &str) -> Vec<Item> {
    let query = text.trim();
    let mut heading = None;
    items
        .into_iter()
        .filter_map(|mut item| {
            if item.heading.is_some() {
                heading = item.heading.take();
            }
            if item.echo {
                if query.is_empty() {
                    return None;
                }
                item.description = query.to_string();
            } else if !query.is_empty() && !item.always {
                let in_label = fuzzy::words(query, &item.label).or_else(|| fuzzy::score(query, &item.label).map(|(_, m)| m));
                let in_description = fuzzy::words(query, &item.description);
                if in_label.is_none() && in_description.is_none() {
                    return None;
                }
                item.in_label = in_label.unwrap_or_default();
                item.in_description = in_description.unwrap_or_default();
            }
            item.heading = heading.take();
            Some(item)
        })
        .collect()
}

const WIDTH: f32 = 600.0;

impl App {
    /// Opens the box for one of a list of choices.
    pub fn pick(&mut self, placeholder: &str, items: Vec<Item>) {
        self.open_quick(Quick::pick(placeholder, items));
    }

    /// Opens the box to ask for a text. `check` says what is wrong with it, if anything.
    pub fn prompt(&mut self, placeholder: &str, value: &str, check: impl Fn(&App, &str) -> Option<String> + 'static, accept: impl Fn(&mut App, &str) + 'static) {
        self.prompt_for(placeholder, "", value, move |app, text| check(app, text).map(Remark::Wrong), accept);
    }

    /// The same, saying below the text what is asked for.
    pub fn prompt_for(&mut self, placeholder: &str, what: &str, value: &str, check: impl Fn(&App, &str) -> Option<Remark> + 'static, accept: impl Fn(&mut App, &str) + 'static) {
        let mut quick = Quick::new(Kind::Prompt { accept: Rc::new(accept), check: Rc::new(check) }, placeholder);
        quick.field.set(value);
        quick.field.select_all();
        quick.message = Some(if what.is_empty() { CONFIRM.into() } else { format!("{what} (Press 'Enter' to confirm or 'Escape' to cancel)") });
        self.open_quick(quick);
        if !value.is_empty() {
            self.quick_changed();
        }
    }

    pub fn open_quick(&mut self, mut quick: Quick) {
        // A box that follows another gives the keyboard back to where the first one got it.
        quick.from = self.quick.as_ref().filter(|_| self.focus == super::Focus::Quick).map_or(self.focus, |q| q.from);
        self.close_popups();
        self.quick = Some(quick);
        self.focus = super::Focus::Quick;
    }

    /// Opens the box with `text` in it: a prefix chooses what is looked for.
    pub fn quick_open(&mut self, text: &str) {
        let mut quick = Quick::new(Kind::Anything, "Search files by name (append : to go to line or @ to go to symbol)");
        quick.field.set(text);
        self.open_quick(quick);
        self.quick_changed();
    }

    /// Opens the box with what was typed in it the last time, if the settings want that.
    pub fn quick_open_again(&mut self, text: &str, setting: &str) {
        let before = self.last_quick.clone().filter(|t| self.config.bool(setting) && t.starts_with('>') == text.starts_with('>'));
        self.quick_open(before.as_deref().unwrap_or(text));
        if let (Some(quick), Some(before)) = (&mut self.quick, before) {
            quick.field.select(usize::from(before.starts_with('>'))..before.len());
        }
    }

    pub fn close_quick(&mut self, cancelled: bool) {
        if cancelled && self.answer_chosen(false) {
            return;
        }
        if let Some(quick) = self.quick.take() {
            match quick.kind {
                Kind::Anything => self.last_quick = Some(quick.field.text().to_string()),
                // A password is not kept.
                _ if quick.field.secret => self.typed_quick.clear(),
                _ => self.typed_quick = quick.field.text().to_string(),
            }
            if self.focus == super::Focus::Quick {
                // Places and files are gone to; anything else leaves the keyboard where it was.
                let goes = !cancelled && matches!(quick.kind, Kind::Anything) && !quick.field.text().starts_with('>');
                match quick.from {
                    from @ (super::Focus::Terminal | super::Focus::TerminalTabs | super::Focus::Output | super::Focus::Explorer | super::Focus::List(_)) if !goes => self.focus = from,
                    _ => self.focus_editor(),
                }
            }
            if let Some(view) = self.group_mut().tab_mut().and_then(|t| t.view_mut()) {
                view.lit = None;
                if let Some((x, y)) = quick.before.filter(|_| cancelled) {
                    (view.scroll_x, view.scroll_y, view.reveal) = (x, y, None);
                }
            }
            if cancelled && let Some(action) = quick.on_cancel {
                action(self);
            }
        }
    }

    /// The text changed: look for something else.
    pub fn quick_changed(&mut self) {
        let Some(quick) = &mut self.quick else { return };
        quick.round += 1;
        if quick.fixed.is_some() {
            return quick.field.set("");
        }
        match quick.kind.clone() {
            Kind::Pick => quick.filter(),
            Kind::Files => return self.file_dialog_changed(),
            // Another text is not an answer.
            Kind::Prompt { .. } if quick.behind.is_some() => {
                self.answer_chosen(false);
                return;
            }
            Kind::Prompt { check, .. } => {
                let text = quick.field.text().to_string();
                let remark = check(self, &text);
                if let Some(quick) = &mut self.quick {
                    quick.remark = remark;
                }
            }
            Kind::Anything => self.find_anything(),
        }
        self.quick_focus_changed();
    }

    /// Lets the text behind the box show what the item in focus stands for.
    fn show_place(&mut self) {
        let Some(mut quick) = self.quick.take() else { return };
        let place = quick.list.focus.and_then(|f| quick.items.get(f)).and_then(|i| i.place.clone());
        let group = self.active_group;
        let view = self.groups.iter_mut().find(|g| g.id == group).and_then(|g| g.tab_mut()).and_then(|t| t.view_mut());
        if let Some(view) = view
            && let Some(document) = self.documents.get(&view.document)
        {
            view.lit = place.as_ref().map(|(part, _)| part.clone());
            if let Some((_, cursor)) = place {
                quick.before.get_or_insert((view.scroll_x, view.scroll_y));
                view.folded.reveal(document.buffer.line_of(cursor));
                view.reveal = Some(crate::editor::view::Reveal::At(cursor));
            }
        }
        self.quick = Some(quick);
    }

    /// Lets the item in focus be tried out.
    pub fn quick_focus_changed(&mut self) {
        if self.quick.as_ref().is_some_and(|q| q.files.is_some()) {
            return self.file_dialog_moved();
        }
        self.show_place();
        let Some(quick) = &mut self.quick else { return };
        let Some(on_focus) = quick.on_focus.clone() else { return };
        let label = quick.list.focus.and_then(|f| quick.items.get(f)).map(|i| i.label.clone());
        if label != quick.last_focus {
            quick.last_focus.clone_from(&label);
            let index = label.and_then(|l| quick.all.iter().position(|i| i.label == l));
            if let Some(index) = index {
                on_focus(self, index);
            }
        }
    }

    pub fn quick_accept(&mut self, index: Option<usize>) {
        if self.answer_chosen(true) {
            return;
        }
        let Some(quick) = &self.quick else { return };
        match quick.kind.clone() {
            Kind::Files => self.file_dialog_accept(index),
            Kind::Prompt { accept, check } => {
                let text = quick.field.text().to_string();
                match check(self, &text) {
                    Some(Remark::Wrong(wrong)) => {
                        if let Some(quick) = &mut self.quick {
                            quick.remark = Some(Remark::Wrong(wrong));
                        }
                    }
                    _ => {
                        self.close_quick(false);
                        accept(self, &text);
                    }
                }
            }
            _ => {
                let action = index.or(quick.list.focus).and_then(|i| quick.items.get(i)).and_then(|i| i.action.clone());
                let fixed = quick.fixed.is_some();
                if let Some(action) = action.clone().filter(|_| fixed) {
                    self.run_fixed(index, &action);
                } else if let Some(action) = action {
                    self.close_quick(false);
                    action(self);
                }
            }
        }
    }

    /// Goes to the item in focus, and leaves the box as it is.
    pub fn quick_accept_behind(&mut self) -> bool {
        let Some(quick) = &self.quick else { return false };
        let kept = matches!(quick.kind, Kind::Anything) && !quick.field.text().starts_with('>');
        let Some(action) = quick.list.focus.filter(|_| kept).and_then(|i| quick.items.get(i)).and_then(|i| i.action.clone()) else { return false };
        let quick = self.quick.take();
        self.held.behind = true;
        action(self);
        self.held.behind = false;
        self.quick = quick;
        self.focus = super::Focus::Quick;
        true
    }

    /// Runs a button beside the title.
    pub fn quick_tool(&mut self, index: usize) {
        if let Some(action) = self.quick.as_ref().and_then(|q| q.tools.get(index)).map(|b| b.action.clone()) {
            action(self);
        }
    }

    /// Runs a button of an item. The box closes, and what the button does may open it again.
    pub fn quick_button(&mut self, index: usize, button: usize) {
        let action = self.quick.as_ref().and_then(|q| q.items.get(index)).and_then(|i| i.buttons.get(button)).map(|b| b.action.clone());
        if let Some(action) = action.clone().filter(|_| self.quick.as_ref().is_some_and(|q| q.fixed.is_some())) {
            self.run_fixed(Some(index), &action);
        } else if let Some(action) = action {
            self.close_quick(false);
            action(self);
        }
    }

    /// Does what an item of a box stands for that stays open.
    fn run_fixed(&mut self, index: Option<usize>, action: &Action) {
        let Some(mut quick) = self.quick.take() else { return };
        quick.list.focus = index.or(quick.list.focus);
        action(self);
        self.quick = Some(quick);
        self.focus = super::Focus::Quick;
        self.refresh_fixed();
    }

    pub fn paint_quick(&mut self, p: &mut Painter<super::Hit>) {
        let Some(mut quick) = self.quick.take() else { return };
        let theme = self.theme.clone();
        let inner = WIDTH.min(p.size.0 * 0.62).max(340.0).min(p.size.0 - 8.0).floor();
        let (width, left) = (inner + 2.0, ((p.size.0 - inner) / 2.0).floor());
        let top = if self.box_in_middle { (p.size.1 * 0.25).round() } else { self.layout.title.bottom() };
        let row_of = |item: &Item| if item.detail.is_empty() { 22.0 } else { 40.0 };
        let heights: Vec<f32> = quick.items.iter().map(row_of).collect();
        let content: f32 = heights.iter().sum();
        // Whole rows and a bit of the next, to tell that there is more.
        let most = (p.size.1 * 0.4 / 44.0).floor().max(3.0) * 44.0 + 6.0;
        let list_height = content.min(most);
        let title = if quick.title.is_some() { 24.2 } else { 0.0 };
        let ink = Ink::new(13.0, theme.color("quickInput.foreground"));
        let (said, tone) = match &quick.remark {
            Some(Remark::Wrong(text)) => (text.as_str(), "inputValidation.error"),
            Some(Remark::Note(text)) => (text.as_str(), "inputValidation.info"),
            None => (quick.message.as_deref().unwrap_or_default(), ""),
        };
        let edge = if tone.is_empty() { 0.0 } else { 1.0 };
        let said: Vec<String> = if matches!(quick.kind, Kind::Anything) { Vec::new() } else { super::popups::wrap(p, said, ink, inner - 22.0 - 2.0 * edge) };
        let below = if said.is_empty() { 0.0 } else { said.len() as f32 * 18.2 + 9.0 + 2.0 * edge };
        let end = if quick.items.is_empty() { 0.0 } else { 7.0 };
        let field = if quick.fixed.is_some() { 4.0 } else { 41.0 };
        let height = title + field + below + list_height + end;
        let place = Rect::new(left, top, width, height);
        let back = theme.color("quickInput.background");
        p.floating(place, 12.0);
        p.rounded(place, 12.0, back);
        p.border(place, 12.0, p.hairline(), theme.get("quickInput.border").or(theme.get("widget.border")).unwrap_or(back));
        p.region(place, super::Hit::Nothing, Pointer::Default);
        if let Some(text) = &quick.title {
            let ink = Ink::new(13.0, theme.color("quickInput.foreground"));
            let tools = quick.tools.len() as f32 * 24.0;
            p.text_center(Rect::new(place.x + 5.0, place.y + 4.0, place.w - 10.0 - tools, 18.2), text, ink);
            for (at, tool) in quick.tools.iter().enumerate() {
                let spot = Rect::new(place.right() - 5.0 - tools + 4.0 + at as f32 * 24.0, place.y + 3.0, 20.0, 20.0);
                self.paint_action(p, spot, tool.icon, theme.color("icon.foreground"), &tool.tooltip, super::Hit::QuickTool(at));
            }
        }
        let input = Rect::new(place.x + 7.0, place.y + title + 7.0, place.w - 14.0, 27.0);
        // Buttons take the end of the line.
        let mut end_of_line = input.right();
        let beside = [(&quick.no, false, super::Hit::QuickNo), (&quick.ok, true, super::Hit::QuickOk)];
        for (label, primary, hit) in beside {
            if let Some(label) = label {
                let width = Self::small_button_width(p, label, primary);
                self.paint_small_button(p, Rect::new(end_of_line - width, input.y, width, if primary { 24.0 } else { 26.0 }), label, primary, false, hit);
                end_of_line -= width + 6.0;
            }
        }
        // Without a title there is only this place for buttons.
        if quick.title.is_none() {
            for (at, tool) in quick.tools.iter().enumerate().rev() {
                end_of_line -= 26.0;
                self.paint_action(p, Rect::new(end_of_line + 5.0, input.y + 3.0, 20.0, 20.0), tool.icon, theme.color("icon.foreground"), &tool.tooltip, super::Hit::QuickTool(at));
            }
        }
        let input = Rect { w: end_of_line - input.x, ..input };
        let look = super::field::Look { placeholder: &quick.placeholder, focused: self.focus == super::Focus::Quick, size: 13.0, invalid: false, right: 0.0, letters: super::field::Letters::Own };
        if quick.fixed.is_none() {
            quick.field.paint(p, input, &theme, look, super::Hit::QuickField);
        }
        if !said.is_empty() {
            let place = Rect::new(input.x, input.bottom() - 1.0, input.w, below + 1.0);
            if !tone.is_empty() {
                p.border(input, 6.0, p.hairline(), theme.color(&format!("{tone}Border")));
                p.fill(place, theme.color(&format!("{tone}Background")));
                p.border(place, 0.0, p.hairline(), theme.color(&format!("{tone}Border")));
            }
            for (row, line) in said.iter().enumerate() {
                p.text(Rect::new(place.x + 5.0 + edge, place.y + 5.0 + edge + row as f32 * 18.2, place.w, 18.2), line, ink);
            }
        }
        if quick.busy {
            // A thin line that moves while something is being looked for.
            let phase = (self.started.elapsed().as_millis() % 1500) as f32 / 1500.0;
            let bar = Rect::new(place.x + 12.0 + phase * (place.w - 24.0 - 60.0), input.bottom() + 3.0, 60.0, 2.0);
            p.fill(bar, theme.color("progressBar.background"));
            self.wake_in(std::time::Duration::from_millis(50));
        }
        let area = Rect::new(place.x + 1.0, place.y + title + field - 1.0 + below, place.w - 2.0, list_height);
        // Rows may differ in height: scroll by pixels, and keep the focused one in sight.
        let mut offsets = Vec::with_capacity(heights.len() + 1);
        let mut at = 0.0;
        for height in &heights {
            offsets.push(at);
            at += height;
        }
        offsets.push(at);
        quick.list.count = quick.items.len();
        quick.list.height = list_height;
        if std::mem::take(&mut quick.list.reveal)
            && let Some(focus) = quick.list.focus.filter(|f| *f < heights.len())
        {
            quick.list.scroll = quick.list.scroll.min(offsets[focus]).max(offsets[focus + 1] - list_height);
        }
        quick.list.scroll = quick.list.scroll.clamp(0.0, (content - list_height).max(0.0));
        p.clipped(area, |p| {
            for (index, item) in quick.items.iter().enumerate() {
                let row = Rect::new(area.x + 6.0, area.y + offsets[index] - quick.list.scroll, area.w - 12.0, heights[index]);
                if row.bottom() < area.y || row.y > area.bottom() {
                    continue;
                }
                let focused = quick.list.focus == Some(index);
                let hovered = row.contains(self.mouse.0, self.mouse.1) && area.contains(self.mouse.0, self.mouse.1);
                p.region(row, super::Hit::QuickItem(index), Pointer::Hand);
                self.paint_quick_item(p, row, item, index, focused, hovered);
            }
        });
        let bar = super::list::Bar { content, scroll: quick.list.scroll, width: 10.0 };
        let state = self.bar_state(area, &super::Area::Quick);
        super::list::scrollbar(p, area, &theme, bar, state, super::Hit::Scrollbar(super::Area::Quick));
        self.quick = Some(quick);
    }

    fn paint_quick_item(&self, p: &mut Painter<super::Hit>, row: Rect, item: &Item, index: usize, focused: bool, hovered: bool) {
        let theme = &self.theme;
        let color = |id: &str| theme.color(id);
        let foreground = if focused { theme.get("quickInputList.focusForeground").unwrap_or(color("quickInput.foreground")) } else { color("quickInput.foreground") };
        if focused {
            p.rounded(row, 3.0, color("quickInputList.focusBackground"));
        } else if hovered {
            p.rounded(row, 3.0, color("list.hoverBackground"));
        }
        if item.heading.is_some() && !focused {
            p.fill(Rect::new(row.x, row.y, row.w, p.hairline()), color("pickerGroup.border"));
        }
        let line = Rect::new(row.x + 11.0, row.y + if item.detail.is_empty() { 0.0 } else { 1.0 }, row.w - 25.0, 22.0);
        let mut x = line.x;
        let ink = Ink::new(13.0, foreground);
        if let Some((icon, tint)) = item.icon {
            p.icon(Rect::new(x, line.y, 16.0, line.h), icon, 16.0, tint.unwrap_or(foreground));
            x += 16.0 + p.measure(" ", ink.font);
        } else if let Some(icon) = &item.file_icon {
            super::paint_file_icon(p, Rect::new(x, line.y, 16.0, line.h), icon, 13.0, 1.0);
            x += 22.0;
        }
        let bright = if focused { theme.get("quickInputList.focusHighlightForeground").unwrap_or(color("list.highlightForeground")) } else { color("list.highlightForeground") };
        // Buttons, shortcuts and headings take the right end.
        let mut right = line.right();
        if focused || hovered {
            let icon = if focused { theme.get("quickInputList.focusIconForeground").unwrap_or(foreground) } else { color("icon.foreground") };
            for (at, button) in item.buttons.iter().enumerate().rev() {
                self.paint_action(p, Rect::new(right - 20.0, line.y + 1.0, 20.0, 20.0), button.icon, icon, &button.tooltip, super::Hit::QuickButton(index, at));
                right -= 24.0;
            }
        }
        if let Some(heading) = &item.heading {
            let ink = Ink::new(11.0, if focused { foreground } else { color("descriptionForeground") });
            let width = p.measure(heading, ink.font);
            p.text(Rect::new(right - width, line.y, width, line.h), heading, ink);
            right -= width + 8.0;
        }
        if !item.keys.is_empty() {
            right -= 4.0;
        }
        for chord in item.keys.iter().rev() {
            right = self.paint_keys(p, right, line, chord, &KeysLook { plus: Some(foreground), ..KeysLook::default() }) - 8.0;
        }
        x += super::text_marked(p, Rect::new(x, line.y, (right - x).max(0.0), line.h), &item.label, &item.in_label, ink, bright);
        if let Some(mark) = item.mark {
            p.icon(Rect::new(x + 8.0, line.y, 16.0, line.h), codicon(mark), 16.0, foreground);
        }
        if !item.description.is_empty() && x + 10.0 < right {
            let ink = Ink::new(11.7, foreground).fade(if focused { 1.0 } else { 0.7 });
            super::text_marked(p, Rect::new(x + 6.0, line.y, right - x - 6.0, line.h), &item.description, &item.in_description, ink, bright);
        }
        if !item.detail.is_empty() {
            p.text_fit(Rect::new(line.x, row.y + 19.0, line.w, 18.0), &item.detail, Ink::new(11.7, foreground).fade(0.7));
        }
    }

    /// Draws a shortcut as keys ending at `right`; returns where it begins.
    pub fn paint_keys(&self, p: &mut Painter<super::Hit>, right: f32, line: Rect, chord: &str, look: &KeysLook<'_>) -> f32 {
        let left = right - keys_width(p, chord);
        self.paint_keys_at(p, left, line, chord, look);
        left
    }

    /// Draws a shortcut as keys beginning at `left`.
    pub fn paint_keys_at(&self, p: &mut Painter<super::Hit>, left: f32, line: Rect, chord: &str, look: &KeysLook<'_>) {
        let theme = &self.theme;
        let color = look.color.unwrap_or(theme.color("keybindingLabel.foreground"));
        let ink = Ink::new(11.0, color);
        let plus = Ink::new(13.0, look.plus.unwrap_or(color));
        let (mut x, mut number) = (left, 0);
        for (index, stroke) in chord.split(' ').enumerate() {
            if index > 0 {
                x += 10.0;
            }
            for (at, key) in split_keys(stroke).into_iter().enumerate() {
                if at > 0 {
                    x += 2.0 + p.text(Rect::new(x + 2.0, line.y, 20.0, line.h), "+", plus) + 2.0;
                }
                let place = Rect::new(x, line.y + ((line.h - 18.0) / 2.0).floor(), key_width(p, key), 18.0);
                p.rounded(place, 3.0, theme.color("keybindingLabel.background"));
                p.border(place, 3.0, p.hairline(), theme.color("keybindingLabel.border"));
                let lit = look.lit.contains(&number);
                p.text_center(place, key, if lit { ink.color(theme.color("list.highlightForeground")) } else { ink });
                x += place.w;
                number += 1;
            }
        }
    }
}

fn key_width(p: &Painter<super::Hit>, key: &str) -> f32 {
    p.measure(key, ui(11.0)).max(12.0) + 12.0
}

/// How wide keys are when `paint_keys` draws them.
pub fn keys_width(p: &Painter<super::Hit>, chord: &str) -> f32 {
    let plus = p.measure("+", ui(13.0)) + 4.0;
    let strokes = chord.split(' ').map(|stroke| {
        let keys = split_keys(stroke);
        keys.iter().map(|k| key_width(p, k)).sum::<f32>() + (keys.len() - 1) as f32 * plus
    });
    strokes.sum::<f32>() + chord.matches(' ').count() as f32 * 10.0
}

/// `Ctrl+Shift++` as its keys.
fn split_keys(stroke: &str) -> Vec<&str> {
    let mut keys = Vec::new();
    let mut rest = stroke;
    while let Some((key, tail)) = rest.split_once('+').filter(|(key, tail)| !key.is_empty() && !tail.is_empty()) {
        keys.push(key);
        rest = tail;
    }
    keys.push(rest);
    keys
}

/// Bold text of the interface.
pub fn strong(size: f32, color: Color) -> Ink {
    Ink::new(size, color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_fall_apart_into_keys() {
        assert_eq!(split_keys("Ctrl+Shift+P"), ["Ctrl", "Shift", "P"]);
        assert_eq!(split_keys("Ctrl++"), ["Ctrl", "+"]);
        assert_eq!(split_keys("F1"), ["F1"]);
    }
}
