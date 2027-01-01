//! Tags of HTML, XML and JSX: which belong together, and which are still open.

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagKind {
    Open,
    Close,
    /// `<br>`, `<img ... />`: nothing goes into it.
    Empty,
}

/// A tag and where it is, in characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    pub range: Range<usize>,
    pub name: String,
    pub kind: TagKind,
}

impl Tag {
    /// Where the name stands.
    pub fn name_range(&self) -> Range<usize> {
        let from = self.range.start + if self.kind == TagKind::Close { 2 } else { 1 };
        from..from + self.name.chars().count()
    }
}

const VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];

/// How a language writes its tags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Html,
    Xml,
    Jsx,
}

impl Dialect {
    pub fn of(language: &str) -> Option<Dialect> {
        Some(match language {
            "html" | "handlebars" | "vue" | "svelte" | "php" | "razor" | "erb" | "ejs" | "twig" | "blade" => Dialect::Html,
            "xml" | "xsl" | "svg" => Dialect::Xml,
            "javascriptreact" | "typescriptreact" => Dialect::Jsx,
            _ => return None,
        })
    }
}

/// Every tag of a text, in order. The last one may not be finished.
pub fn tags(text: &str, dialect: Dialect) -> Vec<Tag> {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<Tag> = Vec::new();
    let is = |at: usize, what: &str| what.chars().enumerate().all(|(i, c)| chars.get(at + i) == Some(&c));
    let mut at = 0;
    while at < chars.len() {
        if chars[at] != '<' {
            at += 1;
            continue;
        }
        if is(at, "<!--") {
            at = (at + 4..chars.len()).find(|i| is(*i, "-->")).map_or(chars.len(), |i| i + 3);
            continue;
        }
        let start = at;
        let close = chars.get(at + 1) == Some(&'/');
        let from = at + 1 + usize::from(close);
        let mut to = from;
        while chars.get(to).is_some_and(|c| c.is_alphanumeric() || matches!(c, '-' | ':' | '.' | '_')) {
            to += 1;
        }
        let name: String = chars[from.min(chars.len())..to.min(chars.len())].iter().collect();
        let fragment = name.is_empty() && dialect == Dialect::Jsx && chars.get(to) == Some(&'>');
        let begins = name.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_') || fragment;
        // `a<b` and `Array<string>` are no tags.
        let glued = dialect == Dialect::Jsx && !close && start.checked_sub(1).is_some_and(|b| chars[b].is_alphanumeric() || matches!(chars[b], '_' | '$' | ')'));
        if !begins || glued {
            at += 1;
            continue;
        }
        let mut end = to;
        let (mut quote, mut depth) = (None, 0usize);
        let mut done = false;
        while end < chars.len() {
            let c = chars[end];
            match quote {
                Some(q) if c == q => quote = None,
                Some(_) => {}
                None => match c {
                    '"' | '\'' => quote = Some(c),
                    '{' if dialect == Dialect::Jsx => depth += 1,
                    '}' if depth > 0 => depth -= 1,
                    '>' if depth == 0 => {
                        done = true;
                        break;
                    }
                    '<' if depth == 0 => break,
                    _ => {}
                },
            }
            end += 1;
        }
        if !done {
            at = end.max(at + 1);
            continue;
        }
        let kind = if close {
            TagKind::Close
        } else if chars[end - 1] == '/' || dialect == Dialect::Html && VOID.contains(&name.to_lowercase().as_str()) {
            TagKind::Empty
        } else {
            TagKind::Open
        };
        at = end + 1;
        // What is inside these is no markup.
        if kind == TagKind::Open && dialect == Dialect::Html && matches!(name.to_lowercase().as_str(), "script" | "style") {
            let closing = format!("</{name}");
            let next = (at..chars.len()).find(|i| is(*i, &closing));
            at = next.unwrap_or(at);
        }
        out.push(Tag { range: start..end + 1, name, kind });
    }
    out
}

fn same(a: &str, b: &str, dialect: Dialect) -> bool {
    if dialect == Dialect::Html { a.eq_ignore_ascii_case(b) } else { a == b }
}

