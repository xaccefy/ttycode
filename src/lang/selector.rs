//! Scope selectors, such as `L:source.js -comment (string | regexp)`.

use std::rc::Rc;

#[derive(Debug, Clone)]
pub enum Selector {
    /// These scopes, in this order, with others between them.
    Path(Vec<String>),
    Not(Box<Selector>),
    All(Vec<Selector>),
    Any(Vec<Selector>),
}

struct Parser<'a> {
    tokens: Vec<&'a str>,
    at: usize,
}

impl Selector {
    /// Reads a list of selectors, each with its priority: -1 for `L:`, 1 for `R:`, else 0.
    pub fn parse(text: &str) -> Vec<(Selector, i32)> {
        let mut parser = Parser { tokens: tokens(text), at: 0 };
        let mut out = Vec::new();
        while parser.peek().is_some() {
            let priority = match parser.peek() {
                Some("L:") => -1,
                Some("R:") => 1,
                _ => 0,
            };
            if priority != 0 {
                parser.at += 1;
            }
            out.push((parser.conjunction(), priority));
            if parser.peek() != Some(",") {
                break;
            }
            parser.at += 1;
        }
        out
    }

    pub fn matches(&self, scopes: &[Rc<str>]) -> bool {
        match self {
            Selector::Path(names) => {
                let mut rest = scopes.iter();
                names.iter().all(|name| {
                    rest.any(|scope| scope.strip_prefix(name.as_str()).is_some_and(|more| more.is_empty() || more.starts_with('.')))
                })
            }
            Selector::Not(inner) => !inner.matches(scopes),
            Selector::All(list) => list.iter().all(|s| s.matches(scopes)),
            Selector::Any(list) => list.iter().any(|s| s.matches(scopes)),
        }
    }
}

fn is_name(token: &str) -> bool {
    token.chars().any(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | ':'))
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a str> {
        self.tokens.get(self.at).copied()
    }

    fn conjunction(&mut self) -> Selector {
        let mut all = Vec::new();
        while let Some(operand) = self.operand() {
            all.push(operand);
        }
        Selector::All(all)
    }

    fn operand(&mut self) -> Option<Selector> {
        match self.peek()? {
            "-" => {
                self.at += 1;
                // Nothing to negate matches nothing.
                Some(self.operand().map_or(Selector::Any(Vec::new()), |inner| Selector::Not(Box::new(inner))))
            }
            "(" => {
                self.at += 1;
                let mut any = vec![self.conjunction()];
                while matches!(self.peek(), Some("|" | ",")) {
                    while matches!(self.peek(), Some("|" | ",")) {
                        self.at += 1;
                    }
                    any.push(self.conjunction());
                }
                if self.peek() == Some(")") {
                    self.at += 1;
                }
                Some(Selector::Any(any))
            }
            token if is_name(token) => {
                let mut names = Vec::new();
                while let Some(token) = self.peek().filter(|t| is_name(t)) {
                    names.push(token.to_string());
                    self.at += 1;
                }
                Some(Selector::Path(names))
            }
            _ => None,
        }
    }
}

fn tokens(text: &str) -> Vec<&str> {
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | ':');
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let len = if rest.starts_with("L:") || rest.starts_with("R:") {
            2
        } else if word(c) {
            rest.find(|c: char| !word(c) && c != '-').unwrap_or(rest.len())
        } else {
            c.len_utf8()
        };
        let (token, tail) = rest.split_at(len);
        if word(c) || matches!(c, ',' | '|' | '-' | '(' | ')') {
            out.push(token);
        }
        rest = tail;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(selector: &str, scopes: &str) -> bool {
        let scopes: Vec<Rc<str>> = scopes.split(' ').map(Rc::from).collect();
        Selector::parse(selector).iter().any(|(s, _)| s.matches(&scopes))
    }

    #[test]
    fn selectors_match_as_in_vscode() {
        for (selector, scopes, expected) in [
            ("foo", "foo", true),
            ("foo", "bar", false),
            ("- foo", "foo", false),
            ("- foo", "bar", true),
            ("- - foo", "bar", false),
            ("bar foo", "foo", false),
            ("bar - foo", "bar", true),
            ("bar - foo", "foo bar", false),
            ("bar, foo", "foo", true),
            ("bar, foo", "foobar", false),
            ("(foo)", "foo", true),
            ("(foo - bar)", "foo", true),
            ("(foo bar)", "foo bar", true),
            ("foo bar - (yo man)", "foo bar yo", true),
            ("foo bar - (yo man)", "foo bar yo man", false),
            ("foo bar - (yo | man)", "foo bar yo", false),
            ("R:text.html - (comment.block, text.html source)", "text.html bar source", false),
            ("text.html.php - (meta.embedded | meta.tag), L:text.html.php meta.tag", "text.html.php bar source.js", true),
            ("L:source.a-b", "source.a-b.c", true),
        ] {
            assert_eq!(matches(selector, scopes), expected, "{selector:?} on {scopes:?}");
        }
        assert_eq!(Selector::parse("L:a, R:b, c").iter().map(|(_, p)| *p).collect::<Vec<_>>(), [-1, 1, 0]);
    }
}
