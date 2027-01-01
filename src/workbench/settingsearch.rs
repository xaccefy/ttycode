//! What is typed into the search of the settings: the filters in it, and which settings its words
//! mean, the best first. The rules are those of the original.

use crate::config::Setting;

/// A search taken apart: `@modified`, `@lang:rust`, `@id:editor.*` and the like, and words.
#[derive(Debug, Default, PartialEq)]
pub struct Query {
    pub words: String,
    pub modified: bool,
    pub stable: bool,
    /// Set by an administrator, which does not exist here.
    pub policy: bool,
    pub tags: Vec<String>,
    pub extensions: Vec<String>,
    pub features: Vec<String>,
    pub ids: Vec<String>,
    pub language: Option<String>,
}

/// Splits at spaces, but not at those in what is quoted.
fn parts(text: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '"' if quoted || out.last().is_some_and(|w| w.starts_with('@')) => quoted = !quoted,
            c if c.is_whitespace() && !quoted => out.push(String::new()),
            c => out.last_mut().unwrap().push(c),
        }
    }
    out.retain(|w| !w.is_empty());
    out
}

impl Query {
    pub fn read(text: &str) -> Query {
        let mut query = Query::default();
        let mut words = Vec::new();
        for word in parts(text) {
            let list = |names: &str| names.split(',').map(str::trim).filter(|n| !n.is_empty()).map(str::to_string).collect::<Vec<_>>();
            match word.split_once(':') {
                _ if word == "@modified" => query.modified = true,
                _ if word == "@stable" => query.stable = true,
                _ if word == "@hasPolicy" => query.policy = true,
                Some(("@tag", name)) if !name.is_empty() => query.tags.push(name.to_string()),
                Some(("@ext", names)) => query.extensions.extend(list(names)),
                Some(("@feature", names)) => query.features.extend(list(names)),
                Some(("@id", names)) => query.ids.extend(list(names)),
                Some(("@lang", names)) => query.language = query.language.or(list(names).into_iter().next()),
                _ => words.push(word),
            }
        }
        query.words = words.join(" ").split(|c: char| c.is_whitespace() || matches!(c, '"' | ':')).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
        if query.words == "@" {
            query.words.clear();
        }
        query
    }

    /// Whether everything is meant.
    pub fn is_empty(&self) -> bool {
        *self == Query::default()
    }
}

// How well a setting fits, as flags of which the higher ones count more.
const BY_LETTERS: u32 = 1 << 2;
const BY_TEXT: u32 = 1 << 3;
const BY_BEGINNINGS: u32 = 1 << 4;
const BY_SOME_WORDS: u32 = 1 << 5;
const BY_ID: u32 = 1 << 6;
const BY_ALL_WORDS: u32 = 1 << 7;
const EXACT: u32 = 1 << 8;
const BY_KEY: u32 = BY_LETTERS | BY_BEGINNINGS | BY_SOME_WORDS | BY_ID | BY_ALL_WORDS;

/// `editor.formatOnPaste` as the words `editor format on paste`.
fn label(key: &str) -> String {
    let mut out = String::new();
    let mut last = ' ';
    for c in key.chars() {
        let c = if matches!(c, '-' | '.' | '_') { ' ' } else { c };
        if last.is_ascii_lowercase() && c.is_ascii_uppercase() || last.is_ascii_alphabetic() && c.is_ascii_digit() || last.is_ascii_digit() && c.is_ascii_alphabetic() {
            out.push(' ');
        }
        out.push(c);
        last = c;
    }
    out.to_lowercase()
}

