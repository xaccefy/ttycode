//! Questions that have to be answered before anything else happens.

use super::field::{Field, Letters, Look};
use super::popups::{severity_icon, wrap};
use super::quick::Action;
use super::{App, Focus, Hit};
use crate::gfx::{Color, Ink, Painter, Pointer, Rect, icons::codicon};
use crate::term::input::{Key, KeyEvent};

pub struct Dialog {
    pub message: String,
    pub detail: String,
    pub severity: &'static str,
    /// The first is what is suggested, and the last what Escape stands for if there are several.
    pub buttons: Vec<(String, Action)>,
    /// Which button has the focus. The box to tick comes after all of them.
    pub focus: usize,
    /// Runs when the dialog is left with Escape, instead of the last button.
    pub cancel: Option<Action>,
    /// A text to be given along with the answer.
    pub field: Option<Field>,
    /// A box that can be ticked, and what happens when it is and the suggestion is taken.
    pub tick: Option<(String, bool, Action)>,
}

impl Dialog {
    pub fn new(severity: &'static str, message: &str, detail: &str, buttons: Vec<(&str, Action)>) -> Dialog {
        Dialog {
            message: message.to_string(),
            detail: detail.to_string(),
            severity,
            buttons: buttons.into_iter().map(|(label, action)| (label.to_string(), action)).collect(),
            focus: 0,
            cancel: None,
            field: None,
            tick: None,
        }
    }

    /// The buttons from left to right. What is suggested comes last, and next to it the way out,
    /// as is the custom on Linux and the Mac.
    fn order(&self) -> Vec<usize> {
        let mut out: Vec<usize> = (0..self.buttons.len()).collect();
        if out.len() < 2 {
            return out;
        }
        let last = out.pop().expect("there are two");
        out.insert(1, last);
        out.reverse();
        out
    }

    /// Everything that can have the focus, in the order it is gone through.
    fn stops(&self) -> Vec<usize> {
        let mut out = Vec::new();
        if self.tick.is_some() {
            out.push(self.buttons.len());
        }
        out.extend(self.order());
        out
    }
}

const PADDING: f32 = 9.0;

impl App {
    pub fn ask(&mut self, severity: &'static str, message: &str, detail: &str, buttons: Vec<(&str, Action)>) {
        self.show_dialog(Dialog::new(severity, message, detail, buttons));
    }

    /// Asks, and offers never to ask again: `never` runs then before what is suggested does.
    pub fn ask_until(&mut self, severity: &'static str, message: &str, detail: &str, buttons: Vec<(&str, Action)>, tick: &str, never: Action) {
        let mut dialog = Dialog::new(severity, message, detail, buttons);
        dialog.tick = Some((tick.to_string(), false, never));
        self.show_dialog(dialog);
    }

    pub fn show_dialog(&mut self, dialog: Dialog) {
        self.close_popups();
        if self.focus != Focus::Dialog {
            self.dialog_from = self.focus;
        }
        self.dialog = Some(dialog);
        self.focus = Focus::Dialog;
    }

    pub fn close_dialog(&mut self, answer: Option<usize>) {
        let Some(dialog) = self.dialog.take() else { return };
        // The keyboard goes back to where it was.
        self.focus = if matches!(self.dialog_from, Focus::Editor | Focus::Menu | Focus::Quick) { self.editor_focus() } else { self.dialog_from };
        let several = dialog.buttons.len() > 1;
        if answer == Some(0)
            && let Some((_, true, never)) = &dialog.tick
        {
            never(self);
        }
        let action = match answer {
            Some(index) => dialog.buttons.into_iter().nth(index).map(|(_, action)| action),
            None => dialog.cancel.or_else(|| dialog.buttons.into_iter().next_back().filter(|_| several).map(|(_, action)| action)),
        };
        if let Some(action) = action {
            action(self);
        }
    }

