//! Finding and replacing in the active document.

use std::ops::Range;
use std::rc::Rc;

use super::field::{Field, Look};
use super::{App, Focus, Hit};
use crate::editor::Document;
use crate::editor::view::Reveal;
use crate::gfx::{Ink, Painter, Pointer, Rect, icons::codicon};
use crate::text::words::{Class, SEPARATORS, classify};
use crate::text::{Edit, EditKind, Selection, Selections};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Options {
    pub case: bool,
    pub word: bool,
    pub regex: bool,
}

#[derive(Default)]
pub struct Find {
    pub open: bool,
    pub replacing: bool,
    pub field: Field,
    pub replacement: Field,
    pub options: Options,
    pub preserve_case: bool,
    /// Searches only what was selected.
    pub within: Option<Range<usize>>,
    pub current: Option<usize>,
    pub stale: bool,
    pub invalid: bool,
    found: Option<(u32, u64, String, Options, Rc<[Range<usize>]>)>,
    history: Vec<String>,
}

/// More than this many places are not looked for.
const MOST: usize = 20_000;

/// Builds the expression for a search text. Regular expressions are those of Rust, which lack
/// only lookaround and back references of JavaScript's.
pub fn pattern(text: &str, options: Options) -> Result<regex::Regex, regex::Error> {
    let source = if options.regex { text.to_string() } else { regex::escape(text) };
    regex::RegexBuilder::new(&source).case_insensitive(!options.case).multi_line(true).size_limit(10 << 20).build()
}

/// Every place `text` is found at, in characters.
pub fn search(document: &Document, text: &str, options: Options, within: Option<&Range<usize>>) -> Result<Vec<Range<usize>>, regex::Error> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let pattern = pattern(text, options)?;
    let buffer = &document.buffer;
    let source = buffer.plain();
    let ascii = source.is_ascii();
    let mut out = Vec::new();
    // Offsets in bytes become offsets in characters along the way.
    let (mut bytes, mut chars) = (0, 0);
    let regular = |c: Option<char>| c.is_some_and(|c| classify(c, SEPARATORS) == Class::Regular);
    for found in pattern.find_iter(&source) {
        let (start, end) = if ascii {
            (found.start(), found.end())
        } else {
            chars += source[bytes..found.start()].chars().count();
            bytes = found.start();
            (chars, chars + found.as_str().chars().count())
        };
        if start == end && !options.regex {
            continue;
        }
        if options.word {
            let first = found.as_str().chars().next();
            let last = found.as_str().chars().next_back();
            if (regular(first) && regular(buffer.char_before(start))) || (regular(last) && regular(buffer.char_at(end))) {
                continue;
            }
        }
        if within.is_some_and(|w| start < w.start || end > w.end) {
            continue;
        }
        out.push(start..end);
        if out.len() >= MOST {
            break;
        }
    }
    Ok(out)
}

/// Turns a replacement as typed into one the regex crate understands: `$1x` is group 1 followed by
/// an x, as in JavaScript, `$&` the whole match, and `\n` and `\t` what they look like.
pub fn template(with: &str) -> String {
    let with = with.replace("\\n", "\n").replace("\\t", "\t");
    let mut template = String::new();
    let mut chars = with.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '$' {
            template.push(c);
            continue;
        }
        match chars.peek() {
            Some('&') => {
                chars.next();
                template.push_str("${0}");
            }
            Some('$') => {
                chars.next();
                template.push_str("$$");
            }
            Some(d) if d.is_ascii_digit() => {
                let digits: String = std::iter::from_fn(|| chars.next_if(char::is_ascii_digit)).collect();
                template.push_str(&format!("${{{digits}}}"));
            }
            _ => template.push_str("$$"),
        }
    }
    template
}

