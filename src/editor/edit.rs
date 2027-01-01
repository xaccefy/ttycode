//! What the keyboard does to text: VS Code's editor commands.

use std::ops::Range;
use std::time::Duration;

use serde_json::Value;

use super::document::Document;
use super::folding::{Fold, FoldKind};
use super::view::{Reveal, View, next_unit, previous_unit};
use crate::config::Config;
use crate::lang::config::{AutoClose, IndentAction};
use crate::lang::tokenizer::TokenKind;
use crate::text::{Edit, EditKind, Position, Selection, Selections, char_width, leading_whitespace, visual_column, words};

/// What was copied, with how it was selected: pasting depends on it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Copied {
    pub text: String,
    /// Whole lines, copied with nothing selected.
    pub lines: bool,
    /// What each of several cursors copied.
    pub parts: Vec<String>,
}

pub trait Clipboard {
    fn read(&mut self) -> Copied;
    fn write(&mut self, copied: Copied);
}

/// A document in a view with what commands need to know.
pub struct Editor<'a> {
    pub view: &'a mut View,
    pub document: &'a mut Document,
    pub config: &'a Config,
    pub clipboard: &'a mut dyn Clipboard,
}

/// Replaces a range and says where the selection goes, relative to the start of the new text.
struct Plan {
    range: Range<usize>,
    text: String,
    anchor: usize,
    head: usize,
}

impl Plan {
    /// Types `text` over `range` with the cursor after it.
    fn typed(range: Range<usize>, text: impl Into<String>) -> Plan {
        let text = text.into();
        let end = text.chars().count();
        Plan { range, text, anchor: end, head: end }
    }
}

