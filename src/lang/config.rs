//! `language-configuration.json`: comments, brackets, automatic closing and indentation.

use serde_json::Value;

/// Two strings that belong together, such as `(` and `)`.
pub type Pair = (String, String);

#[derive(Debug, Clone, Default)]
pub struct AutoClose {
    pub open: String,
    pub close: String,
    /// Not inside strings, or not inside comments.
    pub not_in_string: bool,
    pub not_in_comment: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndentAction {
    None,
    Indent,
    /// The line between two brackets gets indented and the closing one moves to a line of its own.
    IndentOutdent,
    Outdent,
}

pub struct EnterRule {
    pub before: Pattern,
    pub after: Option<Pattern>,
    pub previous: Option<Pattern>,
    pub action: IndentAction,
    pub append: String,
    pub remove: usize,
}

/// A regular expression in JavaScript's dialect, run by Oniguruma.
pub struct Pattern(onig::Regex);

impl Pattern {
    pub fn new(source: &str, ignore_case: bool) -> Option<Pattern> {
        let options = if ignore_case { onig::RegexOptions::REGEX_OPTION_IGNORECASE } else { onig::RegexOptions::REGEX_OPTION_NONE };
        onig::Regex::with_options(&javascript(source), options, onig::Syntax::default()).ok().map(Pattern)
    }

    fn from_value(value: &Value) -> Option<Pattern> {
        match value {
            Value::String(source) => Pattern::new(source, false),
            Value::Object(_) => Pattern::new(value["pattern"].as_str()?, value["flags"].as_str().is_some_and(|f| f.contains('i'))),
            _ => None,
        }
    }

    pub fn matches(&self, text: &str) -> bool {
        self.0.find(text).is_some()
    }

    pub fn find(&self, text: &str) -> Option<(usize, usize)> {
        self.0.find(text)
    }

    pub fn find_all<'a>(&'a self, text: &'a str) -> impl Iterator<Item = (usize, usize)> + 'a {
        self.0.find_iter(text)
    }

    pub fn captures(&self, text: &str) -> Option<Vec<Option<(usize, usize)>>> {
        let found = self.0.captures(text)?;
        Some((0..found.len()).map(|i| found.pos(i)).collect())
    }
}

/// Oniguruma reads nearly all of JavaScript's syntax. The differences are in character classes:
/// `[^]`, a bare `[` or `&&`, and a dash next to `\w`.
fn javascript(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    let mut in_class = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                out.push('\\');
                if let Some(next) = chars.next() {
                    // `\/` is an escaped delimiter.
                    if next == '/' {
                        out.pop();
                    }
                    out.push(next);
                    // `[\w-.]` means the dash itself, there being no range from a class.
                    if in_class && "wdsWDS".contains(next) && chars.peek() == Some(&'-') {
                        chars.next();
                        out.push_str("\\-");
                    }
                }
            }
            '[' if !in_class => {
                in_class = true;
                out.push('[');
                if chars.peek() == Some(&'^') {
                    out.push('^');
                    chars.next();
                    if chars.peek() == Some(&']') {
                        chars.next();
                        out.truncate(out.len() - 2);
                        out.push_str("[\\s\\S]");
                        in_class = false;
                    }
                }
            }
            // A bracket inside a class would open a nested one.
            '[' => out.push_str("\\["),
            ']' => {
                in_class = false;
                out.push(']');
            }
            '&' if in_class && chars.peek() == Some(&'&') => out.push_str("\\&"),
            _ => out.push(c),
        }
    }
    out
}

#[derive(Default)]
pub struct Indentation {
    pub increase: Option<Pattern>,
    pub decrease: Option<Pattern>,
    pub next_line: Option<Pattern>,
    pub unindented: Option<Pattern>,
}

