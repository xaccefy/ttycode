//! Snippets: text with places to fill in, `${1:like this}`.

use std::ops::Range;

use crate::text::Change;
use crate::text::selection::shift;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Text(String),
    /// A place to stop at, with what it holds to begin with, or the choices for it.
    Stop { number: usize, inside: Vec<Part>, choices: Vec<String> },
    Variable { name: String, inside: Vec<Part>, transform: Option<Transform> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Transform {
    pattern: String,
    format: String,
    flags: String,
}

/// A place in the text a snippet became.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stop {
    pub number: usize,
    /// Characters from the start of the snippet.
    pub range: Range<usize>,
    pub choices: Vec<String>,
}

/// A snippet with its variables filled in, ready to insert.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Expanded {
    pub text: String,
    pub stops: Vec<Stop>,
}

struct Parser<'a> {
    source: &'a [char],
    at: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.source.get(self.at).copied()
    }

    fn eat(&mut self, c: char) -> bool {
        let found = self.peek() == Some(c);
        self.at += usize::from(found);
        found
    }

    /// Reads up to one of `until`, which is left standing.
    fn parts(&mut self, until: &[char]) -> Vec<Part> {
        let mut out: Vec<Part> = Vec::new();
        let mut text = String::new();
        while let Some(c) = self.peek() {
            if until.contains(&c) {
                break;
            }
            self.at += 1;
            if c == '\\' {
                match self.peek() {
                    Some(next) if "$}\\,|".contains(next) => {
                        text.push(next);
                        self.at += 1;
                    }
                    _ => text.push('\\'),
                }
                continue;
            }
            if c == '$' {
                let from = self.at;
                if let Some(part) = self.dollar() {
                    if !text.is_empty() {
                        out.push(Part::Text(std::mem::take(&mut text)));
                    }
                    out.push(part);
                    continue;
                }
                self.at = from;
            }
            text.push(c);
        }
        if !text.is_empty() {
            out.push(Part::Text(text));
        }
        out
    }

    fn word(&mut self, fits: impl Fn(char) -> bool) -> String {
        let from = self.at;
        while self.peek().is_some_and(&fits) {
            self.at += 1;
        }
        self.source[from..self.at].iter().collect()
    }

    fn dollar(&mut self) -> Option<Part> {
        let braced = self.eat('{');
        let digits = self.word(|c| c.is_ascii_digit());
        if !digits.is_empty() {
            let number = digits.parse().ok()?;
            let mut stop = Part::Stop { number, inside: Vec::new(), choices: Vec::new() };
            if braced {
                if self.eat(':') {
                    stop = Part::Stop { number, inside: self.parts(&['}']), choices: Vec::new() };
                } else if self.eat('|') {
                    let mut choices = Vec::new();
                    loop {
                        let mut choice = String::new();
                        while let Some(c) = self.peek().filter(|c| !matches!(c, ',' | '|')) {
                            self.at += 1;
                            choice.push(if c == '\\' { self.peek().inspect(|_| self.at += 1)? } else { c });
                        }
                        choices.push(choice);
                        if !self.eat(',') {
                            break;
                        }
                    }
                    if !self.eat('|') {
                        return None;
                    }
                    stop = Part::Stop { number, inside: vec![Part::Text(choices.first()?.clone())], choices };
                } else if self.eat('/') {
                    // The text of another stop, changed: shown as it is.
                    self.transform()?;
                }
                if !self.eat('}') {
                    return None;
                }
            }
            return Some(stop);
        }
        let name = self.word(|c| c.is_ascii_alphanumeric() || c == '_');
        if name.is_empty() {
            return None;
        }
        let (mut inside, mut transform) = (Vec::new(), None);
        if braced {
            if self.eat(':') {
                inside = self.parts(&['}']);
            } else if self.eat('/') {
                transform = Some(self.transform()?);
            }
            if !self.eat('}') {
                return None;
            }
        }
        Some(Part::Variable { name, inside, transform })
    }

    /// `pattern/format/flags`, after the first slash.
    fn transform(&mut self) -> Option<Transform> {
        let mut field = |last: bool| -> Option<String> {
            let mut out = String::new();
            let mut depth = 0;
            loop {
                let c = self.peek()?;
                if c == '}' && last && depth == 0 {
                    return Some(out);
                }
                self.at += 1;
                match c {
                    '/' if depth == 0 => return Some(out),
                    '\\' => {
                        let next = self.peek()?;
                        self.at += 1;
                        if next != '/' {
                            out.push('\\');
                        }
                        out.push(next);
                    }
                    '{' => {
                        depth += 1;
                        out.push(c);
                    }
                    '}' => {
                        depth -= 1;
                        out.push(c);
                    }
                    _ => out.push(c),
                }
            }
        };
        let pattern = field(false)?;
        let format = field(false)?;
        let flags = field(true)?;
        Some(Transform { pattern, format, flags })
    }
}

