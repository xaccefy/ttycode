//! Emmet: `ul>li.item$*3` and `m10-20` become the markup and the styles they stand for. The rules
//! and the snippets are those of the original (https://github.com/emmetio/emmet, MIT).

use std::collections::HashMap;
use std::sync::LazyLock;

struct Tables {
    markup: HashMap<String, String>,
    xsl: HashMap<String, String>,
    styles: Vec<Style>,
    variables: HashMap<String, String>,
}

static TABLES: LazyLock<Tables> = LazyLock::new(|| {
    let mut tables = Tables { markup: HashMap::new(), xsl: HashMap::new(), styles: Vec::new(), variables: HashMap::new() };
    for line in include_str!("../../assets/emmet/snippets.tsv").lines() {
        let mut fields = line.splitn(3, '\t');
        let (Some(kind), Some(key), Some(value)) = (fields.next(), fields.next(), fields.next()) else { continue };
        let value: String = serde_json::from_str(value).unwrap_or_default();
        match kind {
            "markup" => drop(tables.markup.insert(key.into(), value)),
            "xsl" => drop(tables.xsl.insert(key.into(), value)),
            "stylesheet" => tables.styles.push(Style::read(key, &value)),
            _ => drop(tables.variables.insert(key.into(), value)),
        }
    }
    tables.styles.sort_by(|a, b| a.key.cmp(&b.key));
    tables
});

/// What an abbreviation is to become.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Syntax {
    Html,
    Xml,
    Jsx,
    Css,
    /// Without braces and semicolons.
    Sass,
}

impl Syntax {
    pub fn of(language: &str) -> Option<Syntax> {
        Some(match language {
            "html" | "handlebars" | "php" | "vue" | "vue-html" | "svelte" | "razor" | "erb" | "ejs" | "twig" | "blade" | "haml" | "slim" | "pug" | "jade" => Syntax::Html,
            "xml" | "xsl" => Syntax::Xml,
            "javascriptreact" | "typescriptreact" | "jsx-tags" => Syntax::Jsx,
            "css" | "scss" | "less" | "postcss" => Syntax::Css,
            "sass" | "stylus" => Syntax::Sass,
            _ => return None,
        })
    }

    pub fn is_style(self) -> bool {
        matches!(self, Syntax::Css | Syntax::Sass)
    }
}

/// The result as a snippet: tab stops, the last of them being `$0`.
pub fn expand(abbreviation: &str, syntax: Syntax, wrapped: Option<&str>) -> Option<String> {
    let text = if syntax.is_style() { styles(abbreviation, syntax)? } else { markup(abbreviation, syntax, wrapped)? };
    Some(finish(&text))
}

/// Text with fields in it, `\u{1}number:placeholder\u{2}`, as a snippet.
fn finish(text: &str) -> String {
    let mut numbers: Vec<u32> = text.split('\u{1}').skip(1).filter_map(|p| p.split([':', '\u{2}']).next()?.parse().ok()).collect();
    numbers.sort_unstable();
    numbers.dedup();
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\u{1}' => {
                let field: String = chars.by_ref().take_while(|c| *c != '\u{2}').collect();
                let (number, name) = field.split_once(':').unwrap_or((&field, ""));
                // Counted from one, and nought for the last.
                let place = number.parse().ok().and_then(|n| numbers.binary_search(&n).ok()).unwrap_or(0);
                let number = if place + 1 == numbers.len() { 0 } else { place + 1 };
                if name.is_empty() { out.push_str(&format!("${{{number}}}")) } else { out.push_str(&format!("${{{number}:{}}}", name.replace('}', "\\}"))) }
            }
            '$' => out.push_str("\\$"),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out
}

fn field(number: u32, name: &str) -> String {
    if name.is_empty() { format!("\u{1}{number}\u{2}") } else { format!("\u{1}{number}:{name}\u{2}") }
}

// Markup.

#[derive(Debug, Clone, PartialEq)]
enum Piece {
    Text(String),
    Field(u32, String),
    /// `$$@-3`: the number of the repetition.
    Count { size: usize, reverse: bool, base: usize },
}

#[derive(Debug, Clone, PartialEq)]
struct Attribute {
    name: String,
    value: Option<Vec<Piece>>,
    /// Written `name.`: there or not.
    boolean: bool,
    /// `{...}` in JSX, which gets no quotes.
    expression: bool,
}

#[derive(Debug, Clone, Default)]
struct Node {
    name: Option<Vec<Piece>>,
    attributes: Option<Vec<Attribute>>,
    text: Option<Vec<Piece>>,
    children: Vec<Node>,
    /// `Some(0)` is as many times as there are lines to be wrapped.
    repeat: Option<usize>,
    closed: bool,
    /// Parentheses: not an element itself.
    group: bool,
}

