//! Splits lines of code into styled tokens, carrying the state from one line to the next.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::grammar::{Captures, Found, Grammar, PatternId, RuleId, RuleKind, Searches};
use crate::theme::{FontStyle, ScopeRules, Style};

/// What kind of text a token is, whatever its color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TokenKind {
    #[default]
    Code,
    Comment,
    String,
    Regex,
}

/// The open scopes, innermost first, each with the style all of them give together.
#[derive(Debug)]
pub struct Scopes {
    parent: Option<Rc<Scopes>>,
    pub name: Rc<str>,
    pub style: Style,
    pub kind: TokenKind,
    /// Whether brackets in it count as such.
    pub balanced: bool,
}

/// Whether a scope is `wanted` or a kind of it.
fn is_scope(name: &str, wanted: &str) -> bool {
    name.strip_prefix(wanted).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

impl Scopes {
    fn push(self: &Rc<Scopes>, names: &str, rules: &ScopeRules, unbalanced: &[String]) -> Rc<Scopes> {
        let mut scopes = self.clone();
        for name in names.split(' ').filter(|n| !n.is_empty()) {
            let style = rules.match_scope(name, scopes.names()).unwrap_or_default();
            scopes = Rc::new(Scopes {
                name: name.into(),
                style: scopes.style.with(style),
                kind: kind_of(name).unwrap_or(scopes.kind),
                balanced: scopes.balanced && !unbalanced.iter().any(|u| is_scope(name, u)),
                parent: Some(scopes),
            });
        }
        scopes
    }

    /// From the innermost out.
    pub fn names(&self) -> impl Iterator<Item = &str> + Clone {
        std::iter::successors(Some(self), |s| s.parent.as_deref()).map(|s| &*s.name)
    }

    fn path(&self) -> Vec<Rc<str>> {
        let mut path: Vec<Rc<str>> = std::iter::successors(Some(self), |s| s.parent.as_deref()).map(|s| s.name.clone()).collect();
        path.reverse();
        path
    }

    fn same(a: &Rc<Scopes>, b: &Rc<Scopes>) -> bool {
        Rc::ptr_eq(a, b)
            || (a.name == b.name
                && match (&a.parent, &b.parent) {
                    (Some(a), Some(b)) => Scopes::same(a, b),
                    (None, None) => true,
                    _ => false,
                })
    }
}

/// `comment`, `string`, `regex` or `meta.embedded` as whole words anywhere in the name.
fn kind_of(name: &str) -> Option<TokenKind> {
    let mut best: Option<(usize, TokenKind)> = None;
    for (word, kind) in [
        ("comment", TokenKind::Comment),
        ("string", TokenKind::String),
        ("regex", TokenKind::Regex),
        ("meta.embedded", TokenKind::Code),
    ] {
        let is_word = |c: Option<u8>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_');
        let mut from = 0;
        while let Some(at) = name[from..].find(word).map(|n| from + n) {
            let bytes = name.as_bytes();
            let before = at.checked_sub(1).map(|i| bytes[i]);
            let after = bytes.get(at + word.len()).copied();
            if !is_word(before) && !is_word(after) {
                if best.is_none_or(|(b, _)| at < b) {
                    best = Some((at, kind));
                }
                break;
            }
            from = at + word.len();
        }
    }
    best.map(|(_, kind)| kind)
}

/// The rules that are open at some point of the text.
#[derive(Debug)]
pub struct State {
    parent: Option<Rc<State>>,
    rule: RuleId,
    /// The end of the rule, when it depends on what its beginning matched.
    end: Option<PatternId>,
    /// The beginning matched up to the end of its line.
    at_line_end: bool,
    name_scopes: Rc<Scopes>,
    content_scopes: Rc<Scopes>,
    /// Where on the current line the rule was entered and the last match ended.
    entered: Cell<Option<usize>>,
    anchor: Cell<Option<usize>>,
}

impl State {
    fn push(self: &Rc<State>, rule: RuleId, entered: usize, anchor: Option<usize>, at_line_end: bool, scopes: Rc<Scopes>) -> Rc<State> {
        Rc::new(State {
            parent: Some(self.clone()),
            rule,
            end: None,
            at_line_end,
            name_scopes: scopes.clone(),
            content_scopes: scopes,
            entered: Cell::new(Some(entered)),
            anchor: Cell::new(anchor),
        })
    }

    fn with(&self, content_scopes: Rc<Scopes>, end: Option<PatternId>) -> Rc<State> {
        Rc::new(State {
            parent: self.parent.clone(),
            rule: self.rule,
            end,
            at_line_end: self.at_line_end,
            name_scopes: self.name_scopes.clone(),
            content_scopes,
            entered: self.entered.clone(),
            anchor: self.anchor.clone(),
        })
    }

    fn pop(self: &Rc<State>) -> Rc<State> {
        self.parent.clone().unwrap_or_else(|| self.clone())
    }

    fn begin_line(&self) {
        let mut state = Some(self);
        while let Some(at) = state {
            at.entered.set(None);
            at.anchor.set(None);
            state = at.parent.as_deref();
        }
    }

    fn same_rule(&self, other: &State) -> bool {
        let mut at = Some(self);
        while let Some(state) = at.filter(|s| s.entered.get() == other.entered.get()) {
            if state.rule == other.rule {
                return true;
            }
            at = state.parent.as_deref();
        }
        false
    }

    /// Whether a line starting in either state is tokenized the same.
    pub fn same(a: &Rc<State>, b: &Rc<State>) -> bool {
        let (mut a, mut b) = (Some(a), Some(b));
        loop {
            match (a, b) {
                (Some(x), Some(y)) => {
                    if Rc::ptr_eq(x, y) {
                        return true;
                    }
                    if x.rule != y.rule || x.end != y.end || x.at_line_end != y.at_line_end || !Scopes::same(&x.content_scopes, &y.content_scopes) {
                        return false;
                    }
                    (a, b) = (x.parent.as_ref(), y.parent.as_ref());
                }
                (None, None) => return true,
                _ => return false,
            }
        }
    }

    /// The scopes a new line starts inside.
    pub fn scopes(&self) -> &Rc<Scopes> {
        &self.content_scopes
    }
}

/// A piece of a line up to the byte `end`.
#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub end: usize,
    pub style: Style,
    pub kind: TokenKind,
    /// Whether brackets in it count as such: those of an arrow do not.
    pub balanced: bool,
}

