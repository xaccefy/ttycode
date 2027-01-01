//! TextMate grammars: read from JSON or a property list, and compiled to rules.
//!
//! This follows `vscode-textmate`, so that the grammars VS Code ships behave as they do there.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use onig::{RegexOptions, Region, SearchOptions, Syntax};
use serde_json::Value;

use super::selector::Selector;

pub type RuleId = usize;
type RawId = usize;

/// A rule as the grammar's file has it.
#[derive(Default)]
struct RawRule {
    name: Option<Name>,
    content_name: Option<Name>,
    matches: Option<String>,
    begin: Option<String>,
    end: Option<String>,
    while_: Option<String>,
    captures: Option<Vec<(usize, RawId)>>,
    begin_captures: Option<Vec<(usize, RawId)>>,
    end_captures: Option<Vec<(usize, RawId)>>,
    while_captures: Option<Vec<(usize, RawId)>>,
    patterns: Option<Vec<RawId>>,
    repository: Option<HashMap<String, RawId>>,
    include: Option<String>,
    apply_end_last: bool,
}

/// A grammar's file.
pub struct RawGrammar {
    pub scope: String,
    rules: Vec<RawRule>,
    root: RawId,
    injections: Vec<(String, RawId)>,
    injection_selector: Option<String>,
}

impl RawGrammar {
    pub fn from_bytes(bytes: &[u8]) -> Option<RawGrammar> {
        let text = std::str::from_utf8(bytes).ok()?;
        let value = if text.trim_start().starts_with('<') {
            crate::theme::plist::parse(text)?
        } else {
            serde_json::from_str(text).ok().or_else(|| crate::jsonc::parse(text))?
        };
        RawGrammar::from_value(&value)
    }

    pub fn from_value(value: &Value) -> Option<RawGrammar> {
        let scope = value["scopeName"].as_str()?.to_string();
        let mut grammar = RawGrammar { scope, rules: Vec::new(), root: 0, injections: Vec::new(), injection_selector: None };
        let root = RawRule {
            name: Some(Name::new(&grammar.scope)),
            patterns: Some(grammar.add_all(&value["patterns"])),
            repository: grammar.add_named(&value["repository"]),
            ..RawRule::default()
        };
        grammar.rules.push(root);
        grammar.root = grammar.rules.len() - 1;
        for (selector, rule) in value["injections"].as_object().into_iter().flatten() {
            let id = grammar.add(rule);
            grammar.injections.push((selector.clone(), id));
        }
        grammar.injection_selector = value["injectionSelector"].as_str().map(str::to_string);
        Some(grammar)
    }

    fn add_all(&mut self, list: &Value) -> Vec<RawId> {
        list.as_array().into_iter().flatten().map(|rule| self.add(rule)).collect()
    }

    fn add_named(&mut self, map: &Value) -> Option<HashMap<String, RawId>> {
        Some(map.as_object()?.iter().map(|(name, rule)| (name.clone(), self.add(rule))).collect())
    }

    fn add_captures(&mut self, value: &Value) -> Option<Vec<(usize, RawId)>> {
        match value {
            Value::Object(map) => Some(
                map.iter().filter_map(|(key, rule)| Some((key.parse().ok()?, self.add(rule)))).collect(),
            ),
            Value::Array(list) => Some(list.iter().enumerate().map(|(i, rule)| (i, self.add(rule))).collect()),
            _ => None,
        }
    }

    fn add(&mut self, value: &Value) -> RawId {
        let text = |key: &str| value[key].as_str().map(str::to_string);
        let rule = RawRule {
            name: value["name"].as_str().map(Name::new),
            content_name: value["contentName"].as_str().map(Name::new),
            matches: text("match"),
            begin: text("begin"),
            end: text("end"),
            while_: text("while"),
            captures: self.add_captures(&value["captures"]),
            begin_captures: self.add_captures(&value["beginCaptures"]),
            end_captures: self.add_captures(&value["endCaptures"]),
            while_captures: self.add_captures(&value["whileCaptures"]),
            patterns: value["patterns"].is_array().then(|| self.add_all(&value["patterns"])),
            repository: self.add_named(&value["repository"]),
            include: text("include"),
            apply_end_last: match &value["applyEndPatternLast"] {
                Value::Bool(on) => *on,
                Value::Number(n) => n.as_i64() != Some(0),
                _ => false,
            },
        };
        self.rules.push(rule);
        self.rules.len() - 1
    }
}