struct Parser<'a> {
    chars: Vec<char>,
    at: usize,
    jsx: bool,
    variables: &'a HashMap<String, String>,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn eat(&mut self, c: char) -> bool {
        let is = self.peek() == Some(c);
        self.at += usize::from(is);
        is
    }

    fn number(&mut self) -> Option<usize> {
        let from = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.at += 1;
        }
        self.chars[from..self.at].iter().collect::<String>().parse().ok()
    }

    /// `$`, `$$`, `$@-`, `$@3`, or `${1:name}` and `${variable}`.
    fn dollar(&mut self) -> Piece {
        if self.chars.get(self.at + 1) == Some(&'{') {
            self.at += 2;
            let from = self.at;
            let mut depth = 1;
            while let Some(c) = self.peek() {
                match c {
                    '{' => depth += 1,
                    '}' => depth -= 1,
                    _ => {}
                }
                if depth == 0 {
                    break;
                }
                self.at += 1;
            }
            let inside: String = self.chars[from..self.at].iter().collect();
            self.eat('}');
            let (number, name) = inside.split_once(':').unwrap_or((&inside, ""));
            return match number.parse() {
                Ok(number) => Piece::Field(number, name.to_string()),
                Err(_) => Piece::Text(self.variables.get(number).cloned().unwrap_or_else(|| name.to_string())),
            };
        }
        let mut size = 0;
        while self.eat('$') {
            size += 1;
        }
        let (mut reverse, mut base) = (false, 1);
        if self.peek() == Some('@') {
            self.at += 1;
            reverse = self.eat('-');
            base = self.number().unwrap_or(1);
        }
        Piece::Count { size, reverse, base }
    }

    /// Characters as long as they are `wanted`, with numbers and fields between them.
    fn pieces(&mut self, wanted: impl Fn(char) -> bool) -> Vec<Piece> {
        let mut out = Vec::new();
        let mut text = String::new();
        while let Some(c) = self.peek() {
            if c == '$' {
                if !text.is_empty() {
                    out.push(Piece::Text(std::mem::take(&mut text)));
                }
                out.push(self.dollar());
            } else if c == '\\' && self.at + 1 < self.chars.len() {
                text.push(self.chars[self.at + 1]);
                self.at += 2;
            } else if wanted(c) {
                text.push(c);
                self.at += 1;
            } else {
                break;
            }
        }
        if !text.is_empty() {
            out.push(Piece::Text(text));
        }
        out
    }

    /// `{...}`, with braces in it that belong together.
    fn text(&mut self) -> Option<Vec<Piece>> {
        if !self.eat('{') {
            return None;
        }
        let mut out: Vec<Piece> = Vec::new();
        let mut text = String::new();
        let mut depth = 1;
        while let Some(c) = self.peek() {
            match c {
                '$' => {
                    if !text.is_empty() {
                        out.push(Piece::Text(std::mem::take(&mut text)));
                    }
                    out.push(self.dollar());
                    continue;
                }
                '\\' if self.at + 1 < self.chars.len() => {
                    self.at += 1;
                    text.push(self.chars[self.at]);
                }
                '{' => {
                    depth += 1;
                    text.push(c);
                }
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        self.at += 1;
                        if !text.is_empty() {
                            out.push(Piece::Text(text));
                        }
                        return Some(out);
                    }
                    text.push(c);
                }
                c => text.push(c),
            }
            self.at += 1;
        }
        None
    }

    /// `[name=value other="more" on.]`
    fn attributes(&mut self, out: &mut Vec<Attribute>) -> Option<()> {
        loop {
            while self.peek().is_some_and(char::is_whitespace) {
                self.at += 1;
            }
            match self.peek()? {
                ']' => {
                    self.at += 1;
                    return Some(());
                }
                q @ ('"' | '\'') => {
                    // A value alone: the default attribute, which none of ours has.
                    self.at += 1;
                    self.pieces(|c| c != q);
                    self.eat(q);
                }
                _ => {}
            }
            let from = self.at;
            while self.peek().is_some_and(|c| !c.is_whitespace() && !matches!(c, '=' | ']' | '"' | '\'')) {
                self.at += 1;
            }
            let mut name: String = self.chars[from..self.at].iter().collect();
            if name.is_empty() {
                if self.peek() == Some(']') {
                    continue;
                }
                return None;
            }
            let boolean = name.ends_with('.');
            name.truncate(name.trim_end_matches(['.', '!']).len());
            let mut expression = false;
            let value = if self.eat('=') {
                match self.peek() {
                    Some(q @ ('"' | '\'')) => {
                        self.at += 1;
                        let value = self.pieces(|c| c != q);
                        self.eat(q).then_some(value)?.into()
                    }
                    Some('{') => {
                        expression = self.jsx;
                        let mut value = self.text()?;
                        if !expression {
                            value.insert(0, Piece::Text("{".into()));
                            value.push(Piece::Text("}".into()));
                        }
                        Some(value)
                    }
                    _ => Some(self.pieces(|c| !c.is_whitespace() && c != ']')),
                }
            } else {
                None
            };
            out.push(Attribute { name, value, boolean, expression });
        }
    }

    fn element(&mut self) -> Option<Node> {
        let from = self.at;
        let mut node = Node::default();
        let jsx = self.jsx;
        let mut name = self.pieces(|c| c.is_alphanumeric() || matches!(c, '-' | ':' | '_' | '@' | '!'));
        // `Foo.Bar` is one name in JSX.
        while jsx && self.peek() == Some('.') && self.chars.get(self.at + 1).is_some_and(|c| c.is_uppercase()) && matches!(name.first(), Some(Piece::Text(t)) if t.starts_with(char::is_uppercase)) {
            self.at += 1;
            name.push(Piece::Text(".".into()));
            name.extend(self.pieces(|c| c.is_alphanumeric() || matches!(c, '-' | '_')));
        }
        node.name = (!name.is_empty()).then_some(name);
        let word = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '@' | '!' | '/');
        loop {
            match self.peek() {
                Some(c @ ('#' | '.')) => {
                    self.at += 1;
                    let value = self.pieces(|c| word(c) && c != '/');
                    let name = if c == '#' { "id" } else { "class" };
                    node.attributes.get_or_insert_with(Vec::new).push(Attribute { name: name.into(), value: (!value.is_empty()).then_some(value), boolean: false, expression: false });
                }
                Some('[') => {
                    self.at += 1;
                    let mut list = node.attributes.take().unwrap_or_default();
                    self.attributes(&mut list)?;
                    node.attributes = Some(list);
                }
                Some('{') => node.text = Some(self.text()?),
                Some('*') => {
                    self.at += 1;
                    node.repeat = Some(self.number().unwrap_or(0).min(1000));
                }
                Some('/') => {
                    self.at += 1;
                    node.closed = true;
                }
                _ => break,
            }
        }
        (self.at > from).then_some(node)
    }

    /// Elements up to the end, or to the parenthesis that closes a group.
    fn sequence(&mut self, inside: bool) -> Option<Vec<Node>> {
        // The elements that are still open, outermost first.
        let mut open: Vec<Vec<Node>> = vec![Vec::new()];
        let close = |open: &mut Vec<Vec<Node>>| {
            if open.len() > 1
                && let Some(children) = open.pop()
                && let Some(parent) = open.last_mut().and_then(|l| l.last_mut())
            {
                parent.deepest().children.extend(children);
            }
        };
        loop {
            let node = if self.eat('(') {
                let children = self.sequence(true)?;
                let mut group = Node { group: true, children, ..Node::default() };
                if self.eat('*') {
                    group.repeat = Some(self.number().unwrap_or(0).min(1000));
                }
                group
            } else {
                self.element()?
            };
            open.last_mut()?.push(node);
            match self.peek() {
                Some('>') => {
                    self.at += 1;
                    open.push(Vec::new());
                }
                Some('+') => self.at += 1,
                Some('^') => {
                    while self.eat('^') {
                        close(&mut open);
                    }
                }
                Some(')') if inside => {
                    self.at += 1;
                    break;
                }
                None if !inside => break,
                _ => return None,
            }
        }
        while open.len() > 1 {
            close(&mut open);
        }
        open.pop()
    }
}

impl Node {
    /// Where children of a group go: to its last element.
    fn deepest(&mut self) -> &mut Node {
        if self.group && !self.children.is_empty() { self.children.last_mut().expect("not empty").deepest() } else { self }
    }

    fn innermost(&mut self) -> &mut Node {
        if self.children.is_empty() { self } else { self.children.last_mut().expect("not empty").innermost() }
    }

    fn tag(&self) -> Option<String> {
        self.name.as_ref().map(|n| plain(n))
    }