/// Gives a replacement the case of what it replaces.
pub fn keep_case(found: &str, with: &str) -> String {
    let letters = found.chars().any(char::is_alphabetic);
    if letters && found == found.to_uppercase() {
        with.to_uppercase()
    } else if letters && found == found.to_lowercase() {
        with.to_lowercase()
    } else if found.chars().next().is_some_and(char::is_uppercase) {
        let mut chars = with.chars();
        chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
    } else {
        with.to_string()
    }
}

/// What a match is replaced by.
pub fn replacement(document: &Document, range: &Range<usize>, find: &str, with: &str, options: Options, preserve_case: bool) -> String {
    let text = document.buffer.slice(range.clone());
    let out = if options.regex {
        pattern(find, options).map(|p| p.replace(&text, template(with).as_str()).into_owned()).unwrap_or_else(|_| with.to_string())
    } else {
        with.to_string()
    };
    if preserve_case { keep_case(&text, &out) } else { out }
}

impl Find {
    /// How high the box is.
    pub fn height(&self) -> f32 {
        if self.replacing { 62.0 } else { 33.0 }
    }

    pub fn matches(&mut self, document: &Document) -> Rc<[Range<usize>]> {
        let text = self.field.text().to_string();
        if let Some((id, version, old, options, found)) = &self.found
            && (*id, *version, old, *options) == (document.id.0, document.buffer.version, &text, self.options)
            && !self.stale
        {
            return found.clone();
        }
        self.stale = false;
        let found = search(document, &text, self.options, self.within.as_ref());
        self.invalid = found.is_err();
        let found: Rc<[Range<usize>]> = found.unwrap_or_default().into();
        self.found = Some((document.id.0, document.buffer.version, text, self.options, found.clone()));
        if self.current.is_some_and(|c| c >= found.len()) {
            self.current = None;
        }
        found
    }
}

impl App {
    /// Opens the box, with what is selected to be looked for.
    pub fn open_find(&mut self, replace: bool) {
        let seed = self.config.str("editor.find.seedSearchStringFromSelection").to_string();
        let within = self.config.str("editor.find.autoFindInSelection").to_string();
        let Some((view, document)) = self.active() else { return };
        let primary = view.selections.primary();
        let buffer = &document.buffer;
        let selected = buffer.slice(primary.range());
        let several = selected.contains('\n');
        let text = if !selected.is_empty() && !several {
            Some(selected)
        } else if primary.is_empty() && seed == "always" {
            crate::text::words::word_at(buffer, primary.head, SEPARATORS).map(|r| buffer.slice(r))
        } else {
            None
        };
        let region = (several && within != "never" || within == "always" && !primary.is_empty()).then(|| primary.range());
        self.find.open = true;
        self.find.replacing |= replace;
        if region.is_some() {
            self.find.within = region;
        }
        let typed = replace && self.focus == Focus::Find;
        if let Some(text) = text.filter(|_| seed != "never" && !typed) {
            self.find.field.set(&text);
        }
        self.find.field.select_all();
        self.find.stale = true;
        self.focus = if replace && !self.find.field.is_empty() { Focus::Replace } else { Focus::Find };
        self.find.replacement.select_all();
        self.locate();
    }

    pub fn close_find(&mut self) {
        self.find.open = false;
        self.find.within = None;
        self.find.current = None;
        self.focus_editor();
    }

    /// Finds out which match the selection is on.
    fn locate(&mut self) {
        let Some((view, document)) = self.active() else { return };
        let (id, range) = (document.id, view.selections.primary().range());
        let Some(document) = self.documents.get(&id) else { return };
        let matches = self.find.matches(document);
        self.find.current = matches.iter().position(|m| *m == range);
    }

    /// The text to look for changed: go to the first match from the cursor on.
    pub fn find_changed(&mut self) {
        self.find.stale = true;
        let Some((view, _)) = self.active() else { return };
        let from = view.selections.primary().start();
        self.go_to_match(from, true, true);
    }

