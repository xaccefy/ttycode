//! JSON: what is wrong in it, what can be written at a place, what it is made of, and formatting
//! it. Errors, completions and their words are those of the server VS Code has for it.

use std::ops::Range;

use serde_json::{Value, json};

use super::schemas::{Matches, Schema, check};
use super::{Style, Text, problem};

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Object(Vec<usize>),
    Array(Vec<usize>),
    /// The key and the value by their numbers, and where the colon is.
    Property { key: usize, colon: Option<usize>, value: Option<usize> },
    String(String),
    Number(f64),
    Boolean(bool),
    Null,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub kind: Kind,
    pub range: Range<usize>,
    pub parent: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub range: Range<usize>,
    pub message: String,
    pub code: u32,
    pub warning: bool,
}

/// A text taken apart. The parts are numbered and name each other by that.
#[derive(Debug, Default)]
pub struct Tree {
    pub nodes: Vec<Node>,
    pub root: Option<usize>,
    pub problems: Vec<Problem>,
    pub comments: Vec<Range<usize>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    OpenBrace,
    CloseBrace,
    OpenBracket,
    CloseBracket,
    Comma,
    Colon,
    Null,
    True,
    False,
    String,
    Number,
    LineComment,
    BlockComment,
    Unknown,
    End,
}

struct Scanner<'a> {
    text: &'a str,
    at: usize,
    from: usize,
    token: Token,
    /// What a string or a word says.
    value: String,
    error: Option<(&'static str, u32)>,
}

const END_OF_STRING: (&str, u32) = ("Unexpected end of string.", 0x102);

impl<'a> Scanner<'a> {
    fn new(text: &'a str, at: usize) -> Scanner<'a> {
        Scanner { text, at, from: at, token: Token::Unknown, value: String::new(), error: None }
    }

    fn peek(&self) -> Option<char> {
        self.text[self.at..].chars().next()
    }

    fn digits(&mut self) -> bool {
        let from = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.at += 1;
        }
        self.at > from
    }

    fn next(&mut self) -> Token {
        self.value.clear();
        self.error = None;
        let rest = &self.text[self.at..];
        self.at += rest.len() - rest.trim_start_matches([' ', '\t', '\r', '\n', '\u{a0}', '\u{feff}', '\u{2028}', '\u{2029}', '\u{b}', '\u{c}']).len();
        self.from = self.at;
        let Some(c) = self.peek() else {
            self.token = Token::End;
            return self.token;
        };
        self.at += c.len_utf8();
        self.token = match c {
            '{' => Token::OpenBrace,
            '}' => Token::CloseBrace,
            '[' => Token::OpenBracket,
            ']' => Token::CloseBracket,
            ',' => Token::Comma,
            ':' => Token::Colon,
            '"' => self.string(),
            '/' if self.peek() == Some('/') => {
                self.at += self.text[self.at..].find(['\n', '\r']).unwrap_or(self.text.len() - self.at);
                Token::LineComment
            }
            '/' if self.peek() == Some('*') => {
                match self.text[self.at + 1..].find("*/") {
                    Some(end) => self.at += end + 3,
                    None => {
                        self.at = self.text.len();
                        self.error = Some(("Unexpected end of comment.", 0x101));
                    }
                }
                Token::BlockComment
            }
            '-' if !self.peek().is_some_and(|c| c.is_ascii_digit()) => Token::Unknown,
            '-' | '0'..='9' => self.number(c),
            _ => {
                let part = |c: char| !c.is_whitespace() && !"}]{[\",:/".contains(c);
                while part(c) && self.peek().is_some_and(part) {
                    self.at += self.peek().map_or(1, char::len_utf8);
                }
                self.value = self.text[self.from..self.at].into();
                match self.value.as_str() {
                    "null" => Token::Null,
                    "true" => Token::True,
                    "false" => Token::False,
                    _ => Token::Unknown,
                }
            }
        };
        self.token
    }

    fn string(&mut self) -> Token {
        loop {
            let Some(c) = self.peek() else {
                self.error = Some(END_OF_STRING);
                break;
            };
            if matches!(c, '\n' | '\r') {
                self.error = Some(END_OF_STRING);
                break;
            }
            self.at += c.len_utf8();
            match c {
                '"' => break,
                '\\' => {
                    let Some(escaped) = self.peek() else {
                        self.error = Some(END_OF_STRING);
                        break;
                    };
                    self.at += escaped.len_utf8();
                    match escaped {
                        '"' | '\\' | '/' => self.value.push(escaped),
                        'b' => self.value.push('\u{8}'),
                        'f' => self.value.push('\u{c}'),
                        'n' => self.value.push('\n'),
                        'r' => self.value.push('\r'),
                        't' => self.value.push('\t'),
                        'u' => {
                            let digits = self.text[self.at..].chars().take(4).take_while(char::is_ascii_hexdigit).count();
                            if digits == 4 {
                                let unit = u32::from_str_radix(&self.text[self.at..self.at + 4], 16).unwrap_or(0);
                                self.value.push(char::from_u32(unit).unwrap_or('\u{fffd}'));
                            } else {
                                self.error = Some(("Invalid unicode sequence in string.", 0x104));
                            }
                            self.at += digits;
                        }
                        _ => self.error = Some(("Invalid escape character in string.", 0x105)),
                    }
                }
                c => {
                    if (c as u32) < 0x20 {
                        self.error = Some(("Invalid characters in string. Control characters must be escaped.", 0x106));
                    }
                    self.value.push(c);
                }
            }
        }
        Token::String
    }

    fn number(&mut self, first: char) -> Token {
        const CUT: (&str, u32) = ("Unexpected end of number.", 0x103);
        let zero = first == '0' || first == '-' && self.peek() == Some('0');
        if first == '-' {
            self.at += 1;
        }
        if !zero {
            self.digits();
        }
        if self.peek() == Some('.') {
            self.at += 1;
            if !self.digits() {
                self.error = Some(CUT);
                return Token::Number;
            }
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            self.at += 1;
            if matches!(self.peek(), Some('+' | '-')) {
                self.at += 1;
            }
            if !self.digits() {
                self.error = Some(CUT);
            }
        }
        Token::Number
    }

    fn range(&self) -> Range<usize> {
        self.from..self.at
    }
}

struct Parser<'a> {
    scan: Scanner<'a>,
    tree: Tree,
    last: Option<usize>,
}