#[derive(Default)]
pub struct LanguageConfig {
    pub line_comment: Option<String>,
    /// The line comment starts in the first column, whatever the indentation.
    pub comment_no_indent: bool,
    pub block_comment: Option<Pair>,
    pub brackets: Vec<Pair>,
    /// The pairs colored by how deep they are nested.
    pub colorized: Vec<Pair>,
    pub auto_closing: Vec<AutoClose>,
    pub surrounding: Vec<Pair>,
    /// Characters before which a bracket is closed.
    pub auto_close_before: Option<String>,
    pub word: Option<Pattern>,
    pub indentation: Indentation,
    pub enter_rules: Vec<EnterRule>,
    pub folding_markers: Option<(Pattern, Pattern)>,
    /// Folds go by indentation only, blank lines included.
    pub folding_off_side: bool,
}

const DEFAULT_CLOSE_BEFORE: &str = ";:.,=}])> \n\t";

impl LanguageConfig {
    pub fn from_value(value: &Value) -> LanguageConfig {
        let text = |value: &Value| value.as_str().map(str::to_string);
        let pairs = |value: &Value| -> Option<Vec<Pair>> {
            Some(
                value
                    .as_array()?
                    .iter()
                    .filter_map(|pair| match pair {
                        Value::Array(pair) => Some((text(pair.first()?)?, text(pair.get(1)?)?)),
                        Value::Object(_) => Some((text(&pair["open"])?, text(&pair["close"])?)),
                        _ => None,
                    })
                    .collect(),
            )
        };
        let fallback = || -> Vec<Pair> { [("{", "}"), ("[", "]"), ("(", ")")].map(|(a, b)| (a.into(), b.into())).to_vec() };
        let brackets = pairs(&value["brackets"]).unwrap_or_else(fallback);
        let auto_closing: Vec<AutoClose> = match value["autoClosingPairs"].as_array() {
            Some(list) => list
                .iter()
                .filter_map(|pair| {
                    if let Value::Array(pair) = pair {
                        return Some(AutoClose { open: text(pair.first()?)?, close: text(pair.get(1)?)?, ..AutoClose::default() });
                    }
                    let not_in = |what: &str| match &pair["notIn"] {
                        Value::Array(list) => list.iter().any(|v| v == what),
                        Value::String(one) => one == what,
                        _ => false,
                    };
                    Some(AutoClose {
                        open: text(&pair["open"])?,
                        close: text(&pair["close"])?,
                        not_in_string: not_in("string"),
                        not_in_comment: not_in("comment"),
                    })
                })
                .collect(),
            None => brackets
                .iter()
                .cloned()
                .chain([("'".into(), "'".into()), ("\"".into(), "\"".into())])
                .map(|(open, close)| AutoClose { open, close, ..AutoClose::default() })
                .collect(),
        };
        let surrounding = pairs(&value["surroundingPairs"])
            .unwrap_or_else(|| auto_closing.iter().map(|p: &AutoClose| (p.open.clone(), p.close.clone())).collect());
        let comments = &value["comments"];
        let line = &comments["lineComment"];
        let rules = &value["indentationRules"];
        let markers = &value["folding"]["markers"];
        LanguageConfig {
            line_comment: text(line).or_else(|| text(&line["comment"])),
            comment_no_indent: line["noIndent"].as_bool().unwrap_or(false),
            block_comment: comments["blockComment"].as_array().and_then(|p| Some((text(p.first()?)?, text(p.get(1)?)?))),
            colorized: pairs(&value["colorizedBracketPairs"]).unwrap_or_else(|| brackets.clone()),
            brackets,
            auto_closing,
            surrounding,
            auto_close_before: text(&value["autoCloseBefore"]),
            word: Pattern::from_value(&value["wordPattern"]),
            indentation: Indentation {
                increase: Pattern::from_value(&rules["increaseIndentPattern"]),
                decrease: Pattern::from_value(&rules["decreaseIndentPattern"]),
                next_line: Pattern::from_value(&rules["indentNextLinePattern"]),
                unindented: Pattern::from_value(&rules["unIndentedLinePattern"]),
            },
            enter_rules: value["onEnterRules"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|rule| {
                    Some(EnterRule {
                        before: Pattern::from_value(&rule["beforeText"])?,
                        after: Pattern::from_value(&rule["afterText"]),
                        previous: Pattern::from_value(&rule["previousLineText"]),
                        action: match rule["action"]["indent"].as_str()? {
                            "indent" => IndentAction::Indent,
                            "indentOutdent" => IndentAction::IndentOutdent,
                            "outdent" => IndentAction::Outdent,
                            _ => IndentAction::None,
                        },
                        append: text(&rule["action"]["appendText"]).unwrap_or_default(),
                        remove: rule["action"]["removeText"].as_u64().unwrap_or(0) as usize,
                    })
                })
                .collect(),
            folding_markers: Pattern::from_value(&markers["start"]).zip(Pattern::from_value(&markers["end"])),
            folding_off_side: value["folding"]["offSide"].as_bool().unwrap_or(false),
        }
    }