    fn go_to_match(&mut self, from: usize, forward: bool, inclusive: bool) {
        let looped = self.config.bool("editor.find.loop");
        let Some((view, document)) = self.active() else { return };
        let (id, selected) = (document.id, view.selections.primary().range());
        let Some(document) = self.documents.get(&id) else { return };
        let matches = self.find.matches(document);
        if matches.is_empty() {
            self.find.current = None;
            return;
        }
        let index = if forward {
            matches.iter().position(|m| if inclusive { m.start >= from } else { m.start >= from && *m != selected }).or_else(|| looped.then_some(0))
        } else {
            matches.iter().rposition(|m| m.start < from).or_else(|| looped.then(|| matches.len() - 1))
        };
        let Some(index) = index else { return };
        self.find.current = Some(index);
        let range = matches[index].clone();
        if let Some((view, document)) = self.active_mut() {
            view.select(Selections::single(Selection::new(range.start, range.end)));
            view.reveal_folded(&document.buffer);
            view.reveal = Some(Reveal::CenterIfOutside);
        }
    }

    pub fn next_match(&mut self, forward: bool) {
        let text = self.find.field.text().to_string();
        if text.is_empty() {
            // Without anything to look for, take the word at the cursor.
            self.open_find(false);
            return;
        }
        self.find.history.retain(|h| *h != text);
        self.find.history.push(text);
        let Some((view, _)) = self.active() else { return };
        let primary = view.selections.primary();
        self.go_to_match(if forward { primary.end() } else { primary.start() }, forward, false);
    }

    /// Goes through what was looked for before.
    pub fn find_history(&mut self, back: bool) {
        let now = self.find.field.text().to_string();
        let at = self.find.history.iter().position(|h| *h == now);
        let next = match (at, back) {
            (None, true) => self.find.history.len().checked_sub(1),
            (Some(at), true) => at.checked_sub(1),
            (Some(at), false) => Some(at + 1),
            (None, false) => None,
        };
        if let Some(text) = next.and_then(|n| self.find.history.get(n)).cloned() {
            self.find.field.set(&text);
            self.find_changed();
        }
    }

    pub fn replace_one(&mut self) {
        let Some((view, document)) = self.active() else { return };
        let (id, selected) = (document.id, view.selections.primary().range());
        let Some(document) = self.documents.get(&id) else { return };
        let matches = self.find.matches(document);
        if !matches.contains(&selected) {
            return self.next_match(true);
        }
        let (find, with) = (self.find.field.text().to_string(), self.find.replacement.text().to_string());
        let text = replacement(document, &selected, &find, &with, self.find.options, self.find.preserve_case);
        self.replace(vec![(selected.clone(), text.clone())]);
        self.go_to_match(selected.start + text.chars().count(), true, true);
    }

    pub fn replace_all(&mut self) {
        let Some((_, document)) = self.active() else { return };
        let id = document.id;
        let Some(document) = self.documents.get(&id) else { return };
        let matches = self.find.matches(document);
        let (find, with) = (self.find.field.text().to_string(), self.find.replacement.text().to_string());
        let (options, preserve) = (self.find.options, self.find.preserve_case);
        let edits = matches.iter().map(|m| (m.clone(), replacement(document, m, &find, &with, options, preserve))).collect();
        self.replace(edits);
        self.find.current = None;
    }

    fn replace(&mut self, edits: Vec<(Range<usize>, String)>) {
        self.edit(|editor| {
            let edits = edits.into_iter().map(|(range, text)| Edit::new(range, text)).collect();
            editor.edit_with(edits, EditKind::Other);
        });
        self.find.stale = true;
    }

    pub fn select_all_matches(&mut self) {
        let Some((_, document)) = self.active() else { return };
        let id = document.id;
        let Some(document) = self.documents.get(&id) else { return };
        let list: Vec<Selection> = self.find.matches(document).iter().map(|m| Selection::new(m.start, m.end)).collect();
        if let Some((view, _)) = self.active_mut().filter(|_| !list.is_empty()) {
            view.select(Selections::new(list, 0));
        }
        self.focus = Focus::Editor;
    }

