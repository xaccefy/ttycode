//! Which style a TextMate theme gives a stack of scopes.
//!
//! This is the matching of `vscode-textmate`: rules live in a tree by the parts of their scope,
//! each node inheriting what its parents say, and the more specific rule wins.

use std::collections::HashMap;

use cpui_render::Color;
use serde_json::Value;

use super::color::parse_hex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct FontStyle(pub u8);

impl FontStyle {
    pub const NONE: FontStyle = FontStyle(0);
    pub const ITALIC: FontStyle = FontStyle(1);
    pub const BOLD: FontStyle = FontStyle(2);
    pub const UNDERLINE: FontStyle = FontStyle(4);
    pub const STRIKETHROUGH: FontStyle = FontStyle(8);

    pub fn has(self, other: FontStyle) -> bool {
        self.0 & other.0 != 0
    }

    fn parse(text: &str) -> FontStyle {
        FontStyle(text.split_whitespace().fold(0, |bits, word| {
            bits | match word {
                "italic" => 1,
                "bold" => 2,
                "underline" => 4,
                "strikethrough" => 8,
                _ => 0,
            }
        }))
    }
}

/// What a rule sets; the rest is inherited.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Style {
    pub foreground: Option<Color>,
    pub background: Option<Color>,
    pub font: Option<FontStyle>,
}

impl Style {
    /// Reads the `settings` of a rule, and the flags semantic token rules use.
    pub fn from_settings(settings: &Value) -> Style {
        let color = |key: &str| settings[key].as_str().and_then(parse_hex);
        let mut font = settings["fontStyle"].as_str().map(FontStyle::parse);
        for (flag, bit) in [("italic", 1), ("bold", 2), ("underline", 4), ("strikethrough", 8)] {
            if let Some(on) = settings[flag].as_bool() {
                let bits = font.unwrap_or_default().0;
                font = Some(FontStyle(if on { bits | bit } else { bits & !bit }));
            }
        }
        Style { foreground: color("foreground"), background: color("background"), font }
    }

    /// This style with `over` on top.
    pub fn with(self, over: Style) -> Style {
        Style {
            foreground: over.foreground.or(self.foreground),
            background: over.background.or(self.background),
            font: over.font.or(self.font),
        }
    }
}

#[derive(Clone)]
struct Rule {
    depth: usize,
    /// The scopes that have to enclose the matched one, nearest first; `>` for a direct parent.
    parents: Vec<String>,
    style: Style,
}

impl Rule {
    fn overwrite(&mut self, depth: usize, style: Style) {
        if self.depth <= depth {
            self.depth = depth;
        }
        self.style = self.style.with(style);
    }

    /// Whether this rule is more specific than `other`.
    fn more_specific(&self, other: &Rule) -> std::cmp::Ordering {
        use std::cmp::Ordering::Equal;
        let by_depth = other.depth.cmp(&self.depth);
        if by_depth != Equal {
            return by_depth;
        }
        let named = |rule: &Rule| -> Vec<usize> { rule.parents.iter().filter(|p| *p != ">").map(String::len).collect() };
        for (own, theirs) in named(self).into_iter().zip(named(other)) {
            if own != theirs {
                return theirs.cmp(&own);
            }
        }
        other.parents.len().cmp(&self.parents.len())
    }
}

#[derive(Clone)]
struct Node {
    main: Rule,
    with_parents: Vec<Rule>,
    children: HashMap<String, Node>,
}

impl Node {
    fn insert(&mut self, depth: usize, scope: &str, parents: &[String], style: Style) {
        if scope.is_empty() {
            return self.insert_here(depth, parents, style);
        }
        let (head, tail) = scope.split_once('.').unwrap_or((scope, ""));
        self.children
            .entry(head.to_string())
            .or_insert_with(|| Node { main: self.main.clone(), with_parents: self.with_parents.clone(), children: HashMap::new() })
            .insert(depth + 1, tail, parents, style);
    }

    fn insert_here(&mut self, depth: usize, parents: &[String], style: Style) {
        if parents.is_empty() {
            return self.main.overwrite(depth, style);
        }
        if let Some(rule) = self.with_parents.iter_mut().find(|r| r.parents == parents) {
            return rule.overwrite(depth, style);
        }
        let style = self.main.style.with(style);
        self.with_parents.push(Rule { depth, parents: parents.to_vec(), style });
    }

    fn find(&self, scope: &str) -> Vec<&Rule> {
        if !scope.is_empty() {
            let (head, tail) = scope.split_once('.').unwrap_or((scope, ""));
            if let Some(child) = self.children.get(head) {
                return child.find(tail);
            }
        }
        let mut rules: Vec<&Rule> = self.with_parents.iter().chain([&self.main]).collect();
        rules.sort_by(|a, b| a.more_specific(b));
        rules
    }
}

/// The token colors of a theme, ready to be asked.
pub struct ScopeRules {
    root: Node,
    /// What text has before any rule applies.
    pub default: Style,
}