impl Transform {
    fn apply(&self, text: &str) -> String {
        let Some(pattern) = crate::lang::config::Pattern::new(&self.pattern, self.flags.contains('i')) else { return text.to_string() };
        let mut out = String::new();
        let mut rest = text;
        while let Some(captures) = pattern.captures(rest) {
            let Some((from, to)) = captures[0] else { break };
            out.push_str(&rest[..from]);
            let group = |n: usize| captures.get(n).copied().flatten().map(|(a, b)| &rest[a..b]);
            out.push_str(&self.replacement(&group));
            let step = if to > from { to } else { to + rest[to..].chars().next().map_or(1, char::len_utf8) };
            if to == from {
                out.push_str(rest.get(to..step).unwrap_or(""));
            }
            rest = rest.get(step..).unwrap_or("");
            if !self.flags.contains('g') || rest.is_empty() {
                break;
            }
        }
        out + rest
    }

    fn replacement<'t>(&self, group: &dyn Fn(usize) -> Option<&'t str>) -> String {
        let chars: Vec<char> = self.format.chars().collect();
        let mut out = String::new();
        let mut at = 0;
        while at < chars.len() {
            if chars[at] != '$' {
                out.push(chars[at]);
                at += 1;
                continue;
            }
            let braced = chars.get(at + 1) == Some(&'{');
            let from = at + 1 + usize::from(braced);
            let digits: String = chars[from.min(chars.len())..].iter().take_while(|c| c.is_ascii_digit()).collect();
            let Ok(number) = digits.parse::<usize>() else {
                out.push('$');
                at += 1;
                continue;
            };
            let text = group(number);
            at = from + digits.len();
            if !braced {
                out.push_str(text.unwrap_or(""));
                continue;
            }
            let end = chars[at..].iter().position(|c| *c == '}').map_or(chars.len(), |n| at + n);
            let command: String = chars[at..end].iter().collect();
            at = end + 1;
            let words = |text: &str| -> Vec<String> {
                text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect()
            };
            let capital = |word: &str| -> String {
                let mut chars = word.chars();
                chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
            };
            match command.strip_prefix(':').unwrap_or("") {
                "" => out.push_str(text.unwrap_or("")),
                "/upcase" => out.push_str(&text.unwrap_or("").to_uppercase()),
                "/downcase" => out.push_str(&text.unwrap_or("").to_lowercase()),
                "/capitalize" => out.push_str(&capital(text.unwrap_or(""))),
                "/pascalcase" => out.extend(words(text.unwrap_or("")).iter().map(|w| capital(w))),
                "/camelcase" => out.extend(words(text.unwrap_or("")).iter().enumerate().map(|(i, w)| if i == 0 { w.to_lowercase() } else { capital(w) })),
                other => {
                    if let Some(then) = other.strip_prefix('+') {
                        out.push_str(if text.is_some_and(|t| !t.is_empty()) { then } else { "" });
                    } else if let Some(choice) = other.strip_prefix('?') {
                        let (then, or) = choice.split_once(':').unwrap_or((choice, ""));
                        out.push_str(if text.is_some_and(|t| !t.is_empty()) { then } else { or });
                    } else {
                        let or = other.strip_prefix('-').unwrap_or(other);
                        out.push_str(text.filter(|t| !t.is_empty()).unwrap_or(or));
                    }
                }
            }
        }
        out
    }
}