/// A scope name, which may take in parts of what matched.
#[derive(Clone, Debug)]
pub struct Name {
    text: Rc<str>,
    captures: bool,
}

impl Name {
    fn new(text: &str) -> Name {
        let captures = text.as_bytes().windows(2).any(|w| w[0] == b'$' && (w[1].is_ascii_digit() || w[1] == b'{'));
        Name { text: text.into(), captures }
    }

    /// The name with `$1` and `${1:/downcase}` filled in.
    pub fn resolve(&self, line: &str, captures: &Captures) -> Rc<str> {
        if !self.captures {
            return self.text.clone();
        }
        let bytes = self.text.as_bytes();
        let mut out = String::new();
        let mut at = 0;
        while at < bytes.len() {
            if bytes[at] != b'$' {
                let next = self.text[at + 1..].find('$').map_or(bytes.len(), |n| at + 1 + n);
                out.push_str(&self.text[at..next]);
                at = next;
                continue;
            }
            let digits = |from: usize| self.text[from..].bytes().take_while(u8::is_ascii_digit).count();
            let (number, used, command) = if bytes.get(at + 1) == Some(&b'{') {
                let count = digits(at + 2);
                let after = at + 2 + count;
                match self.text[after..].find('}') {
                    Some(end) if count > 0 => {
                        (self.text[at + 2..after].parse::<usize>().ok(), after + end + 1 - at, &self.text[after..after + end])
                    }
                    _ => (None, 0, ""),
                }
            } else {
                let count = digits(at + 1);
                (self.text[at + 1..at + 1 + count].parse().ok(), 1 + count, "")
            };
            let Some(number) = number else {
                out.push('$');
                at += 1;
                continue;
            };
            if let Some((from, to)) = captures.get(number) {
                // Leading dots would split the scope.
                let text = line.get(from..to).unwrap_or("").trim_start_matches('.');
                match command {
                    ":/downcase" => out.push_str(&text.to_lowercase()),
                    ":/upcase" => out.push_str(&text.to_uppercase()),
                    _ => out.push_str(text),
                }
            }
            at += used;
        }
        out.into()
    }
}

/// Where each group of a match lies, in bytes.
#[derive(Clone, Debug, Default)]
pub struct Captures(pub Vec<Option<(usize, usize)>>);

impl Captures {
    pub fn get(&self, index: usize) -> Option<(usize, usize)> {
        self.0.get(index).copied().flatten()
    }

    pub fn start(&self) -> usize {
        self.get(0).map_or(0, |r| r.0)
    }

    pub fn end(&self) -> usize {
        self.get(0).map_or(0, |r| r.1)
    }
}

/// A regular expression of a grammar, compiled when first needed.
struct Pattern {
    source: String,
    /// Whether it asks for the beginning of the document (`\A`) or for where the last match
    /// ended (`\G`).
    anchors: bool,
    /// One for each of: neither anchor may match, `\G` may, `\A` may, both may.
    compiled: [OnceCell<Option<onig::Regex>>; 4],
}

impl Pattern {
    fn new(source: &str) -> Pattern {
        let (source, anchors) = normalize(source);
        Pattern { source, anchors, compiled: Default::default() }
    }

    fn slot(&self, start: bool, anchor: bool) -> usize {
        if self.anchors { usize::from(start) * 2 + usize::from(anchor) } else { 0 }
    }

    fn regex(&self, slot: usize) -> Option<&onig::Regex> {
        self.compiled[slot]
            .get_or_init(|| {
                let source = if self.anchors { forbid(&self.source, slot & 2 == 0, slot & 1 == 0) } else { self.source.clone() };
                onig::Regex::with_options(&source, RegexOptions::REGEX_OPTION_CAPTURE_GROUP, Syntax::default()).ok()
            })
            .as_ref()
    }
}

/// Rewrites `\z`, which has to hold before the newline a line is searched with, and finds out
/// whether there are anchors.
fn normalize(source: &str) -> (String, bool) {
    let mut out = String::with_capacity(source.len());
    let mut anchors = false;
    let mut chars = source.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('z') => out.push_str("$(?!\\n)(?<!\\n)"),
            Some(next) => {
                anchors |= matches!(next, 'A' | 'G');
                out.push('\\');
                out.push(next);
            }
            None => out.push('\\'),
        }
    }
    (out, anchors)
}