/// Deeper than this nobody nests, and the stack has an end.
const DEEPEST: usize = 400;

impl Parser<'_> {
    fn next(&mut self) -> Token {
        loop {
            let token = self.scan.next();
            if let Some((message, code)) = self.scan.error {
                self.error(message, code);
            }
            match token {
                Token::LineComment | Token::BlockComment => self.tree.comments.push(self.scan.range()),
                token => return token,
            }
        }
    }

    fn say(&mut self, message: &str, code: u32, range: Range<usize>, warning: bool) {
        if self.tree.problems.is_empty() || self.last != Some(range.start) {
            self.last = Some(range.start);
            self.tree.problems.push(Problem { range, message: message.into(), code, warning });
        }
    }

    /// Something is wrong at the token that was read; at the end of the text, after the last one.
    fn error(&mut self, message: &str, code: u32) {
        let mut range = self.scan.range();
        if range.is_empty() && range.start > 0 {
            let before = self.scan.text[..range.start].trim_end();
            let last = before.chars().next_back().map_or(0, char::len_utf8);
            range = before.len() - last..before.len().max(1);
        }
        self.say(message, code, range, false);
    }

    /// Goes on up to one of these tokens, or the end.
    fn skip(&mut self, until: [Token; 2]) {
        while self.scan.token != Token::End && !until.contains(&self.scan.token) {
            self.next();
        }
    }

    fn add(&mut self, kind: Kind, range: Range<usize>, parent: Option<usize>) -> usize {
        self.tree.nodes.push(Node { kind, range, parent });
        self.tree.nodes.len() - 1
    }

    fn value(&mut self, parent: Option<usize>, depth: usize) -> Option<usize> {
        let range = self.scan.range();
        let kind = match self.scan.token {
            Token::OpenBracket if depth < DEEPEST => return Some(self.array(parent, depth)),
            Token::OpenBrace if depth < DEEPEST => return Some(self.object(parent, depth)),
            Token::String => Kind::String(self.scan.value.clone()),
            Token::Number => {
                let number = self.scan.text[range.clone()].parse().unwrap_or(0.0);
                Kind::Number(number)
            }
            Token::Null => Kind::Null,
            Token::True => Kind::Boolean(true),
            Token::False => Kind::Boolean(false),
            _ => return None,
        };
        let node = self.add(kind, range, parent);
        self.next();
        Some(node)
    }

    /// The token that ends something, or a comma. True when the thing goes on.
    fn comma(&mut self, needed: bool, close: Token, missing: (&str, u32)) -> bool {
        if self.scan.token == Token::Comma {
            if !needed {
                self.error(missing.0, missing.1);
            }
            let comma = self.scan.range();
            self.next();
            if self.scan.token == close {
                if needed {
                    self.say("Trailing comma", 0x207, comma, false);
                }
                return false;
            }
        } else if needed {
            self.error("Expected comma", 0x202);
        }
        true
    }

    fn array(&mut self, parent: Option<usize>, depth: usize) -> usize {
        let from = self.scan.from;
        let own = self.add(Kind::Array(Vec::new()), from..self.scan.at, parent);
        self.next();
        let (mut items, mut needed) = (Vec::new(), false);
        while !matches!(self.scan.token, Token::CloseBracket | Token::End) {
            if !self.comma(needed, Token::CloseBracket, ("Value expected", 0x204)) {
                continue;
            }
            match self.value(Some(own), depth + 1) {
                Some(item) => items.push(item),
                None => {
                    self.error("Value expected", 0x204);
                    self.skip([Token::CloseBracket, Token::Comma]);
                }
            }
            needed = true;
        }
        self.close(own, Token::CloseBracket, "Expected comma or closing bracket", 0x205);
        self.tree.nodes[own].kind = Kind::Array(items);
        own
    }

    fn close(&mut self, own: usize, close: Token, message: &str, code: u32) {
        self.tree.nodes[own].range.end = self.scan.at;
        if self.scan.token == close {
            self.next();
        } else {
            self.error(message, code);
        }
    }

    fn object(&mut self, parent: Option<usize>, depth: usize) -> usize {
        let from = self.scan.from;
        let own = self.add(Kind::Object(Vec::new()), from..self.scan.at, parent);
        self.next();
        let mut seen: std::collections::HashMap<String, Option<Range<usize>>> = std::collections::HashMap::new();
        let (mut properties, mut needed) = (Vec::new(), false);
        while !matches!(self.scan.token, Token::CloseBrace | Token::End) {
            if !self.comma(needed, Token::CloseBrace, ("Property expected", 0x201)) {
                continue;
            }
            match self.property(own, depth, &mut seen) {
                Some(property) => properties.push(property),
                None => {
                    self.error("Property expected", 0x201);
                    self.skip([Token::CloseBrace, Token::Comma]);
                }
            }
            needed = true;
        }
        self.close(own, Token::CloseBrace, "Expected comma or closing brace", 0x206);
        self.tree.nodes[own].kind = Kind::Object(properties);
        own
    }

    fn property(&mut self, parent: usize, depth: usize, seen: &mut std::collections::HashMap<String, Option<Range<usize>>>) -> Option<usize> {
        let place = self.scan.range();
        if !matches!(self.scan.token, Token::String | Token::Unknown) {
            return None;
        }
        if self.scan.token == Token::Unknown {
            self.error("Property keys must be doublequoted", 0x210);
        }
        let name = self.scan.value.clone();
        let own = self.add(Kind::Property { key: 0, colon: None, value: None }, place.clone(), Some(parent));
        let key = self.add(Kind::String(name.clone()), place.clone(), Some(own));
        self.next();
        // Some write comments as properties with this name.
        if name != "//" {
            match seen.get_mut(&name) {
                Some(first) => {
                    self.say("Duplicate object key", 0x208, place.clone(), true);
                    if let Some(first) = first.take() {
                        self.say("Duplicate object key", 0x208, first, true);
                    }
                }
                None => {
                    seen.insert(name, Some(place.clone()));
                }
            }
        }
        let mut colon = None;
        if self.scan.token == Token::Colon {
            colon = Some(self.scan.from);
            self.next();
        } else {
            self.error("Colon expected", 0x203);
            if self.scan.token == Token::String && self.scan.text[place.end..self.scan.from].contains('\n') {
                self.tree.nodes[own].kind = Kind::Property { key, colon, value: None };
                return Some(own);
            }
        }
        let value = self.value(Some(own), depth + 1);
        match value {
            Some(value) => self.tree.nodes[own].range.end = self.tree.nodes[value].range.end,
            None => {
                self.error("Value expected", 0x204);
                self.tree.nodes[own].range.end = self.scan.at;
                self.skip([Token::CloseBrace, Token::Comma]);
            }
        }
        self.tree.nodes[own].kind = Kind::Property { key, colon, value };
        Some(own)
    }
}