    /// Text alone.
    fn is_text(&self) -> bool {
        self.name.is_none() && self.attributes.is_none()
    }

    fn is_inline(&self) -> bool {
        match self.tag() {
            Some(name) => INLINE.contains(&name.to_lowercase().as_str()),
            None => self.text.is_some() && self.attributes.is_none(),
        }
    }
}

const INLINE: &[&str] = &[
    "a", "abbr", "acronym", "applet", "b", "basefont", "bdo", "big", "br", "button", "cite", "code", "del", "dfn", "em", "font", "i", "iframe", "img", "input", "ins", "kbd", "label", "map",
    "object", "q", "s", "samp", "select", "small", "span", "strike", "strong", "sub", "sup", "textarea", "tt", "u", "var",
];

const BOOLEAN: &[&str] = &[
    "contenteditable", "seamless", "async", "autofocus", "autoplay", "checked", "controls", "defer", "disabled", "formnovalidate", "hidden", "ismap", "loop", "multiple", "muted", "novalidate",
    "readonly", "required", "reversed", "selected", "typemustmatch",
];

fn plain(pieces: &[Piece]) -> String {
    pieces
        .iter()
        .map(|p| match p {
            Piece::Text(text) => text.as_str(),
            Piece::Field(_, name) => name.as_str(),
            Piece::Count { .. } => "",
        })
        .collect()
}

fn parse(text: &str, jsx: bool) -> Option<Vec<Node>> {
    let mut parser = Parser { chars: text.chars().collect(), at: 0, jsx, variables: &TABLES.variables };
    let nodes = parser.sequence(false)?;
    (parser.at == parser.chars.len()).then_some(nodes)
}

/// Writes out repetitions, with their numbers filled in.
fn repeat(nodes: Vec<Node>, counters: &mut Vec<(usize, usize)>, lines: &[&str]) -> Vec<Node> {
    let mut out = Vec::new();
    for mut node in nodes {
        let times = match node.repeat.take() {
            Some(0) => lines.len().max(1),
            Some(times) => times,
            None => {
                let mut one = count(node, counters);
                one.children = repeat(one.children, counters, lines);
                if one.group { out.extend(one.children) } else { out.push(one) }
                continue;
            }
        };
        let by_line = lines.len() == times && !lines.is_empty();
        for number in 1..=times {
            counters.push((number, times));
            let mut one = count(node.clone(), counters);
            one.children = repeat(one.children, counters, &[]);
            if by_line && let Some(line) = lines.get(number - 1) {
                one.innermost().text = Some(vec![Piece::Text(line.trim().to_string())]);
            }
            counters.pop();
            if one.group { out.extend(one.children) } else { out.push(one) }
            if out.len() > 5000 {
                return out;
            }
        }
    }
    out
}

fn count(mut node: Node, counters: &[(usize, usize)]) -> Node {
    let (number, total) = counters.last().copied().unwrap_or((1, 1));
    let fill = |pieces: &mut Vec<Piece>| {
        for piece in pieces.iter_mut() {
            if let Piece::Count { size, reverse, base } = piece {
                let value = if *reverse { total - number + *base } else { number + *base - 1 };
                *piece = Piece::Text(format!("{value:0size$}", size = *size));
            }
        }
    };
    node.name.iter_mut().for_each(fill);
    node.text.iter_mut().for_each(fill);
    node.attributes.iter_mut().flatten().filter_map(|a| a.value.as_mut()).for_each(fill);
    node
}

/// Replaces names that stand for more than an element of that name.
fn resolve(nodes: Vec<Node>, table: &HashMap<String, String>, jsx: bool, stack: &mut Vec<String>) -> Vec<Node> {
    let mut out = Vec::new();
    for mut node in nodes {
        let name = node.tag().unwrap_or_default();
        let known = table.get(&name).filter(|_| !stack.contains(&name)).and_then(|s| parse(s, jsx));
        let Some(known) = known else {
            node.children = resolve(node.children, table, jsx, stack);
            out.push(node);
            continue;
        };
        stack.push(name);
        let mut known = resolve(repeat(known, &mut Vec::new(), &[]), table, jsx, stack);
        stack.pop();
        for top in &mut known {
            if let Some(own) = &node.attributes {
                top.attributes.get_or_insert_with(Vec::new).extend(own.iter().cloned());
            }
            top.closed |= node.closed;
            if node.text.is_some() {
                top.text = node.text.clone();
            }
        }
        let children = resolve(std::mem::take(&mut node.children), table, jsx, stack);
        if let Some(last) = known.last_mut() {
            last.innermost().children.extend(children);
        }
        out.append(&mut known);
    }
    out
}

/// Names elements that were only given a class or an attribute, going by what they are in.
fn name_them(nodes: &mut [Node], parent: &str, jsx: bool) {
    for node in nodes {
        if node.name.is_none() && node.attributes.is_some() {
            let name = match parent.to_lowercase().as_str() {
                "p" => "span",
                "ul" | "ol" => "li",
                "table" | "tbody" | "thead" | "tfoot" => "tr",
                "tr" => "td",
                "colgroup" => "col",
                "select" | "optgroup" => "option",
                "audio" | "video" => "source",
                "object" => "param",
                "map" => "area",
                other if INLINE.contains(&other) => "span",
                _ => "div",
            };
            node.name = Some(vec![Piece::Text(name.into())]);
        }
        merge(node, jsx);
        let own = node.tag().unwrap_or_else(|| parent.to_string());
        name_them(&mut node.children, &own, jsx);
    }
}

/// Joins classes, and lets the last of other attributes with the same name win.
fn merge(node: &mut Node, jsx: bool) {
    let Some(attributes) = node.attributes.take() else { return };
    let mut out: Vec<Attribute> = Vec::new();
    for mut attribute in attributes {
        if let Some(known) = out.iter_mut().find(|a| a.name == attribute.name) {
            match (&mut known.value, attribute.value.take()) {
                (Some(own), Some(more)) if attribute.name == "class" => {
                    own.push(Piece::Text(" ".into()));
                    own.extend(more);
                }
                (own, Some(more)) => *own = Some(more),
                _ => {}
            }
            known.expression |= attribute.expression;
            known.boolean |= attribute.boolean;
        } else {
            out.push(attribute);
        }
    }
    if jsx {
        for attribute in &mut out {
            match attribute.name.as_str() {
                "class" => attribute.name = "className".into(),
                "for" => attribute.name = "htmlFor".into(),
                _ => {}
            }
        }
    }
    node.attributes = Some(out);
}

struct Writer {
    out: String,
    level: usize,
    field: u32,
    syntax: Syntax,
}

impl Writer {
    fn line(&mut self) {
        self.out.push('\n');
        self.out.extend(std::iter::repeat_n('\t', self.level));
    }

