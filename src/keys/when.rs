//! `when` clauses: conditions such as `editorTextFocus && !editorReadonly`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use serde_json::Value;

/// Answers what the value of a context key is.
pub trait Context {
    /// `null` for keys nothing sets.
    fn value(&self, key: &str) -> Value;
}

/// A context written out, for tests.
pub struct Fixed(HashMap<String, String>);

impl Fixed {
    pub fn new(values: &[(&str, &str)]) -> Fixed {
        Fixed(values.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())
    }
}

impl Context for Fixed {
    fn value(&self, key: &str) -> Value {
        match self.0.get(key).map(String::as_str) {
            None => Value::Null,
            Some("true") => Value::Bool(true),
            Some("false") => Value::Bool(false),
            Some(text) => Value::from(text),
        }
    }
}

#[derive(Debug, Clone)]
pub enum When {
    Always,
    Never,
    Key(Rc<str>),
    Not(Box<When>),
    And(Vec<When>),
    Or(Vec<When>),
    Equals(Rc<str>, Rc<str>),
    Matches(Rc<str>, Rc<onig::Regex>),
    Compare(Rc<str>, Order, f64),
    In(Rc<str>, Rc<str>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Word(String),
    /// `/pattern/flags`
    Regex(String, String),
    Text(String),
    Op(&'static str),
}

impl When {
    /// Reads a clause; an empty one always holds, and one that makes no sense never does.
    pub fn parse(text: &str) -> When {
        thread_local! {
            static SEEN: RefCell<HashMap<String, When>> = RefCell::default();
        }
        if text.trim().is_empty() {
            return When::Always;
        }
        // The same few hundred clauses come up again and again.
        SEEN.with_borrow_mut(|seen| {
            seen.entry(text.to_string())
                .or_insert_with(|| {
                    let tokens = tokens(text);
                    let mut parser = Parser { tokens: &tokens, at: 0 };
                    parser.or().filter(|_| parser.at == tokens.len()).unwrap_or(When::Never)
                })
                .clone()
        })
    }

    pub fn holds(&self, context: &dyn Context) -> bool {
        match self {
            When::Always => true,
            When::Never => false,
            When::Key(key) => truthy(&context.value(key)),
            When::Not(inner) => !inner.holds(context),
            When::And(all) => all.iter().all(|w| w.holds(context)),
            When::Or(any) => any.iter().any(|w| w.holds(context)),
            When::Equals(key, wanted) => match context.value(key) {
                Value::String(text) => *text == **wanted,
                Value::Null => false,
                other => other.to_string() == **wanted,
            },
            When::Matches(key, regex) => match context.value(key) {
                Value::String(text) => regex.find(&text).is_some(),
                _ => false,
            },
            When::Compare(key, order, number) => {
                let value = match context.value(key) {
                    Value::Number(n) => n.as_f64(),
                    Value::String(text) => text.parse().ok(),
                    _ => None,
                };
                value.is_some_and(|value| match order {
                    Order::Less => value < *number,
                    Order::LessEqual => value <= *number,
                    Order::Greater => value > *number,
                    Order::GreaterEqual => value >= *number,
                })
            }
            When::In(key, list) => {
                let value = context.value(key);
                match context.value(list) {
                    Value::Array(items) => items.contains(&value),
                    Value::Object(map) => value.as_str().is_some_and(|v| map.contains_key(v)),
                    _ => false,
                }
            }
        }
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(on) => *on,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        _ => true,
    }
}

struct Parser<'a> {
    tokens: &'a [Token],
    at: usize,
}

impl Parser<'_> {
    fn eat(&mut self, op: &str) -> bool {
        let found = matches!(self.tokens.get(self.at), Some(Token::Op(o)) if *o == op);
        self.at += usize::from(found);
        found
    }

    fn or(&mut self) -> Option<When> {
        let mut any = vec![self.and()?];
        while self.eat("||") {
            any.push(self.and()?);
        }
        Some(if any.len() == 1 { any.remove(0) } else { When::Or(any) })
    }

    fn and(&mut self) -> Option<When> {
        let mut all = vec![self.term()?];
        while self.eat("&&") {
            all.push(self.term()?);
        }
        Some(if all.len() == 1 { all.remove(0) } else { When::And(all) })
    }