/// Reads a snippet and fills in its variables. `None` for a variable nobody knows keeps its name,
/// an empty text takes its default.
pub fn expand(source: &str, variable: &dyn Fn(&str) -> Option<String>) -> Expanded {
    let chars: Vec<char> = source.chars().collect();
    let parts = Parser { source: &chars, at: 0 }.parts(&[]);
    // What a stop holds is shown wherever its number comes up again.
    let mut held: Vec<(usize, Vec<Part>)> = Vec::new();
    fn collect(parts: &[Part], held: &mut Vec<(usize, Vec<Part>)>) {
        for part in parts {
            if let Part::Stop { inside, .. } | Part::Variable { inside, .. } = part {
                collect(inside, held);
            }
            if let Part::Stop { number, inside, .. } = part
                && !inside.is_empty()
                && !held.iter().any(|(n, _)| n == number)
            {
                held.push((*number, inside.clone()));
            }
        }
    }
    collect(&parts, &mut held);
    let mut out = Expanded::default();
    write(&parts, &held, variable, &mut out, 0);
    if !out.stops.iter().any(|s| s.number == 0) {
        let end = out.text.chars().count();
        out.stops.push(Stop { number: 0, range: end..end, choices: Vec::new() });
    }
    out
}

fn write(parts: &[Part], held: &[(usize, Vec<Part>)], variable: &dyn Fn(&str) -> Option<String>, out: &mut Expanded, depth: usize) {
    for part in parts {
        match part {
            Part::Text(text) => out.text.push_str(text),
            Part::Stop { number, inside, choices } => {
                let start = out.text.chars().count();
                let at = out.stops.len();
                out.stops.push(Stop { number: *number, range: start..start, choices: choices.clone() });
                let inside = if inside.is_empty() { held.iter().find(|(n, _)| n == number).map_or(inside, |(_, parts)| parts) } else { inside };
                if depth < 8 {
                    write(inside, held, variable, out, depth + 1);
                }
                out.stops[at].range.end = out.text.chars().count();
            }
            Part::Variable { name, inside, transform } => match variable(name) {
                Some(value) if !value.is_empty() => match transform {
                    Some(transform) => out.text.push_str(&transform.apply(&value)),
                    None => out.text.push_str(&value),
                },
                Some(_) => write(inside, held, variable, out, depth + 1),
                None if inside.is_empty() => {
                    let start = out.text.chars().count();
                    out.text.push_str(name);
                    let number = out.stops.iter().map(|s| s.number).max().unwrap_or(0) + 100;
                    out.stops.push(Stop { number, range: start..out.text.chars().count(), choices: Vec::new() });
                }
                None => write(inside, held, variable, out, depth + 1),
            },
        }
    }
}

/// A snippet being filled in: Tab goes from stop to stop.
#[derive(Debug, Clone)]
pub struct Session {
    /// The stops in the order they are visited, each with all its places in the document.
    stops: Vec<(Vec<Range<usize>>, Vec<String>)>,
    pub current: usize,
}

impl Session {
    /// Starts at the first stop of snippets inserted at `starts`; nothing to do when there is only
    /// the place the cursor ends up at.
    pub fn new(expanded: &[(usize, Expanded)]) -> Option<Session> {
        let mut numbers: Vec<usize> = expanded.first()?.1.stops.iter().map(|s| s.number).collect();
        numbers.sort_unstable();
        numbers.dedup();
        // The last stop is $0.
        numbers.retain(|n| *n != 0);
        numbers.push(0);
        let stops = numbers
            .into_iter()
            .map(|number| {
                let mut choices = Vec::new();
                let ranges = expanded
                    .iter()
                    .flat_map(|(start, e)| e.stops.iter().filter(|s| s.number == number).map(move |s| (*start, s)))
                    .map(|(start, stop)| {
                        if !stop.choices.is_empty() {
                            choices.clone_from(&stop.choices);
                        }
                        start + stop.range.start..start + stop.range.end
                    })
                    .collect();
                (ranges, choices)
            })
            .collect();
        Some(Session { stops, current: 0 })
    }

    pub fn ranges(&self) -> &[Range<usize>] {
        self.stops.get(self.current).map_or(&[], |(ranges, _)| ranges)
    }

    pub fn choices(&self) -> &[String] {
        self.stops.get(self.current).map_or(&[], |(_, choices)| choices)
    }

    pub fn is_last(&self) -> bool {
        self.current + 1 >= self.stops.len()
    }

    pub fn is_first(&self) -> bool {
        self.current == 0
    }