/// Replaces anchors that may not match by a character no text has.
fn forbid(source: &str, start: bool, anchor: bool) -> String {
    let mut out = String::with_capacity(source.len() + 8);
    let mut chars = source.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('A') if start => out.push('\u{ffff}'),
            Some('G') if anchor => out.push('\u{ffff}'),
            Some(next) => {
                out.push('\\');
                out.push(next);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn has_back_references(source: &str) -> bool {
    let bytes = source.as_bytes();
    let mut at = 0;
    while at + 1 < bytes.len() {
        if bytes[at] == b'\\' {
            if bytes[at + 1].is_ascii_digit() {
                return true;
            }
            at += 1;
        }
        at += 1;
    }
    false
}

/// Puts what the beginning captured into the pattern for the end, as heredocs need.
fn resolve_back_references(source: &str, line: &str, captures: &Captures) -> String {
    let bytes = source.as_bytes();
    let mut out = String::new();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'\\' && at + 1 < bytes.len() {
            let digits = source[at + 1..].bytes().take_while(u8::is_ascii_digit).count();
            if digits > 0 {
                let number: usize = source[at + 1..at + 1 + digits].parse().unwrap_or(0);
                let text = captures.get(number).and_then(|(from, to)| line.get(from..to)).unwrap_or("");
                for c in text.chars() {
                    if "-\\{}*+?|^$.,[]()#".contains(c) || c.is_whitespace() {
                        out.push('\\');
                    }
                    out.push(c);
                }
                at += 1 + digits;
                continue;
            }
            let next = source[at + 1..].chars().next().map_or(0, char::len_utf8);
            out.push_str(&source[at..at + 1 + next]);
            at += 1 + next;
            continue;
        }
        let len = source[at..].chars().next().map_or(1, char::len_utf8);
        out.push_str(&source[at..at + len]);
        at += len;
    }
    out
}

pub type PatternId = usize;
type CaptureRules = Vec<Option<RuleId>>;

pub enum RuleKind {
    /// What a capture group is named, and the rule its text is tokenized with.
    Capture { retokenize: Option<RuleId> },
    Match { pattern: PatternId, captures: CaptureRules },
    Include { patterns: Vec<RuleId>, missing: bool },
    BeginEnd {
        begin: PatternId,
        begin_captures: CaptureRules,
        end: PatternId,
        /// The end depends on what the beginning matched.
        dynamic: bool,
        end_captures: CaptureRules,
        end_last: bool,
        patterns: Vec<RuleId>,
        missing: bool,
    },
    BeginWhile {
        begin: PatternId,
        begin_captures: CaptureRules,
        while_: PatternId,
        dynamic: bool,
        while_captures: CaptureRules,
        patterns: Vec<RuleId>,
        missing: bool,
    },
}

pub struct Rule {
    pub name: Option<Name>,
    pub content_name: Option<Name>,
    pub kind: RuleKind,
}

struct Injection {
    selector: Selector,
    rule: RuleId,
    priority: i32,
}

/// Finds grammars by the name of their scope.
pub trait Library {
    fn grammar(&self, scope: &str) -> Option<Rc<RawGrammar>>;
    /// Scopes of the grammars that add themselves to `scope`.
    fn injections(&self, scope: &str) -> Vec<String>;
}

/// What a scanner looks for: patterns with the rule each belongs to, or the end of the current
/// rule.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Found {
    Rule(RuleId),
    End,
}

type Scanner = Rc<Vec<(PatternId, Found)>>;

/// Where names are looked up while compiling: the repositories around a rule, innermost last.
#[derive(Clone)]
struct Context {
    grammar: usize,
    repositories: Rc<Vec<RawId>>,
}

pub struct Grammar {
    pub scope: String,
    grammars: RefCell<Vec<Rc<RawGrammar>>>,
    by_scope: RefCell<HashMap<String, Option<usize>>>,
    rules: RefCell<Vec<Option<Rc<Rule>>>>,
    ids: RefCell<HashMap<(usize, RawId), RuleId>>,
    patterns: RefCell<Vec<Rc<Pattern>>>,
    pattern_ids: RefCell<HashMap<String, PatternId>>,
    scanners: RefCell<HashMap<(RuleId, Option<PatternId>), Scanner>>,
    injections: OnceCell<Vec<Injection>>,
    pub root: Cell<RuleId>,
    library: Rc<dyn Library>,
}

