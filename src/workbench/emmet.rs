//! Emmet and tags in the editor: what an abbreviation offers, closing tags while typing, and the
//! commands that work on elements.

use std::ops::Range;

use super::App;
use super::suggest::Suggestion;
use crate::editor::emmet::{self, Syntax};
use crate::editor::markup::{self, Dialect, TagKind};
use crate::text::{Edit, EditKind, Selection, Selections};

/// An abbreviation before the cursor.
pub struct Here {
    pub from: usize,
    pub abbreviation: String,
    pub expanded: String,
    syntax: Syntax,
}

impl App {
    /// The abbreviation that ends at the cursor, if there is one worth to be offered.
    pub fn emmet_here(&mut self, any: bool) -> Option<Here> {
        let include = self.config.get("emmet.includeLanguages").clone();
        let exclude = self.config.get("emmet.excludeLanguages").clone();
        let (view, document) = self.active_mut()?;
        if document.read_only || view.selections.len() > 1 || !view.selections.all_empty() {
            return None;
        }
        let head = view.head();
        let language = document.language.clone();
        if exclude.as_array().is_some_and(|e| e.iter().any(|l| l == language.as_str())) {
            return None;
        }
        let mut syntax = Syntax::of(include[&language].as_str().unwrap_or(&language))?;
        let position = document.buffer.position(head);
        document.highlight(position.line + 1, std::time::Duration::from_millis(20));
        let scopes = document.highlighter.scopes_at(&document.buffer, position.line, position.column.saturating_sub(1));
        let within = |name: &str| scopes.iter().any(|s| s.starts_with(name));
        if within("comment") {
            return None;
        }
        // Style sheets and scripts in a page follow rules of their own.
        if syntax == Syntax::Html {
            if within("source.css") {
                syntax = Syntax::Css;
            } else if within("source.js") || within("source.ts") {
                return None;
            }
        }
        let line: String = document.buffer.line(position.line).chars().take(position.column).collect();
        if !syntax.is_style() {
            let from = document.buffer.line_start(position.line.saturating_sub(20)).max(head.saturating_sub(500));
            if in_tag(&document.buffer.slice(from..head)) || within("string") && syntax == Syntax::Jsx {
                return None;
            }
        }
        let (start, abbreviation) = emmet::extract(&line, syntax.is_style())?;
        if syntax.is_style() && !style_place(&line, start) {
            return None;
        }
        if !any && !emmet::is_worth(&abbreviation, syntax) {
            return None;
        }
        let expanded = emmet::expand(&abbreviation, syntax, None).filter(|e| !e.is_empty() && *e != abbreviation)?;
        Some(Here { from: document.buffer.line_start(position.line) + start, abbreviation, expanded, syntax })
    }

    /// The abbreviation as something to choose from the list.
    pub fn emmet_item(&mut self) -> Option<Suggestion> {
        if self.config.str("emmet.showExpandedAbbreviation") == "never" {
            return None;
        }
        let here = self.emmet_here(false)?;
        let preview = crate::editor::snippet::expand(&here.expanded, &|_| None).text;
        let language = if here.syntax.is_style() { "css" } else { "html" };
        let label = if here.syntax.is_style() { preview.lines().next().unwrap_or_default().to_string() } else { here.abbreviation.clone() };
        let documentation = format!("```{language}\n{}\n```", emmet_preview(&here.expanded));
        Some(Suggestion::emmet(label, here.abbreviation, here.expanded, here.from, documentation))
    }

    pub fn emmet_command(&mut self, id: &str) -> bool {
        let Some(name) = id.strip_prefix("editor.emmet.action.") else { return false };
        match name {
            "expandAbbreviation" => {
                let Some(here) = self.emmet_here(true) else {
                    self.run("tab");
                    return true;
                };
                self.edit(|editor| {
                    let before = editor.view.head() - here.from;
                    editor.insert_snippet(&here.expanded, before, &|_| None);
                });
            }
            "wrapWithAbbreviation" => self.prompt("Enter Abbreviation", "", |_, _| None, |app, text| app.wrap(text)),
            "balanceOut" | "balanceIn" | "matchTag" | "removeTag" | "updateTag" | "splitJoinTag" | "mergeLines" => self.tag_command(name),
            _ => {
                let steps = [("ByOneTenth", 0.1), ("ByOne", 1.0), ("ByTen", 10.0)];
                let step = steps.into_iter().find(|(end, _)| name.ends_with(end)).map(|(_, s)| s);
                match (step, name.starts_with("incrementNumber"), name.starts_with("decrementNumber")) {
                    (Some(step), true, _) => self.change_number(step),
                    (Some(step), _, true) => self.change_number(-step),
                    _ => return false,
                }
            }
        }
        true
    }