    pub fn paint_find(&mut self, p: &mut Painter<Hit>, editor: Rect) {
        let theme = self.theme.clone();
        // With less room the count goes first, then width, and last of all what keys do as well.
        let (counted, narrow, small) = (editor.w > 447.0, editor.w <= 378.0, editor.w <= 328.0);
        let width = if small { 170.0 } else if narrow { 257.0 } else { (editor.w - 43.0).min(419.0) };
        let replacing = self.find.replacing;
        let place = Rect::new((editor.right() - width - 28.0).max(editor.x), editor.y + 4.0, width, self.find.height());
        p.lifted(place, 8.0);
        p.rounded(place, 8.0, theme.color("editorWidget.background"));
        if let Some(border) = theme.get("widget.border").or(theme.get("editorWidget.border")) {
            p.border(place, 8.0, p.hairline(), border);
        }
        p.region(place, Hit::Nothing, Pointer::Default);
        let ink = theme.color("icon.foreground");
        let toggle = Rect::new(place.x + 6.0, place.y + 5.0, 18.0, place.h - 10.0);
        if self.hovered(toggle) {
            p.rounded(toggle, 3.0, theme.color("toolbar.hoverBackground"));
        }
        p.icon(toggle, codicon(if replacing { "chevron-down" } else { "chevron-right" }), 16.0, ink);
        p.region_with(toggle, Hit::command("editor.action.toggleReplace"), Pointer::Hand, Some("Toggle Replace".into()));

        let mut buttons = vec![
            (27.0, 6.0, "close", "Close", "closeFindWidget"),
            (52.0, 5.5, "selection", "Find in Selection", "toggleFindInSelection"),
        ];
        if !small {
            buttons.push((76.0, 5.5, "arrow-down", "Next Match", "editor.action.nextMatchFindAction"));
            buttons.push((101.0, 5.5, "arrow-up", "Previous Match", "editor.action.previousMatchFindAction"));
        }
        // The code was painted just before, with these matches.
        let count = self.find.found.as_ref().map_or(0, |found| found.4.len());
        let missing = count == 0 && !self.find.field.is_empty();
        let taken = buttons.last().map_or(0.0, |b| b.0) + 3.0 + if counted { 77.0 } else { 0.0 };
        for (from, down, icon, tooltip, command) in buttons {
            let spot = Rect::new(place.right() - from, place.y + down, 22.0, 22.0);
            if icon == "selection" {
                let on = self.find.within.is_some();
                self.paint_toggle(p, spot, icon, tooltip, on, command);
            } else {
                self.paint_action_if(p, spot, (icon, ink, theme.color("disabledForeground")), &self.hint(tooltip, command), Hit::command(command), icon == "close" || count > 0);
            }
        }
        let input = Rect::new(place.x + 27.0, place.y + 4.0, place.w - 27.0 - taken, 25.0);
        let look = Look { placeholder: "Find", focused: self.focus == Focus::Find, size: 13.0, invalid: self.find.invalid, right: if small { 0.0 } else { 67.0 }, letters: super::field::Letters::Own };
        self.find.field.paint(p, input, &theme, look, Hit::FindField);
        let options = self.find.options;
        for (index, (icon, tooltip, on, command)) in [
            ("case-sensitive", "Match Case", options.case, "toggleFindCaseSensitive"),
            ("whole-word", "Match Whole Word", options.word, "toggleFindWholeWord"),
            ("regex", "Use Regular Expression", options.regex, "toggleFindRegex"),
        ]
        .into_iter()
        .enumerate()
        .filter(|_| !small)
        {
            let spot = Rect::new(input.right() - 66.0 + index as f32 * 22.0, input.y + 3.0, 20.0, 20.0);
            self.paint_toggle(p, spot, icon, tooltip, on, command);
        }
        if counted {
            let text = match self.find.current {
                _ if missing || self.find.field.is_empty() => "No results".to_string(),
                Some(at) => format!("{} of {count}{}", at + 1, if count >= MOST { "+" } else { "" }),
                None => format!("? of {count}"),
            };
            let color = if missing { theme.color("errorForeground") } else { theme.color("editorWidget.foreground") };
            p.text_fit(Rect::new(input.right() + 5.0, input.y + 1.0, 74.0, input.h), &text, Ink::new(12.0, color));
        }
        if replacing {
            let input = Rect { y: input.y + 28.0, ..input };
            let look = Look { placeholder: "Replace", focused: self.focus == Focus::Replace, size: 13.0, invalid: false, right: if small { 0.0 } else { 24.0 }, letters: super::field::Letters::Own };
            self.find.replacement.paint(p, input, &theme, look, Hit::ReplaceField);
            if !small {
                let on = self.find.preserve_case;
                self.paint_toggle(p, Rect::new(input.right() - 22.0, input.y + 3.0, 20.0, 20.0), "preserve-case", "Preserve Case", on, "togglePreserveCase");
            }
            let mut x = input.right() + 3.0;
            for (icon, tooltip, command) in [("replace", "Replace", "editor.action.replaceOne"), ("replace-all", "Replace All", "editor.action.replaceAll")] {
                self.paint_action_if(p, Rect::new(x, input.y + 1.5, 22.0, 22.0), (icon, ink, theme.color("disabledForeground")), &self.hint(tooltip, command), Hit::command(command), !self.find.field.is_empty());
                x += 25.0;
            }
        }
    }