impl Grammar {
    pub fn new(raw: Rc<RawGrammar>, library: Rc<dyn Library>) -> Grammar {
        let scope = raw.scope.clone();
        let root = raw.root;
        let grammar = Grammar {
            by_scope: RefCell::new(HashMap::from([(scope.clone(), Some(0))])),
            scope,
            grammars: RefCell::new(vec![raw]),
            rules: RefCell::default(),
            ids: RefCell::default(),
            patterns: RefCell::default(),
            pattern_ids: RefCell::default(),
            scanners: RefCell::default(),
            injections: OnceCell::new(),
            root: Cell::new(0),
            library,
        };
        let id = grammar.compile(root, &grammar.context(0));
        grammar.root.set(id);
        grammar
    }

    fn context(&self, grammar: usize) -> Context {
        let root = self.grammars.borrow()[grammar].root;
        Context { grammar, repositories: Rc::new(vec![root]) }
    }

    pub fn rule(&self, id: RuleId) -> Rc<Rule> {
        self.rules.borrow()[id].clone().expect("a rule is compiled before it is used")
    }

    fn pattern(&self, source: &str) -> PatternId {
        if let Some(&id) = self.pattern_ids.borrow().get(source) {
            return id;
        }
        let mut patterns = self.patterns.borrow_mut();
        patterns.push(Rc::new(Pattern::new(source)));
        self.pattern_ids.borrow_mut().insert(source.to_string(), patterns.len() - 1);
        patterns.len() - 1
    }

    fn external(&self, scope: &str) -> Option<usize> {
        if let Some(found) = self.by_scope.borrow().get(scope) {
            return *found;
        }
        let found = self.library.grammar(scope).map(|raw| {
            let mut grammars = self.grammars.borrow_mut();
            grammars.push(raw);
            grammars.len() - 1
        });
        self.by_scope.borrow_mut().insert(scope.to_string(), found);
        found
    }

    fn compile(&self, raw: RawId, context: &Context) -> RuleId {
        if let Some(&id) = self.ids.borrow().get(&(context.grammar, raw)) {
            return id;
        }
        // The id is known before the rule is made: rules include each other in circles.
        let id = {
            let mut rules = self.rules.borrow_mut();
            rules.push(None);
            rules.len() - 1
        };
        self.ids.borrow_mut().insert((context.grammar, raw), id);
        let file = self.grammars.borrow()[context.grammar].clone();
        let rule = &file.rules[raw];
        let captures = |list: &Option<Vec<(usize, RawId)>>, other: &Option<Vec<(usize, RawId)>>| {
            self.compile_captures(list.as_ref().or(other.as_ref()), context, &file)
        };
        let kind = if let Some(source) = &rule.matches {
            RuleKind::Match { pattern: self.pattern(source), captures: captures(&rule.captures, &None) }
        } else if let Some(begin) = &rule.begin {
            let begin_captures = captures(&rule.begin_captures, &rule.captures);
            if let Some(while_) = &rule.while_ {
                let while_captures = captures(&rule.while_captures, &rule.captures);
                let (patterns, missing) = self.compile_patterns(rule.patterns.as_deref(), context, &file);
                RuleKind::BeginWhile {
                    begin: self.pattern(begin),
                    begin_captures,
                    while_: self.pattern(while_),
                    dynamic: has_back_references(while_),
                    while_captures,
                    patterns,
                    missing,
                }
            } else {
                // A rule that never says how it ends goes on to the end of the document.
                let end = rule.end.as_deref().unwrap_or("\u{ffff}");
                let end_captures = captures(&rule.end_captures, &rule.captures);
                let (patterns, missing) = self.compile_patterns(rule.patterns.as_deref(), context, &file);
                RuleKind::BeginEnd {
                    begin: self.pattern(begin),
                    begin_captures,
                    end: self.pattern(end),
                    dynamic: has_back_references(end),
                    end_captures,
                    end_last: rule.apply_end_last,
                    patterns,
                    missing,
                }
            }
        } else {
            let mut inner = context.clone();
            if rule.repository.is_some() && raw != file.root {
                let mut repositories = (*context.repositories).clone();
                repositories.push(raw);
                inner.repositories = Rc::new(repositories);
            }
            let (patterns, missing) = match (&rule.patterns, &rule.include) {
                (Some(patterns), _) => self.compile_patterns(Some(patterns), &inner, &file),
                (None, Some(_)) => {
                    let found = self.include(raw, &inner, &file);
                    (found.into_iter().collect(), found.is_none())
                }
                (None, None) => (Vec::new(), false),
            };
            RuleKind::Include { patterns, missing }
        };
        let compiled = Rule { name: rule.name.clone(), content_name: rule.content_name.clone(), kind };
        self.rules.borrow_mut()[id] = Some(Rc::new(compiled));
        id
    }