    /// Puts elements around what is selected, or around the line.
    fn wrap(&mut self, abbreviation: &str) {
        let Some((view, document)) = self.active() else { return };
        let syntax = Syntax::of(&document.language).filter(|s| !s.is_style()).unwrap_or(Syntax::Html);
        let selection = view.selections.primary();
        let range = if selection.is_empty() {
            let line = document.buffer.line_of(selection.head);
            let text = document.buffer.line(line);
            let space = crate::text::leading_whitespace(&text).chars().count();
            document.buffer.line_start(line) + space..document.buffer.line_end(line)
        } else {
            selection.range()
        };
        let text = document.buffer.slice(range.clone());
        // Further lines lose the indentation they share, for they get another.
        let shared = text.lines().skip(1).filter(|l| !l.trim().is_empty()).map(|l| crate::text::leading_whitespace(l).len()).min().unwrap_or(0);
        let text: Vec<&str> = text.lines().enumerate().map(|(i, l)| if i == 0 { l } else { l.get(shared..).unwrap_or("") }).collect();
        match emmet::expand(abbreviation, syntax, Some(&text.join("\n"))) {
            Some(expanded) => {
                self.edit(|editor| {
                    editor.view.select(Selections::single(Selection::new(range.start, range.end)));
                    editor.insert_snippet(&expanded, 0, &|_| None);
                });
            }
            None => self.inform(&format!("'{abbreviation}' is not a valid abbreviation.")),
        }
    }

    /// A tag was finished, or a closing one begun: writes the rest.
    pub fn close_tag(&mut self, typed: char) {
        let Some((view, document)) = self.active() else { return };
        let Some(dialect) = Dialect::of(&document.language) else { return };
        let setting = match dialect {
            Dialect::Jsx if document.language.starts_with("type") => "typescript.autoClosingTags",
            Dialect::Jsx => "javascript.autoClosingTags",
            _ => "html.autoClosingTags",
        };
        let head = view.head();
        if view.selections.len() > 1 || !self.config.bool(setting) || document.buffer.len() > 2 << 20 {
            return;
        }
        let position = document.buffer.position(head);
        let kind = document.highlighter.kind_at(&document.buffer, position.line, position.column.saturating_sub(1));
        if kind == crate::lang::tokenizer::TokenKind::Comment {
            return;
        }
        let text = document.buffer.plain();
        let (rest, stay) = match typed {
            '>' => (markup::closing_after(&text, head, dialect), true),
            '/' if document.buffer.char_before(head.saturating_sub(1)) == Some('<') && document.buffer.char_at(head) != Some('>') => {
                (markup::open_at(&text, head - 2, dialect).map(|name| format!("{name}>")), false)
            }
            _ => (None, false),
        };
        let Some(rest) = rest else { return };
        self.edit(|editor| {
            let length = rest.chars().count();
            editor.edit_with(vec![Edit::insert(head, rest)], EditKind::Typing);
            editor.view.selections = Selections::single(Selection::caret(if stay { head } else { head + length }));
        });
    }

    fn tag_command(&mut self, name: &str) {
        let Some((view, document)) = self.active() else { return };
        let Some(dialect) = Dialect::of(&document.language).or(Some(Dialect::Html)) else { return };
        let selection = view.selections.primary();
        let text = document.buffer.plain().to_string();
        let around = markup::around(&text, selection.head, dialect);
        let select = |app: &mut App, range: Range<usize>| {
            if let Some((view, _)) = app.active_mut() {
                view.select(Selections::single(Selection::new(range.start, range.end)));
            }
        };
        match name {
            "balanceOut" => {
                // First what is inside of an element, then the element itself.
                let inner = around.iter().flat_map(|(open, close)| [open.range.end..close.range.start.max(open.range.end), open.range.start..close.range.end]);
                let own = selection.range();
                let next = inner.filter(|r| r.start <= own.start && own.end <= r.end).find(|r| r.len() > own.len());
                if let Some(range) = next {
                    select(self, range);
                }
            }
            "balanceIn" => {
                let own = selection.range();
                let tags = markup::tags(&text, dialect);
                let pairs = markup::pairs(&tags, dialect);
                let inside = pairs.into_iter().filter_map(|(open, close)| Some((tags[open].clone(), tags[close?].clone())));
                let ranges = inside.flat_map(|(open, close)| [open.range.start..close.range.end, open.range.end..close.range.start.max(open.range.end)]);
                if let Some(range) = ranges.filter(|r| own.start <= r.start && r.end <= own.end && r.len() < own.len()).max_by_key(|r| r.len()) {
                    select(self, range);
                }
            }
            "matchTag" => {
                if let Some((open, close)) = around.first() {
                    let to = if open.range.contains(&selection.head) { close.range.start + 2 } else { open.range.start + 1 };
                    select(self, to..to);
                }
            }
            "removeTag" => {
                if let Some((open, close)) = around.first().cloned() {
                    self.edit(|editor| editor.edit_with(if open == close { vec![Edit::delete(open.range)] } else { vec![Edit::delete(open.range), Edit::delete(close.range)] }, EditKind::Other));
                }
            }
            "updateTag" => {
                let Some((open, close)) = around.first().cloned() else { return };
                self.prompt("Enter Tag", &open.name.clone(), |_, text| text.trim().is_empty().then(|| "Please enter a name.".into()), move |app, text| {
                    let mut edits = vec![Edit::new(open.name_range(), text.trim())];
                    if close != open {
                        edits.push(Edit::new(close.name_range(), text.trim()));
                    }
                    app.edit(|editor| editor.edit_with(edits, EditKind::Other));
                });
            }
            "splitJoinTag" => {
                let Some((open, close)) = around.first().cloned() else { return };
                let edits = if open == close && open.kind == TagKind::Empty {
                    let from = open.range.end - 1;
                    let slash = text.chars().nth(from - 1) == Some('/');
                    vec![Edit::new(from - usize::from(slash)..open.range.end, format!("></{}>", open.name))]
                } else {
                    vec![Edit::new(open.range.end - 1..close.range.end, "/>")]
                };
                self.edit(|editor| editor.edit_with(edits, EditKind::Other));
            }
            "mergeLines" => {
                let range = if selection.is_empty() { around.first().map(|(open, close)| open.range.start..close.range.end) } else { Some(selection.range()) };
                if let Some(range) = range {
                    let joined: String = document.buffer.slice(range.clone()).lines().map(str::trim).collect();
                    self.edit(|editor| editor.edit_with(vec![Edit::new(range, joined)], EditKind::Other));
                }
            }
            _ => {}
        }
    }