    /// A small button that stays pressed.
    pub fn paint_toggle(&self, p: &mut Painter<Hit>, place: Rect, icon: &str, tooltip: &str, on: bool, command: &'static str) {
        let theme = &self.theme;
        if on {
            p.rounded(place, 3.0, theme.color("inputOption.activeBackground"));
            p.border(place, 3.0, p.hairline(), theme.color("inputOption.activeBorder"));
        } else if self.hovered(place) {
            p.rounded(place, 3.0, theme.color("inputOption.hoverBackground"));
        }
        let color = if on { theme.color("inputOption.activeForeground") } else { theme.color("foreground") };
        p.icon(place, codicon(icon), 16.0, color);
        p.region_with(place, Hit::command(command), Pointer::Hand, Some(self.hint(tooltip, command)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::document::sample;

    fn found(text: &str, query: &str, options: Options) -> Vec<Range<usize>> {
        search(&sample(text, "plaintext"), query, options, None).unwrap()
    }

    #[test]
    fn searches_heed_their_options() {
        let plain = Options::default();
        assert_eq!(found("Foo foo food", "foo", plain), [0..3, 4..7, 8..11]);
        assert_eq!(found("Foo foo food", "foo", Options { case: true, ..plain }), [4..7, 8..11]);
        assert_eq!(found("Foo foo food", "foo", Options { word: true, ..plain }), [0..3, 4..7]);
        assert_eq!(found("a1 b22", r"\w(\d+)", Options { regex: true, ..plain }), [0..2, 3..6]);
        assert_eq!(found("日本 本", "本", plain), [1..2, 3..4]);
        assert_eq!(found("a\nb\na", "^a$", Options { regex: true, ..plain }), [0..1, 4..5]);
        assert!(search(&sample("a", "plaintext"), "(", Options { regex: true, ..plain }, None).is_err());
        assert_eq!(found("a.b", ".", plain), [1..2]);
    }

    #[test]
    fn replacing_fills_in_groups_and_keeps_case() {
        let document = sample("getName FOO Foo", "plaintext");
        let regex = Options { regex: true, ..Options::default() };
        assert_eq!(replacement(&document, &(0..7), "get(\\w+)", "set$1x", regex, false), "setNamex");
        assert_eq!(replacement(&document, &(0..7), "get", "[$&]", regex, false), "[get]Name");
        let plain = Options::default();
        assert_eq!(replacement(&document, &(8..11), "foo", "bar", plain, true), "BAR");
        assert_eq!(replacement(&document, &(12..15), "foo", "bar", plain, true), "Bar");
    }
}
