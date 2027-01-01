//! JSON with comments and trailing commas, as VS Code writes its settings, read and edited in
//! place so that a person's comments and layout survive.

use serde_json::Value;

fn skip_line_comment(source: &[u8], at: usize) -> usize {
    source[at..].iter().position(|&b| b == b'\n').map_or(source.len(), |n| at + n)
}

fn skip_block_comment(source: &[u8], at: usize) -> usize {
    source[at + 2..].windows(2).position(|w| w == b"*/").map_or(source.len(), |n| at + 2 + n + 2)
}

/// The end of the comment at `at`, if there is one.
fn comment(source: &[u8], at: usize) -> Option<usize> {
    match (source.get(at), source.get(at + 1)) {
        (Some(b'/'), Some(b'/')) => Some(skip_line_comment(source, at)),
        (Some(b'/'), Some(b'*')) => Some(skip_block_comment(source, at)),
        _ => None,
    }
}

/// The end of the string literal at `at`, past its closing quote.
fn string_end(source: &[u8], at: usize) -> usize {
    let mut index = at + 1;
    while index < source.len() {
        match source[index] {
            b'\\' => index += 2,
            b'"' => return index + 1,
            _ => index += 1,
        }
    }
    source.len()
}

fn skip_trivia(source: &[u8], mut at: usize) -> usize {
    while at < source.len() {
        if let Some(end) = comment(source, at) {
            at = end;
        } else if source[at].is_ascii_whitespace() {
            at += 1;
        } else {
            break;
        }
    }
    at
}

fn value_end(source: &[u8], at: usize) -> usize {
    match source.get(at) {
        None => at,
        Some(b'"') => string_end(source, at),
        Some(b'{' | b'[') => {
            let (mut index, mut depth) = (at, 0usize);
            while index < source.len() {
                if let Some(end) = comment(source, index) {
                    index = end;
                    continue;
                }
                match source[index] {
                    b'"' => {
                        index = string_end(source, index);
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return index + 1;
                        }
                    }
                    _ => {}
                }
                index += 1;
            }
            index
        }
        Some(_) => {
            let mut index = at;
            while index < source.len() {
                let b = source[index];
                if b.is_ascii_whitespace() || b",}]".contains(&b) || comment(source, index).is_some() {
                    break;
                }
                index += 1;
            }
            index
        }
    }
}

struct Member {
    /// From the opening quote of the key.
    key: usize,
    start: usize,
    end: usize,
}

/// Finds the last member named `key` directly inside the outermost object, the one that counts.
fn locate(source: &[u8], key: &str) -> Option<Member> {
    let (mut index, mut depth) = (0, 0i32);
    let mut found = None;
    while index < source.len() {
        if let Some(end) = comment(source, index) {
            index = end;
            continue;
        }
        match source[index] {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth -= 1,
            b'"' => {
                let end = string_end(source, index);
                if depth == 1 {
                    let colon = skip_trivia(source, end);
                    let name: Option<String> = serde_json::from_slice(&source[index..end]).ok();
                    if source.get(colon) == Some(&b':') && name.as_deref() == Some(key) {
                        let start = skip_trivia(source, colon + 1);
                        found = Some(Member { key: index, start, end: value_end(source, start) });
                    }
                }
                index = end;
                continue;
            }
            _ => {}
        }
        index += 1;
    }
    found
}

fn root_brace(source: &[u8]) -> Option<usize> {
    let at = skip_trivia(source, 0);
    (source.get(at) == Some(&b'{')).then_some(at)
}

/// The indentation of the first member after the brace.
fn indent_of(source: &str, after: usize) -> String {
    for line in source[after..].split('\n').skip(1) {
        let indent: String = line.chars().take_while(|c| matches!(c, ' ' | '\t')).collect();
        if !indent.is_empty() && line.len() > indent.len() && !line[indent.len()..].starts_with('\r') {
            return indent;
        }
    }
    "    ".into()
}

/// Writes `value` pretty printed, continuing at `indent`.
fn encode(value: &Value, indent: &str) -> String {
    match value {
        Value::Object(map) if !map.is_empty() => pretty(value, indent),
        Value::Array(items) if items.iter().any(|v| v.is_object() || v.is_array()) => pretty(value, indent),
        _ => value.to_string(),
    }
}

fn pretty(value: &Value, indent: &str) -> String {
    let mut out = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(indent.as_bytes());
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, formatter);
    if serde::Serialize::serialize(value, &mut serializer).is_err() {
        return value.to_string();
    }
    String::from_utf8(out).unwrap_or_default().replace('\n', &format!("\n{indent}"))
}

/// Sets `key` in the outermost object of `source`, leaving everything else as it is.
pub fn set_key(source: &str, key: &str, value: &Value) -> String {
    let text = if source.trim().is_empty() { "{}" } else { source };
    let bytes = text.as_bytes();
    let Some(brace) = root_brace(bytes) else {
        return format!("{{\n    {}: {}\n}}\n", Value::from(key), encode(value, "    "));
    };
    let indent = indent_of(text, brace + 1);
    let encoded = encode(value, &indent);
    if let Some(found) = locate(bytes, key) {
        return format!("{}{encoded}{}", &text[..found.start], &text[found.end..]);
    }
    let empty = bytes.get(skip_trivia(bytes, brace + 1)) == Some(&b'}');
    let rest = &text[brace + 1..];
    let comma = if empty { "" } else { "," };
    let gap = if empty && !rest.starts_with('\n') { "\n" } else { "" };
    format!("{}\n{indent}{}: {encoded}{comma}{gap}{rest}", &text[..brace + 1], Value::from(key))
}

