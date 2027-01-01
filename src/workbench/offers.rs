//! Names offered below a text field for the word at the cursor: the filters of a search, or what a
//! condition can ask for.

use super::field::Field;
use super::{Hit, fuzzy};
use crate::gfx::{Ink, Painter, Pointer, Rect, reading_font};
use crate::term::input::{Key, KeyEvent};
use crate::theme::Theme;

const ROW: f32 = 20.0;
const MOST: usize = 12;

#[derive(Default)]
pub struct Offers {
    /// Each name with the letters of it that were typed.
    names: Vec<(String, Vec<usize>)>,
    focus: usize,
}

/// What a key did to the names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taken {
    /// It was not for them.
    No,
    Moved,
    /// A name was written into the field.
    Written,
}

impl Offers {
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    pub fn clear(&mut self) {
        self.names.clear();
    }

    /// Offers those of `all` that fit `word`, the best first, or in their own order where they fit
    /// alike. A word that is one of them already needs no offer.
    pub fn offer(&mut self, word: &str, all: impl Iterator<Item = String>) {
        self.focus = 0;
        self.names.clear();
        if word.is_empty() {
            return;
        }
        let mut found: Vec<(i32, String, Vec<usize>)> = all.filter(|n| n != word).filter_map(|n| fuzzy::suggestion(word, &n).map(|(score, marks)| (score, n, marks))).collect();
        // Those that begin with the word are all as good, and keep the order they came in.
        let begins = |name: &str| name.get(..word.len()).is_some_and(|start| start.eq_ignore_ascii_case(word));
        found.sort_by_key(|(score, name, _)| if begins(name) { (false, std::cmp::Reverse(0)) } else { (true, std::cmp::Reverse(*score)) });
        self.names.extend(found.into_iter().take(50).map(|(_, name, marks)| (name, marks)));
    }

    /// Writes a name in the place of the word that begins at `from`.
    pub fn take(&mut self, index: usize, field: &mut Field, from: usize) -> Taken {
        let names = std::mem::take(&mut self.names);
        let Some((name, _)) = names.get(index) else { return Taken::No };
        field.select(from..field.head);
        field.insert(name);
        Taken::Written
    }

    /// A key while names are offered.
    pub fn key(&mut self, event: &KeyEvent, field: &mut Field, from: usize) -> Taken {
        let count = self.names.len();
        if count == 0 || event.mods.any() {
            return Taken::No;
        }
        match event.key {
            Key::Down => self.focus = (self.focus + 1) % count,
            Key::Up => self.focus = (self.focus + count - 1) % count,
            Key::Escape => self.clear(),
            Key::Enter | Key::Tab => return self.take(self.focus, field, from),
            _ => return Taken::No,
        }
        Taken::Moved
    }

    /// Paints them with their upper left corner at a point. `hit` is what a click on one stands for.
    pub fn paint(&self, p: &mut Painter<Hit>, (x, y): (f32, f32), width: f32, theme: &Theme, hit: impl Fn(usize) -> Hit) {
        if self.names.is_empty() {
            return;
        }
        let shown = self.names.len().min(MOST);
        let first = (self.focus + 1).saturating_sub(shown);
        let place = Rect::new(x.min(p.size.0 - width - 4.0).max(0.0), y, width.min(p.size.0), shown as f32 * ROW + 2.0);
        p.lifted(place, 8.0);
        p.rounded(place, 8.0, theme.color("editorSuggestWidget.background"));
        p.border(place, 8.0, p.hairline(), theme.color("editorSuggestWidget.border"));
        for (at, (name, marks)) in self.names.iter().enumerate().skip(first).take(shown) {
            let row = Rect::new(place.x + 1.0, place.y + 1.0 + (at - first) as f32 * ROW, place.w - 2.0, ROW);
            let chosen = at == self.focus;
            if chosen {
                p.rounded(row, 6.0, theme.color("editorSuggestWidget.selectedBackground"));
            }
            let plain = theme.color("editorSuggestWidget.foreground");
            let color = if chosen { theme.get("editorSuggestWidget.selectedForeground").unwrap_or(plain) } else { plain };
            let bright = theme.get(if chosen { "editorSuggestWidget.focusHighlightForeground" } else { "editorSuggestWidget.highlightForeground" }).unwrap_or(color);
            p.region(row, hit(at), Pointer::Hand);
            super::text_marked(p, row.inset(6.0, 0.0), name, marks, Ink { font: reading_font(13.0), color }, bright);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::input::Mods;

    #[test]
    fn names_are_offered_chosen_and_written() {
        let key = |key| KeyEvent { key, mods: Mods::default(), text: None };
        let mut offers = Offers::default();
        let mut field = Field::new("theme @ins");
        let all = || ["@installed ", "@updates ", "@disabled "].map(String::from).into_iter();
        offers.offer("@ins", all());
        assert_eq!(offers.names.len(), 1);
        assert_eq!(offers.key(&key(Key::Tab), &mut field, 6), Taken::Written);
        assert_eq!((field.text(), offers.is_empty()), ("theme @installed ", true));
        assert_eq!(offers.key(&key(Key::Tab), &mut field, 6), Taken::No, "nothing is offered any more");
        offers.offer("@", all());
        assert_eq!(offers.names.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["@installed ", "@updates ", "@disabled "]);
        assert_eq!(offers.key(&key(Key::Up), &mut field, 0), Taken::Moved);
        assert_eq!(offers.focus, 2);
        assert_eq!(offers.key(&key(Key::Escape), &mut field, 0), Taken::Moved);
        assert!(offers.is_empty());
        offers.offer("", all());
        assert!(offers.is_empty());
    }
}