    fn pieces(&mut self, pieces: &[Piece]) {
        let mut largest = None;
        for piece in pieces {
            match piece {
                Piece::Text(text) => {
                    for (index, line) in text.split('\n').enumerate() {
                        if index > 0 {
                            self.line();
                        }
                        self.out.push_str(line);
                    }
                }
                Piece::Field(number, name) => {
                    self.out.push_str(&field(self.field + number, name));
                    largest = largest.max(Some(*number));
                }
                Piece::Count { .. } => {}
            }
        }
        if let Some(largest) = largest {
            self.field += largest + 1;
        }
    }

    fn formats(&self, items: &[Node], index: usize, parent: Option<&Node>) -> bool {
        let node = &items[index];
        if index == 0 && parent.is_none() || parent.is_some_and(Node::is_text) && items.len() == 1 {
            return false;
        }
        if node.is_text() {
            let text = |at: Option<usize>| at.and_then(|a| items.get(a)).is_some_and(Node::is_text);
            let breaks = node.text.iter().flatten().any(|p| matches!(p, Piece::Text(t) if t.contains('\n')));
            let holds = node.text.iter().flatten().any(|p| matches!(p, Piece::Field(..))) && !node.children.is_empty();
            if text(index.checked_sub(1)) || text(Some(index + 1)) || breaks || holds {
                return true;
            }
        }
        if !node.is_inline() {
            return true;
        }
        if index == 0 {
            if items.iter().any(|i| !i.is_inline()) {
                return true;
            }
        } else if !items[index - 1].is_inline() {
            return true;
        }
        // Three or more in a row are easier to read below each other.
        let before = items[..index].iter().rev().take_while(|i| i.is_inline()).count();
        let after = items[index + 1..].iter().take_while(|i| i.is_inline()).count();
        before + 1 + after >= 3 || (0..node.children.len()).any(|i| self.formats(&node.children, i, Some(node)))
    }

    fn node(&mut self, items: &[Node], index: usize, parent: Option<&Node>) {
        let node = &items[index];
        let formats = self.formats(items, index, parent);
        let deeper = usize::from(parent.is_some_and(|p| !p.is_text() && p.tag().as_deref() != Some("html")));
        self.level += deeper;
        if formats {
            self.line();
        }
        if let Some(name) = &node.name {
            let name = plain(name);
            self.out.push_str(&format!("<{name}"));
            for attribute in node.attributes.iter().flatten() {
                self.attribute(attribute);
            }
            let empty = node.children.is_empty() && node.text.is_none();
            if node.closed && empty {
                self.out.push_str(match self.syntax {
                    Syntax::Html => ">",
                    Syntax::Jsx => " />",
                    _ => "/>",
                });
            } else {
                self.out.push('>');
                if !self.around(node) {
                    if let Some(text) = &node.text {
                        let breaks = text.iter().any(|p| matches!(p, Piece::Text(t) if t.contains('\n')));
                        if breaks {
                            self.level += 1;
                            self.line();
                        }
                        self.pieces(text);
                        if breaks {
                            self.level -= 1;
                            self.line();
                        }
                    }
                    self.children(node);
                    if empty {
                        let open = name == "body";
                        if open {
                            self.level += 1;
                            self.line();
                        }
                        self.pieces(&[Piece::Field(0, String::new())]);
                        if open {
                            self.level -= 1;
                            self.line();
                        }
                    }
                }
                self.out.push_str(&format!("</{name}>"));
            }
        } else if !self.around(node) && let Some(text) = &node.text {
            self.pieces(text);
            self.children(node);
        }
        if formats && index + 1 == items.len() && let Some(parent) = parent {
            let level = self.level;
            self.level -= usize::from(!parent.is_text()).min(deeper);
            self.line();
            self.level = level;
        }
        self.level -= deeper;
    }

    fn children(&mut self, node: &Node) {
        for index in 0..node.children.len() {
            self.node(&node.children, index, Some(node));
        }
    }

    /// Puts the children where the text of their parent has a field.
    fn around(&mut self, node: &Node) -> bool {
        let Some(text) = node.text.as_ref().filter(|_| !node.children.is_empty()) else { return false };
        let Some(at) = text.iter().position(|p| matches!(p, Piece::Field(..))) else { return false };
        self.pieces(&text[..at]);
        self.children(node);
        self.pieces(&text[at + 1..]);
        true
    }

    fn attribute(&mut self, attribute: &Attribute) {
        self.out.push_str(&format!(" {}", attribute.name));
        let boolean = attribute.boolean || BOOLEAN.contains(&attribute.name.to_lowercase().as_str());
        match &attribute.value {
            Some(value) => {
                let (open, close) = if attribute.expression { ('{', '}') } else { ('"', '"') };
                self.out.push('=');
                self.out.push(open);
                self.pieces(value);
                self.out.push(close);
            }
            None if boolean && self.syntax == Syntax::Jsx => {}
            None if boolean => self.out.push_str(&format!("=\"{}\"", attribute.name)),
            None => {
                self.out.push_str("=\"");
                self.pieces(&[Piece::Field(0, String::new())]);
                self.out.push('"');
            }
        }
    }
}

fn markup(abbreviation: &str, syntax: Syntax, wrapped: Option<&str>) -> Option<String> {
    let jsx = syntax == Syntax::Jsx;
    let table = if syntax == Syntax::Xml { &TABLES.xsl } else { &TABLES.markup };
    let lines: Vec<&str> = wrapped.into_iter().flat_map(str::lines).filter(|l| !l.trim().is_empty()).collect();
    let by_line = abbreviation.contains('*') && parse(abbreviation, jsx)?.iter().any(has_open_repeat);
    let nodes = repeat(parse(abbreviation, jsx)?, &mut Vec::new(), if by_line { &lines } else { &[] });
    let mut nodes = resolve(nodes, table, jsx, &mut Vec::new());
    lorem(&mut nodes, 0);
    name_them(&mut nodes, "", jsx);
    if let (Some(text), false) = (wrapped, by_line)
        && let Some(last) = nodes.last_mut()
    {
        last.innermost().text = Some(vec![Piece::Text(text.trim_matches('\n').to_string())]);
    }
    let mut writer = Writer { out: String::new(), level: 0, field: 1, syntax };
    for index in 0..nodes.len() {
        writer.node(&nodes, index, None);
    }
    Some(writer.out)
}

fn has_open_repeat(node: &Node) -> bool {
    node.repeat == Some(0) || node.children.iter().any(has_open_repeat)
}