    /// Every place of every stop, for drawing them.
    pub fn all(&self) -> impl Iterator<Item = (&Range<usize>, bool)> + '_ {
        let current = self.current;
        self.stops.iter().enumerate().flat_map(move |(i, (ranges, _))| ranges.iter().map(move |r| (r, i == current)))
    }

    /// Moves the stops along with changes; the current one grows with what is typed into it.
    pub fn follow(&mut self, changes: &[Change]) {
        for change in changes {
            let inserted = change.text.chars().count();
            for (index, (ranges, _)) in self.stops.iter_mut().enumerate() {
                for range in ranges {
                    let current = index == self.current;
                    if current && range.start <= change.range.start && change.range.end <= range.end {
                        range.end = range.end - change.range.len() + inserted;
                    } else {
                        let start = if change.range.end <= range.start { range.start - change.range.len() + inserted } else { shift(range.start, change) };
                        *range = start..shift(range.end, change).max(start);
                    }
                }
            }
        }
    }

    /// Whether every cursor is still inside the snippet's current stop.
    pub fn holds(&self, at: usize) -> bool {
        self.ranges().iter().any(|r| r.start <= at && at <= r.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simple(source: &str) -> Expanded {
        expand(source, &|name| match name {
            "TM_FILENAME" => Some("my-file.test.ts".into()),
            "TM_SELECTED_TEXT" => Some(String::new()),
            _ => None,
        })
    }

    #[test]
    fn stops_are_found_and_defaults_repeated() {
        let e = simple("for (let ${1:i} = 0; $1 < ${2:array}.length; $1++) {\n\t$0\n}");
        assert_eq!(e.text, "for (let i = 0; i < array.length; i++) {\n\t\n}");
        let ranges: Vec<_> = e.stops.iter().filter(|s| s.number == 1).map(|s| s.range.clone()).collect();
        assert_eq!(ranges, [9..10, 16..17, 34..35]);
        assert_eq!(e.stops.iter().find(|s| s.number == 0).unwrap().range, 42..42);
    }

    #[test]
    fn variables_nesting_choices_and_escapes() {
        assert_eq!(simple("${1:a ${2:b} c}").text, "a b c");
        assert_eq!(simple("${TM_SELECTED_TEXT:none}").text, "none");
        assert_eq!(simple("${TM_FILENAME/(.*)\\..+$/$1/}").text, "my-file.test");
        assert_eq!(simple("${TM_FILENAME/^([^.]*).*$/${1:/pascalcase}/}").text, "MyFile");
        assert_eq!(simple("\\$x \\} $ {}").text, "$x } $ {}");
        let e = simple("${1|one,two\\, three|}");
        assert_eq!((e.text.as_str(), e.stops[0].choices.len()), ("one", 2));
        assert_eq!(simple("$UNKNOWN").text, "UNKNOWN");
        assert_eq!(simple("console.log($1)").stops.len(), 2);
    }

    #[test]
    fn every_builtin_snippet_expands() {
        let languages = crate::lang::Languages::builtin();
        let mut count = 0;
        for source in &languages.snippets {
            let value: serde_json::Value = serde_json::from_slice(&source.resource.read().unwrap()).unwrap();
            for (name, snippet) in value.as_object().unwrap() {
                let body = match &snippet["body"] {
                    serde_json::Value::Array(lines) => lines.iter().filter_map(|l| l.as_str()).collect::<Vec<_>>().join("\n"),
                    body => body.as_str().unwrap_or("").to_string(),
                };
                let e = simple(&body);
                assert!(e.stops.iter().any(|s| s.number == 0), "{name}: {}", e.text);
                count += 1;
            }
        }
        assert!(count > 150, "{count}");
    }

    #[test]
    fn stops_grow_and_move_while_typing() {
        let e = simple("f(${1:a}, ${2:b})$0");
        let mut session = Session::new(&[(10, e)]).unwrap();
        assert_eq!(session.ranges(), [12..13]);
        let mut buffer = crate::text::Buffer::new("0123456789f(a, b)");
        let here = crate::text::Selections::default();
        let changes = buffer.edit(vec![crate::text::Edit::new(12..13, "long")], crate::text::EditKind::Typing, &here, |_| here.clone());
        session.follow(&changes);
        assert_eq!(session.ranges(), [12..16]);
        session.current = 1;
        assert_eq!(session.ranges(), [18..19]);
        session.current = 2;
        assert!(session.is_last());
        assert_eq!(session.ranges(), [20..20]);
    }
}