    pub fn dialog_key(&mut self, event: &KeyEvent) {
        let Some(dialog) = &mut self.dialog else { return };
        let typing = dialog.field.is_some();
        let on_tick = dialog.focus == dialog.buttons.len();
        match event.key {
            Key::Escape => self.close_dialog(None),
            Key::Enter | Key::Char(' ') if on_tick => self.tick_dialog(),
            Key::Enter => {
                let focus = dialog.focus;
                self.close_dialog(Some(focus));
            }
            Key::Char(' ') if !typing => {
                let focus = dialog.focus;
                self.close_dialog(Some(focus));
            }
            Key::Tab | Key::Right | Key::Left if !typing || event.key == Key::Tab => {
                let back = event.key == Key::Left || event.key == Key::Tab && event.mods.shift;
                let stops = dialog.stops();
                let at = stops.iter().position(|s| *s == dialog.focus).unwrap_or(0);
                dialog.focus = stops[if back { at + stops.len() - 1 } else { at + 1 } % stops.len()];
            }
            _ => self.field_key(event),
        }
    }

    pub fn tick_dialog(&mut self) {
        if let Some((_, on, _)) = self.dialog.as_mut().and_then(|d| d.tick.as_mut()) {
            *on = !*on;
        }
    }

    /// How wide a button of a dialog or a notification is.
    pub fn small_button_width(p: &Painter<Hit>, label: &str, primary: bool) -> f32 {
        p.measure(label, Ink::new(12.0, Color::hex(0)).font) + if primary { 16.0 } else { 18.0 }
    }

    /// A button as dialogs and notifications have it.
    pub fn paint_small_button(&self, p: &mut Painter<Hit>, place: Rect, label: &str, primary: bool, focused: bool, hit: Hit) {
        let kind = if primary { "button." } else { "button.secondary" };
        let name = |rest: &str| if primary { format!("{kind}{rest}") } else { format!("{kind}{}{}", rest[..1].to_uppercase(), &rest[1..]) };
        let lit = focused || self.hovered(place);
        p.rounded(place, 4.0, self.color(&name(if lit { "hoverBackground" } else { "background" })));
        if !primary {
            let ink = self.color("button.secondaryForeground");
            p.border(place, 4.0, p.hairline(), self.theme.get("button.secondaryBorder").unwrap_or(ink.alpha(0.15)));
        }
        if focused {
            p.border(place.inset(-2.0, -2.0), 6.0, 1.0, self.color("focusBorder"));
        }
        p.text_center(place, label, Ink::new(12.0, self.color(&name("foreground"))));
        p.region_with(place, hit, Pointer::Hand, None);
    }