impl Token {
    pub fn font(&self) -> FontStyle {
        self.style.font.unwrap_or_default()
    }
}

/// Tokens as they are found, neighbors that look the same joined.
struct Sink<'a> {
    tokens: Vec<Token>,
    last: usize,
    scopes: Option<&'a mut Vec<(usize, Rc<Scopes>)>>,
}

impl Sink<'_> {
    fn produce(&mut self, scopes: &Rc<Scopes>, end: usize) {
        if self.last >= end {
            return;
        }
        self.last = end;
        if let Some(all) = &mut self.scopes {
            all.push((end, scopes.clone()));
        }
        match self.tokens.last_mut() {
            Some(token) if token.style == scopes.style && token.kind == scopes.kind && token.balanced == scopes.balanced => token.end = end,
            _ => self.tokens.push(Token { end, style: scopes.style, kind: scopes.kind, balanced: scopes.balanced }),
        }
    }
}

pub struct Tokenizer {
    pub grammar: Rc<Grammar>,
    rules: Rc<crate::theme::Theme>,
    searches: Searches,
    /// Lines longer than this are left plain.
    pub longest: usize,
    /// Scopes in which brackets do not count.
    pub unbalanced: Rc<[String]>,
}

struct Line<'a> {
    text: &'a str,
    /// Nothing after this instant: the line is taking too long.
    deadline: Option<Instant>,
}