impl Editor<'_> {
    fn separators(&self) -> String {
        self.config.str_for("editor.wordSeparators", &self.document.language).to_string()
    }

    fn setting(&self, key: &str) -> &str {
        self.config.str_for(key, &self.document.language)
    }

    fn on(&self, key: &str) -> bool {
        self.config.bool_for(key, &self.document.language)
    }

    /// Changes the document and has this view follow, before anything else looks at it. Other views
    /// hear of the changes later, from [`Document::take_changes`].
    fn change<R>(&mut self, change: impl FnOnce(&mut Document) -> R) -> R {
        let pending = self.document.take_changes();
        let out = change(self.document);
        let changes = self.document.take_changes();
        self.view.text_changed(&changes, true);
        self.document.put_back(changes);
        self.document.put_back(pending);
        out
    }

    /// Makes the edits of `plans`, one for each selection in order; a selection without one moves
    /// along with the text.
    fn apply(&mut self, plans: Vec<Option<Plan>>, kind: EditKind) -> bool {
        let before = self.view.selections.clone();
        let primary = before.primary_index();
        let mut edits = Vec::new();
        let mut after = Vec::new();
        let mut last_end = 0;
        let mut delta = 0isize;
        for (plan, selection) in plans.into_iter().zip(before.iter()) {
            match plan {
                Some(plan) if plan.range.start >= last_end || edits.is_empty() => {
                    let start = (plan.range.start as isize + delta) as usize;
                    after.push(Selection::new(start + plan.anchor, start + plan.head));
                    delta += plan.text.chars().count() as isize - plan.range.len() as isize;
                    last_end = plan.range.end;
                    edits.push(Edit::new(plan.range, plan.text));
                }
                _ => {
                    let moved = |at: usize| (at.max(last_end) as isize + delta).max(0) as usize;
                    after.push(Selection::new(moved(selection.anchor), moved(selection.head)));
                }
            }
        }
        let after = Selections::new(after, primary);
        let changed = self.change(|document| document.edit(edits, kind, &before, |_| after.clone()));
        self.settle(after);
        changed
    }

    /// Makes edits that are not tied to single selections, which move along.
    fn edit_all(&mut self, edits: Vec<Edit>, kind: EditKind) -> bool {
        let before = self.view.selections.clone();
        // Where the selections end up follows from the edits, last one first.
        let mut ordered: Vec<&Edit> = edits.iter().collect();
        ordered.sort_by_key(|e| std::cmp::Reverse((e.range.start, e.range.end)));
        let after = before.map(|s| {
            let moved = |at: usize| ordered.iter().fold(at, |at, e| crate::text::selection::shift_by(at, &e.range, e.text.chars().count()));
            Selection::new(moved(s.anchor), moved(s.head))
        });
        let changed = self.change(|document| document.edit(edits, kind, &before, |_| after.clone()));
        if changed {
            self.settle(after);
        }
        changed
    }

    /// Makes edits given from outside, such as those of a search, with the selections following.
    pub fn edit_with(&mut self, edits: Vec<Edit>, kind: EditKind) -> bool {
        self.document.buffer.break_undo();
        let changed = self.edit_all(edits, kind);
        self.document.buffer.break_undo();
        changed
    }

    /// Takes over the selections an edit led to.
    fn settle(&mut self, after: Selections) {
        self.view.selections = after;
        self.view.reveal = Some(Reveal::Minimal);
        self.view.expanded.clear();
    }

    fn line_text(&self, line: usize) -> String {
        self.document.buffer.line(line).into_owned()
    }

    /// The lines each selection touches; one that ends at the start of a line leaves it out.
    fn touched_lines(&self) -> Vec<Range<usize>> {
        let buffer = &self.document.buffer;
        let mut out: Vec<Range<usize>> = Vec::new();
        for s in self.view.selections.iter() {
            let first = buffer.line_of(s.start());
            let last = buffer.position(s.end());
            let last = if !s.is_empty() && last.column == 0 && last.line > first { last.line - 1 } else { last.line };
            match out.last_mut() {
                Some(range) if first < range.end => range.end = range.end.max(last + 1),
                _ => out.push(first..last + 1),
            }
        }
        out
    }

    fn kind_at(&mut self, at: usize) -> TokenKind {
        let position = self.document.buffer.position(at);
        self.document.highlight(position.line + 1, Duration::from_millis(20));
        self.document.highlighter.kind_at(&self.document.buffer, position.line, position.column)
    }

    // Typing.

    /// Types what a key or an input method gives.
    pub fn type_text(&mut self, text: &str) {
        if self.document.read_only {
            return;
        }
        let mut chars = text.chars();
        let one = chars.next().filter(|_| chars.next().is_none());
        match one {
            Some('\n') => self.enter(),
            Some(c) => self.type_char(c),
            None => {
                let plans = self.view.selections.iter().map(|s| Some(Plan::typed(s.range(), text))).collect();
                self.apply(plans, EditKind::Typing);
            }
        }
    }

    fn type_char(&mut self, c: char) {
        if self.overtype(c) || self.surround(c) || self.close(c) || self.outdent_closing(c) {
            return;
        }
        let plans = self.view.selections.iter().map(|s| Some(Plan::typed(self.over(s, 1), c))).collect();
        self.apply(plans, EditKind::Typing);
    }

    /// What typing `length` characters takes the place of: in overtype mode as many as are typed,
    /// up to the end of the line.
    fn over(&self, s: &Selection, length: usize) -> Range<usize> {
        if !self.config.overtype {
            return s.range();
        }
        let buffer = &self.document.buffer;
        let more = length - usize::from(!s.is_empty() && length > 0);
        s.start()..(s.end() + more).min(buffer.line_end(buffer.line_of(s.end())))
    }

    /// Passes over a closing character the editor typed before.
    fn overtype(&mut self, c: char) -> bool {
        if self.setting("editor.autoClosingOvertype") == "never" || !self.view.selections.all_empty() {
            return false;
        }
        let always = self.setting("editor.autoClosingOvertype") == "always" && self.document.config.auto_closing.iter().any(|p| p.close == c.to_string());
        let buffer = &self.document.buffer;
        let fits = self.view.selections.iter().all(|s| buffer.char_at(s.head) == Some(c) && (always || self.view.auto_closed.contains(&s.head)));
        if !fits {
            return false;
        }
        // Typing it over itself, so that it can be undone like anything typed.
        let heads: Vec<usize> = self.view.selections.iter().map(|s| s.head).collect();
        self.view.auto_closed.retain(|at| !heads.contains(at));
        let plans = heads.iter().map(|at| Some(Plan::typed(*at..at + 1, c))).collect();
        self.apply(plans, EditKind::Typing);
        true
    }

    /// Puts brackets or quotes around what is selected.
    fn surround(&mut self, c: char) -> bool {
        let quote = matches!(c, '"' | '\'' | '`');
        let wanted = match self.setting("editor.autoSurround") {
            "never" => false,
            "quotes" => quote,
            "brackets" => !quote,
            _ => true,
        };
        let open = c.to_string();
        let Some(close) = self.document.config.surrounding.iter().find(|(o, _)| *o == open).map(|(_, close)| close.clone()) else { return false };
        let buffer = &self.document.buffer;
        if !wanted || self.view.selections.iter().any(|s| s.is_empty() || buffer.slice(s.range()).trim().is_empty()) {
            return false;
        }
        // A quote typed over a quote replaces it.
        if quote && self.view.selections.iter().all(|s| s.range().len() == 1 && buffer.char_at(s.start()).is_some_and(|c| matches!(c, '"' | '\'' | '`'))) {
            return false;
        }
        let plans = self
            .view
            .selections
            .iter()
            .map(|s| {
                let inside = buffer.slice(s.range());
                let length = inside.chars().count();
                let (anchor, head) = if s.is_reversed() { (1 + length, 1) } else { (1, 1 + length) };
                Some(Plan { range: s.range(), text: format!("{open}{inside}{close}"), anchor, head })
            })
            .collect();
        self.apply(plans, EditKind::Other);
        true
    }

    /// Types an opening character together with the one that closes it.
    fn close(&mut self, c: char) -> bool {
        let quote = matches!(c, '"' | '\'' | '`');
        let when = self.setting(if quote { "editor.autoClosingQuotes" } else { "editor.autoClosingBrackets" }).to_string();
        if when == "never" || !self.view.selections.all_empty() {
            return false;
        }
        let separators = self.separators();
        let language = self.document.config.clone();
        let mut chosen: Option<AutoClose> = None;
        for s in self.view.selections.clone().iter() {
            let position = self.document.buffer.position(s.head);
            let line = self.line_text(position.line);
            let before: String = line.chars().take(position.column).collect::<String>() + &c.to_string();
            let after: String = line.chars().skip(position.column).collect();
            // The longest opening text that is now complete, such as `/**`.
            let Some(pair) = language.auto_closing.iter().filter(|p| before.ends_with(&p.open)).max_by_key(|p| p.open.len()) else { return false };
            // What it closes may be there already.
            if chosen.as_ref().is_some_and(|other| other.close != pair.close) {
                return false;
            }
            let next = after.chars().next();
            let before_closing = language.auto_closing.iter().any(|p| p.close != p.open && after.starts_with(&p.close));
            let allowed = match when.as_str() {
                "always" => true,
                "beforeWhitespace" => next.is_none_or(char::is_whitespace),
                _ => language.closes_before(next),
            };
            if !allowed && !before_closing {
                return false;
            }
            if quote && when != "always" && pair.open.chars().count() == 1 {
                let previous = before.chars().rev().nth(1);
                if previous.is_some_and(|p| words::classify(p, &separators) == words::Class::Regular) {
                    return false;
                }
            }
            // Would the place be inside a string or a comment, were something else typed there?
            self.document.highlight(position.line + 1, Duration::from_millis(20));
            let kind = self.document.highlighter.kind_if_typed(&self.document.buffer, position.line, position.column, 'a');
            if (pair.not_in_string && matches!(kind, TokenKind::String | TokenKind::Regex)) || (pair.not_in_comment && kind == TokenKind::Comment) {
                return false;
            }
            chosen = Some(pair.clone());
        }
        let Some(pair) = chosen else { return false };
        // `/**` closes with ` */`, but not when that follows anyway.
        let buffer = &self.document.buffer;
        let there = self.view.selections.iter().all(|s| {
            let line = buffer.line(buffer.line_of(s.head));
            let rest: String = line.chars().skip(buffer.position(s.head).column).collect();
            pair.close.chars().count() > 1 && rest.trim_start().starts_with(pair.close.trim_start())
        });
        if there {
            return false;
        }
        let plans = self.view.selections.iter().map(|s| Some(Plan { range: s.range(), text: format!("{c}{}", pair.close), anchor: 1, head: 1 })).collect();
        self.apply(plans, EditKind::Typing);
        if pair.close.chars().count() == 1 {
            let heads: Vec<usize> = self.view.selections.iter().map(|s| s.head).collect();
            self.view.auto_closed.extend(heads);
        }
        true
    }

    /// Moves a closing bracket typed on a blank line under the line that opened it.
    fn outdent_closing(&mut self, c: char) -> bool {
        if self.setting("editor.autoIndent") == "none" || self.setting("editor.autoIndent") == "keep" || !self.view.selections.all_empty() || self.view.selections.len() > 1 {
            return false;
        }
        let head = self.view.head();
        let position = self.document.buffer.position(head);
        let line = self.line_text(position.line);
        let before: String = line.chars().take(position.column).collect();
        let after: String = line.chars().skip(position.column).collect();
        let language = self.document.config.clone();
        let closing = language.brackets.iter().any(|(_, close)| before.trim_start().to_string() + &c.to_string() == *close);
        let mut wanted = None;
        if closing {
            self.document.highlight(position.line + 1, Duration::from_millis(20));
            if let Some(((open, _), _)) = self.document.highlighter.enclosing_open(&self.document.buffer, head, &c.to_string(), &language.colorized) {
                let opener = self.line_text(self.document.buffer.line_of(open));
                wanted = Some(leading_whitespace(&opener).to_string());
            }
        }
        let rules = &language.indentation;
        if wanted.is_none()
            && let Some(decrease) = &rules.decrease
            && !decrease.matches(&format!("{before}{after}"))
            && decrease.matches(&format!("{before}{c}{after}"))
            && let Some((inherited, deeper)) = self.inherited_indent(position.line)
        {
            wanted = Some(if deeper { inherited } else { self.shifted(&inherited, -1) });
        }
        let Some(wanted) = wanted else { return false };
        let current = leading_whitespace(&line);
        if wanted == current || visual_column(&wanted, usize::MAX, self.document.indent.tab) > visual_column(current, usize::MAX, self.document.indent.tab) {
            return false;
        }
        let start = self.document.buffer.line_start(position.line);
        let rest: String = before.chars().skip(current.chars().count()).collect();
        self.apply(vec![Some(Plan::typed(start..head, format!("{wanted}{rest}{c}")))], EditKind::Typing);
        true
    }

    /// Whitespace moved by whole levels of indentation.
    fn shifted(&self, space: &str, levels: isize) -> String {
        let indent = self.document.indent;
        let width = visual_column(space, usize::MAX, indent.tab);
        let width = if levels < 0 { width.saturating_sub(1) / indent.size * indent.size } else { (width / indent.size + 1) * indent.size };
        indent.whitespace(width)
    }

    /// The indentation the rules of the language give `line` from those before it, and whether it
    /// is to be one level deeper.
    fn inherited_indent(&self, line: usize) -> Option<(String, bool)> {
        let rules = &self.document.config.indentation;
        let (increase, decrease) = (rules.increase.as_ref()?, rules.decrease.as_ref()?);
        let unindented = |text: &str| rules.unindented.as_ref().is_some_and(|p| p.matches(text));
        let previous = (0..line).rev().find(|l| {
            let text = self.document.buffer.line(*l);
            !text.trim().is_empty() && !unindented(&text)
        })?;
        let text = self.line_text(previous);
        let space = leading_whitespace(&text).to_string();
        let next_only = |text: &str| rules.next_line.as_ref().is_some_and(|p| p.matches(text));
        if increase.matches(&text) || next_only(&text) {
            return Some((space, true));
        }
        if decrease.matches(&text) || previous == 0 {
            return Some((space, false));
        }
        // After the single line of an `if` without braces, back to where the `if` is.
        let mut above = previous - 1;
        let is_next_only = |l: usize| {
            let text = self.document.buffer.line(l);
            !increase.matches(&text) && !decrease.matches(&text) && next_only(&text)
        };
        if is_next_only(above) {
            while above > 0 && is_next_only(above - 1) {
                above -= 1;
            }
            return Some((leading_whitespace(&self.document.buffer.line(above)).to_string(), false));
        }
        Some((space, false))
    }

    /// Enter: a new line, indented as the language wants.
    fn enter(&mut self) {
        let auto = self.setting("editor.autoIndent").to_string();
        let plans = self
            .view
            .selections
            .clone()
            .iter()
            .map(|s| {
                let start = self.document.buffer.position(s.start());
                let end = self.document.buffer.position(s.end());
                let first = self.line_text(start.line);
                let before: String = first.chars().take(start.column).collect();
                let after: String = self.document.buffer.line(end.line).chars().skip(end.column).collect();
                let (text, back) = self.new_line(&auto, start.line, &before, &after);
                let length = text.chars().count();
                Some(Plan { range: s.range(), text, anchor: length - back, head: length - back })
            })
            .collect();
        self.apply(plans, EditKind::Typing);
        self.document.buffer.break_undo();
        self.trim_blank_line();
    }

    /// The text Enter inserts between `before` and `after`, and how far before its end the cursor
    /// goes.
    fn new_line(&mut self, auto: &str, line: usize, before: &str, after: &str) -> (String, usize) {
        if auto == "none" {
            return ("\n".into(), 0);
        }
        let own = leading_whitespace(before).to_string();
        if auto == "keep" {
            return (format!("\n{own}"), 0);
        }
        let language = self.document.config.clone();
        let normalize = |space: &str| {
            let end = space.find(|c: char| !matches!(c, ' ' | '\t')).unwrap_or(space.len());
            self.document.indent.whitespace(visual_column(&space[..end], usize::MAX, self.document.indent.tab)) + &space[end..]
        };
        let deeper = |space: &str| self.shifted(space, 1);
        if matches!(auto, "advanced" | "full") {
            let previous = line.checked_sub(1).map(|l| self.line_text(l)).unwrap_or_default();
            let rule = language.enter_rules.iter().find(|rule| {
                rule.before.matches(before)
                    && rule.after.as_ref().is_none_or(|p| p.matches(after))
                    && rule.previous.as_ref().is_none_or(|p| p.matches(&previous))
            });
            if let Some(rule) = rule {
                let kept: String = own.chars().take(own.chars().count().saturating_sub(rule.remove)).collect();
                return match rule.action {
                    IndentAction::None => (format!("\n{}{}", normalize(&kept), rule.append), 0),
                    IndentAction::Indent => (format!("\n{}{}", deeper(&kept), rule.append), 0),
                    IndentAction::Outdent => (format!("\n{}{}", self.shifted(&kept, -1), rule.append), 0),
                    IndentAction::IndentOutdent => {
                        let inner = if rule.append.is_empty() { deeper(&kept) } else { normalize(&kept) + &rule.append };
                        let outer = normalize(&kept);
                        let back = outer.chars().count() + 1;
                        (format!("\n{inner}\n{outer}"), back)
                    }
                };
            }
        }
        // Between two brackets the closing one gets a line of its own.
        let (left, right) = (before.trim_end(), after.trim_start());
        let opened = language.brackets.iter().find(|(open, _)| left.ends_with(open.as_str()) && !open.is_empty());
        if let Some((_, close)) = opened {
            if right.starts_with(close.as_str()) {
                let outer = normalize(&own);
                let back = outer.chars().count() + 1;
                return (format!("\n{}\n{outer}", deeper(&own)), back);
            }
            return (format!("\n{}", deeper(&own)), 0);
        }
        if auto == "full"
            && let (Some(increase), Some(decrease)) = (&language.indentation.increase, &language.indentation.decrease)
        {
            let next = language.indentation.next_line.as_ref();
            let inherited = if before.trim().is_empty() {
                own.clone()
            } else if increase.matches(before) || next.is_some_and(|p| p.matches(before)) {
                deeper(&own)
            } else {
                // The indentation rules look back from the line that is to come.
                match line.checked_sub(1).map(|above| self.line_text(above)) {
                    Some(above) if next.is_some_and(|p| p.matches(&above) && !increase.matches(&above)) && !decrease.matches(before) => {
                        self.inherited_after(line).unwrap_or_else(|| own.clone())
                    }
                    _ => own.clone(),
                }
            };
            let inherited = if !after.trim().is_empty() && decrease.matches(after) { self.shifted(&inherited, -1) } else { inherited };
            return (format!("\n{}", normalize(&inherited)), 0);
        }
        (format!("\n{}", normalize(&own)), 0)
    }

    fn inherited_after(&self, line: usize) -> Option<String> {
        self.inherited_indent(line + 1).map(|(space, deeper)| if deeper { self.shifted(&space, 1) } else { space })
    }

    /// Leaves no spaces behind on a line that Enter was pressed on twice.
    fn trim_blank_line(&mut self) {
        if !self.on("editor.trimAutoWhitespace") {
            return;
        }
        let buffer = &self.document.buffer;
        let edits: Vec<Edit> = self
            .view
            .selections
            .iter()
            .filter_map(|s| {
                let line = buffer.line_of(s.head).checked_sub(1)?;
                let length = buffer.line_len(line);
                (length > 0 && buffer.line(line).trim().is_empty()).then(|| Edit::delete(buffer.line_start(line)..buffer.line_start(line) + length))
            })
            .collect();
        if !edits.is_empty() {
            self.edit_all(edits, EditKind::Typing);
        }
    }

    fn tab(&mut self) {
        let buffer = &self.document.buffer;
        let several = self.view.selections.iter().any(|s| buffer.line_of(s.start()) != buffer.line_of(s.end()));
        if several {
            return self.indent_lines(1);
        }
        let indent = self.document.indent;
        let plans = self
            .view
            .selections
            .clone()
            .iter()
            .map(|s| {
                let position = self.document.buffer.position(s.start());
                let line = self.line_text(position.line);
                // On a blank line, straight to where code would go.
                if s.is_empty() && line.trim().is_empty() {
                    let wanted = self.inherited_after_blank(position.line);
                    if visual_column(&wanted, usize::MAX, indent.tab) > visual_column(&line, usize::MAX, indent.tab) {
                        let start = self.document.buffer.line_start(position.line);
                        return Some(Plan::typed(start..self.document.buffer.line_end(position.line), wanted));
                    }
                }
                let text = if indent.spaces {
                    let column = visual_column(&line, position.column, indent.tab);
                    " ".repeat(indent.size - column % indent.size)
                } else {
                    "\t".into()
                };
                Some(Plan::typed(s.range(), text))
            })
            .collect();
        self.apply(plans, EditKind::Typing);
    }

    fn inherited_after_blank(&self, line: usize) -> String {
        let above = (0..line).rev().find(|l| !self.document.buffer.line(*l).trim().is_empty());
        let Some(above) = above else { return String::new() };
        let text = self.line_text(above);
        let own = leading_whitespace(&text).to_string();
        let opens = self.document.config.brackets.iter().any(|(open, _)| text.trim_end().ends_with(open.as_str()));
        let increases = self.document.config.indentation.increase.as_ref().is_some_and(|p| p.matches(&text));
        if opens || increases { self.shifted(&own, 1) } else { own }
    }

    /// Moves the selected lines by levels of indentation.
    fn indent_lines(&mut self, levels: isize) {
        let mut edits = Vec::new();
        for lines in self.touched_lines() {
            for line in lines {
                let text = self.line_text(line);
                let start = self.document.buffer.line_start(line);
                let space = leading_whitespace(&text);
                if levels > 0 {
                    if text.is_empty() {
                        continue;
                    }
                    let wanted = self.shifted(space, 1);
                    // Adding at the start keeps the rest of the line where cursors are.
                    let common = wanted.strip_prefix(space).map(str::to_string);
                    match common {
                        Some(more) => edits.push(Edit::insert(start + space.chars().count(), more)),
                        None => edits.push(Edit::new(start..start + space.chars().count(), wanted)),
                    }
                } else if !space.is_empty() {
                    let wanted = self.shifted(space, -1);
                    match space.strip_prefix(wanted.as_str()) {
                        Some(less) => edits.push(Edit::delete(start + wanted.chars().count()..start + wanted.chars().count() + less.chars().count())),
                        None => edits.push(Edit::new(start..start + space.chars().count(), wanted)),
                    }
                }
            }
        }
        self.edit_all(edits, EditKind::Other);
    }

    // Deleting.

    fn delete_left(&mut self) {
        let buffer = &self.document.buffer;
        let language = self.document.config.clone();
        let closing = self.setting("editor.autoClosingDelete") != "never";
        let indent = self.document.indent;
        let stops = self.on("editor.useTabStops") || self.config.get("editor.useTabStops").is_null();
        let plans = self
            .view
            .selections
            .iter()
            .map(|s| {
                if !s.is_empty() {
                    return Some(Plan::typed(s.range(), ""));
                }
                if s.head == 0 {
                    return None;
                }
                // Both halves of an empty pair.
                if closing
                    && let (Some(before), Some(after)) = (buffer.char_before(s.head), buffer.char_at(s.head))
                    && language.auto_closing.iter().any(|p| p.open == before.to_string() && p.close == after.to_string())
                    && (self.view.auto_closed.contains(&s.head) || self.setting("editor.autoClosingDelete") == "always")
                {
                    return Some(Plan::typed(s.head - 1..s.head + 1, ""));
                }
                // Back to the tab stop before, through spaces that only indent.
                let position = buffer.position(s.head);
                let line = buffer.line(position.line);
                let before: String = line.chars().take(position.column).collect();
                if stops && position.column > 0 && indent.spaces && before.chars().all(|c| c == ' ') {
                    let target = (position.column - 1) / indent.size * indent.size;
                    return Some(Plan::typed(s.head - (position.column - target)..s.head, ""));
                }
                Some(Plan::typed(previous_unit(buffer, s.head)..s.head, ""))
            })
            .collect();
        self.apply(plans, EditKind::Deleting);
    }

    fn delete_right(&mut self) {
        let buffer = &self.document.buffer;
        let plans = self
            .view
            .selections
            .iter()
            .map(|s| Some(Plan::typed(if s.is_empty() { s.head..next_unit(buffer, s.head) } else { s.range() }, "")).filter(|p| !p.range.is_empty()))
            .collect();
        self.apply(plans, EditKind::Deleting);
    }

    /// Deletes from each cursor to where `to` says, or what is selected.
    fn delete_to(&mut self, to: impl Fn(&crate::text::Buffer, usize) -> usize) {
        let buffer = &self.document.buffer;
        let plans = self
            .view
            .selections
            .iter()
            .map(|s| {
                let range = if s.is_empty() {
                    let other = to(buffer, s.head);
                    s.head.min(other)..s.head.max(other)
                } else {
                    s.range()
                };
                (!range.is_empty()).then(|| Plan::typed(range, ""))
            })
            .collect();
        self.apply(plans, EditKind::Other);
    }

    // Whole lines.

    fn delete_lines(&mut self) {
        let buffer = &self.document.buffer;
        let count = buffer.line_count();
        let column = buffer.position(self.view.head()).column;
        let mut edits = Vec::new();
        for lines in self.touched_lines() {
            let range = if lines.end < count {
                buffer.line_start(lines.start)..buffer.line_start(lines.end)
            } else if lines.start > 0 {
                buffer.line_end(lines.start - 1)..buffer.len()
            } else {
                0..buffer.len()
            };
            edits.push(Edit::delete(range));
        }
        self.edit_all(edits, EditKind::Other);
        let buffer = &self.document.buffer;
        let selections = self.view.selections.map(|s| {
            let line = buffer.line_of(s.head);
            Selection::caret(buffer.offset(Position::new(line, column)))
        });
        self.settle(selections);
    }

    fn move_lines(&mut self, down: bool) {
        let count = self.document.buffer.line_count();
        let blocks = self.touched_lines();
        let blocked = if down { blocks.last().is_none_or(|b| b.end >= count) } else { blocks.first().is_none_or(|b| b.start == 0) };
        if blocked {
            return;
        }
        let before = self.view.selections.clone();
        let mut edits = Vec::new();
        for block in &blocks {
            let buffer = &self.document.buffer;
            let text: Vec<String> = block.clone().map(|l| self.line_text(l)).collect();
            let (whole, other) = if down { (block.start..block.end + 1, block.end) } else { (block.start - 1..block.end, block.start - 1) };
            let other = self.line_text(other);
            let new = if down { [vec![other], text].concat() } else { [text, vec![other]].concat() };
            edits.push(Edit::new(buffer.line_start(whole.start)..buffer.line_end(whole.end - 1), new.join("\n")));
        }
        let places: Vec<(Position, Position)> =
            before.iter().map(|s| (self.document.buffer.position(s.anchor), self.document.buffer.position(s.head))).collect();
        let moved = |p: Position| Position::new(if down { p.line + 1 } else { p.line.saturating_sub(1) }, p.column);
        let primary = before.primary_index();
        let mut after = before.clone();
        self.change(|document| {
            document.edit(edits, EditKind::Other, &before, |buffer| {
                let list = places.iter().map(|(a, h)| Selection::new(buffer.offset(moved(*a)), buffer.offset(moved(*h)))).collect();
                after = Selections::new(list, primary);
                after.clone()
            })
        });
        self.settle(after);
    }

    fn copy_lines(&mut self, down: bool) {
        let mut edits = Vec::new();
        let before = self.view.selections.clone();
        for block in self.touched_lines() {
            let buffer = &self.document.buffer;
            let text = buffer.slice(buffer.line_start(block.start)..buffer.line_end(block.end - 1));
            edits.push((block.clone(), Edit::insert(buffer.line_end(block.end - 1), format!("\n{text}"))));
        }
        let places: Vec<(Position, Position)> =
            before.iter().map(|s| (self.document.buffer.position(s.anchor), self.document.buffer.position(s.head))).collect();
        let blocks: Vec<Range<usize>> = edits.iter().map(|(b, _)| b.clone()).collect();
        // Copies above push what follows down; copying down also moves to the copy.
        let moved = |p: Position| {
            let line = p.line
                + blocks.iter().filter(|b| b.end <= p.line).map(|b| b.len()).sum::<usize>()
                + blocks.iter().find(|b| down && b.contains(&p.line)).map_or(0, |b| b.len());
            Position::new(line, p.column)
        };
        let primary = before.primary_index();
        let mut after = before.clone();
        let edits = edits.into_iter().map(|(_, e)| e).collect();
        self.change(|document| {
            document.edit(edits, EditKind::Other, &before, |buffer| {
                let list = places.iter().map(|(a, h)| Selection::new(buffer.offset(moved(*a)), buffer.offset(moved(*h)))).collect();
                after = Selections::new(list, primary);
                after.clone()
            })
        });
        self.settle(after);
    }

    fn duplicate_selection(&mut self) {
        if self.view.selections.all_empty() {
            return self.copy_lines(true);
        }
        let buffer = &self.document.buffer;
        let plans = self
            .view
            .selections
            .iter()
            .map(|s| {
                let text = buffer.slice(s.range());
                let length = text.chars().count();
                (length > 0).then(|| Plan { range: s.end()..s.end(), text, anchor: if s.is_reversed() { length } else { 0 }, head: if s.is_reversed() { 0 } else { length } })
            })
            .collect();
        self.apply(plans, EditKind::Other);
    }

    fn insert_line(&mut self, below: bool) {
        let auto = self.setting("editor.autoIndent").to_string();
        let mut plans = Vec::new();
        for s in self.view.selections.clone().iter() {
            let line = self.document.buffer.line_of(s.head);
            if below {
                let text = self.line_text(line);
                let (new, back) = self.new_line(&auto, line, &text, "");
                let at = self.document.buffer.line_end(line);
                let length = new.chars().count();
                plans.push(Some(Plan { range: at..at, text: new, anchor: length - back, head: length - back }));
            } else {
                let space = if line == 0 {
                    leading_whitespace(&self.line_text(line)).to_string()
                } else {
                    let above = self.line_text(line - 1);
                    let (new, _) = self.new_line(&auto, line - 1, &above, "");
                    new.trim_start_matches('\n').split('\n').next().unwrap_or("").to_string()
                };
                let at = self.document.buffer.line_start(line);
                let length = space.chars().count();
                plans.push(Some(Plan { range: at..at, text: format!("{space}\n"), anchor: length, head: length }));
            }
        }
        self.apply(plans, EditKind::Other);
    }

    fn join_lines(&mut self) {
        let buffer = &self.document.buffer;
        let count = buffer.line_count();
        let mut edits = Vec::new();
        for lines in self.touched_lines() {
            let last = if lines.len() == 1 { lines.end } else { lines.end - 1 };
            for line in lines.start..last.min(count - 1) {
                let next = buffer.line(line + 1);
                let space = leading_whitespace(&next).chars().count();
                let own = buffer.line(line);
                let trailing = own.chars().rev().take_while(|c| matches!(c, ' ' | '\t')).count();
                let glue = if own.trim().is_empty() || next.trim().is_empty() || next.trim_start().starts_with(')') { "" } else { " " };
                edits.push(Edit::new(buffer.line_end(line) - trailing..buffer.line_start(line + 1) + space, glue));
            }
        }
        self.edit_all(edits, EditKind::Other);
    }

    /// Replaces the selected lines, or all, by what `change` makes of them.
    fn change_lines(&mut self, change: impl Fn(Vec<String>) -> Vec<String>) {
        let mut edits = Vec::new();
        let blocks = if self.view.selections.all_empty() { vec![0..self.document.buffer.line_count()] } else { self.touched_lines() };
        for mut lines in blocks {
            // The empty line at the end of a file stays there.
            if lines.end == self.document.buffer.line_count() && lines.len() > 1 && self.document.buffer.line_len(lines.end - 1) == 0 {
                lines.end -= 1;
            }
            let old: Vec<String> = lines.clone().map(|l| self.line_text(l)).collect();
            let new = change(old.clone());
            if new != old {
                let buffer = &self.document.buffer;
                edits.push(Edit::new(buffer.line_start(lines.start)..buffer.line_end(lines.end - 1), new.join("\n")));
            }
        }
        self.edit_all(edits, EditKind::Other);
    }

    fn transform(&mut self, change: impl Fn(&str) -> String) {
        let separators = self.separators();
        let buffer = &self.document.buffer;
        let plans = self
            .view
            .selections
            .iter()
            .map(|s| {
                let range = if s.is_empty() { words::word_at(buffer, s.head, &separators)? } else { s.range() };
                let text = change(&buffer.slice(range.clone()));
                let length = text.chars().count();
                let (anchor, head) = if s.is_empty() {
                    let at = (s.head - range.start).min(length);
                    (at, at)
                } else if s.is_reversed() {
                    (length, 0)
                } else {
                    (0, length)
                };
                Some(Plan { range, text, anchor, head })
            })
            .collect();
        self.apply(plans, EditKind::Other);
    }

    fn transpose(&mut self) {
        let buffer = &self.document.buffer;
        let plans = self
            .view
            .selections
            .iter()
            .map(|s| {
                let position = buffer.position(s.head);
                let length = buffer.line_len(position.line);
                if !s.is_empty() || position.column == 0 || length < 2 {
                    return None;
                }
                let at = if position.column == length { s.head - 1 } else { s.head };
                let (a, b) = (buffer.char_at(at - 1)?, buffer.char_at(at)?);
                Some(Plan::typed(at - 1..at + 1, format!("{b}{a}")))
            })
            .collect();
        self.apply(plans, EditKind::Other);
    }

    // Comments.

    /// Comments lines out or back in. `want` forces one or the other.
    fn line_comment(&mut self, want: Option<bool>) {
        let language = self.document.config.clone();
        let Some(mark) = &language.line_comment else { return self.block_comment_lines() };
        let space = self.on("editor.comments.insertSpace");
        let skip_empty = self.on("editor.comments.ignoreEmptyLines");
        let blocks = self.touched_lines();
        let mut edits = Vec::new();
        for lines in blocks {
            let texts: Vec<(usize, String)> = lines.clone().map(|l| (l, self.line_text(l))).collect();
            let blank = texts.iter().all(|(_, t)| t.trim().is_empty());
            let considered = |t: &str| blank || !skip_empty || !t.trim().is_empty();
            let commented = |t: &str| if language.comment_no_indent { t.starts_with(mark) } else { t.trim_start().starts_with(mark) };
            let remove = want.map_or_else(|| !blank && texts.iter().filter(|(_, t)| !t.trim().is_empty()).all(|(_, t)| commented(t)), |add| !add);
            // Comments line up at the least indentation.
            let tab = self.document.indent.tab;
            let least = texts
                .iter()
                .filter(|(_, t)| considered(t) && (blank || !t.trim().is_empty()))
                .map(|(_, t)| visual_column(leading_whitespace(t), usize::MAX, tab))
                .min()
                .unwrap_or(0);
            for (line, text) in &texts {
                if !considered(text) {
                    continue;
                }
                let start = self.document.buffer.line_start(*line);
                if remove {
                    if !commented(text) {
                        continue;
                    }
                    let at = text.find(mark.as_str()).unwrap_or(0);
                    let from = start + text[..at].chars().count();
                    let after = &text[at + mark.len()..];
                    let more = usize::from(space && after.starts_with(' '));
                    edits.push(Edit::delete(from..from + mark.chars().count() + more));
                } else {
                    let at = if language.comment_no_indent { 0 } else { crate::text::column_at_visual(text, least, tab) };
                    edits.push(Edit::insert(start + at, if space { format!("{mark} ") } else { mark.clone() }));
                }
            }
        }
        // A cursor at the end of a line goes behind a comment sign put there.
        let ends: Vec<usize> = edits.iter().filter(|e| e.range.is_empty()).map(|e| e.range.start).collect();
        let buffer = &self.document.buffer;
        let behind: Vec<bool> = self.view.selections.iter().map(|s| s.is_empty() && ends.contains(&s.head) && s.head == buffer.line_end(buffer.line_of(s.head))).collect();
        let added = mark.chars().count() + usize::from(space);
        self.edit_all(edits, EditKind::Other);
        if behind.contains(&true) {
            let list = self.view.selections.iter().zip(behind).map(|(s, b)| if b { Selection::caret(s.head + added) } else { *s }).collect();
            let selections = Selections::new(list, self.view.selections.primary_index());
            self.settle(selections);
        }
    }

    /// Languages without line comments get block comments around each block of lines.
    fn block_comment_lines(&mut self) {
        let lines = self.touched_lines();
        let buffer = &self.document.buffer;
        let ranges = lines
            .into_iter()
            .map(|lines| {
                let first = buffer.line(lines.start);
                let start = buffer.line_start(lines.start) + leading_whitespace(&first).chars().count();
                start..buffer.line_end(lines.end - 1)
            })
            .collect();
        self.wrap_in_comments(ranges);
    }

    fn block_comment(&mut self) {
        let ranges = self.view.selections.iter().map(Selection::range).collect();
        self.wrap_in_comments(ranges);
    }

    fn wrap_in_comments(&mut self, ranges: Vec<Range<usize>>) {
        let language = self.document.config.clone();
        let Some((open, close)) = &language.block_comment else { return };
        let space = if self.on("editor.comments.insertSpace") { " " } else { "" };
        let (open_len, close_len) = (open.chars().count(), close.chars().count());
        let mut edits = Vec::new();
        let mut added = false;
        for range in ranges {
            let buffer = &self.document.buffer;
            // A comment around the range, or right inside it, is taken away.
            let text = buffer.plain();
            let byte = |at: usize| buffer.rope().char_to_byte(at);
            let char = |at: usize| buffer.rope().byte_to_char(at);
            let (from, to) = (byte(range.start), byte(range.end));
            let inner = &text[from..to];
            let trimmed = inner.trim();
            let found = if trimmed.starts_with(open.as_str()) && trimmed.ends_with(close.as_str()) && trimmed.len() >= open.len() + close.len() {
                let start = from + (inner.len() - inner.trim_start().len());
                Some((start, start + trimmed.len() - close.len()))
            } else {
                let start = text[..from].rfind(open.as_str()).filter(|s| !text[s + open.len()..from].contains(close.as_str()));
                let end = text[to..].find(close.as_str()).map(|e| to + e).filter(|e| !text[to..*e].contains(open.as_str()));
                start.zip(end)
            };
            if let Some((start, end)) = found {
                let (start, end) = (char(start), char(end));
                let lead = usize::from(!space.is_empty() && buffer.char_at(start + open_len) == Some(' ') && start + open_len < end);
                let trail = usize::from(!space.is_empty() && buffer.char_before(end) == Some(' ') && end > start + open_len + lead);
                edits.push(Edit::delete(start..start + open_len + lead));
                edits.push(Edit::delete(end - trail..end + close_len));
            } else {
                added = true;
                edits.push(Edit::insert(range.start, format!("{open}{space}")));
                edits.push(Edit::insert(range.end, format!("{space}{close}")));
            }
        }
        // Both ends of an empty comment are at one place: put them in as one, with the cursor
        // between them.
        if added && self.view.selections.all_empty() && edits.len() == 2 && edits[0].range == edits[1].range {
            let at = edits[0].range.clone();
            let inside = edits[0].text.chars().count();
            let text = format!("{}{}", edits[0].text, edits[1].text);
            self.apply(vec![Some(Plan { range: at, text, anchor: inside, head: inside })], EditKind::Other);
            return;
        }
        self.edit_all(edits, EditKind::Other);
        if added {
            let lead = open_len + space.len();
            let selections = self.view.selections.map(|s| if s.is_empty() { *s } else { Selection::new(s.anchor + if s.is_reversed() { 0 } else { lead }, s.head + if s.is_reversed() { lead } else { 0 }) });
            self.settle(selections);
        }
    }

    // The clipboard.

    fn copied(&self) -> Copied {
        let buffer = &self.document.buffer;
        let eol = buffer.eol.text();
        let selections = &self.view.selections;
        if selections.all_empty() {
            if !self.on("editor.emptySelectionClipboard") {
                return Copied::default();
            }
            let mut lines: Vec<usize> = selections.iter().map(|s| buffer.line_of(s.head)).collect();
            lines.dedup();
            let text: String = lines.iter().map(|l| format!("{}{eol}", buffer.line(*l))).collect();
            return Copied { text, lines: true, parts: Vec::new() };
        }
        let parts: Vec<String> = selections.iter().filter(|s| !s.is_empty()).map(|s| buffer.slice(s.range())).collect();
        Copied { text: parts.join("\n").replace('\n', eol), lines: false, parts: if parts.len() > 1 { parts } else { Vec::new() } }
    }

    fn copy(&mut self) {
        let copied = self.copied();
        if !copied.text.is_empty() {
            self.clipboard.write(copied);
        }
    }

    fn cut(&mut self) {
        self.copy();
        if self.view.selections.all_empty() {
            if self.on("editor.emptySelectionClipboard") {
                self.delete_lines();
            }
            return;
        }
        let plans = self.view.selections.iter().map(|s| (!s.is_empty()).then(|| Plan::typed(s.range(), ""))).collect();
        self.apply(plans, EditKind::Other);
    }

    pub fn paste(&mut self, copied: &Copied) {
        let text = crate::text::buffer::normalize(&copied.text).into_owned();
        if text.is_empty() {
            return;
        }
        self.document.buffer.break_undo();
        let count = self.view.selections.len();
        // Whole lines go above the line the cursor is on.
        if copied.lines && self.view.selections.all_empty() {
            let buffer = &self.document.buffer;
            let edits: Vec<Edit> = self.view.selections.iter().map(|s| Edit::insert(buffer.line_start(buffer.line_of(s.head)), text.clone())).collect();
            let at_start: Vec<bool> = self.view.selections.iter().map(|s| buffer.position(s.head).column == 0).collect();
            let length = text.chars().count();
            self.edit_all(edits, EditKind::Other);
            let list = self.view.selections.iter().zip(at_start).map(|(s, start)| if start { Selection::caret(s.head + length) } else { *s }).collect();
            let selections = Selections::new(list, self.view.selections.primary_index());
            self.settle(selections);
            self.document.buffer.break_undo();
            return;
        }
        // One part for each cursor, if there are as many.
        let lines: Vec<String> = text.strip_suffix('\n').unwrap_or(&text).split('\n').map(str::to_string).collect();
        let parts = if count > 1 && copied.parts.len() == count {
            Some(copied.parts.clone())
        } else if count > 1 && lines.len() == count {
            Some(lines)
        } else {
            None
        };
        let plans = self
            .view
            .selections
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let text = parts.as_ref().map_or_else(|| text.clone(), |p| p[i].clone());
                let range = if self.config.bool("editor.overtypeOnPaste") { self.over(s, text.chars().count()) } else { s.range() };
                Some(Plan::typed(range, text))
            })
            .collect();
        self.apply(plans, EditKind::Other);
        self.document.buffer.break_undo();
    }

    // Selecting.

    /// Selects the word at the cursor, or adds the next place its text is found at.
    fn add_next_match(&mut self, forward: bool, replace_last: bool) {
        let separators = self.separators();
        let buffer = &self.document.buffer;
        if self.view.selections.iter().any(Selection::is_empty) {
            let selections = self.view.selections.map(|s| {
                if !s.is_empty() {
                    return *s;
                }
                words::word_at(buffer, s.head, &separators).map_or(*s, |w| Selection::new(w.start, w.end))
            });
            self.view.select(selections);
            return;
        }
        let primary = self.view.selections.primary();
        let wanted = buffer.slice(primary.range());
        if wanted.is_empty() || self.view.selections.iter().any(|s| !buffer.slice(s.range()).eq_ignore_ascii_case(&wanted)) {
            return;
        }
        let text = buffer.plain();
        let from_byte = buffer.rope().char_to_byte(if forward { primary.end() } else { primary.start() });
        let taken = |start: usize| self.view.selections.iter().any(|s| s.start() == start);
        let places: Vec<usize> = find_all(&text, &wanted).collect();
        let order: Vec<usize> = if forward {
            places.iter().filter(|p| **p >= from_byte).chain(places.iter().filter(|p| **p < from_byte)).copied().collect()
        } else {
            places.iter().rev().filter(|p| **p < from_byte).chain(places.iter().rev().filter(|p| **p >= from_byte)).copied().collect()
        };
        let next = order.into_iter().map(|b| buffer.rope().byte_to_char(b)).find(|c| !taken(*c));
        if let Some(start) = next {
            let selection = Selection::new(start, start + wanted.chars().count());
            let mut selections = self.view.selections.clone();
            if replace_last {
                selections = selections.without(selections.primary_index());
                if self.view.selections.len() == 1 {
                    selections = Selections::single(selection);
                }
            }
            self.view.select(selections.with(selection));
        }
    }

    fn select_all_matches(&mut self) {
        let separators = self.separators();
        let buffer = &self.document.buffer;
        let primary = self.view.selections.primary();
        let range = if primary.is_empty() { words::word_at(buffer, primary.head, &separators) } else { Some(primary.range()) };
        let Some(range) = range else { return };
        let whole = primary.is_empty();
        let wanted = buffer.slice(range.clone());
        let text = buffer.plain();
        let length = wanted.chars().count();
        let offset = primary.head.saturating_sub(range.start);
        let list: Vec<Selection> = find_all(&text, &wanted)
            .map(|b| buffer.rope().byte_to_char(b))
            .filter(|start| !whole || words::word_at(buffer, *start, &separators) == Some(*start..start + length))
            .map(|start| if whole { Selection::caret(start + offset) } else { Selection::new(start, start + length) })
            .collect();
        let index = list.iter().position(|s| s.start() >= range.start).unwrap_or(0);
        if !list.is_empty() {
            self.view.select(Selections::new(list, index));
        }
    }

    /// Selects the next larger thing around each selection.
    fn expand(&mut self) {
        let separators = self.separators();
        let before = self.view.selections.clone();
        let last = self.document.buffer.line_count();
        self.document.highlight(last, Duration::from_millis(50));
        let document = &*self.document;
        let selections = before.map(|s| {
            let range = s.range();
            let larger = enclosing_ranges(document, &range, &separators)
                .into_iter()
                .filter(|r| r.start <= range.start && r.end >= range.end && r.len() > range.len())
                .min_by_key(Range::len);
            larger.map_or(*s, |r| Selection::new(r.start, r.end))
        });
        if selections != before {
            let mut expanded = std::mem::take(&mut self.view.expanded);
            expanded.push(before);
            self.view.select(selections);
            self.view.expanded = expanded;
            self.view.reveal = None;
        }
    }

    fn shrink(&mut self) {
        let mut expanded = std::mem::take(&mut self.view.expanded);
        if let Some(smaller) = expanded.pop() {
            self.view.select(smaller);
            self.view.expanded = expanded;
        }
    }

    fn jump_to_bracket(&mut self, select: bool) {
        let last = self.document.buffer.line_count();
        self.document.highlight(last, Duration::from_millis(50));
        let document = &*self.document;
        let selections = self.view.selections.map(|s| {
            let highlighter = &document.highlighter;
            if let Some(((own, own_len), (other, other_len))) = highlighter.match_at(&document.buffer, s.head) {
                if select {
                    let (from, to) = if own < other { (own, other + other_len) } else { (other, own + own_len) };
                    return Selection::new(from, to);
                }
                return Selection::caret(other);
            }
            match highlighter.enclosing(&document.buffer, s.head) {
                Some(((open, _), (close, length))) if select => Selection::new(open, close + length),
                Some((_, (close, _))) => Selection::caret(close),
                None => *s,
            }
        });
        self.view.select(selections);
    }

    /// Takes away the pair of brackets at the cursor, or else around it.
    fn remove_brackets(&mut self) {
        let last = self.document.buffer.line_count();
        self.document.highlight(last, Duration::from_millis(50));
        let mut edits: Vec<Edit> = Vec::new();
        for s in self.view.selections.iter() {
            let (highlighter, buffer) = (&self.document.highlighter, &self.document.buffer);
            let Some(((a, a_len), (b, b_len))) = highlighter.match_at(buffer, s.head).or_else(|| highlighter.enclosing(buffer, s.head)) else { continue };
            for (at, length) in [(a, a_len), (b, b_len)] {
                if !edits.iter().any(|e| e.range.start == at) {
                    edits.push(Edit::new(at..at + length, ""));
                }
            }
        }
        edits.sort_by_key(|e| e.range.start);
        self.edit_all(edits, EditKind::Other);
    }

    // Folding.

    fn fold_at(&mut self, line: usize) -> Option<Fold> {
        // The fold that starts here, or else the innermost one around the line.
        let folds = self.document.folds();
        folds
            .iter()
            .find(|f| f.start == line)
            .or_else(|| folds.iter().filter(|f| f.start < line && line <= f.end).max_by_key(|f| f.start))
            .copied()
    }

    fn fold_where(&mut self, wanted: impl Fn(&Fold, usize) -> bool) {
        let folds = self.document.folds();
        for (index, fold) in folds.iter().enumerate() {
            let level = folds[..index].iter().filter(|outer| outer.start < fold.start && fold.end <= outer.end).count() + 1;
            if wanted(fold, level) {
                self.view.folded.add(*fold);
            }
        }
        self.leave_folded();
    }

    /// Moves cursors out of what was folded, to the line that is left of it.
    fn leave_folded(&mut self) {
        let buffer = &self.document.buffer;
        let folded = &self.view.folded;
        let outermost = |line: usize| folded.iter().find(|f| f.start < line && line <= f.end).map(|f| f.start);
        let selections = self.view.selections.map(|s| {
            let position = buffer.position(s.head);
            outermost(position.line).map_or(*s, |line| Selection::caret(buffer.offset(Position::new(line, position.column))))
        });
        self.view.selections = selections;
    }

    fn fold_command(&mut self, command: &str) -> bool {
        let lines: Vec<usize> = self.view.selections.iter().map(|s| self.document.buffer.line_of(s.head)).collect();
        match command {
            "editor.fold" => {
                for line in lines {
                    // Folding again on a folded line folds what is around it.
                    let folds = self.document.folds();
                    let fold = self.fold_at(line).filter(|f| !self.view.folded.contains(f.start));
                    let fold = fold.or_else(|| folds.iter().filter(|f| f.start < line && line <= f.end && !self.view.folded.contains(f.start)).max_by_key(|f| f.start).copied());
                    if let Some(fold) = fold {
                        self.view.folded.add(fold);
                    }
                }
                self.leave_folded();
            }
            "editor.unfold" => lines.into_iter().for_each(|line| {
                self.view.folded.remove(line);
            }),
            "editor.toggleFold" => {
                for line in lines {
                    if !self.view.folded.remove(line)
                        && let Some(fold) = self.fold_at(line)
                    {
                        self.view.folded.add(fold);
                    }
                }
                self.leave_folded();
            }
            "editor.foldRecursively" | "editor.toggleFoldRecursively" => {
                for line in lines {
                    if let Some(outer) = self.fold_at(line) {
                        self.fold_where(|f, _| outer.start <= f.start && f.end <= outer.end);
                    }
                }
            }
            "editor.unfoldRecursively" => {
                for line in lines {
                    if let Some(outer) = self.fold_at(line) {
                        let inside: Vec<usize> = self.view.folded.iter().filter(|f| outer.start <= f.start && f.end <= outer.end).map(|f| f.start).collect();
                        inside.into_iter().for_each(|start| {
                            self.view.folded.remove(start);
                        });
                    }
                }
            }
            "editor.foldAll" => self.fold_where(|_, _| true),
            "editor.unfoldAll" => self.view.folded.clear(),
            "editor.foldAllBlockComments" => {
                let folds = self.comment_folds();
                folds.into_iter().for_each(|f| self.view.folded.add(f));
                self.leave_folded();
            }
            "editor.foldAllMarkerRegions" => self.fold_where(|f, _| f.kind == FoldKind::Region),
            "editor.unfoldAllMarkerRegions" => {
                let regions: Vec<usize> = self.view.folded.iter().filter(|f| f.kind == FoldKind::Region).map(|f| f.start).collect();
                regions.into_iter().for_each(|start| {
                    self.view.folded.remove(start);
                });
            }
            "editor.foldAllExcept" => self.fold_where(|f, _| !lines.iter().any(|l| f.start <= *l && *l <= f.end)),
            "editor.unfoldAllExcept" => {
                let folded: Vec<Fold> = self.view.folded.iter().filter(|f| !lines.iter().any(|l| f.start <= *l && *l <= f.end)).copied().collect();
                folded.into_iter().for_each(|f| {
                    self.view.folded.remove(f.start);
                });
            }
            "editor.createFoldingRangeFromSelection" => {
                let buffer = &self.document.buffer;
                let made: Vec<Fold> = self
                    .view
                    .selections
                    .iter()
                    .map(|s| (buffer.position(s.start()), buffer.position(s.end())))
                    // A selection up to the start of a line does not mean that line.
                    .map(|(a, b)| (a.line, if b.column == 0 && b.line > a.line { b.line - 1 } else { b.line }))
                    .filter(|(start, end)| end > start)
                    .map(|(start, end)| Fold { start, end, kind: FoldKind::Manual })
                    .collect();
                for fold in made {
                    self.document.add_fold(fold);
                    self.view.folded.add(fold);
                    let at = self.document.buffer.line_start(fold.start);
                    self.view.to(at, false);
                }
            }
            "editor.removeManualFoldingRanges" => {
                let own: Vec<(usize, usize)> = self.view.selections.iter().map(|s| (self.document.buffer.line_of(s.start()), self.document.buffer.line_of(s.end()))).collect();
                self.document.remove_folds(|f| own.iter().any(|(a, b)| f.start <= *b && *a <= f.end));
                let folds = self.document.folds();
                self.view.folded.keep_only(&folds);
            }
            "editor.gotoParentFold" | "editor.gotoPreviousFold" | "editor.gotoNextFold" => {
                let folds = self.document.folds();
                let line = lines.first().copied().unwrap_or(0);
                let target = match command {
                    "editor.gotoParentFold" => folds.iter().filter(|f| f.start < line && line <= f.end).map(|f| f.start).max(),
                    "editor.gotoPreviousFold" => folds.iter().map(|f| f.start).filter(|s| *s < line).max(),
                    _ => folds.iter().map(|f| f.start).filter(|s| *s > line).min(),
                };
                if let Some(line) = target {
                    let at = self.document.buffer.line_start(line);
                    self.view.to(at, false);
                }
            }
            _ => {
                let Some(level) = command.strip_prefix("editor.foldLevel").and_then(|n| n.parse::<usize>().ok()) else { return false };
                self.view.folded.clear();
                self.fold_where(|f, own| own == level && !lines.iter().any(|l| f.start <= *l && *l <= f.end));
            }
        }
        true
    }

    /// Runs of lines that are nothing but comments.
    fn comment_folds(&mut self) -> Vec<Fold> {
        let count = self.document.buffer.line_count();
        self.document.highlight(count, Duration::from_millis(200));
        let mut out: Vec<Fold> = Vec::new();
        for line in 0..count {
            let text = self.document.buffer.line(line);
            let comment = !text.trim().is_empty()
                && self.document.highlighter.line(line).is_some_and(|l| {
                    let mut from = 0;
                    l.tokens.iter().all(|t| {
                        let part = &text[from.min(text.len())..t.end.min(text.len())];
                        from = t.end;
                        t.kind == TokenKind::Comment || part.trim().is_empty()
                    })
                });
            if comment {
                match out.last_mut() {
                    Some(fold) if fold.end + 1 == line => fold.end = line,
                    _ => out.push(Fold { start: line, end: line, kind: FoldKind::Comment }),
                }
            }
        }
        out.retain(|f| f.end > f.start);
        out
    }

    // Snippets.

    /// Inserts a snippet in place of what is selected, or of the `before` characters typed
    /// for it.
    pub fn insert_snippet(&mut self, source: &str, before: usize, variable: &dyn Fn(&str) -> Option<String>) {
        self.put_snippet(source, before, 0, variable);
    }

    /// Like `insert_snippet`, also in place of `after` characters that follow. Cursors that have
    /// other text around them than the first one keep that.
    pub fn put_snippet(&mut self, source: &str, before: usize, after: usize, variable: &dyn Fn(&str) -> Option<String>) {
        let mut inserted = Vec::new();
        let mut plans = Vec::new();
        let mut delta = 0isize;
        let length = self.document.buffer.len();
        let main = self.view.selections.primary();
        let around = |buffer: &crate::text::Buffer, s: &Selection| {
            (buffer.slice(s.start().saturating_sub(before)..s.start()), buffer.slice(s.end()..(s.end() + after).min(length)))
        };
        let wanted = around(&self.document.buffer, &main);
        for s in self.view.selections.clone().iter() {
            let found = around(&self.document.buffer, s);
            let from = if found.0 == wanted.0 && s.is_empty() { s.start().saturating_sub(before) } else { s.start() };
            let to = if found.1 == wanted.1 { (s.end() + after).min(length) } else { s.end() };
            let range = from..to;
            let position = self.document.buffer.position(range.start);
            let line = self.line_text(position.line);
            let space: String = leading_whitespace(&line).chars().take(position.column).collect();
            // Further lines keep the indentation of the first, and tabs become what the file uses.
            let source: String = source
                .split('\n')
                .enumerate()
                .map(|(i, text)| {
                    let tabs = text.chars().take_while(|c| *c == '\t').count();
                    let own = self.document.indent.unit().repeat(tabs) + &text[tabs..];
                    if i == 0 { own } else { format!("\n{space}{own}") }
                })
                .collect();
            let expanded = super::snippet::expand(&source, variable);
            let start = (range.start as isize + delta) as usize;
            delta += expanded.text.chars().count() as isize - range.len() as isize;
            plans.push(Some(Plan::typed(range, expanded.text.clone())));
            inserted.push((start, expanded));
        }
        self.document.buffer.break_undo();
        self.apply(plans, EditKind::Other);
        self.document.buffer.break_undo();
        // One without places to fill in leaves the one it was put into going.
        let plain = inserted.iter().all(|(_, e)| e.stops.len() == 1);
        let outer = self.view.snippet.take().filter(|_| plain);
        self.view.snippet = super::snippet::Session::new(&inserted);
        self.go_to_stop();
        if outer.is_some() {
            self.view.snippet = outer;
        }
    }

    /// Selects the places of the current stop; the session ends at the last one.
    fn go_to_stop(&mut self) {
        let Some(session) = &self.view.snippet else { return };
        let list: Vec<Selection> = session.ranges().iter().map(|r| Selection::new(r.start, r.end)).collect();
        let done = session.is_last();
        if !list.is_empty() {
            let selections = Selections::new(list, 0);
            self.settle(selections);
        }
        if done {
            self.view.snippet = None;
        }
    }

    pub fn next_stop(&mut self, back: bool) {
        if let Some(session) = &mut self.view.snippet {
            session.current = if back { session.current.saturating_sub(1) } else { session.current + 1 };
        }
        self.go_to_stop();
    }

    // Commands.

    /// Runs an editor command by its id. False when it is not one of the text editor's.
    pub fn run(&mut self, command: &str, args: &Value) -> bool {
        self.view.layout(self.document, self.config);
        let tab = self.document.indent.tab;
        let separators = self.separators();
        let page = self.view.page().saturating_sub(2).max(1) as isize;
        // Movement commands come in pairs: the one that selects ends in `Select`.
        let (name, extend) = match command.strip_suffix("Select") {
            Some(name) if name.starts_with("cursor") && !name.starts_with("cursorColumn") => (name, true),
            _ => (command, false),
        };
        let several = self.view.selections.len() > 1;
        {
            let buffer = &self.document.buffer;
            let view = &mut *self.view;
            let moved = match name {
                "cursorLeft" => Some(view.left(buffer, 1, extend)),
                "cursorRight" => Some(view.right(buffer, 1, extend)),
                "cursorUp" => Some(view.vertical(buffer, -1, extend, tab)),
                "cursorDown" => Some(view.vertical(buffer, 1, extend, tab)),
                "cursorPageUp" => Some(view.vertical(buffer, -page, extend, tab)),
                "cursorPageDown" => Some(view.vertical(buffer, page, extend, tab)),
                "cursorHome" => Some(view.home(buffer, extend)),
                "cursorEnd" => Some(view.end(buffer, extend)),
                "cursorTop" => Some(view.to(0, extend)),
                "cursorBottom" => Some(view.to(buffer.len(), extend)),
                "cursorLineStart" => Some(view.move_each(extend, |_, s| Selection::caret(buffer.line_start(buffer.line_of(s.head))))),
                "cursorLineEnd" => Some(view.move_each(extend, |_, s| Selection::caret(buffer.line_end(buffer.line_of(s.head))))),
                "cursorWordLeft" if several => Some(view.by_words(buffer, extend, &separators, words::start_left)),
                "cursorWordLeft" => Some(view.by_words(buffer, extend, &separators, words::left)),
                "cursorWordStartLeft" => Some(view.by_words(buffer, extend, &separators, words::start_left)),
                "cursorWordRight" | "cursorWordEndRight" => Some(view.by_words(buffer, extend, &separators, words::right)),
                "cursorWordStartRight" => Some(view.by_words(buffer, extend, &separators, words::right_start)),
                "cursorWordPartLeft" | "cursorWordPartStartLeft" => Some(view.by_words(buffer, extend, &separators, words::part_left)),
                "cursorWordPartRight" => Some(view.by_words(buffer, extend, &separators, words::part_right)),
                _ => None,
            };
            if moved.is_some() {
                self.document.buffer.break_undo();
                self.view.reveal_folded(&self.document.buffer);
                return true;
            }
        }
        let height = self.view.metrics.line_height;
        match command {
            "type" => self.type_text(args["text"].as_str().unwrap_or("")),
            "tab" | "editor.action.indentUsingSpacesOrTab" => self.tab(),
            "outdent" | "editor.action.outdentLines" => self.indent_lines(-1),
            "editor.action.indentLines" => self.indent_lines(1),
            "lineBreakInsert" => {
                let plans = self.view.selections.iter().map(|s| Some(Plan { range: s.range(), text: "\n".into(), anchor: 0, head: 0 })).collect();
                self.apply(plans, EditKind::Other);
            }
            "deleteLeft" => self.delete_left(),
            "deleteRight" => self.delete_right(),
            "deleteWordLeft" => self.delete_to(|b, at| words::delete_left(b, at, &separators)),
            "deleteWordStartLeft" => self.delete_to(|b, at| words::start_left(b, at, &separators)),
            "deleteWordRight" => self.delete_to(|b, at| words::delete_right(b, at, &separators)),
            "deleteWordEndRight" => self.delete_to(|b, at| words::right(b, at, &separators)),
            "deleteWordPartLeft" => self.delete_to(|b, at| words::part_left(b, at, &separators)),
            "deleteWordPartRight" => self.delete_to(|b, at| words::part_right(b, at, &separators)),
            "deleteInsideWord" => {
                let plans = self.view.selections.iter().map(|s| Some(Plan::typed(words::run_at(&self.document.buffer, s.head, &separators), ""))).collect();
                self.apply(plans, EditKind::Other);
            }
            "deleteAllLeft" => self.delete_to(|b, at| {
                let start = b.line_start(b.line_of(at));
                if start == at { at.saturating_sub(1) } else { start }
            }),
            "deleteAllRight" => self.delete_to(|b, at| {
                let end = b.line_end(b.line_of(at));
                if end == at { (at + 1).min(b.len()) } else { end }
            }),
            "undo" => {
                if let Some(selections) = self.change(Document::undo) {
                    self.view.auto_closed.clear();
                    self.settle(selections);
                }
            }
            "redo" => {
                if let Some(selections) = self.change(Document::redo) {
                    self.settle(selections);
                }
            }
            "editor.action.clipboardCopyAction" => self.copy(),
            "editor.action.clipboardCutAction" => self.cut(),
            "editor.action.clipboardPasteAction" => {
                let copied = self.clipboard.read();
                self.paste(&copied);
            }
            "editor.action.selectAll" => {
                let all = Selection::new(0, self.document.buffer.len());
                self.view.select(Selections::single(all));
                self.view.reveal = None;
            }
            "expandLineSelection" => {
                let buffer = &self.document.buffer;
                let selections = self.view.selections.map(|s| {
                    let last = buffer.line_of(s.end());
                    let end = if last + 1 < buffer.line_count() { buffer.line_start(last + 1) } else { buffer.len() };
                    Selection::new(buffer.line_start(buffer.line_of(s.start())), end)
                });
                self.view.select(selections);
            }
            "cursorUndo" => {
                if let Some(selections) = self.view.history.pop() {
                    self.settle(selections);
                }
            }
            "cancelSelection" => {
                let selections = self.view.selections.map(|s| Selection::caret(s.head));
                self.view.select(selections);
            }
            "removeSecondaryCursors" => {
                let primary = self.view.selections.primary();
                self.view.select(Selections::single(primary));
            }
            "editor.action.insertCursorAbove" => self.view.add_cursor(&self.document.buffer, -1, tab),
            "editor.action.insertCursorBelow" => self.view.add_cursor(&self.document.buffer, 1, tab),
            "editor.action.insertCursorAtEndOfEachLineSelected" => {
                let buffer = &self.document.buffer;
                let list: Vec<Selection> = self
                    .view
                    .selections
                    .iter()
                    .flat_map(|s| {
                        let (first, last) = (buffer.line_of(s.start()), buffer.position(s.end()));
                        (first..last.line).map(|l| buffer.line_end(l)).chain((last.column > 0).then_some(s.end())).map(Selection::caret).collect::<Vec<_>>()
                    })
                    .collect();
                let last = list.len().saturating_sub(1);
                self.view.select(Selections::new(list, last));
            }
            "editor.action.addSelectionToNextFindMatch" => self.add_next_match(true, false),
            "editor.action.addSelectionToPreviousFindMatch" => self.add_next_match(false, false),
            "editor.action.moveSelectionToNextFindMatch" => self.add_next_match(true, true),
            "editor.action.moveSelectionToPreviousFindMatch" => self.add_next_match(false, true),
            "editor.action.selectHighlights" | "editor.action.changeAll" => self.select_all_matches(),
            "editor.action.smartSelect.expand" => self.expand(),
            "editor.action.smartSelect.shrink" => self.shrink(),
            "editor.action.jumpToBracket" => self.jump_to_bracket(false),
            "editor.action.selectToBracket" => self.jump_to_bracket(true),
            "editor.action.removeBrackets" => self.remove_brackets(),
            "editor.action.setSelectionAnchor" => self.view.mark = Some(self.view.head()),
            "editor.action.selectFromAnchorToCursor" => {
                if let Some(mark) = self.view.mark.take() {
                    let head = self.view.head();
                    self.view.select(Selections::single(Selection::new(mark, head)));
                }
            }
            "editor.action.goToSelectionAnchor" => {
                if let Some(mark) = self.view.mark {
                    self.view.to(mark, false);
                }
            }
            "editor.action.cancelSelectionAnchor" => self.view.mark = None,
            "cursorColumnSelectUp" | "cursorColumnSelectDown" | "cursorColumnSelectLeft" | "cursorColumnSelectRight" | "cursorColumnSelectPageUp" | "cursorColumnSelectPageDown" => {
                self.column_select(command, page)
            }
            "editor.action.deleteLines" => self.delete_lines(),
            "editor.action.moveLinesUpAction" => self.move_lines(false),
            "editor.action.moveLinesDownAction" => self.move_lines(true),
            "editor.action.copyLinesUpAction" => self.copy_lines(false),
            "editor.action.copyLinesDownAction" => self.copy_lines(true),
            "editor.action.duplicateSelection" => self.duplicate_selection(),
            "editor.action.insertLineAfter" => self.insert_line(true),
            "editor.action.insertLineBefore" => self.insert_line(false),
            "editor.action.joinLines" => self.join_lines(),
            "editor.action.transposeLetters" | "editor.action.transpose" => self.transpose(),
            "editor.action.commentLine" => self.line_comment(None),
            "editor.action.addCommentLine" => self.line_comment(Some(true)),
            "editor.action.removeCommentLine" => self.line_comment(Some(false)),
            "editor.action.blockComment" => self.block_comment(),
            "editor.action.transformToUppercase" => self.transform(str::to_uppercase),
            "editor.action.transformToLowercase" => self.transform(str::to_lowercase),
            "editor.action.transformToTitlecase" => self.transform(title_case),
            "editor.action.transformToSnakecase" => self.transform(|t| case_words(t).join("_").to_lowercase()),
            "editor.action.transformToKebabcase" => self.transform(|t| case_words(t).join("-").to_lowercase()),
            "editor.action.transformToCamelcase" => self.transform(|t| camel_case(t, false)),
            "editor.action.transformToPascalcase" => self.transform(|t| camel_case(t, true)),
            "editor.action.sortLinesAscending" => self.change_lines(|mut lines| {
                lines.sort_by_key(|l| (l.to_lowercase(), l.clone()));
                lines
            }),
            "editor.action.sortLinesDescending" => self.change_lines(|mut lines| {
                lines.sort_by_key(|l| std::cmp::Reverse((l.to_lowercase(), l.clone())));
                lines
            }),
            "editor.action.reverseLines" => self.change_lines(|mut lines| {
                lines.reverse();
                lines
            }),
            "editor.action.removeDuplicateLines" => self.change_lines(|lines| {
                let mut seen = std::collections::HashSet::new();
                lines.into_iter().filter(|l| seen.insert(l.clone())).collect()
            }),
            "editor.action.trimTrailingWhitespace" => {
                let buffer = &self.document.buffer;
                let edits = (0..buffer.line_count())
                    .filter_map(|line| {
                        let text = buffer.line(line);
                        let (kept, all) = (text.trim_end_matches([' ', '\t']).chars().count(), text.chars().count());
                        (kept < all).then(|| Edit::delete(buffer.line_start(line) + kept..buffer.line_start(line) + all))
                    })
                    .collect();
                self.edit_all(edits, EditKind::Other);
            }
            "editor.action.indentationToSpaces" | "editor.action.indentationToTabs" => {
                self.document.indent.spaces = command.ends_with("Spaces");
                let buffer = &self.document.buffer;
                let indent = self.document.indent;
                let edits = (0..buffer.line_count())
                    .filter_map(|line| {
                        let text = buffer.line(line);
                        let space = leading_whitespace(&text);
                        let wanted = indent.whitespace(visual_column(space, usize::MAX, tab));
                        let start = buffer.line_start(line);
                        (wanted != space).then(|| Edit::new(start..start + space.chars().count(), wanted))
                    })
                    .collect();
                self.edit_all(edits, EditKind::Other);
            }
            "editor.action.reindentlines" | "editor.action.reindentselectedlines" => self.reindent(command.ends_with("selectedlines")),
            "scrollLineUp" => self.scroll(-height),
            "scrollLineDown" => self.scroll(height),
            "scrollPageUp" => self.scroll(-(self.view.metrics.height - height)),
            "scrollPageDown" => self.scroll(self.view.metrics.height - height),
            "scrollEditorTop" => self.scroll(f32::MIN),
            "scrollEditorBottom" => self.scroll(f32::MAX),
            "editorScroll" => {
                let value = args["value"].as_f64().unwrap_or(1.0) as f32;
                let step = match args["by"].as_str().unwrap_or("wrappedLine") {
                    "page" => self.view.metrics.height,
                    "halfPage" => self.view.metrics.height / 2.0,
                    _ => height,
                };
                self.scroll(if args["to"] == "up" { -step * value } else { step * value });
            }
            "revealLine" => {
                let line = args["lineNumber"].as_u64().map_or(0, |l| l as usize);
                let row = self.view.map.row_of(Position::new(line, 0)) as f32 * height;
                self.view.scroll_y = match args["at"].as_str() {
                    Some("top") => row,
                    Some("bottom") => row + height - self.view.metrics.height,
                    _ => row - self.view.metrics.height / 2.0,
                }
                .clamp(0.0, self.view.max_scroll(self.config));
            }
            "jumpToNextSnippetPlaceholder" => self.next_stop(false),
            "jumpToPrevSnippetPlaceholder" => self.next_stop(true),
            "leaveSnippet" => {
                self.view.snippet = None;
                let selections = self.view.selections.map(|s| Selection::caret(s.head));
                self.view.select(selections);
            }
            _ => return self.fold_command(command),
        }
        // Typing goes on in one undo step; anything else ends it.
        if !matches!(command, "type" | "deleteLeft" | "deleteRight" | "tab") {
            self.document.buffer.break_undo();
        }
        self.view.reveal_folded(&self.document.buffer);
        true
    }

    fn scroll(&mut self, by: f32) {
        self.view.scroll_y = (self.view.scroll_y + by).clamp(0.0, self.view.max_scroll(self.config));
        self.view.reveal = None;
    }

    fn column_select(&mut self, command: &str, page: isize) {
        let tab = self.document.indent.tab;
        let buffer = &self.document.buffer;
        let list: Vec<Selection> = self.view.selections.iter().copied().collect();
        // The corners of the rectangle: the cursor is the primary one's head.
        let primary = self.view.selections.primary();
        let anchor = if primary == list[0] { list[list.len() - 1] } else { list[0] };
        let from = self.view.cell_of(buffer, buffer.position(anchor.anchor), tab);
        let mut to = self.view.cell_of(buffer, buffer.position(primary.head), tab);
        to.1 = primary.goal.unwrap_or(to.1);
        let last = self.view.map.row_count() - 1;
        let step = if command.contains("Page") { page as usize } else { 1 };
        match command {
            c if c.ends_with("Up") => to.0 = to.0.saturating_sub(step),
            c if c.ends_with("Down") => to.0 = (to.0 + step).min(last),
            c if c.ends_with("Left") => to.1 = to.1.saturating_sub(1),
            _ => to.1 += 1,
        }
        self.view.select_block(buffer, from, to, tab);
    }

    /// Indents lines anew by the rules of the language.
    fn reindent(&mut self, selected: bool) {
        let blocks = if selected { self.touched_lines() } else { vec![0..self.document.buffer.line_count()] };
        let language = self.document.config.clone();
        let (Some(increase), Some(decrease)) = (&language.indentation.increase, &language.indentation.decrease) else { return };
        let mut edits = Vec::new();
        for lines in blocks {
            let first = self.line_text(lines.start);
            let mut width = visual_column(leading_whitespace(&first), usize::MAX, self.document.indent.tab);
            let mut before: Option<String> = None;
            for line in lines {
                let text = self.line_text(line);
                if text.trim().is_empty() {
                    continue;
                }
                let size = self.document.indent.size;
                if before.as_ref().is_some_and(|b| increase.matches(b)) {
                    width += size;
                }
                if before.is_some() && decrease.matches(&text) {
                    width = width.saturating_sub(size);
                }
                let space = leading_whitespace(&text);
                let wanted = self.document.indent.whitespace(width);
                if wanted != space {
                    let start = self.document.buffer.line_start(line);
                    edits.push(Edit::new(start..start + space.chars().count(), wanted));
                }
                before = Some(text);
            }
        }
        self.edit_all(edits, EditKind::Other);
    }

    /// Whether the place of the cursor is inside a string or a comment.
    pub fn cursor_kind(&mut self) -> TokenKind {
        let head = self.view.head();
        self.kind_at(head.saturating_sub(1).max(usize::from(head == 0)))
    }
}