/// Whether what `abbreviation` gives is worth offering. Any word could be an element of that name.
pub fn is_worth(abbreviation: &str, syntax: Syntax) -> bool {
    if syntax.is_style() {
        return true;
    }
    if abbreviation.is_empty() || abbreviation.ends_with(['+', '>', '^', '*', '.', '#', '-', ':', '$', '@', '(', '[', '{', '/']) {
        return false;
    }
    let word = abbreviation.chars().all(char::is_alphanumeric);
    if !word {
        // Such as `a.b` in a sentence or a call: something has to look like an element.
        let first = abbreviation.split(['.', '#', '[', '{', '>', '+', '*', ':', '/', '^', '(']).next().unwrap_or("");
        return first.is_empty() || is_tag(first) || first.contains('-') || syntax == Syntax::Xml || syntax == Syntax::Jsx && first.starts_with(char::is_uppercase);
    }
    is_tag(abbreviation) || TABLES.markup.contains_key(abbreviation) || syntax == Syntax::Jsx && abbreviation.starts_with(char::is_uppercase) || lorem_words(abbreviation).is_some()
}

pub fn is_tag(name: &str) -> bool {
    const TAGS: &[&str] = &[
        "a", "abbr", "address", "area", "article", "aside", "audio", "b", "base", "bdi", "bdo", "blockquote", "body", "br", "button", "canvas", "caption", "center", "cite", "code", "col", "colgroup",
        "data", "datalist", "dd", "del", "details", "dfn", "dialog", "div", "dl", "dt", "em", "embed", "fieldset", "figcaption", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "head",
        "header", "hgroup", "hr", "html", "i", "iframe", "img", "input", "ins", "kbd", "label", "legend", "li", "link", "main", "map", "mark", "menu", "meta", "meter", "nav", "noscript", "object", "ol",
        "optgroup", "option", "output", "p", "param", "picture", "pre", "progress", "q", "rp", "rt", "ruby", "s", "samp", "script", "search", "section", "select", "slot", "small", "source", "span",
        "strong", "style", "sub", "summary", "sup", "svg", "table", "tbody", "td", "template", "textarea", "tfoot", "th", "thead", "time", "title", "tr", "track", "u", "ul", "var", "video", "wbr",
    ];
    TAGS.binary_search(&name).is_ok()
}

fn lorem_words(name: &str) -> Option<usize> {
    let rest = name.strip_prefix("lorem").or(name.strip_prefix("lipsum"))?;
    if rest.is_empty() { Some(30) } else { rest.parse().ok().filter(|n| (1..=2000).contains(n)) }
}

/// `lorem10` is so many words to fill a page with.
fn lorem(nodes: &mut [Node], mut seed: usize) {
    const WORDS: &[&str] = &[
        "exercitationem", "perferendis", "perspiciatis", "laborum", "eveniet", "sunt", "iure", "nam", "nobis", "eum", "cum", "officiis", "excepturi", "odio", "quasi", "aut", "quisquam", "vel",
        "eligendi", "itaque", "non", "odit", "tempore", "quaerat", "dignissimos", "facilis", "neque", "nihil", "expedita", "vitae", "vero", "nisi", "animi", "cumque", "pariatur", "velit", "modi",
        "natus", "iusto", "eaque", "sequi", "illo", "sed", "ex", "et", "voluptatibus", "tempora", "veritatis", "ratione", "assumenda", "incidunt", "nostrum", "placeat", "aliquid", "fuga", "provident",
    ];
    const FIRST: &[&str] = &["Lorem", "ipsum", "dolor", "sit", "amet", "consectetur", "adipisicing", "elit."];
    for node in nodes {
        if let Some(count) = node.tag().as_deref().and_then(lorem_words) {
            let mut text: Vec<String> = FIRST.iter().take(if seed == 0 { count } else { 0 }).map(|w| w.to_string()).collect();
            let mut begins = true;
            while text.len() < count {
                seed = seed.wrapping_mul(31).wrapping_add(text.len() * 7 + 11);
                let word = WORDS[seed % WORDS.len()];
                let word = if begins { word[..1].to_uppercase() + &word[1..] } else { word.to_string() };
                begins = text.len() % 9 == 8 || text.len() + 1 == count;
                text.push(if begins { word + "." } else { word });
            }
            seed += 1;
            node.name = None;
            node.text = Some(vec![Piece::Text(text.join(" "))]);
        }
        lorem(&mut node.children, seed);
    }
}

// Style sheets.

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Word(String),
    /// As it was written, and its unit.
    Number(String, String),
    Color(String),
    Text(String),
    Field(u32, String),
    Call(String, Vec<Vec<Token>>),
}

/// A shorthand for a property with values to choose from, or for any text.
struct Style {
    key: String,
    /// The name of the property; `None` for a piece of text.
    property: Option<String>,
    raw: String,
    values: Vec<Vec<Vec<Token>>>,
}

const KEYWORDS: &[&str] = &["auto", "inherit", "unset", "none"];
const UNITLESS: &[&str] = &["z-index", "line-height", "opacity", "font-weight", "zoom", "flex", "flex-grow", "flex-shrink"];

impl Style {
    fn read(key: &str, value: &str) -> Style {
        let name_end = value.find(|c: char| !(c.is_ascii_lowercase() || c == '-')).unwrap_or(value.len());
        let (name, rest) = value.split_at(name_end);
        let rest = rest.trim();
        let is_property = !name.is_empty() && (rest.is_empty() || rest.starts_with(':') && !rest.contains(['\n', '{']) || rest.starts_with(':') && rest.contains("${") && !rest.contains('\n'));
        if !is_property {
            return Style { key: key.into(), property: None, raw: value.into(), values: Vec::new() };
        }
        let rest = rest.trim_start_matches(':').trim().trim_end_matches(';');
        let values = if rest.is_empty() { Vec::new() } else { split(rest, '|').iter().map(|v| tokens(v)).collect() };
        Style { key: key.into(), property: Some(name.into()), raw: String::new(), values }
    }

    /// The words its values can be.
    fn keywords(&self) -> impl Iterator<Item = (&str, &Token)> {
        self.values.iter().flatten().flatten().filter_map(|t| match t {
            Token::Word(word) => Some((word.as_str(), t)),
            Token::Call(name, _) => Some((name.as_str(), t)),
            Token::Field(_, name) if !name.trim().is_empty() => Some((name.trim(), t)),
            _ => None,
        })
    }
}

/// Splits at a character, but not inside of parentheses, braces and quotes.
fn split(text: &str, at: char) -> Vec<String> {
    let mut out = vec![String::new()];
    let (mut depth, mut quote) = (0, None);
    for c in text.chars() {
        match c {
            '\'' | '"' if quote == Some(c) => quote = None,
            '\'' | '"' if quote.is_none() => quote = Some(c),
            '(' | '{' if quote.is_none() => depth += 1,
            ')' | '}' if quote.is_none() => depth -= 1,
            _ => {}
        }
        if c == at && depth == 0 && quote.is_none() {
            out.push(String::new());
        } else {
            out.last_mut().expect("there is one").push(c);
        }
    }
    out
}