pub fn parse(text: &str) -> Tree {
    let mut parser = Parser { scan: Scanner::new(text, 0), tree: Tree::default(), last: None };
    if parser.next() != Token::End {
        parser.tree.root = parser.value(None, 0);
        if parser.tree.root.is_none() {
            parser.error("Expected a JSON object, array or literal.", 0);
        } else if parser.scan.token != Token::End {
            parser.error("End of file expected.", 0);
        }
    }
    parser.tree
}

impl Tree {
    /// The innermost part a place is in; right after its end counts, too, if `after`.
    fn at(&self, offset: usize, after: bool) -> Option<usize> {
        let holds = |node: usize| {
            let range = &self.nodes[node].range;
            range.start <= offset && (offset < range.end || after && offset == range.end)
        };
        let mut at = self.root.filter(|r| holds(*r))?;
        while let Some(child) = self.children(at).into_iter().find(|c| holds(*c)) {
            at = child;
        }
        Some(at)
    }

    pub fn children(&self, node: usize) -> Vec<usize> {
        match &self.nodes[node].kind {
            Kind::Object(all) | Kind::Array(all) => all.clone(),
            Kind::Property { key, value, .. } => std::iter::once(*key).chain(*value).collect(),
            _ => Vec::new(),
        }
    }

    /// The name of a property.
    pub fn key(&self, property: usize) -> &str {
        let Kind::Property { key, .. } = &self.nodes[property].kind else { return "" };
        if let Kind::String(name) = &self.nodes[*key].kind { name } else { "" }
    }

    pub fn value_of(&self, property: usize) -> Option<usize> {
        if let Kind::Property { value, .. } = &self.nodes[property].kind { *value } else { None }
    }

    /// A part as a value again.
    pub fn read(&self, node: usize) -> Value {
        match &self.nodes[node].kind {
            Kind::Object(all) => Value::Object(all.iter().map(|p| (self.key(*p).to_string(), self.value_of(*p).map_or(Value::Null, |v| self.read(v)))).collect()),
            Kind::Array(all) => all.iter().map(|i| self.read(*i)).collect(),
            Kind::Property { value, .. } => value.map_or(Value::Null, |v| self.read(v)),
            Kind::String(text) => json!(text),
            Kind::Number(n) if n.fract() == 0.0 && n.abs() < 9e15 => json!(*n as i64),
            Kind::Number(n) => json!(n),
            Kind::Boolean(on) => json!(on),
            Kind::Null => Value::Null,
        }
    }

    pub fn properties(&self, node: usize) -> &[usize] {
        if let Kind::Object(all) = &self.nodes[node].kind { all } else { &[] }
    }

    fn is_plain(&self, node: usize) -> bool {
        matches!(self.nodes[node].kind, Kind::String(_) | Kind::Number(_) | Kind::Boolean(_) | Kind::Null)
    }
}

/// All that is wrong with a text, by itself and by the schema it has to follow.
pub fn problems(text: &Text, schema: Option<&Schema>) -> Vec<Value> {
    let tree = parse(&text.text);
    let relaxed = text.language != "json";
    let allows = |key: &str| schema.is_some_and(|s| s.root()[key] == true);
    let mut out = Vec::new();
    let severity = |warning: bool| if warning { 2 } else { 1 };
    if let (Some(schema), Some(_)) = (schema, tree.root) {
        for found in check(&tree, schema).problems {
            out.push(problem(text, found.range, severity(found.warning), json!(found.code), &text.language, &found.message));
        }
    }
    for (range, why) in text.path.as_deref().map(|p| super::schemas::without_effect(&tree, p)).unwrap_or_default() {
        let mut hint = problem(text, range, 4, Value::Null, "", why);
        hint["tags"] = json!([1]);
        out.push(hint);
    }
    for found in &tree.problems {
        // Files that may have comments may also have commas at the end of lists, but had better not.
        let trailing = found.code == 0x207;
        if trailing && allows("allowTrailingCommas") {
            continue;
        }
        out.push(problem(text, found.range.clone(), severity(found.warning || trailing && relaxed), json!(found.code), &text.language, &found.message));
    }
    if !relaxed && !allows("allowComments") {
        out.extend(tree.comments.iter().map(|c| problem(text, c.clone(), 1, json!(0x209), &text.language, "Comments are not permitted in JSON.")));
    }
    out
}

// What a text is made of.

pub fn symbols(text: &Text) -> Value {
    const MOST: usize = 5000;
    let tree = parse(&text.text);
    let Some(root) = tree.root else { return json!([]) };
    let kind = |node: usize| match &tree.nodes[node].kind {
        Kind::Object(_) => 2,
        Kind::String(_) => 15,
        Kind::Number(_) => 16,
        Kind::Array(_) => 18,
        Kind::Boolean(_) => 17,
        _ => 13,
    };
    if text.path.as_deref() == Some(&crate::paths::keybindings_file()) {
        // Shortcuts are found by their keys.
        let of = |item: &usize| {
            let key = tree.properties(*item).iter().find(|p| tree.key(**p) == "key")?;
            let name = tree.read(tree.value_of(*key)?);
            Some(json!({"name": name.as_str()?, "kind": 12, "range": text.range(tree.nodes[*item].range.clone()), "selectionRange": text.range(tree.nodes[*key].range.clone())}))
        };
        return tree.children(root).iter().filter_map(of).collect();
    }
    fn list(tree: &Tree, text: &Text, node: usize, left: &mut usize, kind: &dyn Fn(usize) -> u32) -> Vec<Value> {
        let mut out = Vec::new();
        for (index, child) in tree.children(node).into_iter().enumerate() {
            let (name, value, place) = match &tree.nodes[child].kind {
                Kind::Property { key, value: Some(value), .. } => (tree.key(child).to_string(), *value, tree.nodes[*key].range.clone()),
                Kind::Property { .. } => continue,
                _ => (index.to_string(), child, tree.nodes[child].range.clone()),
            };
            if *left == 0 {
                break;
            }
            *left -= 1;
            let inside = if tree.is_plain(value) { Vec::new() } else { list(tree, text, value, left, kind) };
            let name = if name.trim().is_empty() { format!("\"{name}\"") } else { name.replace('\n', "↵") };
            out.push(json!({"name": name, "kind": kind(value), "range": text.range(tree.nodes[child].range.clone()), "selectionRange": text.range(place), "children": inside}));
        }
        out
    }
    json!(list(&tree, text, root, &mut MOST.clone(), &kind))
}