impl Tokenizer {
    pub fn new(grammar: Rc<Grammar>, theme: Rc<crate::theme::Theme>) -> Tokenizer {
        Tokenizer { grammar, rules: theme, searches: Searches::default(), longest: 20_000, unbalanced: Rc::from([]) }
    }

    /// The state before the first line.
    pub fn start(&self) -> Rc<State> {
        let root = self.grammar.root.get();
        let default = self.rules.scopes.default;
        let name = &self.grammar.scope;
        let own = self.rules.scopes.match_scope(name, std::iter::empty()).unwrap_or_default();
        let scopes = Rc::new(Scopes {
            parent: None,
            name: name.as_str().into(),
            style: default.with(own),
            kind: kind_of(name).unwrap_or_default(),
            balanced: true,
        });
        Rc::new(State {
            parent: None,
            rule: root,
            end: None,
            at_line_end: false,
            name_scopes: scopes.clone(),
            content_scopes: scopes,
            entered: Cell::new(None),
            anchor: Cell::new(None),
        })
    }

    /// Tokenizes `text`, one line without its line break, and returns the state after it.
    pub fn line(&mut self, text: &str, first: bool, state: &Rc<State>) -> (Vec<Token>, Rc<State>) {
        self.tokenize(text, first, state, None)
    }

    /// Like [`Tokenizer::line`], telling the scopes of each piece, outermost first.
    pub fn scopes(&mut self, text: &str, first: bool, state: &Rc<State>) -> (Vec<(usize, Vec<Rc<str>>)>, Rc<State>) {
        let mut found = Vec::new();
        let (_, state) = self.tokenize(text, first, state, Some(&mut found));
        let mut out: Vec<(usize, Vec<Rc<str>>)> = Vec::new();
        for (end, scopes) in found {
            let end = end.min(text.len());
            let path = scopes.path();
            match out.last_mut() {
                Some((last, same)) if *same == path => *last = end,
                Some((last, _)) if *last >= end => {}
                _ => out.push((end, path)),
            }
        }
        (out, state)
    }

    fn tokenize(
        &mut self,
        text: &str,
        first: bool,
        state: &Rc<State>,
        scopes: Option<&mut Vec<(usize, Rc<Scopes>)>>,
    ) -> (Vec<Token>, Rc<State>) {
        if text.len() > self.longest {
            let scopes = state.scopes();
            return (vec![Token { end: text.len(), style: scopes.style, kind: scopes.kind, balanced: scopes.balanced }], state.clone());
        }
        state.begin_line();
        self.searches.clear();
        let with_break = format!("{text}\n");
        let line = Line { text: &with_break, deadline: Some(Instant::now() + Duration::from_millis(500)) };
        let mut sink = Sink { tokens: Vec::new(), last: 0, scopes };
        let after = self.run(&line, first, 0, state.clone(), &mut sink, true);
        let mut tokens = sink.tokens;
        // The line break is not part of the line.
        while tokens.len() > 1 && tokens[tokens.len() - 2].end >= text.len() {
            tokens.pop();
        }
        if let Some(last) = tokens.last_mut() {
            last.end = text.len();
        }
        (tokens, after)
    }