impl ScopeRules {
    pub fn new(rules: &[Value], foreground: Option<Color>) -> ScopeRules {
        let mut parsed: Vec<(String, Vec<String>, usize, Style)> = Vec::new();
        for (index, rule) in rules.iter().enumerate() {
            let settings = &rule["settings"];
            if !settings.is_object() {
                continue;
            }
            let style = Style::from_settings(settings);
            let scopes: Vec<String> = match &rule["scope"] {
                Value::String(list) => list.trim_matches(',').split(',').map(|s| s.trim().to_string()).collect(),
                Value::Array(list) => list.iter().filter_map(|s| s.as_str().map(|s| s.trim().to_string())).collect(),
                _ => vec![String::new()],
            };
            for scope in scopes {
                let mut parts: Vec<String> = scope.split_whitespace().map(str::to_string).collect();
                let last = parts.pop().unwrap_or_default();
                parts.reverse();
                parsed.push((last, parts, index, style));
            }
        }
        parsed.sort_by(|a, b| (&a.0, &a.1, a.2).cmp(&(&b.0, &b.1, b.2)));
        let mut default = Style { foreground, background: None, font: Some(FontStyle::NONE) };
        let mut root = Node {
            main: Rule { depth: 0, parents: Vec::new(), style: Style::default() },
            with_parents: Vec::new(),
            children: HashMap::new(),
        };
        for (scope, parents, _, style) in parsed {
            if scope.is_empty() && parents.is_empty() {
                // A rule without a scope is about the editor; its background is a workbench color.
                default.foreground = foreground.or(style.foreground);
            } else {
                root.insert(0, &scope, &parents, style);
            }
        }
        ScopeRules { root, default }
    }

    /// The style the rules give `scope` itself, `enclosing` giving the scopes around it from the
    /// nearest out.
    pub fn match_scope<'a>(&self, scope: &str, enclosing: impl Iterator<Item = &'a str> + Clone) -> Option<Style> {
        self.root
            .find(scope)
            .into_iter()
            .find(|rule| encloses(enclosing.clone(), &rule.parents))
            .map(|rule| rule.style)
            .filter(|style| *style != Style::default())
    }

    /// The style of a whole path of scopes, outermost first, separated by spaces.
    pub fn match_path(&self, path: &str) -> Option<Style> {
        let scopes: Vec<&str> = path.split_whitespace().collect();
        let mut style = Style::default();
        for (at, scope) in scopes.iter().enumerate() {
            if let Some(found) = self.match_scope(scope, scopes[..at].iter().rev().copied()) {
                style = style.with(found);
            }
        }
        (style != Style::default()).then_some(style)
    }
}

fn encloses<'a>(mut enclosing: impl Iterator<Item = &'a str>, parents: &[String]) -> bool {
    let mut wanted = parents.iter();
    while let Some(mut pattern) = wanted.next() {
        let direct = pattern == ">";
        if direct {
            match wanted.next() {
                Some(next) => pattern = next,
                None => return false,
            }
        }
        loop {
            let Some(scope) = enclosing.next() else { return false };
            if scope.strip_prefix(pattern.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('.')) {
                break;
            }
            if direct {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::color::{hex, to_rgb};
    use serde_json::json;

    fn rules() -> ScopeRules {
        ScopeRules::new(
            &[
                json!({"scope": "a", "settings": {"foreground": "#000001"}}),
                json!({"scope": "a.b", "settings": {"foreground": "#000002", "fontStyle": "italic"}}),
                json!({"scope": "x a.b", "settings": {"foreground": "#000003"}}),
                json!({"scope": "y > a", "settings": {"foreground": "#000004"}}),
                json!({"scope": ["m, n"], "settings": {"foreground": "#000005"}}),
                json!({"scope": "p, q.r", "settings": {"fontStyle": "bold underline"}}),
            ],
            None,
        )
    }

    fn ink(path: &str) -> String {
        rules().match_path(path).and_then(|s| s.foreground).map_or("-".into(), |c| hex(to_rgb(c))[6..].to_string())
    }

    #[test]
    fn the_more_specific_rule_wins() {
        assert_eq!(ink("a"), "1");
        assert_eq!(ink("a.c"), "1");
        assert_eq!(ink("a.b.c"), "2");
        assert_eq!(ink("ab"), "-");
        assert_eq!(ink("x a.b"), "3");
        assert_eq!(ink("x.z s a.b"), "3");
        assert_eq!(ink("y a"), "4");
        assert_eq!(ink("y s a"), "1", "only a direct parent counts after `>`");
    }

    #[test]
    fn inner_scopes_inherit_what_they_do_not_set() {
        let style = rules().match_path("a.b p").unwrap();
        assert_eq!(style.font, Some(FontStyle(6)));
        assert!(style.foreground.is_some());
        assert_eq!(rules().match_path("q"), None);
    }
}