/// Removes `key` from the outermost object, with the line it stood on.
pub fn remove_key(source: &str, key: &str) -> String {
    let bytes = source.as_bytes();
    let Some(found) = locate(bytes, key) else { return source.to_string() };
    let mut end = skip_trivia_on_line(bytes, found.end);
    let mut start = found.key;
    let comma = bytes.get(end) == Some(&b',');
    if comma {
        end += 1;
    }
    let line = source[..start].rfind('\n').map_or(0, |n| n + 1);
    if source[line..start].trim().is_empty() {
        start = line.saturating_sub(1).max(usize::from(line == 0));
        end = source[end..].find('\n').filter(|n| source[end..end + n].trim().is_empty()).map_or(end, |n| end + n);
    }
    let mut out = format!("{}{}", &source[..start], &source[end..]);
    if !comma {
        // The last member went: the one before it must not end in a comma.
        let before = out[..start].trim_end().len();
        if out[..before].ends_with(',') {
            out.replace_range(before - 1..before, "");
        }
    }
    out
}

fn skip_trivia_on_line(source: &[u8], mut at: usize) -> usize {
    while source.get(at).is_some_and(|b| matches!(b, b' ' | b'\t')) {
        at += 1;
    }
    at
}

/// Reads the value of `key` in the outermost object.
pub fn read_key(source: &str, key: &str) -> Option<Value> {
    let found = locate(source.as_bytes(), key)?;
    parse(&source[found.start..found.end])
}

/// The range of the value of `key`, to point an editor at it.
pub fn key_range(source: &str, key: &str) -> Option<std::ops::Range<usize>> {
    locate(source.as_bytes(), key).map(|m| m.key..m.end)
}

/// Plain JSON with the same contents: comments and trailing commas become spaces, so positions
/// in errors stay true.
fn plain(source: &str) -> Vec<u8> {
    let mut out = source.trim_start_matches('\u{feff}').as_bytes().to_vec();
    let mut index = 0;
    let mut comma = None;
    while index < out.len() {
        if let Some(end) = comment(&out, index) {
            out[index..end].iter_mut().filter(|b| **b != b'\n').for_each(|b| *b = b' ');
            index = end;
            continue;
        }
        match out[index] {
            b'"' => {
                index = string_end(&out, index);
                comma = None;
                continue;
            }
            b',' => comma = Some(index),
            b'}' | b']' => {
                if let Some(at) = comma.take() {
                    out[at] = b' ';
                }
            }
            b if b.is_ascii_whitespace() => {}
            _ => comma = None,
        }
        index += 1;
    }
    out
}

pub fn parse(source: &str) -> Option<Value> {
    parse_or(source).ok()
}

/// Like [`parse`], with what is wrong and where.
pub fn parse_or(source: &str) -> Result<Value, String> {
    serde_json::from_slice(&plain(source)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_what_people_write_in_settings() {
        let source = "\u{feff}{\n  // a comment, with \"quotes\"\n  \"a\": 1, /* and */ \"b\": \"x, }\",\n  \"c\": [1, 2,],\n}\n";
        assert_eq!(parse(source), Some(json!({"a": 1, "b": "x, }", "c": [1, 2]})));
        assert!(parse("{ \"a\": }").is_none());
    }

    #[test]
    fn setting_a_key_keeps_everything_else() {
        let source = "{\n\t// mine\n\t\"a\": 1, // one\n\t\"b\": { \"a\": 2 }\n}\n";
        assert_eq!(set_key(source, "a", &json!(5)), source.replace("\"a\": 1", "\"a\": 5"));
        let added = set_key(source, "c", &json!("x"));
        assert!(added.starts_with("{\n\t\"c\": \"x\",\n\t// mine"));
        assert_eq!(read_key(&added, "c"), Some(json!("x")));
        assert_eq!(read_key(&added, "b"), Some(json!({"a": 2})));
        assert_eq!(set_key("", "a", &json!(true)), "{\n    \"a\": true\n}");
        assert_eq!(set_key("{}", "a", &json!(true)), "{\n    \"a\": true\n}");
    }

    #[test]
    fn the_last_of_two_equal_keys_counts() {
        assert_eq!(read_key("{\"a\": 1, \"a\": 2}", "a"), Some(json!(2)));
    }

    #[test]
    fn removing_a_key_leaves_valid_json() {
        for (source, left) in [
            ("{\n  \"a\": 1,\n  \"b\": 2\n}", json!({"b": 2})),
            ("{\n  \"b\": 2,\n  \"a\": 1\n}", json!({"b": 2})),
            ("{\"b\": 2, \"a\": 1}", json!({"b": 2})),
            ("{\"a\": 1}", json!({})),
            ("{\n  \"a\": 1\n}", json!({})),
        ] {
            let out = remove_key(source, "a");
            let strict: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{out:?}: {e}"));
            assert_eq!(strict, left);
        }
    }

    #[test]
    fn nested_values_are_written_indented() {
        let out = set_key("{\n  \"x\": 1\n}", "o", &json!({"k": [1, 2]}));
        assert_eq!(parse(&out), Some(json!({"o": {"k": [1, 2]}, "x": 1})));
        assert!(out.contains("\n    \"k\""), "{out}");
    }
}