    fn run(&mut self, line: &Line<'_>, mut first: bool, mut at: usize, mut state: Rc<State>, sink: &mut Sink<'_>, check: bool) -> Rc<State> {
        let grammar = self.grammar.clone();
        let theme = self.rules.clone();
        let rules = &theme.scopes;
        let unbalanced = self.unbalanced.clone();
        let length = line.text.len();
        let mut anchor = None;
        if check {
            (state, at, anchor, first) = self.check_conditions(line, first, at, state, sink);
        }
        loop {
            if line.deadline.is_some_and(|deadline| Instant::now() > deadline) {
                sink.produce(&state.content_scopes, length);
                return state;
            }
            let Some((captures, found)) = self.next(line.text, first, at, &state, anchor) else {
                sink.produce(&state.content_scopes, length);
                return state;
            };
            let (start, end) = (captures.start(), captures.end());
            let advanced = end > at;
            match found {
                Found::End => {
                    let rule = grammar.rule(state.rule);
                    sink.produce(&state.content_scopes, start);
                    state = state.with(state.name_scopes.clone(), state.end);
                    if let RuleKind::BeginEnd { end_captures, .. } = &rule.kind {
                        self.captures(line, first, &state, sink, end_captures, &captures);
                    }
                    sink.produce(&state.content_scopes, end);
                    let popped = state.clone();
                    state = state.pop();
                    anchor = popped.anchor.get();
                    if !advanced && popped.entered.get() == Some(at) {
                        // The grammar entered and left a rule without moving: stay, or it never ends.
                        sink.produce(&popped.content_scopes, length);
                        return popped;
                    }
                }
                Found::Rule(id) => {
                    let rule = grammar.rule(id);
                    sink.produce(&state.content_scopes, start);
                    let before = state.clone();
                    let name = rule.name.as_ref().map(|n| n.resolve(line.text, &captures));
                    let scopes = name.map_or_else(|| state.content_scopes.clone(), |n| state.content_scopes.push(&n, rules, &unbalanced));
                    state = state.push(id, at, anchor, end == length, scopes.clone());
                    let begin = match &rule.kind {
                        RuleKind::BeginEnd { begin_captures, end, dynamic, .. } => Some((begin_captures, *end, *dynamic)),
                        RuleKind::BeginWhile { begin_captures, while_, dynamic, .. } => Some((begin_captures, *while_, *dynamic)),
                        _ => None,
                    };
                    if let Some((begin_captures, until, dynamic)) = begin {
                        self.captures(line, first, &state, sink, begin_captures, &captures);
                        sink.produce(&state.content_scopes, end);
                        anchor = Some(end);
                        let content = rule.content_name.as_ref().map(|n| n.resolve(line.text, &captures));
                        let content = content.map_or(scopes.clone(), |n| scopes.push(&n, rules, &unbalanced));
                        let until = dynamic.then(|| grammar.resolve_end(until, line.text, &captures));
                        state = state.with(content, until);
                        if !advanced && before.same_rule(&state) {
                            // The grammar entered the same rule again without moving.
                            state = state.pop();
                            sink.produce(&state.content_scopes, length);
                            return state;
                        }
                    } else {
                        if let RuleKind::Match { captures: list, .. } = &rule.kind {
                            self.captures(line, first, &state, sink, list, &captures);
                        }
                        sink.produce(&state.content_scopes, end);
                        state = state.pop();
                        if !advanced {
                            state = state.pop();
                            sink.produce(&state.content_scopes, length);
                            return state;
                        }
                    }
                }
            }
            if end > at {
                at = end;
                first = false;
            }
        }
    }

    /// The next match, of the open rule or of one another grammar injects here.
    fn next(&mut self, line: &str, first: bool, at: usize, state: &State, anchor: Option<usize>) -> Option<(Captures, Found)> {
        let grammar = self.grammar.clone();
        let anchored = anchor == Some(at);
        let scanner = grammar.scanner(state.rule, state.end);
        let own = self.searches.scan(&grammar, &scanner, line, at, first, anchored);
        if !grammar.has_injections() {
            return own;
        }
        let mut best: Option<(Captures, Found, bool)> = None;
        for (rule, before) in grammar.injected(&state.content_scopes.path()) {
            let scanner = grammar.scanner(rule, None);
            let Some((captures, found)) = self.searches.scan(&grammar, &scanner, line, at, first, anchored) else { continue };
            if best.as_ref().is_some_and(|(b, _, _)| captures.start() >= b.start()) {
                continue;
            }
            let here = captures.start() == at;
            best = Some((captures, found, before));
            if here {
                break;
            }
        }
        match (own, best) {
            (own, None) => own,
            (None, Some((captures, found, _))) => Some((captures, found)),
            (Some(own), Some((captures, found, before))) => {
                let (a, b) = (own.0.start(), captures.start());
                if b < a || (before && a == b) { Some((captures, found)) } else { Some(own) }
            }
        }
    }