    fn compile_captures(&self, list: Option<&Vec<(usize, RawId)>>, context: &Context, file: &RawGrammar) -> CaptureRules {
        let Some(list) = list else { return Vec::new() };
        let mut out = vec![None; list.iter().map(|(n, _)| n + 1).max().unwrap_or(0)];
        for &(number, raw) in list {
            let rule = &file.rules[raw];
            let retokenize = rule.patterns.is_some().then(|| self.compile(raw, context));
            let mut rules = self.rules.borrow_mut();
            rules.push(Some(Rc::new(Rule {
                name: rule.name.clone(),
                content_name: rule.content_name.clone(),
                kind: RuleKind::Capture { retokenize },
            })));
            out[number] = Some(rules.len() - 1);
        }
        out
    }

    fn compile_patterns(&self, list: Option<&[RawId]>, context: &Context, file: &RawGrammar) -> (Vec<RuleId>, bool) {
        let list = list.unwrap_or(&[]);
        let mut out = Vec::with_capacity(list.len());
        for &raw in list {
            let id = if file.rules[raw].include.is_some() { self.include(raw, context, file) } else { Some(self.compile(raw, context)) };
            let Some(id) = id else { continue };
            // Rules that only include what cannot be found would match nothing.
            let empty = self.rules.borrow()[id].as_ref().is_some_and(|rule| match &rule.kind {
                RuleKind::Include { patterns, missing }
                | RuleKind::BeginEnd { patterns, missing, .. }
                | RuleKind::BeginWhile { patterns, missing, .. } => *missing && patterns.is_empty(),
                _ => false,
            });
            if !empty {
                out.push(id);
            }
        }
        let missing = out.len() != list.len();
        (out, missing)
    }

    fn include(&self, raw: RawId, context: &Context, file: &RawGrammar) -> Option<RuleId> {
        let target = file.rules[raw].include.as_deref()?;
        match target {
            "$self" => return Some(self.compile(file.root, &self.context(context.grammar))),
            "$base" => {
                let root = self.grammars.borrow()[0].root;
                return Some(self.compile(root, &self.context(0)));
            }
            _ => {}
        }
        if let Some(name) = target.strip_prefix('#') {
            return context.repositories.iter().rev().find_map(|&at| {
                let raw = *file.rules[at].repository.as_ref()?.get(name)?;
                Some(self.compile(raw, context))
            });
        }
        let (scope, name) = target.split_once('#').map_or((target, None), |(scope, name)| (scope, Some(name)));
        let grammar = self.external(scope)?;
        let other = self.grammars.borrow()[grammar].clone();
        let context = self.context(grammar);
        match name {
            Some(name) => {
                let raw = *other.rules[other.root].repository.as_ref()?.get(name)?;
                Some(self.compile(raw, &context))
            }
            None => Some(self.compile(other.root, &context)),
        }
    }

    fn injections(&self) -> &[Injection] {
        self.injections.get_or_init(|| {
            let mut found = Vec::new();
            let mut add = |selector: &str, raw: RawId, context: &Context| {
                let rule = self.compile(raw, context);
                for (selector, priority) in Selector::parse(selector) {
                    found.push(Injection { selector, rule, priority });
                }
            };
            let own = self.grammars.borrow()[0].clone();
            let context = self.context(0);
            for (selector, raw) in &own.injections {
                add(selector, *raw, &context);
            }
            for scope in self.library.injections(&self.scope) {
                let Some(grammar) = self.external(&scope) else { continue };
                let other = self.grammars.borrow()[grammar].clone();
                if let Some(selector) = &other.injection_selector {
                    add(selector, other.root, &self.context(grammar));
                }
            }
            found.sort_by_key(|injection| injection.priority);
            found
        })
    }

    /// Rules other grammars add where `scopes` are open, with whether each goes before the
    /// grammar's own.
    pub fn injected(&self, scopes: &[Rc<str>]) -> Vec<(RuleId, bool)> {
        self.injections().iter().filter(|i| i.selector.matches(scopes)).map(|i| (i.rule, i.priority < 0)).collect()
    }

    pub fn has_injections(&self) -> bool {
        !self.injections().is_empty()
    }