/// Reads a value as style sheets have it, as lists separated by commas.
fn tokens(text: &str) -> Vec<Vec<Token>> {
    split(text, ',').iter().map(|part| {
        let chars: Vec<char> = part.trim().chars().collect();
        let mut out = Vec::new();
        let mut at = 0;
        while at < chars.len() {
            let from = at;
            match chars[at] {
                c if c.is_whitespace() => at += 1,
                '$' if chars.get(at + 1) == Some(&'{') => {
                    let end = chars[at..].iter().position(|c| *c == '}').map_or(chars.len(), |e| at + e);
                    let inside: String = chars[at + 2..end].iter().collect();
                    let (number, name) = inside.split_once(':').unwrap_or((&inside, ""));
                    out.push(Token::Field(number.parse().unwrap_or(0), name.into()));
                    at = end + 1;
                }
                q @ ('\'' | '"') => {
                    at += 1;
                    while at < chars.len() && chars[at] != q {
                        at += 1;
                    }
                    at = (at + 1).min(chars.len());
                    out.push(Token::Text(chars[from..at].iter().collect()));
                }
                _ => {
                    while at < chars.len() && !chars[at].is_whitespace() && !matches!(chars[at], '(' | '$' | '\'' | '"') {
                        at += 1;
                    }
                    let word: String = chars[from..at].iter().collect();
                    if chars.get(at) == Some(&'(') {
                        let mut depth = 0;
                        let open = at;
                        while at < chars.len() {
                            depth += i32::from(chars[at] == '(') - i32::from(chars[at] == ')');
                            at += 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        let inside: String = chars[open + 1..at.saturating_sub(1).max(open + 1)].iter().collect();
                        out.push(Token::Call(word, tokens(&inside)));
                    } else {
                        out.push(Token::Word(word));
                    }
                }
            }
            if at == from {
                at += 1;
            }
        }
        out
    }).collect()
}

/// How well a shorthand fits a key: 1 is exactly, 0 not at all.
fn score(short: &str, key: &str, partial: bool) -> f32 {
    let (a, b): (Vec<char>, Vec<char>) = (short.to_lowercase().chars().collect(), key.to_lowercase().chars().collect());
    if a == b {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() || a[0] != b[0] || !partial && a.len() > b.len() {
        return 0.0;
    }
    let (least, most) = (a.len().min(b.len()), a.len().max(b.len()));
    let sum = |n: usize| (n * (n + 1) / 2) as f32;
    let (mut i, mut j) = (1, 1);
    let mut score = most as f32;
    while i < a.len() {
        let (mut found, mut acronym) = (false, false);
        while j < b.len() {
            if a[i] == b[j] {
                found = true;
                score += (most - if acronym { i } else { j }) as f32;
                break;
            }
            // What follows a dash counts like the beginning.
            acronym = b[j] == '-';
            j += 1;
        }
        if !found {
            if !partial {
                return 0.0;
            }
            break;
        }
        i += 1;
    }
    score * (i as f32 / most as f32) / (sum(most) - sum(most - least))
}

fn best<'a, T>(short: &str, items: impl Iterator<Item = (&'a str, T)>, partial: bool) -> Option<(&'a str, T)> {
    let mut found: Option<(f32, (&str, T))> = None;
    for (key, item) in items {
        let own = score(short, key, partial);
        if own == 1.0 {
            return Some((key, item));
        }
        if own > 0.0 && found.as_ref().is_none_or(|(most, _)| own >= *most) {
            found = Some((own, (key, item)));
        }
    }
    found.map(|(_, item)| item)
}

/// The part of a shorthand that is not in the key it was matched with.
fn unmatched<'a>(short: &'a str, key: &str) -> &'a str {
    let mut from = 0;
    for (at, c) in short.char_indices() {
        match key[from..].find(c) {
            Some(found) => from += found + c.len_utf8(),
            None => return &short[at..],
        }
    }
    ""
}

/// A color as written after `#`, or what else begins there.
fn short_color(digits: &str) -> String {
    let short = |hex: String| -> String {
        let c: Vec<char> = hex.chars().collect();
        if c.len() == 6 && c[0] == c[1] && c[2] == c[3] && c[4] == c[5] { format!("#{}{}{}", c[0], c[2], c[4]) } else { format!("#{hex}") }
    };
    let digits = digits.to_lowercase();
    match digits.len() {
        0 => "#000".into(),
        1 => short(digits.repeat(6)),
        2 => short(digits.repeat(3)),
        3 => short(digits.chars().flat_map(|c| [c, c]).collect()),
        _ => short(digits),
    }
}

/// One property of an abbreviation: name, values and whether it is important.
fn property(text: &str) -> Option<(String, Vec<Vec<Token>>, bool)> {
    let (text, important) = match text.strip_suffix('!') {
        Some(rest) => (rest, true),
        None => (text, false),
    };
    let chars: Vec<char> = text.chars().collect();
    let mut at = 0;
    while at < chars.len() && (chars[at].is_ascii_alphabetic() || chars[at] == '@' || chars[at] == '-' && chars.get(at + 1).is_some_and(|c| c.is_ascii_alphabetic())) {
        at += 1;
    }
    let name: String = chars[..at].iter().collect();
    let mut values: Vec<Vec<Token>> = vec![Vec::new()];
    while at < chars.len() {
        match chars[at] {
            ',' => {
                values.push(Vec::new());
                at += 1;
            }
            ':' | ' ' => at += 1,
            // Between two values it only separates them.
            '-' if !values.last()?.is_empty() && chars.get(at + 1) != Some(&'-') && !matches!(chars.get(at.wrapping_sub(1)), Some('-')) => at += 1,
            '-' if chars.get(at + 1) == Some(&'-') => at += 1,
            '#' => {
                let from = at + 1;
                at += 1;
                while at < chars.len() && chars[at].is_ascii_hexdigit() && at - from < 8 {
                    at += 1;
                }
                let digits: String = chars[from..at].iter().collect();
                if digits.is_empty() && chars.get(at) == Some(&'t') {
                    at += 1;
                    values.last_mut()?.push(Token::Color("transparent".into()));
                } else {
                    values.last_mut()?.push(Token::Color(short_color(&digits)));
                }
            }
            c if c.is_ascii_digit() || c == '.' || c == '-' => {
                let from = at;
                at += 1;
                while at < chars.len() && (chars[at].is_ascii_digit() || chars[at] == '.') {
                    at += 1;
                }
                let number: String = chars[from..at].iter().collect();
                let unit_from = at;
                while at < chars.len() && (chars[at].is_ascii_alphabetic() || chars[at] == '%') {
                    at += 1;
                }
                if !number.contains(|c: char| c.is_ascii_digit()) {
                    return None;
                }
                values.last_mut()?.push(Token::Number(number, chars[unit_from..at].iter().collect()));
            }
            '\'' | '"' | '$' => {
                let rest: String = chars[at..].iter().collect();
                values.last_mut()?.extend(tokens(&rest).into_iter().flatten());
                break;
            }
            c if c.is_ascii_alphabetic() => {
                let from = at;
                while at < chars.len() && (chars[at].is_ascii_alphanumeric() || chars[at] == '-') {
                    at += 1;
                }
                let word: String = chars[from..at].iter().collect();
                if chars.get(at) == Some(&'(') {
                    let rest: String = chars[at..].iter().collect();
                    let end = rest.rfind(')')?;
                    values.last_mut()?.push(Token::Call(word, tokens(&rest[1..end])));
                    at += rest[..=end].chars().count();
                } else {
                    values.last_mut()?.push(Token::Word(word));
                }
            }
            _ => return None,
        }
    }
    values.retain(|v| !v.is_empty());
    Some((name, values, important))
}