    fn term(&mut self) -> Option<When> {
        if self.eat("!") {
            return Some(When::Not(Box::new(self.term()?)));
        }
        if self.eat("(") {
            let inner = self.or()?;
            return self.eat(")").then_some(inner);
        }
        let Some(Token::Word(name)) = self.tokens.get(self.at) else { return None };
        self.at += 1;
        match name.as_str() {
            "true" => return Some(When::Always),
            "false" => return Some(When::Never),
            _ => {}
        }
        let key: Rc<str> = name.as_str().into();
        for (op, negate) in [("==", false), ("===", false), ("!=", true), ("!==", true)] {
            if self.eat(op) {
                let equals = When::Equals(key, self.operand()?.into());
                return Some(if negate { When::Not(Box::new(equals)) } else { equals });
            }
        }
        if self.eat("=~") {
            let Some(Token::Regex(source, flags)) = self.tokens.get(self.at) else { return None };
            self.at += 1;
            let options = if flags.contains('i') { onig::RegexOptions::REGEX_OPTION_IGNORECASE } else { onig::RegexOptions::REGEX_OPTION_NONE };
            let regex = onig::Regex::with_options(source, options, onig::Syntax::default()).ok()?;
            return Some(When::Matches(key, Rc::new(regex)));
        }
        for (op, order) in [("<=", Order::LessEqual), (">=", Order::GreaterEqual), ("<", Order::Less), (">", Order::Greater)] {
            if self.eat(op) {
                return Some(When::Compare(key, order, self.operand()?.parse().ok()?));
            }
        }
        match (self.tokens.get(self.at), self.tokens.get(self.at + 1)) {
            (Some(Token::Word(word)), _) if word == "in" => {
                self.at += 1;
                Some(When::In(key, self.operand()?.into()))
            }
            (Some(Token::Word(not)), Some(Token::Word(word))) if not == "not" && word == "in" => {
                self.at += 2;
                Some(When::Not(Box::new(When::In(key, self.operand()?.into()))))
            }
            _ => Some(When::Key(key)),
        }
    }

    fn operand(&mut self) -> Option<String> {
        let Some(Token::Word(text) | Token::Text(text)) = self.tokens.get(self.at) else { return None };
        self.at += 1;
        Some(text.clone())
    }
}

fn tokens(text: &str) -> Vec<Token> {
    const OPS: [&str; 15] = ["===", "!==", "||", "&&", "==", "!=", "=~", "<=", ">=", "<", ">", "!", "(", ")", "="];
    let mut out: Vec<Token> = Vec::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c.is_whitespace() {
            rest = &rest[c.len_utf8()..];
            continue;
        }
        if c == '\'' || c == '"' {
            let end = rest[1..].find(c).map_or(rest.len(), |n| n + 1);
            out.push(Token::Text(rest[1..end].to_string()));
            rest = rest.get(end + 1..).unwrap_or("");
            continue;
        }
        if c == '/' && out.last() == Some(&Token::Op("=~")) {
            let bytes = rest.as_bytes();
            let mut end = 1;
            while end < bytes.len() && bytes[end] != b'/' {
                end += if bytes[end] == b'\\' { 2 } else { 1 };
            }
            let source = rest.get(1..end).unwrap_or("").replace("\\/", "/");
            let after = rest.get(end + 1..).unwrap_or("");
            let flags = after.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(after.len());
            out.push(Token::Regex(source, after[..flags].to_string()));
            rest = &after[flags..];
            continue;
        }
        if let Some(op) = OPS.iter().find(|op| rest.starts_with(**op)) {
            out.push(Token::Op(op));
            rest = &rest[op.len()..];
            continue;
        }
        let end = rest.find(|c: char| c.is_whitespace() || "=!<>&|()'\"".contains(c)).unwrap_or(rest.len()).max(1);
        out.push(Token::Word(rest[..end].to_string()));
        rest = &rest[end..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clauses_hold_as_in_vscode() {
        let context = Fixed::new(&[("a", "true"), ("b", "false"), ("lang", "typescript"), ("n", "3"), ("empty", "")]);
        for (clause, expected) in [
            ("", true),
            ("a", true),
            ("b", false),
            ("unknown", false),
            ("!unknown", true),
            ("empty", false),
            ("a && !b", true),
            ("b || a && lang == typescript", true),
            ("lang == 'typescript'", true),
            ("lang != typescript", false),
            ("unknown != x", true),
            ("lang =~ /^(java|type)script$/", true),
            ("lang =~ /TYPE/i", true),
            ("lang =~ /TYPE/", false),
            ("n > 2", true),
            ("n >= 3 && n < 4", true),
            ("(a || b) && b", false),
            ("a && (b || lang == typescript)", true),
            ("true", true),
            ("a == true", true),
            ("a &&", false),
            ("config.editor.stablePeek", false),
        ] {
            assert_eq!(When::parse(clause).holds(&context), expected, "{clause}");
        }
    }

    #[test]
    fn every_default_clause_is_understood() {
        for line in crate::assets::KEYMAP.lines() {
            let clause = line.split('\t').nth(2).unwrap_or("");
            assert!(!matches!(When::parse(clause), When::Never), "{clause}");
        }
    }
}