/// Every place `wanted` begins at, in bytes; case counts.
pub fn find_all<'t>(text: &'t str, wanted: &'t str) -> impl Iterator<Item = usize> + 't {
    let mut from = 0;
    std::iter::from_fn(move || {
        if wanted.is_empty() {
            return None;
        }
        let at = from + text.get(from..)?.find(wanted)?;
        from = at + wanted.len();
        Some(at)
    })
}

/// The things around a range that selecting more goes through: words, strings, what brackets hold,
/// lines, blocks and the whole text.
fn enclosing_ranges(document: &Document, range: &Range<usize>, separators: &str) -> Vec<Range<usize>> {
    let buffer = &document.buffer;
    let mut out = Vec::new();
    out.extend(words::word_at(buffer, range.start, separators));
    let (first, last) = (buffer.line_of(range.start), buffer.line_of(range.end));
    if first == last {
        // A string, without its quotes and with them.
        let position = buffer.position(range.start);
        if let Some(line) = document.highlighter.line(first) {
            let text = buffer.line(first);
            let byte = text.char_indices().nth(position.column).map_or(text.len(), |(b, _)| b);
            let tokens = &line.tokens;
            let at = tokens.iter().position(|t| byte < t.end).unwrap_or(tokens.len().saturating_sub(1));
            if tokens.get(at).is_some_and(|t| t.kind == TokenKind::String) {
                let mut from = at;
                while from > 0 && tokens[from - 1].kind == TokenKind::String {
                    from -= 1;
                }
                let mut to = at;
                while to + 1 < tokens.len() && tokens[to + 1].kind == TokenKind::String {
                    to += 1;
                }
                let start = if from == 0 { 0 } else { tokens[from - 1].end };
                let chars = |b: usize| buffer.line_start(first) + text[..b.min(text.len())].chars().count();
                let (start, end) = (chars(start), chars(tokens[to].end));
                out.push(start..end);
                if end - start >= 2 {
                    out.push(start + 1..end - 1);
                }
            }
        }
    }
    let mut at = range.clone();
    for _ in 0..64 {
        let Some(((open, open_len), (close, close_len))) = document.highlighter.enclosing(buffer, at.start) else { break };
        if close + close_len >= range.end {
            out.push(open + open_len..close);
            out.push(open..close + close_len);
        }
        at = open..close;
        if open == 0 {
            break;
        }
    }
    let start = buffer.line_start(first);
    let text = buffer.line(first);
    out.push(start + leading_whitespace(&text).chars().count()..buffer.line_end(last));
    out.push(start..if last + 1 < buffer.line_count() { buffer.line_start(last + 1) } else { buffer.len() });
    out.push(0..buffer.len());
    out
}