fn styles(abbreviation: &str, syntax: Syntax) -> Option<String> {
    let mut out = Vec::new();
    let mut number = 1;
    for part in split(abbreviation, '+') {
        let (name, mut values, important) = property(&part)?;
        if name.is_empty() {
            return None;
        }
        let known = best(&name, TABLES.styles.iter().map(|s| (s.key.as_str(), s)), true)?.1;
        let mut write = |tokens: &[Vec<Token>], wrap: bool| -> String {
            let mut largest = 0;
            let text = tokens.iter().map(|t| write_tokens(t, number, wrap, &mut largest)).collect::<Vec<_>>().join(", ");
            number += largest;
            text
        };
        let Some(property) = &known.property else {
            if unmatched(&name, &known.key) != "" {
                return None;
            }
            // A piece of text with fields.
            let mut text = String::new();
            let mut rest = known.raw.as_str();
            while let Some(at) = rest.find("${") {
                text.push_str(&rest[..at]);
                let Some(end) = rest[at..].find('}') else { break };
                let (index, name) = rest[at + 2..at + end].split_once(':').unwrap_or((&rest[at + 2..at + end], ""));
                let index: u32 = index.parse().unwrap_or(0);
                text.push_str(&field(if index == 0 { 99 } else { index }, name));
                rest = &rest[at + end + 1..];
            }
            text.push_str(rest);
            out.push(text);
            continue;
        };
        // `dib` is `d` with a value that did not match.
        let rest = unmatched(&name, &known.key);
        if !rest.is_empty() {
            if !values.is_empty() {
                return None;
            }
            values = vec![vec![keyword(rest, known, property)?]];
        }
        let text = if values.is_empty() {
            match known.values.first() {
                Some(first) => {
                    let has_field = first.iter().flatten().any(|t| matches!(t, Token::Field(..)) || matches!(t, Token::Call(_, args) if args.iter().flatten().any(|a| matches!(a, Token::Field(..)))));
                    write(first, known.values.len() > 1 && !has_field)
                }
                None => field(99, ""),
            }
        } else {
            for token in values.iter_mut().flatten() {
                match token {
                    Token::Word(word) => {
                        if let Some(better) = keyword(word, known, property) {
                            *token = better;
                        }
                    }
                    Token::Number(number, unit) => {
                        *unit = match unit.as_str() {
                            "e" => "em".into(),
                            "p" => "%".into(),
                            "x" => "ex".into(),
                            "r" => "rem".into(),
                            "" if number.trim_start_matches('-') == "0" || UNITLESS.contains(&property.as_str()) => String::new(),
                            "" => if number.contains('.') { "em".into() } else { "px".into() },
                            other => other.into(),
                        };
                    }
                    _ => {}
                }
            }
            write(&values, false)
        };
        let end = if syntax == Syntax::Sass { "" } else { ";" };
        out.push(format!("{property}: {text}{}{end}", if important { " !important" } else { "" }));
    }
    Some(out.join("\n"))
}

/// The word a shorthand for a value stands for.
fn keyword(short: &str, known: &Style, property: &str) -> Option<Token> {
    let own = best(short, known.keywords(), false);
    // More specific properties know more words: `background-repeat` for `background`.
    let near = || TABLES.styles.iter().filter(|s| s.property.as_deref().is_some_and(|p| p.starts_with(property) && p[property.len()..].starts_with('-'))).find_map(|s| best(short, s.keywords(), false));
    let found = own.or_else(near).map(|(word, token)| match token {
        Token::Field(..) => Token::Word(word.to_string()),
        token => token.clone(),
    });
    found.or_else(|| best(short, KEYWORDS.iter().map(|k| (*k, ())), false).map(|(word, _)| Token::Word(word.to_string())))
}

/// Writes tokens with spaces between them. `wrap` makes each word a field, to be typed over.
fn write_tokens(tokens: &[Token], number: u32, wrap: bool, largest: &mut u32) -> String {
    let mut out = String::new();
    let mut before_field = false;
    for (index, token) in tokens.iter().enumerate() {
        let is_field = matches!(token, Token::Field(..));
        if index > 0 && !(is_field && before_field && matches!(&tokens[index - 1], Token::Field(_, name) if name.ends_with(' '))) {
            out.push(' ');
        }
        before_field = is_field;
        let mut place = |name: &str, index: u32| {
            *largest = (*largest).max(index);
            field(number + index - 1, name)
        };
        match token {
            Token::Word(word) if wrap => out.push_str(&{
                let next = *largest + 1;
                field_next(largest, number, next, word)
            }),
            Token::Word(word) | Token::Color(word) | Token::Text(word) => out.push_str(word),
            Token::Number(value, unit) => {
                let value = value.trim_start_matches('+');
                let shown = value.parse::<f64>().map_or_else(|_| value.to_string(), |v| v.to_string());
                out.push_str(&format!("{shown}{unit}"));
            }
            Token::Field(index, name) => out.push_str(&place(name, if *index == 0 { 90 } else { *index })),
            Token::Call(name, args) => {
                let args: Vec<String> = args.iter().map(|a| write_tokens(a, number, false, largest)).collect();
                out.push_str(&format!("{name}({})", args.join(", ")));
            }
        }
    }
    out
}

fn field_next(largest: &mut u32, number: u32, next: u32, word: &str) -> String {
    *largest = next;
    field(number + next - 1, word)
}

// Finding the abbreviation before the cursor.