fn plain(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Whether a word is made of beginnings of the words of a label, or with `whole` begins one.
fn begins(word: &[u8], label: &[u8], whole: bool) -> bool {
    let separates = |c: u8| !c.is_ascii_alphanumeric() && c.is_ascii();
    let next = |from: usize| (from..label.len()).find(|i| separates(label[*i]) || *i > 0 && separates(label[*i - 1])).unwrap_or(label.len());
    // Whether the rest of the word can go on at each place, from its last letter to the first.
    let mut fits = vec![true; label.len() + 1];
    for (at, letter) in word.iter().enumerate().rev() {
        let last = at + 1 == word.len();
        let mut now = vec![false; label.len() + 1];
        for place in 0..label.len() {
            if label[place] != *letter && !(separates(label[place]) && separates(*letter)) {
                continue;
            }
            let mut on = place + 1;
            let mut can = last || fits[on];
            while !can && !whole {
                on = next(on);
                if on >= label.len() {
                    break;
                }
                can = fits[on];
                on += 1;
            }
            now[place] = can;
        }
        fits = now;
    }
    let mut at = 0;
    while at < label.len() {
        if fits[at] {
            return true;
        }
        at = next(at + 1);
    }
    false
}

/// Whether all letters come in this order.
fn in_order(letters: &str, text: &str) -> bool {
    let mut rest = text.chars();
    !letters.is_empty() && letters.chars().all(|c| rest.any(|r| r == c))
}

/// How well a setting fits, and how many words did.
fn fitness(words: &str, setting: &Setting, value: Option<&str>) -> (u32, usize) {
    let words = words.to_lowercase();
    let mut each: Vec<&str> = words.split(' ').filter(|w| !w.is_empty()).collect();
    each.sort_unstable();
    each.dedup();
    let named = label(&setting.key);
    let (typed, id) = (plain(&words), plain(&setting.key));
    let count = |whole: bool| each.iter().filter(|w| begins(w.as_bytes(), named.as_bytes(), whole)).count();
    let (mut found, mut score) = (0, 0);
    let whole = count(true);
    if whole == each.len() {
        found |= BY_ALL_WORDS;
    } else if whole >= 2 {
        found |= BY_SOME_WORDS;
        score = whole;
    }
    if !typed.is_empty() && id.contains(&typed) {
        found |= BY_ID;
    }
    if found == 0 {
        let parts = count(false);
        if parts >= 2 || parts == 1 && each.len() == 1 {
            found |= BY_BEGINNINGS;
            score = parts;
        } else if in_order(&typed, &id) {
            found |= BY_LETTERS;
        }
    }
    if found < BY_SOME_WORDS {
        let has_all = |text: &str| {
            let text = text.to_lowercase();
            each.iter().all(|w| text.contains(w))
        };
        let in_value = if setting.choices.is_empty() { value.is_some_and(has_all) } else { setting.choices.iter().any(|(choice, _)| has_all(choice)) };
        if has_all(&setting.description) || in_value {
            found |= BY_TEXT;
        }
    }
    if setting.key.eq_ignore_ascii_case(&words) {
        found = EXACT;
    }
    (found, score)
}

/// Which of the settings words mean, the best first; `order` is where they are in the book.
pub fn rank<'v>(words: &str, all: &[Setting], among: impl Iterator<Item = usize>, order: &dyn Fn(usize) -> usize, value: &dyn Fn(&str) -> Option<&'v str>) -> Vec<usize> {
    let mut found: Vec<(u32, usize, usize)> = among.map(|i| (fitness(words, &all[i], value(&all[i].key)), i)).filter(|((kind, _), _)| *kind != 0).map(|((kind, score), i)| (kind, score, i)).collect();
    // What fits by its name in a worse way than the best does is left out.
    let best = found.iter().map(|(kind, ..)| kind & BY_KEY).max().unwrap_or(0);
    found.retain(|(kind, ..)| kind & best != 0 || kind & BY_TEXT != 0 || *kind == EXACT);
    found.sort_by_key(|(kind, score, i)| (std::cmp::Reverse(*kind), std::cmp::Reverse(*score), order(*i)));
    found.into_iter().map(|(.., i)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_are_told_from_words() {
        let query = Query::read("@modified tab @lang:rust size @ext:a.b,c.d @feature:\"scm\" @tag:preview");
        assert_eq!((query.words.as_str(), query.modified, query.language.as_deref()), ("tab size", true, Some("rust")));
        assert_eq!((query.extensions, query.features, query.tags), (vec!["a.b".to_string(), "c.d".into()], vec!["scm".to_string()], vec!["preview".to_string()]));
        assert_eq!(Query::read("\"editor.tabSize\": 4").words, "editor.tabSize 4");
        assert!(Query::read(" @").is_empty() && Query::read("@ext:").is_empty() && !Query::read("@id:x").is_empty());
    }

    #[test]
    fn the_best_settings_come_first() {
        let all = crate::config::settings();
        let find = |words: &str| -> Vec<&str> { rank(words, all, 0..all.len(), &|i| i, &|_| None).into_iter().map(|i| all[i].key.as_str()).collect() };
        assert_eq!(find("tab size")[..2], ["editor.tabSize", "workbench.editor.doubleClickTabToToggleEditorGroupSizes"]);
        assert_eq!(find("editor.wordWrap")[0], "editor.wordWrap");
        assert_eq!(find("edforonpas"), ["editor.formatOnPaste"]);
        assert_eq!(find("editorformatonp")[0], "editor.formatOnPaste");
        assert!(find("word wrap").contains(&"editor.wordWrapColumn"));
        assert!(find("qqqq").is_empty());
    }
}