    /// Whether a pair may be closed before `next`, the character after the cursor.
    pub fn closes_before(&self, next: Option<char>) -> bool {
        next.is_none_or(|c| c.is_whitespace() || self.auto_close_before.as_deref().unwrap_or(DEFAULT_CLOSE_BEFORE).contains(c))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::Languages;

    #[test]
    fn every_builtin_configuration_is_understood() {
        let languages = Languages::builtin();
        let rust = languages.config("rust");
        assert_eq!(rust.line_comment.as_deref(), Some("//"));
        assert_eq!(rust.block_comment, Some(("/*".into(), "*/".into())));
        assert!(rust.brackets.contains(&("{".into(), "}".into())));
        assert!(rust.indentation.increase.as_ref().is_some_and(|p| p.matches("fn main() {")));
        assert!(!rust.enter_rules.is_empty());
        let ts = languages.config("typescript");
        assert!(ts.enter_rules.iter().any(|r| r.before.matches("  /** text") && r.append == " * "));
        assert!(ts.auto_closing.iter().any(|p| p.open == "\"" && p.not_in_string));
        let python = languages.config("python");
        assert!(python.folding_off_side);
        assert!(python.enter_rules.iter().any(|r| r.action == IndentAction::Indent && r.before.matches("def f(x):")));
        for language in languages.named() {
            languages.config(&language.id);
        }
    }

    #[test]
    fn every_builtin_pattern_compiles() {
        fn visit(value: &Value, name: &str, wrong: &mut Vec<String>) {
            match value {
                Value::Object(map) => {
                    for (key, value) in map {
                        let pattern = matches!(key.as_str(), "pattern" | "beforeText" | "afterText" | "previousLineText" | "wordPattern" | "start" | "end")
                            || key.ends_with("Pattern");
                        match value.as_str() {
                            Some(source) if pattern && Pattern::new(source, false).is_none() => wrong.push(format!("{name} {key}: {source}")),
                            _ => visit(value, name, wrong),
                        }
                    }
                }
                Value::Array(list) => list.iter().for_each(|v| visit(v, name, wrong)),
                _ => {}
            }
        }
        let mut wrong = Vec::new();
        for extension in crate::assets::extensions() {
            let manifest = crate::assets::read_json(&format!("{extension}/package.json")).unwrap();
            for language in manifest["contributes"]["languages"].as_array().into_iter().flatten() {
                let Some(path) = language["configuration"].as_str() else { continue };
                let path = format!("{extension}/{}", path.trim_start_matches("./"));
                visit(&crate::assets::read_json(&path).unwrap(), &path, &mut wrong);
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn javascript_patterns_run_unchanged() {
        assert!(Pattern::new(r"^[^]*\/x[[a]$", false).unwrap().matches("a\nb/x["));
        assert!(Pattern::new("ABC", true).unwrap().matches("xabcx"));
        assert_eq!(Pattern::new(r"\d+", false).unwrap().find("ab12c"), Some((2, 4)));
    }
}