/// The abbreviation that ends at the end of `line`, in characters from its start.
pub fn extract(line: &str, styles: bool) -> Option<(usize, String)> {
    let chars: Vec<char> = line.chars().collect();
    let mut at = chars.len();
    let mut stack: Vec<char> = Vec::new();
    let partner = |c: char| match c {
        '[' => ']',
        '(' => ')',
        _ => '}',
    };
    while at > 0 {
        let c = chars[at - 1];
        if stack.contains(&'}') && c != '}' && c != '{' {
            at -= 1;
            continue;
        }
        let closes = c == ')' || !styles && matches!(c, ']' | '}');
        let opens = c == '(' || !styles && matches!(c, '[' | '{');
        if closes {
            stack.push(c);
        } else if opens {
            if stack.pop() != Some(partner(c)) {
                break;
            }
        } else if stack.contains(&']') || stack.contains(&'}') {
            at -= 1;
            continue;
        } else if ends_tag(&chars[..at]) || !(c.is_ascii_alphanumeric() || "#.*:$-_!@%^+>/".contains(c) || styles && matches!(c, ',' | '\'')) {
            break;
        }
        at -= 1;
    }
    if !stack.is_empty() {
        return None;
    }
    while at < chars.len() && "*+>^".contains(chars[at]) {
        at += 1;
    }
    (at < chars.len()).then(|| (at, chars[at..].iter().collect()))
}

/// Whether a text ends with `<div class="a">` or `</div>`.
fn ends_tag(chars: &[char]) -> bool {
    if chars.last() != Some(&'>') {
        return false;
    }
    let mut at = chars.len() - 1;
    let mut quote = None;
    while at > 0 {
        let c = chars[at - 1];
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '<') => return chars.get(at).is_some_and(|c| c.is_ascii_alphabetic() || *c == '/'),
            (None, '>') => return false,
            _ => {}
        }
        at -= 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn html(abbreviation: &str) -> String {
        expand(abbreviation, Syntax::Html, None).unwrap_or_else(|| "nothing".into())
    }

    fn css(abbreviation: &str) -> String {
        expand(abbreviation, Syntax::Css, None).unwrap_or_else(|| "nothing".into())
    }

    #[test]
    fn markup_is_written_as_emmet_writes_it() {
        assert_eq!(html("div"), "<div>${0}</div>");
        assert_eq!(html("ul>li.item$*2"), "<ul>\n\t<li class=\"item1\">${1}</li>\n\t<li class=\"item2\">${0}</li>\n</ul>");
        assert_eq!(html("a.b#c[title=x y]{Hi}"), "<a href=\"${1}\" class=\"b\" id=\"c\" title=\"x\" y=\"${0}\">Hi</a>");
        assert_eq!(html(".a>.b+em>.c"), "<div class=\"a\">\n\t<div class=\"b\">${1}</div>\n\t<em><span class=\"c\">${0}</span></em>\n</div>");
        assert_eq!(html("div>p^h1"), "<div>\n\t<p>${1}</p>\n</div>\n<h1>${0}</h1>");
        assert_eq!(html("(header>nav)+footer"), "<header>\n\t<nav>${1}</nav>\n</header>\n<footer>${0}</footer>");
        assert_eq!(html("img"), "<img src=\"${1}\" alt=\"${0}\">");
        assert_eq!(html("table>.r>.c"), "<table>\n\t<tr class=\"r\">\n\t\t<td class=\"c\">${0}</td>\n\t</tr>\n</table>");
        assert_eq!(html("h$$@3*2"), "<h03>${1}</h03>\n<h04>${0}</h04>");
        assert_eq!(html("input:c"), "<input type=\"checkbox\" name=\"${1}\" id=\"${0}\">");
        assert!(html("!").starts_with("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n\t<meta charset=\"UTF-8\">"), "{}", html("!"));
        assert_eq!(html("ul>"), "nothing");
        assert_eq!(expand("Foo.Bar>.x+img/", Syntax::Jsx, None).unwrap(), "<Foo.Bar>\n\t<div className=\"x\">${1}</div>\n\t<img src=\"${2}\" alt=\"${0}\" />\n</Foo.Bar>");
    }

    #[test]
    fn text_can_be_wrapped() {
        assert_eq!(expand("ul>li*", Syntax::Html, Some("one\ntwo")).unwrap(), "<ul>\n\t<li>one</li>\n\t<li>two</li>\n</ul>");
        assert_eq!(expand("p>b", Syntax::Html, Some("some $text")).unwrap(), "<p><b>some \\$text</b></p>");
    }

    #[test]
    fn styles_are_written_as_emmet_writes_them() {
        assert_eq!(css("m10"), "margin: 10px;");
        assert_eq!(css("m10-20"), "margin: 10px 20px;");
        assert_eq!(css("m-10--5"), "margin: -10px -5px;");
        assert_eq!(css("p1.5"), "padding: 1.5em;");
        assert_eq!(css("w100p"), "width: 100%;");
        assert_eq!(css("dib"), "display: inline-block;");
        assert_eq!(css("d:n"), "display: none;");
        assert_eq!(css("posa"), "position: absolute;");
        assert_eq!(css("c#f"), "color: #fff;");
        assert_eq!(css("bgc#1e2a3b!"), "background-color: #1e2a3b !important;");
        assert_eq!(css("m"), "margin: ${0};");
        assert_eq!(css("lh1.5+op.5"), "line-height: 1.5;\nopacity: 0.5;");
        assert_eq!(css("c"), "color: ${0:#000};");
        assert_eq!(css("pos"), "position: ${0:relative};");
        assert_eq!(css("zz9"), "nothing");
    }

    #[test]
    fn abbreviations_are_found_before_the_cursor() {
        let found = |line: &str| extract(line, false);
        assert_eq!(found("<div>ul>li"), Some((5, "ul>li".into())));
        assert_eq!(found("  text a[title=\"b c\"]{d e}"), Some((7, "a[title=\"b c\"]{d e}".into())));
        assert_eq!(found("<p class=\"a>b\">"), None);
        assert_eq!(found("a (b"), Some((3, "b".into())));
        assert_eq!(extract("\tm10", true), Some((1, "m10".into())));
        assert_eq!(extract("a { color: rgb(1,2,3)", true).map(|f| f.1), Some("rgb(1,2,3)".into()));
    }

    #[test]
    fn plain_words_are_no_abbreviations() {
        assert!(is_worth("div", Syntax::Html) && is_worth("ul>li", Syntax::Html) && is_worth("my-tag", Syntax::Html) && is_worth("Foo", Syntax::Jsx));
        assert!(!is_worth("hello", Syntax::Html) && !is_worth("foo.bar", Syntax::Jsx) && !is_worth("div>", Syntax::Html));
    }
}