fn title_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut inside = false;
    for c in text.chars() {
        if c.is_alphanumeric() || c == '\'' {
            if inside { out.extend(c.to_lowercase()) } else { out.extend(c.to_uppercase()) }
            inside = true;
        } else {
            out.push(c);
            inside = false;
        }
    }
    out
}

/// The words of a name in any of the usual styles.
fn case_words(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<String> = Vec::new();
    let mut word = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_alphanumeric() {
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
            continue;
        }
        let previous = i.checked_sub(1).map(|p| chars[p]);
        let begins = c.is_uppercase()
            && previous.is_some_and(|p| p.is_lowercase() || p.is_ascii_digit() || (p.is_uppercase() && chars.get(i + 1).is_some_and(|n| n.is_lowercase())));
        if begins && !word.is_empty() {
            out.push(std::mem::take(&mut word));
        }
        word.push(c);
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

fn camel_case(text: &str, first: bool) -> String {
    case_words(text)
        .into_iter()
        .enumerate()
        .map(|(i, word)| {
            let lower = word.to_lowercase();
            if i == 0 && !first {
                return lower;
            }
            let mut chars = lower.chars();
            chars.next().map(|c| c.to_uppercase().chain(chars).collect::<String>()).unwrap_or_default()
        })
        .collect()
}

/// The width of text in cells, for drawing.
pub fn cells(text: &str, tab: usize) -> usize {
    text.chars().fold(0, |at, c| at + char_width(c, at, tab))
}

#[cfg(test)]
pub mod tests {
    use super::super::document::sample;
    use super::*;

    #[derive(Default)]
    pub struct Memory(pub Copied);

    impl Clipboard for Memory {
        fn read(&mut self) -> Copied {
            self.0.clone()
        }
        fn write(&mut self, copied: Copied) {
            self.0 = copied;
        }
    }

    /// Reads a text in which `|` marks cursors and `^` the other end of selections before them.
    fn marked(text: &str) -> (String, Selections) {
        let mut out = String::new();
        let mut list = Vec::new();
        let mut anchor = None;
        let mut at = 0;
        for c in text.chars() {
            match c {
                '|' => list.push(Selection::new(anchor.take().unwrap_or(at), at)),
                '^' => anchor = Some(at),
                _ => {
                    out.push(c);
                    at += 1;
                }
            }
        }
        (out, Selections::new(list, 0))
    }

    fn mark(text: &str, selections: &Selections) -> String {
        let mut marks: Vec<(usize, char)> = selections.iter().flat_map(|s| if s.is_empty() { vec![(s.head, '|')] } else { vec![(s.anchor, '^'), (s.head, '|')] }).collect();
        marks.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        let mut out: Vec<char> = text.chars().collect();
        marks.into_iter().for_each(|(at, c)| out.insert(at, c));
        out.into_iter().collect()
    }

    struct Bench {
        document: Document,
        view: View,
        config: Config,
        clipboard: Memory,
    }

    impl Bench {
        fn new(language: &str, text: &str) -> Bench {
            let (text, selections) = marked(text);
            let mut document = sample(&text, language);
            let config = Config::default();
            // The samples are too short to guess from.
            document.indent = crate::text::Indent { spaces: config.bool_for("editor.insertSpaces", language), ..Default::default() };
            let mut view = View::new(document.id);
            view.selections = selections;
            Bench { document, view, config, clipboard: Memory::default() }
        }

        fn run(&mut self, commands: &[&str]) -> &mut Self {
            for command in commands {
                let mut editor = Editor { view: &mut self.view, document: &mut self.document, config: &self.config, clipboard: &mut self.clipboard };
                if let Some(text) = command.strip_prefix("type ") {
                    text.chars().for_each(|c| editor.type_text(&c.to_string()));
                } else {
                    assert!(editor.run(command, &Value::Null), "unknown command {command}");
                }
            }
            self
        }

        fn text(&self) -> String {
            mark(&self.document.buffer.plain(), &self.view.selections)
        }
    }

    fn check(language: &str, before: &str, commands: &[&str], after: &str) {
        let mut bench = Bench::new(language, before);
        bench.run(commands);
        assert_eq!(bench.text(), after, "{commands:?} on {before:?}");
    }

    #[test]
    fn brackets_and_quotes_close_themselves() {
        check("rust", "|", &["type foo("], "foo(|)");
        check("rust", "|", &["type foo()"], "foo()|");
        check("rust", "|", &["type (", "deleteLeft"], "|");
        check("rust", "|x", &["type ("], "(|x");
        check("rust", "|", &["type \"a\";"], "\"a\";|");
        check("typescript", "don|", &["type 't"], "don't|");
        check("typescript", "// |", &["type '"], "// '|");
        check("typescript", "let a = \"x|\"", &["type ("], "let a = \"x(|\"");
        check("typescript", "let a = \"x| y\"", &["type ("], "let a = \"x(|) y\"");
        check("typescript", "f(^abc|)", &["type \""], "f(\"^abc|\")");
        check("rust", "a|\nb|", &["type ["], "a[|]\nb[|]");
        check("typescript", "^\"|x", &["type '"], "'|x");
    }

    #[test]
    fn enter_indents_as_the_language_wants() {
        check("rust", "fn main() {|}", &["type \n"], "fn main() {\n    |\n}");
        check("rust", "fn main() {|", &["type \nx;\n}"], "fn main() {\n    x;\n}|");
        check("rust", "    let a = 1;|", &["type \n"], "    let a = 1;\n    |");
        check("rust", "    // note|", &["type \n"], "    // note\n    |");
        check("rust", "    // note| more", &["type \n"], "    // note\n    // | more");
        check("typescript", "/**|", &["type \n"], "/**\n * |");
        check("typescript", "/** a\n * b|", &["type \n"], "/** a\n * b\n * |");
        check("typescript", "    if (a)|", &["type \nb();\n"], "    if (a)\n        b();\n    |");
        check("python", "def f(x):|", &["type \nreturn 1"], "def f(x):\n    return 1|");
        check("go", "func f() {|}", &["type \n"], "func f() {\n\t|\n}");
        check("rust", "a {\n    |", &["type \n\n"], "a {\n\n\n    |");
        check("html", "<div>|</div>", &["type \n"], "<div>\n    |\n</div>");
        check("json", "{ \"a\": [|] }", &["type \n"], "{ \"a\": [\n    |\n] }");
    }

    #[test]
    fn a_closing_bracket_goes_under_its_opening_one() {
        check("rust", "fn a() {\n    if x {\n        y\n        |", &["type }"], "fn a() {\n    if x {\n        y\n    }|");
        check("typescript", "f({\n    a,\n    |", &["type }"], "f({\n    a,\n}|");
    }

    #[test]
    fn tab_and_backspace_keep_to_the_stops() {
        check("rust", "|", &["tab"], "    |");
        check("rust", "ab|", &["tab"], "ab  |");
        check("rust", "        |x", &["deleteLeft"], "    |x");
        check("rust", "      |x", &["deleteLeft"], "    |x");
        check("rust", "^a\nb|", &["tab"], "^    a\n    b|");
        check("rust", "    ^a\n        b|\nc", &["outdent"], "^a\n    b|\nc");
        check("rust", "fn a() {\n|", &["tab"], "fn a() {\n    |");
        check("rust", "a\n|b", &["deleteLeft"], "a|b");
        check("plaintext", "e\u{301}|", &["deleteLeft"], "|");
    }

    #[test]
    fn lines_move_copy_and_go() {
        check("rust", "a\nb|\nc", &["editor.action.moveLinesUpAction"], "b|\na\nc");
        check("rust", "a\nb|\nc", &["editor.action.moveLinesDownAction"], "a\nc\nb|");
        check("rust", "|a\nb", &["editor.action.moveLinesUpAction"], "|a\nb");
        check("rust", "a|\nb", &["editor.action.copyLinesDownAction"], "a\na|\nb");
        check("rust", "a|\nb", &["editor.action.copyLinesUpAction"], "a|\na\nb");
        check("rust", "a\nb|b\nc", &["editor.action.deleteLines"], "a\nc|");
        check("rust", "a\nb|", &["editor.action.deleteLines"], "a|");
        check("rust", "^a\nb|\nc", &["editor.action.deleteLines"], "c|");
        check("rust", "    a|b", &["editor.action.insertLineAfter"], "    ab\n    |");
        check("rust", "a\n    b|", &["editor.action.insertLineBefore"], "a\n|\n    b");
        check("rust", "a|\n   b\nc", &["editor.action.joinLines"], "a| b\nc");
        check("rust", "^c\na\nb|", &["editor.action.sortLinesAscending"], "^a\nb\nc|");
        check("rust", "ab|cd", &["editor.action.transposeLetters"], "acb|d");
    }

    #[test]
    fn comments_toggle() {
        check("rust", "a|", &["editor.action.commentLine"], "// a|");
        check("rust", "    // a|", &["editor.action.commentLine"], "    a|");
        check("rust", "^    a\n        b\n\n    c|", &["editor.action.commentLine"], "^    // a\n    //     b\n\n    // c|");
        check("rust", "^// a\n// b|", &["editor.action.commentLine"], "^a\nb|");
        check("rust", "^// a\nb|", &["editor.action.commentLine"], "^// // a\n// b|");
        check("rust", "|", &["editor.action.commentLine"], "// |");
        check("css", "  a|", &["editor.action.commentLine"], "  /* a| */");
        check("rust", "x ^y| z", &["editor.action.blockComment"], "x /* ^y| */ z");
        check("rust", "x /* ^y| */ z", &["editor.action.blockComment"], "x ^y| z");
        check("rust", "a |", &["editor.action.blockComment"], "a /* | */");
    }

    #[test]
    fn the_clipboard_knows_lines_from_pieces() {
        check("rust", "a|\nb", &["editor.action.clipboardCopyAction", "cursorDown", "editor.action.clipboardPasteAction"], "a\na\nb|");
        check("rust", "a|\nb", &["editor.action.clipboardCutAction"], "b|");
        check("rust", "^ab| c", &["editor.action.clipboardCopyAction", "cursorEnd", "editor.action.clipboardPasteAction"], "ab cab|");
        check(
            "rust",
            "^a|\n^b|",
            &["editor.action.clipboardCopyAction", "cursorEnd", "editor.action.clipboardPasteAction"],
            "aa|\nbb|",
        );
    }

    #[test]
    fn cursors_multiply() {
        check("rust", "a|b\nab\nab", &["editor.action.insertCursorBelow", "editor.action.insertCursorBelow", "type x"], "ax|b\nax|b\nax|b");
        check("rust", "fo|o foo food", &["editor.action.addSelectionToNextFindMatch"], "^foo| foo food");
        check(
            "rust",
            "fo|o foo food",
            &["editor.action.addSelectionToNextFindMatch", "editor.action.addSelectionToNextFindMatch", "type b"],
            "b| b| food",
        );
        check("rust", "^foo| foo", &["editor.action.selectHighlights"], "^foo| ^foo|");
        check("rust", "^a\nb\nc|", &["editor.action.insertCursorAtEndOfEachLineSelected"], "a|\nb|\nc|");
        check("rust", "a|b\nab", &["editor.action.insertCursorBelow", "removeSecondaryCursors"], "ab\na|b");
    }

    #[test]
    fn selections_grow_and_shrink() {
        let mut bench = Bench::new("rust", "fn a() {\n    call(one, t|wo);\n}\n");
        let mut seen = Vec::new();
        for _ in 0..5 {
            bench.run(&["editor.action.smartSelect.expand"]);
            seen.push(bench.document.buffer.slice(bench.view.selections.primary().range()));
        }
        assert_eq!(seen[..4], ["two", "one, two", "(one, two)", "call(one, two);"]);
        bench.run(&["editor.action.smartSelect.shrink", "editor.action.smartSelect.shrink"]);
        assert_eq!(bench.document.buffer.slice(bench.view.selections.primary().range()), "(one, two)");
    }

    #[test]
    fn brackets_are_jumped_between() {
        check("rust", "f|(a[1])", &["editor.action.jumpToBracket"], "f(a[1]|)");
        check("rust", "f(a[1]|)", &["editor.action.jumpToBracket"], "f|(a[1])");
        check("rust", "f(a|[1])", &["editor.action.selectToBracket"], "f(a^[1]|)");
    }

    #[test]
    fn names_change_their_style() {
        check("rust", "someName|", &["editor.action.transformToSnakecase"], "some_nam|e");
        check("rust", "^some_long name|", &["editor.action.transformToCamelcase"], "^someLongName|");
        check("rust", "^HTTPServer|", &["editor.action.transformToKebabcase"], "^http-server|");
        check("rust", "^hello wide world|", &["editor.action.transformToTitlecase"], "^Hello Wide World|");
    }

    #[test]
    fn the_cursor_keeps_its_column_through_short_lines() {
        check("rust", "abcdef|\nx\nabcdef", &["cursorDown", "cursorDown"], "abcdef\nx\nabcdef|");
        check("rust", "    ab|c", &["cursorHome"], "    |abc");
        check("rust", "    |abc", &["cursorHome"], "|    abc");
        check("rust", "^abc|", &["cursorLeft"], "|abc");
        check("rust", "^abc| d", &["cursorRight"], "abc| d");
        check("rust", "ab|c", &["cursorBottomSelect"], "ab^c|");
        check("rust", "a|\nb", &["cursorUp"], "|a\nb");
        check("rust", "a\nb|c", &["cursorDown"], "a\nbc|");
    }

    #[test]
    fn folding_hides_and_shows() {
        let mut bench = Bench::new("rust", "fn a() {\n    x|\n}\nfn b() {\n    y\n}\n");
        bench.run(&["editor.fold"]);
        assert_eq!(bench.document.buffer.line_of(bench.view.head()), 0, "the cursor leaves what is hidden");
        assert!(bench.view.folded.is_hidden(1));
        bench.run(&["cursorDown"]);
        assert_eq!(bench.document.buffer.line_of(bench.view.head()), 2);
        bench.run(&["editor.foldAll"]);
        assert_eq!(bench.view.folded.iter().count(), 2);
        bench.run(&["editor.unfoldAll"]);
        assert!(bench.view.folded.is_empty());
    }

    #[test]
    fn snippets_are_filled_in_stop_by_stop() {
        let mut bench = Bench::new("typescript", "  for|");
        let mut editor = Editor { view: &mut bench.view, document: &mut bench.document, config: &bench.config, clipboard: &mut bench.clipboard };
        editor.insert_snippet("for (const ${1:x} of ${2:list}) {\n\t$0\n}", 3, &|_| None);
        assert_eq!(bench.text(), "  for (const ^x| of list) {\n      \n  }");
        bench.run(&["type item", "jumpToNextSnippetPlaceholder"]);
        assert_eq!(bench.text(), "  for (const item of ^list|) {\n      \n  }");
        bench.run(&["jumpToNextSnippetPlaceholder", "type y"]);
        assert_eq!(bench.text(), "  for (const item of list) {\n      y|\n  }");
        assert!(bench.view.snippet.is_none());
    }

    #[test]
    fn undo_brings_back_the_selection() {
        check("rust", "^abc| d", &["type x", "undo"], "^abc| d");
        check("rust", "a|", &["type b", "undo", "redo"], "ab|");
    }

    #[test]
    fn read_only_documents_do_not_change() {
        let mut bench = Bench::new("rust", "a|b");
        bench.document.read_only = true;
        bench.run(&["type x", "deleteLeft", "editor.action.deleteLines"]);
        assert_eq!(bench.document.buffer.plain(), "ab");
    }
}