    /// Adds to the numbers at the cursors.
    fn change_number(&mut self, by: f64) {
        let Some((view, document)) = self.active() else { return };
        let buffer = &document.buffer;
        let part = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit() || c == '.');
        let mut edits = Vec::new();
        for selection in view.selections.iter() {
            let (mut from, mut to) = (selection.head, selection.head);
            while part(buffer.char_before(from)) {
                from -= 1;
            }
            if buffer.char_before(from) == Some('-') {
                from -= 1;
            }
            while part(buffer.char_at(to)) {
                to += 1;
            }
            let text = buffer.slice(from..to);
            let Ok(number) = text.parse::<f64>() else { continue };
            // No more places than there are, or are added.
            let places = text.split_once('.').map_or(0, |(_, p)| p.len()).max(usize::from(by.fract() != 0.0));
            let mut new = format!("{:.places$}", number + by);
            if new.contains('.') {
                new.truncate(new.trim_end_matches('0').trim_end_matches('.').len());
            }
            if !edits.iter().any(|e: &Edit| e.range.start == from) {
                edits.push(Edit::new(from..to, if new == "-0" { "0".into() } else { new }));
            }
        }
        if !edits.is_empty() {
            self.edit(|editor| editor.edit_with(edits, EditKind::Other));
        }
    }
}

/// Whether the end of a text is inside of a tag, such as after `<div `.
fn in_tag(before: &str) -> bool {
    let chars: Vec<char> = before.chars().collect();
    let mut space = false;
    let mut at = chars.len();
    if chars.last() == Some(&'<') {
        return true;
    }
    while at > 0 {
        at -= 1;
        let c = chars[at];
        if !space && c.is_whitespace() {
            space = true;
            continue;
        }
        match c {
            '>' if at > 0 && chars[at - 1] == '=' => {}
            '>' => return false,
            '<' => return space || chars.get(at + 1).is_some_and(|c| c.is_alphabetic() || *c == '/'),
            _ => {}
        }
    }
    false
}

/// Whether a style sheet can have a property where an abbreviation begins: not in a value, and not
/// where a selector is.
fn style_place(line: &str, start: usize) -> bool {
    let before: String = line.chars().take(start).collect();
    let statement = before.rsplit([';', '{', '}']).next().unwrap_or("");
    statement.trim().is_empty()
}

/// An expansion with a bar for each tab stop, as it shows beside the list.
fn emmet_preview(snippet: &str) -> String {
    let mut out = String::new();
    let mut rest = snippet;
    while let Some(at) = rest.find("${") {
        out.push_str(&rest[..at]);
        let Some(end) = rest[at..].find('}') else { break };
        let inside = &rest[at + 2..at + end];
        out.push_str(inside.split_once(':').map_or("|", |(_, name)| name));
        rest = &rest[at + end + 1..];
    }
    (out + rest).replace("\\$", "$").replace("\\\\", "\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_expands_inside_of_a_tag() {
        assert!(in_tag("<div cl") && in_tag("<di") && in_tag("a <") && in_tag("</di"));
        assert!(!in_tag("<div>ul>li") && !in_tag("p") && !in_tag("x => (div") && !in_tag("<b>a</b> div"));
    }

    #[test]
    fn styles_expand_where_a_property_can_stand() {
        assert!(style_place("  m10", 2) && style_place("a { m10", 4) && style_place("color: red; m10", 12));
        assert!(!style_place("color: m10", 7));
    }
}