// What is known of a place.

/// Keeps what is not Markdown from being read as it.
fn plain(text: &str) -> String {
    crate::workbench::hover::escape(text.trim())
}

pub fn hover(text: &Text, offset: usize, schema: Option<&Schema>) -> Value {
    let (Some(schema), tree) = (schema, parse(&text.text)) else { return Value::Null };
    let Some(mut node) = tree.at(offset, false) else { return Value::Null };
    // Inside of lists and objects there is nothing to tell but at their brackets.
    let range = tree.nodes[node].range.clone();
    if !tree.is_plain(node) && !matches!(tree.nodes[node].kind, Kind::Property { .. }) && offset > range.start + 1 && offset < range.end - 1 {
        return Value::Null;
    }
    let mut about = range;
    if let Some(parent) = tree.nodes[node].parent
        && let Kind::Property { key, value, .. } = tree.nodes[parent].kind
        && key == node
    {
        about = tree.nodes[key].range.clone();
        let Some(value) = value else { return Value::Null };
        node = value;
    }
    let (mut title, mut description, mut of_value) = (String::new(), String::new(), String::new());
    let own = tree.read(node);
    let matches = check(&tree, schema).matches;
    for (_, found, inverted) in matches.iter().filter(|(n, ..)| *n == node) {
        if *inverted {
            continue;
        }
        let said = |key: &str| found[key].as_str().map(str::to_string);
        if title.is_empty() {
            title = said("title").map(|t| plain(&t)).unwrap_or_default();
        }
        if description.is_empty() {
            description = said("markdownDescription").or(said("description").map(|d| plain(&d))).unwrap_or_default();
        }
        if let Some(at) = found["enum"].as_array().and_then(|all| all.iter().position(|v| *v == own)) {
            let what = found["markdownEnumDescriptions"][at].as_str().map(str::to_string).or(found["enumDescriptions"][at].as_str().map(plain));
            if let Some(what) = what.filter(|w| !w.is_empty()) {
                of_value = format!("`{}`: {what}", own.as_str().map_or_else(|| own.to_string(), str::to_string));
            }
        }
    }
    let said: Vec<String> = [title, description, of_value].into_iter().filter(|t| !t.is_empty()).collect();
    if said.is_empty() { Value::Null } else { json!({"contents": {"kind": "markdown", "value": said.join("\n\n")}, "range": text.range(about)}) }
}

// Completions.

struct Items<'a> {
    text: &'a Text,
    range: Value,
    out: Vec<Value>,
    known: std::collections::HashSet<String>,
}

impl Items<'_> {
    fn add(&mut self, mut item: Value) {
        let label = item["label"].as_str().unwrap_or_default().replace('\n', "↵");
        if !self.known.insert(label.clone()) {
            return;
        }
        let short = if label.chars().count() > 60 { label.chars().take(57).collect::<String>().trim_end().to_string() + "..." } else { label };
        item["label"] = json!(short);
        item["insertTextFormat"] = json!(2);
        item["textEdit"] = json!({"range": self.range, "newText": item["insertText"]});
        self.out.push(item);
    }

    fn documented(schema: &Value) -> Value {
        match (schema["markdownDescription"].as_str(), schema["description"].as_str()) {
            (Some(text), _) => json!({"kind": "markdown", "value": text}),
            (None, Some(text)) => json!(text),
            _ => Value::Null,
        }
    }
}

const PROPERTY: u8 = 10;
const VALUE: u8 = 12;
const MODULE: u8 = 9;

/// Keeps text from being read as a snippet.
fn literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '$' | '}') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn inserted(value: &Value, after: &str) -> String {
    match value {
        Value::Object(all) if all.is_empty() => format!("{{$1}}{after}"),
        Value::Array(all) if all.is_empty() => format!("[$1]{after}"),
        _ => {
            let mut bytes = Vec::new();
            let mut out = serde_json::Serializer::with_formatter(&mut bytes, serde_json::ser::PrettyFormatter::with_indent(b"\t"));
            let _ = serde::Serialize::serialize(value, &mut out);
            literal(&(String::from_utf8_lossy(&bytes).into_owned() + after))
        }
    }
}