    pub fn paint_dialog(&mut self, p: &mut Painter<Hit>) {
        let Some(mut dialog) = self.dialog.take() else { return };
        let theme = self.theme.clone();
        p.region(p.bounds(), Hit::Nothing, Pointer::Default);
        p.fill(p.bounds(), Color::hex(0).alpha(0.5));
        let color = theme.color("editorWidget.foreground");
        let (large, ink) = (Ink::new(14.0, color), Ink::new(13.0, color));
        let widths: Vec<f32> = dialog.buttons.iter().enumerate().map(|(at, (label, _))| Self::small_button_width(p, label, at == 0)).collect();
        // Long buttons make it wider.
        let inner = (67.0 + widths.iter().map(|w| w + 8.0).sum::<f32>()).max(480.0).min(p.size.0 * 0.9 - 2.0 * PADDING);
        let text_width = inner - 56.0;
        // What is alone in a dialog is written like a detail.
        let (head, body) = if dialog.detail.is_empty() { ("", dialog.message.as_str()) } else { (dialog.message.as_str(), dialog.detail.as_str()) };
        let head = wrap(p, head, large, text_width);
        let body = wrap(p, body, ink, text_width);
        let head_height = if head.is_empty() { 0.0 } else { (head.len() as f32 * 18.2).max(22.0) + 4.0 };
        let field_height = if dialog.field.is_some() { 15.0 + 26.0 } else { 0.0 };
        let tick_height = if dialog.tick.is_some() { 15.0 + 18.0 } else { 0.0 };
        let content = (head_height + body.len() as f32 * 20.0 + field_height + tick_height).max(24.0);
        let (width, height) = (inner + 2.0 * PADDING, content + 96.0);
        let place = Rect::new(((p.size.0 - width) / 2.0).round(), ((p.size.1 - height) / 2.0).floor().max(4.0), width, height);
        p.floating(place, 12.0);
        p.shadow(place, 12.0, 8.0, 0.0, theme.color("widget.shadow"));
        p.rounded(place, 12.0, theme.color("editorWidget.background"));
        p.border(place, 12.0, p.hairline(), theme.get("editorWidget.border").unwrap_or(theme.color("widget.border")));
        let close = Rect::new(place.right() - PADDING - 22.0, place.y + PADDING, 22.0, 22.0);
        self.paint_action(p, close, "close", theme.color("icon.foreground"), "", Hit::DialogClose);
        let (icon, color) = severity_icon(dialog.severity);
        p.icon(Rect::new(place.x + 21.0, place.y + 33.0, 24.0, 24.0), codicon(icon), 24.0, theme.color(color));
        let left = place.x + 57.0;
        let mut y = place.y + 33.0;
        if !head.is_empty() {
            let lines = head.len() as f32 * 18.2;
            let top = y + ((lines.max(22.0) - lines) / 2.0);
            for (row, line) in head.iter().enumerate() {
                p.text(Rect::new(left, top + row as f32 * 18.2, text_width, 18.2), line, large);
            }
            y += head_height;
        }
        for line in &body {
            p.text(Rect::new(left, y, text_width, 20.0), line, ink);
            y += 20.0;
        }
        if let Some(field) = &mut dialog.field {
            let look = Look { placeholder: "", focused: true, size: 13.0, invalid: false, right: 0.0, letters: Letters::Own };
            field.paint(p, Rect::new(left, y + 15.0, text_width, 26.0), &theme, look, Hit::Nothing);
            y += field_height;
        }
        if let Some((label, on, _)) = &dialog.tick {
            let tick = Rect::new(left, y + 15.0, 18.0, 18.0);
            p.rounded(tick, 3.0, theme.color("checkbox.background"));
            let edge = if dialog.focus == dialog.buttons.len() { theme.color("focusBorder") } else { theme.color("checkbox.border") };
            p.border(tick, 3.0, p.hairline(), edge);
            if *on {
                p.icon(tick, codicon("check"), 16.0, theme.color("checkbox.foreground"));
            }
            p.text(Rect::new(left + 27.0, y + 15.0, text_width - 27.0, 18.2), label, ink);
            p.region(Rect::new(left, y + 15.0, text_width, 18.2), Hit::DialogTick, Pointer::Hand);
        }
        let mut right = place.right() - PADDING - 4.0;
        for index in dialog.order().into_iter().rev() {
            let button = Rect::new(right - widths[index], place.bottom() - PADDING - 30.0, widths[index], 26.0);
            let focused = dialog.focus == index && dialog.field.is_none();
            self.paint_small_button(p, button, &dialog.buttons[index].0, index == 0, focused, Hit::DialogButton(index));
            right -= widths[index] + 8.0;
        }
        self.dialog = Some(dialog);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    fn dialog(labels: &[&str]) -> Dialog {
        Dialog::new("info", "Really?", "", labels.iter().map(|l| (*l, Rc::new(|_: &mut App| {}) as Action)).collect())
    }

    #[test]
    fn buttons_are_in_the_order_of_the_platform() {
        let shown = |labels: &[&str]| dialog(labels).order().into_iter().map(|at| labels[at]).collect::<Vec<_>>().join(" ");
        assert_eq!(shown(&["Yes", "Always", "Never", "Cancel"]), "Never Always Cancel Yes");
        assert_eq!(shown(&["Save", "Don't Save", "Cancel"]), "Don't Save Cancel Save");
        assert_eq!(shown(&["OK", "Cancel"]), "Cancel OK");
        assert_eq!(shown(&["OK"]), "OK");
    }

    #[test]
    fn the_box_to_tick_comes_before_the_buttons() {
        let mut dialog = dialog(&["Delete", "Cancel"]);
        dialog.tick = Some(("Do not ask me again".into(), false, Rc::new(|_: &mut App| {})));
        assert_eq!(dialog.stops(), vec![2, 1, 0]);
    }
}