    fn collect(&self, id: RuleId, out: &mut Vec<(PatternId, Found)>, seen: &mut Vec<RuleId>) {
        let rule = self.rule(id);
        match &rule.kind {
            RuleKind::Match { pattern, .. } => out.push((*pattern, Found::Rule(id))),
            RuleKind::BeginEnd { begin, .. } | RuleKind::BeginWhile { begin, .. } => out.push((*begin, Found::Rule(id))),
            RuleKind::Include { patterns, .. } => {
                if seen.contains(&id) {
                    return;
                }
                seen.push(id);
                patterns.iter().for_each(|&p| self.collect(p, out, seen));
                seen.pop();
            }
            RuleKind::Capture { .. } => {}
        }
    }

    /// What can match inside the rule `id`, `end` standing in for its end when that depends on
    /// what the beginning matched.
    pub fn scanner(&self, id: RuleId, end: Option<PatternId>) -> Scanner {
        if let Some(found) = self.scanners.borrow().get(&(id, end)) {
            return found.clone();
        }
        let mut out = Vec::new();
        let rule = self.rule(id);
        match &rule.kind {
            RuleKind::BeginEnd { end: own, end_last, patterns, .. } => {
                let end = (end.unwrap_or(*own), Found::End);
                if !end_last {
                    out.push(end);
                }
                patterns.iter().for_each(|&p| self.collect(p, &mut out, &mut vec![id]));
                if *end_last {
                    out.push(end);
                }
            }
            RuleKind::BeginWhile { patterns, .. } => {
                patterns.iter().for_each(|&p| self.collect(p, &mut out, &mut vec![id]));
            }
            _ => self.collect(id, &mut out, &mut Vec::new()),
        }
        let scanner = Rc::new(out);
        self.scanners.borrow_mut().insert((id, end), scanner.clone());
        scanner
    }

    /// The end pattern of a rule, with what its beginning captured filled in.
    pub fn resolve_end(&self, pattern: PatternId, line: &str, captures: &Captures) -> PatternId {
        let source = self.patterns.borrow()[pattern].source.clone();
        self.pattern(&resolve_back_references(&source, line, captures))
    }
}

/// Remembers where patterns matched on the line at hand: most are asked about again and again
/// while the position moves along.
#[derive(Default)]
pub struct Searches {
    seen: HashMap<(PatternId, usize), (usize, Option<Captures>)>,
}

impl Searches {
    pub fn clear(&mut self) {
        self.seen.clear();
    }

    /// The first match of `pattern` in `line` at or after `from`.
    ///
    /// `start` is whether the line begins the document, and `anchor` whether the last match ended
    /// at `from`.
    fn find(&mut self, grammar: &Grammar, id: PatternId, line: &str, from: usize, start: bool, anchor: bool) -> Option<Captures> {
        let pattern = grammar.patterns.borrow()[id].clone();
        let slot = pattern.slot(start, anchor);
        // A pattern anchored to the position means something else at every position.
        let cached = slot & 1 == 0;
        if cached
            && let Some((searched, found)) = self.seen.get(&(id, slot))
            && *searched <= from
        {
            match found {
                None => return None,
                Some(captures) if captures.start() >= from => return Some(captures.clone()),
                Some(_) => {}
            }
        }
        let regex = pattern.regex(slot)?;
        let mut region = Region::new();
        let found = regex
            .search_with_options(line, from, line.len(), SearchOptions::SEARCH_OPTION_NONE, Some(&mut region))
            .map(|_| Captures((0..region.len()).map(|i| region.pos(i)).collect()));
        if cached {
            self.seen.insert((id, slot), (from, found.clone()));
        }
        found
    }

    /// The match of `scanner` that starts first; of those starting together, the first listed.
    pub fn scan(
        &mut self,
        grammar: &Grammar,
        scanner: &[(PatternId, Found)],
        line: &str,
        from: usize,
        start: bool,
        anchor: bool,
    ) -> Option<(Captures, Found)> {
        let mut best: Option<(Captures, Found)> = None;
        for &(pattern, found) in scanner {
            let Some(captures) = self.find(grammar, pattern, line, from, start, anchor) else { continue };
            if best.as_ref().is_none_or(|(b, _)| captures.start() < b.start()) {
                let here = captures.start() == from;
                best = Some((captures, found));
                if here {
                    break;
                }
            }
        }
        best
    }

    /// Whether `pattern` matches at or after `from`, for the condition of a `while` rule.
    pub fn check(&mut self, grammar: &Grammar, pattern: PatternId, line: &str, from: usize, start: bool, anchor: bool) -> Option<Captures> {
        self.find(grammar, pattern, line, from, start, anchor)
    }
}