/// A value that is only proposed, to be written over at once.
fn guessed(value: &Value) -> String {
    match value {
        Value::String(text) => {
            let quoted = json!(text).to_string();
            format!("\"${{1:{}}}\"", literal(&quoted[1..quoted.len() - 1]))
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => format!("${{1:{value}}}"),
        value => inserted(value, ""),
    }
}

/// A value with places of a snippet in its strings.
fn snippet(value: &Value, indent: &str) -> String {
    let deeper = format!("{indent}\t");
    match value {
        // After this mark comes text that is no string.
        Value::String(text) => text.strip_prefix('^').map_or_else(|| value.to_string(), str::to_string),
        Value::Array(all) if !all.is_empty() => format!("[\n{}\n{indent}]", all.iter().map(|v| format!("{deeper}{}", snippet(v, &deeper))).collect::<Vec<_>>().join(",\n")),
        Value::Object(all) if !all.is_empty() => format!("{{\n{}\n{indent}}}", all.iter().map(|(k, v)| format!("{deeper}{}: {}", json!(k), snippet(v, &deeper))).collect::<Vec<_>>().join(",\n")),
        value => value.to_string(),
    }
}

fn property(name: &str, schema: Option<&Value>, with_value: bool, after: &str) -> String {
    let key = inserted(&json!(name), "");
    if !with_value {
        return key;
    }
    let mut value = String::new();
    let mut proposals = 0;
    if let Some(schema) = schema {
        let all = |key: &str| schema[key].as_array().map_or(&[][..], Vec::as_slice);
        if let [only] = all("defaultSnippets") {
            value = if only["body"].is_null() { String::new() } else { snippet(&only["body"], "") };
        }
        proposals += all("defaultSnippets").len();
        if let ([only], true) = (all("enum"), value.is_empty()) {
            value = guessed(only);
        }
        proposals += all("enum").len();
        for one in [schema.get("const"), schema.get("default"), all("examples").first()].into_iter().flatten() {
            if value.is_empty() {
                value = guessed(one);
            }
            proposals += 1;
        }
        if proposals == 0 {
            let kind = schema["type"].as_str().or(schema["type"][0].as_str()).or(schema["properties"].is_object().then_some("object")).or(schema["items"].is_object().then_some("array"));
            value = match kind {
                Some("boolean") => "$1",
                Some("string") => "\"$1\"",
                Some("object") => "{$1}",
                Some("array") => "[$1]",
                Some("number" | "integer") => "${1:0}",
                Some("null") => "${1:null}",
                _ => return key,
            }
            .into();
        }
    }
    if value.is_empty() || proposals > 1 {
        value = "$1".into();
    }
    format!("{key}: {value}{after}")
}

pub fn complete(text: &Text, offset: usize, schema: Option<&Schema>) -> Value {
    let source = &text.text;
    let tree = parse(source);
    if tree.comments.iter().any(|c| c.start < offset && (offset < c.end || offset == c.end && source[c.clone()].starts_with("//"))) {
        return Value::Null;
    }
    let mut node = tree.at(offset, true);
    // Between the quotes of an object that is closed right there one is behind it.
    if let Some(at) = node
        && offset == tree.nodes[at].range.end
        && offset > 0
        && source[..offset].ends_with(['}', ']'])
    {
        node = tree.nodes[at].parent;
    }
    let word_start = source[..offset].rfind([' ', '\t', '\n', '\r', '\u{b}', '"', ':', '{', '[', ',', ']', '}']).map_or(0, |at| at + source[at..].chars().next().map_or(1, char::len_utf8));
    let word = &source[word_start..offset];
    let replaced = match node.filter(|n| tree.is_plain(*n)) {
        Some(plain) => tree.nodes[plain].range.clone(),
        None => (if word_start > 0 && source[..word_start].ends_with('"') { word_start - 1 } else { word_start })..offset,
    };
    let mut items = Items { text, range: text.range(replaced.clone()), out: Vec::new(), known: std::collections::HashSet::new() };
    let after = |at: usize| match Scanner::new(source, at).next() {
        Token::Comma | Token::CloseBrace | Token::CloseBracket | Token::End => "",
        _ => ",",
    };
    let matches = schema.map(|s| check(&tree, s).matches);
    let mut with_value = true;
    let mut current = None;
    if let Some(at) = node
        && let Some(parent) = tree.nodes[at].parent
        && let Kind::Property { key, value, .. } = tree.nodes[parent].kind
        && key == at
    {
        with_value = value.is_none();
        current = Some(parent);
        node = tree.nodes[parent].parent;
    }
    if let Some(object) = node.filter(|n| matches!(tree.nodes[*n].kind, Kind::Object(_))) {
        if tree.nodes[object].range.start == offset {
            return json!([]);
        }
        items.known.extend(tree.properties(object).iter().filter(|p| Some(**p) != current).map(|p| tree.key(*p).to_string()));
        let end = if with_value { after(replaced.end) } else { "" };
        match (&matches, schema) {
            (Some(matches), Some(schema)) => propose_properties(&mut items, matches, schema, object, with_value, end),
            _ => propose_like(&mut items, &tree, object),
        }
        if schema.is_none() && !word.is_empty() && !source[..word_start].ends_with('"') {
            items.add(json!({"kind": PROPERTY, "label": json!(word).to_string(), "insertText": property(word, None, false, end)}));
        }
    }
    let types = match (&matches, schema) {
        (Some(matches), Some(schema)) => propose_values(&mut items, &tree, matches, schema, node, offset, &after),
        _ => {
            propose_same_values(&mut items, &tree, node, offset, &after);
            Vec::new()
        }
    };
    if items.out.is_empty() {
        let end = after(node.filter(|n| tree.is_plain(*n)).map_or(offset, |n| tree.nodes[n].range.end));
        for (kind, label, empty, detail) in [("object", "{}", json!({}), "New object"), ("array", "[]", json!([]), "New array")] {
            if types.iter().any(|t| t == kind) {
                items.add(json!({"kind": VALUE, "label": label, "insertText": inserted(&empty, end), "detail": detail}));
            }
        }
    }
    json!({"isIncomplete": false, "items": items.out})
}

fn propose_properties(items: &mut Items<'_>, matches: &Matches<'_>, all: &Schema, object: usize, with_value: bool, after: &str) {
    for (_, schema, inverted) in matches.iter().filter(|(n, ..)| *n == object) {
        if *inverted {
            continue;
        }
        for (name, own) in schema["properties"].as_object().into_iter().flatten() {
            let what = Items::documented(own);
            let own = all.resolve(own);
            if !own.is_object() || own["deprecationMessage"].is_string() || own["doNotSuggest"] == true {
                continue;
            }
            let insert = property(name, Some(own), with_value, after);
            let what = if what.is_null() { Items::documented(own) } else { what };
            let mut item = json!({"kind": PROPERTY, "label": name, "filterText": json!(name).to_string(), "documentation": what, "insertText": insert});
            // Where there is something to choose from, that comes next.
            if insert.ends_with(&format!("$1{after}")) {
                item["command"] = json!({"title": "Suggest", "command": "editor.action.triggerSuggest"});
            }
            items.add(item);
        }
        for name in schema["propertyNames"]["enum"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            items.add(json!({"kind": PROPERTY, "label": name, "filterText": json!(name).to_string(), "insertText": property(name, None, with_value, after)}));
        }
    }
}

/// Without a schema, objects in the same place are likely to have the same properties.
fn propose_like(items: &mut Items<'_>, tree: &Tree, object: usize) {
    let mut add = |other: usize| {
        for own in tree.properties(other) {
            let name = tree.key(*own);
            items.add(json!({"kind": PROPERTY, "label": name, "filterText": json!(name).to_string(), "insertText": inserted(&json!(name), "")}));
        }
    };
    match tree.nodes[object].parent {
        Some(parent) => match &tree.nodes[parent].kind {
            Kind::Array(all) => all.iter().filter(|o| **o != object).for_each(|o| add(*o)),
            Kind::Property { .. } => (0..tree.nodes.len()).filter(|n| *n != parent && matches!(tree.nodes[*n].kind, Kind::Property { .. }) && tree.key(*n) == tree.key(parent)).filter_map(|n| tree.value_of(n)).for_each(&mut add),
            _ => {}
        },
        None => items.add(json!({"kind": PROPERTY, "label": "$schema", "filterText": "\"$schema\"", "insertText": property("$schema", None, true, "")})),
    }
}

/// Values that stand elsewhere under the same name.
fn propose_same_values(items: &mut Items<'_>, tree: &Tree, node: Option<usize>, offset: usize, after: &dyn Fn(usize) -> &'static str) {
    let plain = node.filter(|n| tree.is_plain(*n));
    let end = after(plain.map_or(offset, |n| tree.nodes[n].range.end));
    let Some(node) = plain.map_or(node, |n| tree.nodes[n].parent) else {
        for (label, empty) in [("Empty object", json!({})), ("Empty array", json!([]))] {
            items.add(json!({"kind": if label.ends_with('t') { MODULE } else { VALUE }, "label": label, "insertText": inserted(&empty, "")}));
        }
        return;
    };
    let named = |name: &str| -> Vec<usize> { (0..tree.nodes.len()).filter(|n| matches!(tree.nodes[*n].kind, Kind::Property { .. }) && tree.key(*n) == name).filter_map(|n| tree.value_of(n)).collect() };
    let values: Vec<usize> = match &tree.nodes[node].kind {
        Kind::Property { colon, value, .. } if offset > colon.unwrap_or(0) => {
            if value.is_some_and(|v| offset > tree.nodes[v].range.end || !tree.is_plain(v)) {
                return;
            }
            named(tree.key(node))
        }
        Kind::Array(own) => match tree.nodes[node].parent {
            Some(parent) => named(tree.key(parent)).into_iter().flat_map(|v| if let Kind::Array(all) = &tree.nodes[v].kind { all.clone() } else { Vec::new() }).collect(),
            None => own.clone(),
        },
        _ => return,
    };
    for value in values {
        let place = tree.nodes[value].range.clone();
        let around = tree.nodes[value].parent.map_or(0..0, |p| tree.nodes[p].range.clone());
        if !(around.start <= offset && offset <= around.end) || matches!(tree.nodes[node].kind, Kind::Array(_)) && !(place.start <= offset && offset <= place.end) {
            let (label, insert) = match tree.nodes[value].kind {
                Kind::Object(_) => ("{}".to_string(), inserted(&json!({}), end)),
                Kind::Array(_) => ("[]".to_string(), inserted(&json!([]), end)),
                _ => (items.text.text[place.clone()].to_string(), literal(&(items.text.text[place].to_string() + end))),
            };
            items.add(json!({"kind": VALUE, "label": label, "insertText": insert}));
        }
        if let Kind::Boolean(on) = tree.nodes[value].kind {
            items.add(json!({"kind": VALUE, "label": (!on).to_string(), "insertText": format!("{}{end}", !on)}));
        }
    }
}

/// The values a schema has for a place. Returns the types it allows there.
fn propose_values(items: &mut Items<'_>, tree: &Tree, matches: &Matches<'_>, schema: &Schema, node: Option<usize>, offset: usize, after: &dyn Fn(usize) -> &'static str) -> Vec<String> {
    let mut types = Vec::new();
    let plain = node.filter(|n| tree.is_plain(*n));
    let end = after(plain.map_or(offset, |n| tree.nodes[n].range.end));
    let Some(mut node) = plain.map_or(node, |n| tree.nodes[n].parent) else {
        values_of(items, schema, schema.root(), "", &mut types, 0);
        return types;
    };
    let mut name = None;
    if let Kind::Property { colon, value, .. } = &tree.nodes[node].kind
        && offset > colon.unwrap_or(0)
    {
        if value.is_some_and(|v| offset > tree.nodes[v].range.end) {
            return types;
        }
        name = Some(tree.key(node).to_string());
        node = tree.nodes[node].parent.unwrap_or(node);
    }
    if name.is_none() && !matches!(tree.nodes[node].kind, Kind::Array(_)) {
        return types;
    }
    for (_, found, inverted) in matches.iter().filter(|(n, ..)| *n == node) {
        if *inverted {
            continue;
        }
        let of = match &name {
            None => schema.items(found, tree.children(node).iter().take_while(|c| tree.nodes[**c].range.end < offset).count()),
            Some(name) => schema.property(found, name),
        };
        if let Some(of) = of {
            values_of(items, schema, of, end, &mut types, 0);
        }
    }
    if types.iter().any(|t| t == "boolean") {
        for on in ["true", "false"] {
            items.add(json!({"kind": VALUE, "label": on, "insertText": format!("{on}{end}")}));
        }
    }
    if types.iter().any(|t| t == "null") {
        items.add(json!({"kind": VALUE, "label": "null", "insertText": format!("null{end}")}));
    }
    types
}

fn values_of(items: &mut Items<'_>, all: &Schema, schema: &Value, after: &str, types: &mut Vec<String>, depth: usize) {
    if depth > 12 {
        return;
    }
    let schema = all.resolve(schema);
    if let Some(only) = schema.get("const") {
        items.add(json!({"kind": VALUE, "label": only.to_string(), "insertText": inserted(only, after), "documentation": Items::documented(schema)}));
    }
    for (at, value) in schema["enum"].as_array().into_iter().flatten().enumerate() {
        let what = match (&schema["markdownEnumDescriptions"][at], &schema["enumDescriptions"][at]) {
            (Value::String(text), _) => json!({"kind": "markdown", "value": text}),
            (_, Value::String(text)) => json!(text),
            _ => Items::documented(schema),
        };
        items.add(json!({"kind": VALUE, "label": value.to_string(), "insertText": inserted(value, after), "documentation": what}));
    }
    if let Some(default) = schema.get("default") {
        items.add(json!({"kind": VALUE, "label": default.to_string(), "insertText": inserted(default, after), "labelDetails": {"description": "Default value"}}));
    }
    for example in schema["examples"].as_array().into_iter().flatten() {
        items.add(json!({"kind": VALUE, "label": example.to_string(), "insertText": inserted(example, after)}));
    }
    for one in schema["defaultSnippets"].as_array().into_iter().flatten() {
        let insert = one["body"].is_null().then(|| one["bodyText"].as_str().unwrap_or_default().to_string()).unwrap_or_else(|| snippet(&one["body"], ""));
        let label = one["label"].as_str().map_or_else(|| insert.replace('\n', " "), str::to_string);
        items.add(json!({"kind": VALUE, "label": label, "insertText": insert + after, "documentation": Items::documented(one)}));
    }
    if schema.get("enum").or(schema.get("const")).is_none() {
        match &schema["type"] {
            Value::String(one) => types.push(one.clone()),
            Value::Array(all) => types.extend(all.iter().filter_map(|t| t.as_str().map(str::to_string))),
            _ => {}
        }
    }
    for key in ["allOf", "anyOf", "oneOf"] {
        for one in schema[key].as_array().into_iter().flatten() {
            values_of(items, all, one, after, types, depth + 1);
        }
    }
}

// Formatting.

/// Sets the space between all parts anew, as VS Code's formatter does, within a range of lines.
pub fn format(text: &Text, range: Range<usize>, style: &Style) -> Value {
    let source = &text.text;
    let whole = range.start == 0 && range.end >= source.len();
    let from = if whole { 0 } else { text.line_start(text.line_of(range.start)) };
    let to = if whole { source.len() } else { text.line_start(text.line_of(range.end.saturating_sub(1).max(range.start)) + 1) };
    let part = &source[from..to];
    // A part keeps the indentation it begins with.
    let base = if whole { 0 } else {
        let columns = part.trim_start_matches(['\n', '\r']).chars().take_while(|c| matches!(c, ' ' | '\t')).map(|c| if c == '\t' { style.unit.len().max(1) } else { 1 }).sum::<usize>();
        columns / style.unit.chars().map(|c| if c == '\t' { 1 } else { 1 }).sum::<usize>().max(1)
    };
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    let mut scan = Scanner::new(part, 0);
    let mut depth = base;
    let mut cut = false;
    let mut next = |scan: &mut Scanner<'_>| -> (Token, Range<usize>, bool) {
        let before = scan.at;
        let token = scan.next();
        cut |= token == Token::Unknown || scan.error.is_some();
        (token, scan.range(), part[before..scan.from].contains('\n'))
    };
    let line = |depth: usize| format!("\n{}", style.unit.repeat(depth));
    let (mut first, mut place, _) = next(&mut scan);
    if first != Token::End && !part[..place.start].is_empty() {
        let wanted = if place.start > 0 { style.unit.repeat(base) } else { String::new() };
        edits.push((0..place.start, wanted));
    }
    while first != Token::End {
        let mut end = place.end;
        let (mut second, mut after, broken) = next(&mut scan);
        let mut comment = false;
        let mut broken = broken;
        // Comments stay on the line they are on.
        while !broken && matches!(second, Token::LineComment | Token::BlockComment) {
            edits.push((end..after.start, " ".into()));
            end = after.end;
            comment = second == Token::LineComment;
            let (token, range, lines) = next(&mut scan);
            (second, after, broken) = (token, range, lines);
        }
        let gap = if second == Token::CloseBrace {
            depth = if first == Token::OpenBrace { depth } else { depth.saturating_sub(1) };
            if first == Token::OpenBrace { if comment { line(depth) } else { String::new() } } else { line(depth) }
        } else if second == Token::CloseBracket {
            depth = if first == Token::OpenBracket { depth } else { depth.saturating_sub(1) };
            if first == Token::OpenBracket { if comment { line(depth) } else { String::new() } } else { line(depth) }
        } else {
            match first {
                Token::OpenBracket | Token::OpenBrace => {
                    depth += 1;
                    line(depth)
                }
                Token::Comma | Token::LineComment => line(depth),
                Token::BlockComment => if broken { line(depth) } else { " ".into() },
                Token::Colon => if comment { String::new() } else { " ".into() },
                Token::String if second == Token::Colon => String::new(),
                Token::Null | Token::True | Token::False | Token::Number | Token::String | Token::CloseBrace | Token::CloseBracket => match second {
                    Token::LineComment | Token::BlockComment => if broken { line(depth) } else { " ".into() },
                    Token::Comma | Token::End => String::new(),
                    _ => part[end..after.start].to_string(),
                },
                _ => part[end..after.start].to_string(),
            }
        };
        let gap = if second == Token::End { if whole && part[end..].contains('\n') { "\n".into() } else { part[end..after.start].to_string() } } else { gap };
        edits.push((end..after.start, gap));
        (first, place) = (second, after);
    }
    if cut {
        return json!([]);
    }
    let edits = edits.into_iter().filter(|(range, new)| part[range.clone()] != **new);
    edits.map(|(range, new)| json!({"range": text.range(from + range.start..from + range.end), "newText": new})).collect()
}