    /// Leaves the `while` rules whose condition does not hold on this line.
    fn check_conditions(
        &mut self,
        line: &Line<'_>,
        mut first: bool,
        mut at: usize,
        mut state: Rc<State>,
        sink: &mut Sink<'_>,
    ) -> (Rc<State>, usize, Option<usize>, bool) {
        let grammar = self.grammar.clone();
        let mut anchor = state.at_line_end.then_some(0);
        let mut open = Vec::new();
        let mut node = Some(state.clone());
        while let Some(at) = node {
            let rule = grammar.rule(at.rule);
            node = at.parent.clone();
            if matches!(rule.kind, RuleKind::BeginWhile { .. }) {
                open.push((rule, at));
            }
        }
        for (rule, frame) in open.into_iter().rev() {
            let RuleKind::BeginWhile { while_, while_captures, .. } = &rule.kind else { continue };
            let pattern = frame.end.unwrap_or(*while_);
            let Some(captures) = self.searches.check(&grammar, pattern, line.text, at, first, anchor == Some(at)) else {
                state = frame.pop();
                break;
            };
            sink.produce(&frame.content_scopes, captures.start());
            self.captures(line, first, &frame, sink, while_captures, &captures);
            sink.produce(&frame.content_scopes, captures.end());
            anchor = Some(captures.end());
            if captures.end() > at {
                at = captures.end();
                first = false;
            }
        }
        (state, at, anchor, first)
    }

    fn captures(&mut self, line: &Line<'_>, first: bool, state: &Rc<State>, sink: &mut Sink<'_>, list: &[Option<RuleId>], captures: &Captures) {
        if list.is_empty() {
            return;
        }
        let grammar = self.grammar.clone();
        let theme = self.rules.clone();
        let rules = &theme.scopes;
        let unbalanced = self.unbalanced.clone();
        let limit = captures.end();
        let mut open: Vec<(Rc<Scopes>, usize)> = Vec::new();
        for (rule, group) in list.iter().zip(&captures.0) {
            let (Some(rule), Some((from, to))) = (rule, group) else { continue };
            if from == to {
                continue;
            }
            if *from > limit {
                break;
            }
            while let Some((scopes, end)) = open.last().filter(|(_, end)| end <= from) {
                sink.produce(scopes, *end);
                open.pop();
            }
            match open.last() {
                Some((scopes, _)) => sink.produce(scopes, *from),
                None => sink.produce(&state.content_scopes, *from),
            }
            let rule = grammar.rule(*rule);
            let RuleKind::Capture { retokenize } = &rule.kind else { continue };
            let name = rule.name.as_ref().map(|n| n.resolve(line.text, captures));
            if let Some(inner) = retokenize {
                let scopes = name.map_or_else(|| state.content_scopes.clone(), |n| state.content_scopes.push(&n, rules, &unbalanced));
                let content = rule.content_name.as_ref().map(|n| n.resolve(line.text, captures));
                let content = content.map_or(scopes.clone(), |n| scopes.push(&n, rules, &unbalanced));
                let inside = state.push(*inner, *from, None, false, scopes);
                let inside = inside.with(content, None);
                // The captured text is a line of its own: what was found on this one means nothing.
                let outer = std::mem::take(&mut self.searches);
                let part = Line { text: &line.text[..*to], deadline: line.deadline };
                self.run(&part, first && *from == 0, *from, inside, sink, false);
                self.searches = outer;
                continue;
            }
            if let Some(name) = name {
                let base = open.last().map_or(&state.content_scopes, |(scopes, _)| scopes);
                open.push((base.push(&name, rules, &unbalanced), *to));
            }
        }
        while let Some((scopes, end)) = open.pop() {
            sink.produce(&scopes, end);
        }
    }
}