/// Pairs of indices into `tags`: an opening tag and the one that closes it, if there is one.
pub fn pairs(tags: &[Tag], dialect: Dialect) -> Vec<(usize, Option<usize>)> {
    let mut open: Vec<usize> = Vec::new();
    let mut out = Vec::new();
    for (index, tag) in tags.iter().enumerate() {
        match tag.kind {
            TagKind::Open => open.push(index),
            TagKind::Empty => out.push((index, Some(index))),
            TagKind::Close => {
                if let Some(at) = open.iter().rposition(|o| same(&tags[*o].name, &tag.name, dialect)) {
                    // Those in between were never closed.
                    out.extend(open.drain(at + 1..).map(|o| (o, None)));
                    out.extend(open.pop().map(|o| (o, Some(index))));
                }
            }
        }
    }
    out.extend(open.into_iter().map(|o| (o, None)));
    out.sort_unstable();
    out
}

/// What closes the tag that was finished right before the cursor, unless something does already.
pub fn closing_after(text: &str, at: usize, dialect: Dialect) -> Option<String> {
    let tags = tags(text, dialect);
    let index = tags.iter().position(|t| t.range.end == at && t.kind == TagKind::Open)?;
    let closed = pairs(&tags, dialect).into_iter().any(|(open, close)| open == index && close.is_some());
    // A closing tag further on may be that of an element around this one.
    let balance = |name: &str| {
        let count = |kind: TagKind| tags.iter().filter(|t| t.kind == kind && same(&t.name, name, dialect)).count();
        count(TagKind::Open) > count(TagKind::Close)
    };
    (!closed || balance(&tags[index].name)).then(|| format!("</{}>", tags[index].name))
}

/// The name of the innermost element that is open at a place, for `</` there.
pub fn open_at(text: &str, at: usize, dialect: Dialect) -> Option<String> {
    let before: String = text.chars().take(at).collect();
    let tags = tags(&before, dialect);
    pairs(&tags, dialect).into_iter().filter(|(_, close)| close.is_none()).map(|(open, _)| tags[open].name.clone()).next_back()
}

/// The elements around a place, innermost first: their opening and closing tags.
pub fn around(text: &str, at: usize, dialect: Dialect) -> Vec<(Tag, Tag)> {
    let tags = tags(text, dialect);
    let mut out: Vec<(Tag, Tag)> = pairs(&tags, dialect)
        .into_iter()
        .filter_map(|(open, close)| Some((tags[open].clone(), tags[close?].clone())))
        .filter(|(open, close)| open.range.start <= at && at <= close.range.end)
        .collect();
    out.sort_by_key(|(open, close)| close.range.end - open.range.start);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_are_told_from_everything_else() {
        let names = |text: &str, dialect| tags(text, dialect).into_iter().map(|t| (t.name, t.kind)).collect::<Vec<_>>();
        use TagKind::{Close, Empty, Open};
        assert_eq!(names("<a href=\"x>y\"><!-- <b> --><br><img src=x /></a> 1 < 2", Dialect::Html), [("a".into(), Open), ("br".into(), Empty), ("img".into(), Empty), ("a".into(), Close)]);
        assert_eq!(names("const a: Array<string> = <Foo.Bar on={() => 1}><></></Foo.Bar>", Dialect::Jsx), [("Foo.Bar".into(), Open), (String::new(), Open), (String::new(), Close), ("Foo.Bar".into(), Close)]);
        assert_eq!(names("<script>if (a<b) {}</script>", Dialect::Html), [("script".into(), Open), ("script".into(), Close)]);
    }

    #[test]
    fn tags_are_closed_that_are_not_yet() {
        let close = |text: &str| {
            let at = text.find('|').unwrap();
            closing_after(&text.replace('|', ""), text[..at].chars().count(), Dialect::Html)
        };
        assert_eq!(close("<div>|").as_deref(), Some("</div>"));
        assert_eq!(close("<div class='a'>|</div>"), None);
        assert_eq!(close("<div><div>|</div>").as_deref(), Some("</div>"));
        assert_eq!(close("<br>|"), None);
        assert_eq!(close("a > |"), None);
        assert_eq!(open_at("<ul><li>a</li><li>b</", 21, Dialect::Html).as_deref(), Some("li"));
    }

    #[test]
    fn elements_around_a_place_are_found() {
        let text = "<a><b>x</b></a>";
        let found: Vec<String> = around(text, 6, Dialect::Xml).into_iter().map(|(open, _)| open.name).collect();
        assert_eq!(found, ["b", "a"]);
        assert_eq!(around(text, 6, Dialect::Xml)[0].1.name_range(), 9..10);
    }
}