#[cfg(test)]
mod tests {
    use super::super::schemas::Schema;
    use super::*;

    fn text(source: &str) -> Text {
        Text::new("json", None, source.into())
    }

    fn wrong(source: &str) -> Vec<String> {
        problems(&text(source), None).iter().map(|p| format!("{}:{} {}", p["range"]["start"]["character"], p["range"]["end"]["character"], p["message"].as_str().unwrap())).collect()
    }

    #[test]
    fn errors_are_those_of_vscode() {
        assert_eq!(wrong(r#"{"a": [1, "x", null, -1.5e3, true]}"#), Vec::<String>::new());
        assert_eq!(wrong(r#"{"a" 1}"#), ["5:6 Colon expected"]);
        assert_eq!(wrong(r#"{"a": 1 "b": 2}"#), ["8:11 Expected comma"]);
        assert_eq!(wrong(r#"{"a": }"#), ["6:7 Value expected"]);
        assert_eq!(wrong(r#"[1, 2,]"#), ["5:6 Trailing comma"]);
        assert_eq!(wrong(r#"{"a": 1"#), ["6:7 Expected comma or closing brace"]);
        assert_eq!(wrong(r#"{a: 1}"#), ["1:2 Property keys must be doublequoted"]);
        assert_eq!(wrong(r#"{"a": "x"#), ["6:8 Unexpected end of string.", "7:8 Expected comma or closing brace"]);
        assert_eq!(wrong(r#"{"a": 1, "a": 2}"#), ["9:12 Duplicate object key", "1:4 Duplicate object key"]);
        assert_eq!(wrong(r#"["\q"]"#), ["1:5 Invalid escape character in string."]);
        assert_eq!(wrong("[1] // x"), ["4:8 Comments are not permitted in JSON."]);
        assert_eq!(wrong("[1] 2"), ["4:5 End of file expected."]);
        assert_eq!(wrong("oh"), ["0:2 Expected a JSON object, array or literal."]);
        // Where comments are allowed a comma at the end is not as bad.
        let relaxed = problems(&Text::new("jsonc", None, "[1, /* x */]".into()), None);
        assert_eq!(relaxed.iter().map(|p| p["severity"].clone()).collect::<Vec<_>>(), [2]);
        assert!(wrong(&"[".repeat(5000)).len() < 5, "it does not run out of stack");
    }

    /// What VS Code's own service said about two hundred texts, most of them broken: each with its
    /// problems, and how it is formatted.
    #[test]
    fn broken_texts_are_told_about_as_vscode_does() {
        let mut different = Vec::new();
        for line in include_str!("cases/json.jsonl").lines() {
            let case: Value = serde_json::from_str(line).unwrap();
            let source = case[0].as_str().unwrap();
            let units = |at: usize| source[..at].encode_utf16().count();
            let text = text(source);
            let found: Vec<Value> = problems(&text, None).iter().map(|p| json!([units(text.offset(&p["range"]["start"])), units(text.offset(&p["range"]["end"])), p["severity"], p["message"]])).collect();
            if json!(found) != case[1] {
                different.push(format!("{source:?}\n  ours {}\n  its  {}", json!(found), case[1]));
            }
            if let Some(neat) = case[2].as_str().filter(|_| !source.contains('*')) {
                let mut own = source.to_string();
                for edit in format(&text, 0..source.len(), &Style { unit: "  ".into() }).as_array().unwrap().iter().rev() {
                    own.replace_range(text.offset(&edit["range"]["start"])..text.offset(&edit["range"]["end"]), edit["newText"].as_str().unwrap());
                }
                if own != neat {
                    different.push(format!("{source:?}\n  ours {own:?}\n  its  {neat:?}"));
                }
            }
        }
        assert!(different.is_empty(), "{} differ:\n{}", different.len(), different.iter().take(12).cloned().collect::<Vec<_>>().join("\n"));
    }

    #[test]
    fn it_is_taken_apart_for_the_outline() {
        let found = symbols(&text(r#"{"a": {"b": [1, {"c": true}]}, "d": "x"}"#));
        let names = |list: &Value| list.as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(names(&found), ["a", "d"]);
        assert_eq!(names(&found[0]["children"][0]["children"]), ["0", "1"]);
        assert_eq!(found[0]["children"][0]["children"][1]["children"][0]["kind"], 17);
    }

    fn formatted(source: &str) -> String {
        let text = Text::new("jsonc", None, source.into());
        let edits = format(&text, 0..source.len(), &Style { unit: "  ".into() });
        let mut out = source.to_string();
        for edit in edits.as_array().unwrap().iter().rev() {
            out.replace_range(text.offset(&edit["range"]["start"])..text.offset(&edit["range"]["end"]), edit["newText"].as_str().unwrap());
        }
        out
    }

    #[test]
    fn it_is_written_neatly() {
        assert_eq!(formatted(r#"{"a":1,"b":[1,2,{}],"c":{"d":[]}}"#), "{\n  \"a\": 1,\n  \"b\": [\n    1,\n    2,\n    {}\n  ],\n  \"c\": {\n    \"d\": []\n  }\n}");
        assert_eq!(formatted("{ // one\n\"a\":1, /* two */ \"b\":2}\n\n"), "{ // one\n  \"a\": 1, /* two */\n  \"b\": 2\n}\n");
        let neat = "{\n  \"a\": [\n    1\n  ]\n}\n";
        assert_eq!(formatted(neat), neat);
        assert_eq!(formatted("{\"a\": oh}"), "{\"a\": oh}", "what cannot be read is left alone");
    }

    fn offered(source: &str, schema: Option<&Schema>) -> Vec<(String, String)> {
        let at = source.find('|').unwrap();
        let text = text(&source.replacen('|', "", 1));
        let found = complete(&text, at, schema);
        found["items"].as_array().map(|all| all.iter().map(|i| (i["label"].as_str().unwrap().to_string(), i["insertText"].as_str().unwrap().to_string())).collect()).unwrap_or_default()
    }

    #[test]
    fn completions_come_from_the_schema_or_from_what_is_there() {
        let schema = Schema::new(json!({"properties": {
            "mode": {"enum": ["on", "off"]}, "size": {"type": "number", "default": 4}, "deep": {"$ref": "#/definitions/deep"}, "flag": {"type": "boolean"}},
            "definitions": {"deep": {"type": "object", "properties": {"inner": {"type": "string"}}}}}));
        let pairs = |list: &[(&str, &str)]| list.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        assert_eq!(offered(r#"{"flag": true, |}"#, Some(&schema)), pairs(&[("mode", "\"mode\": $1"), ("size", "\"size\": ${1:4}"), ("deep", "\"deep\": {$1}")]));
        assert_eq!(offered(r#"{"mode": |, "size": 1}"#, Some(&schema)), pairs(&[("\"on\"", "\"on\""), ("\"off\"", "\"off\"")]));
        assert_eq!(offered(r#"{"flag": |}"#, Some(&schema)), pairs(&[("true", "true"), ("false", "false")]));
        assert_eq!(offered(r#"{"deep": {"|"}}"#, Some(&schema)), pairs(&[("inner", "\"inner\": \"$1\"")]));
        assert_eq!(offered(r#"[{"a": 1, "b": "x"}, {"|"}]"#, None), pairs(&[("a", "\"a\""), ("b", "\"b\"")]));
        assert_eq!(offered(r#"[{"a": "x"}, {"a": |}]"#, None), pairs(&[("\"x\"", "\"x\"")]));
        assert_eq!(offered("// |", None), []);
    }

    #[test]
    fn descriptions_show_for_names_and_values() {
        let schema = Schema::new(json!({"properties": {"mode": {"description": "How it *works*", "enum": ["on", "off"], "enumDescriptions": ["Yes", "No"]}}}));
        let source = r#"{"mode": "off"}"#;
        let on_key = hover(&text(source), 3, Some(&schema));
        assert_eq!(on_key["contents"]["value"], "How it \\*works\\*\n\n`off`: No");
        assert_eq!(on_key["range"]["end"]["character"], 7);
        assert_eq!(hover(&text(source), 11, Some(&schema))["range"]["start"]["character"], 9);
        assert!(hover(&text(source), 3, None).is_null());
    }
}
