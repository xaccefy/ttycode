//! Reads XML property lists, the format of TextMate's grammars and themes.

use serde_json::{Map, Value};

pub fn parse(source: &str) -> Option<Value> {
    let mut reader = Reader { rest: source };
    loop {
        match reader.next_tag()? {
            Tag::Open(name) if name == "plist" => break,
            _ => {}
        }
    }
    let tag = reader.next_tag()?;
    reader.value(tag)
}

struct Reader<'a> {
    rest: &'a str,
}

enum Tag<'a> {
    Open(&'a str),
    Close(&'a str),
    /// `<true/>`
    Empty(&'a str),
}

impl<'a> Reader<'a> {
    fn next_tag(&mut self) -> Option<Tag<'a>> {
        loop {
            let at = self.rest.find('<')?;
            self.rest = &self.rest[at..];
            if self.rest.starts_with("<!--") {
                self.rest = &self.rest[self.rest.find("-->")? + 3..];
                continue;
            }
            let end = self.rest.find('>')?;
            let body = &self.rest[1..end];
            self.rest = &self.rest[end + 1..];
            if body.starts_with(['?', '!']) {
                continue;
            }
            let name = |body: &'a str| body.split_whitespace().next().unwrap_or("");
            return Some(if let Some(body) = body.strip_prefix('/') {
                Tag::Close(name(body))
            } else if let Some(body) = body.strip_suffix('/') {
                Tag::Empty(name(body))
            } else {
                Tag::Open(name(body))
            });
        }
    }

    /// The text up to the tag that closes the element.
    fn text(&mut self) -> Option<String> {
        let mut out = String::new();
        loop {
            let at = self.rest.find('<')?;
            unescape(&self.rest[..at], &mut out);
            self.rest = &self.rest[at..];
            if let Some(rest) = self.rest.strip_prefix("<![CDATA[") {
                let end = rest.find("]]>")?;
                out.push_str(&rest[..end]);
                self.rest = &rest[end + 3..];
                continue;
            }
            let end = self.rest.find('>')?;
            self.rest = &self.rest[end + 1..];
            return Some(out);
        }
    }

    fn value(&mut self, tag: Tag<'a>) -> Option<Value> {
        match tag {
            Tag::Empty("true") => Some(Value::Bool(true)),
            Tag::Empty("false") => Some(Value::Bool(false)),
            Tag::Empty("dict") => Some(Value::Object(Map::new())),
            Tag::Empty("array") => Some(Value::Array(Vec::new())),
            Tag::Empty(_) => Some(Value::String(String::new())),
            Tag::Close(_) => None,
            Tag::Open("dict") => {
                let mut map = Map::new();
                loop {
                    match self.next_tag()? {
                        Tag::Close("dict") => return Some(Value::Object(map)),
                        Tag::Open("key") => {
                            let key = self.text()?;
                            let tag = self.next_tag()?;
                            map.insert(key, self.value(tag)?);
                        }
                        _ => {}
                    }
                }
            }
            Tag::Open("array") => {
                let mut items = Vec::new();
                loop {
                    match self.next_tag()? {
                        Tag::Close("array") => return Some(Value::Array(items)),
                        tag => items.push(self.value(tag)?),
                    }
                }
            }
            Tag::Open("integer") => self.text()?.trim().parse::<i64>().ok().map(Value::from),
            Tag::Open("real") => self.text()?.trim().parse::<f64>().ok().map(Value::from),
            Tag::Open(_) => self.text().map(Value::String),
        }
    }
}

fn unescape(text: &str, out: &mut String) {
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest.find(';') else { break };
        let c = match &rest[1..end] {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            code => code.strip_prefix('#').and_then(|code| {
                let number = match code.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => code.parse().ok(),
                };
                number.and_then(char::from_u32)
            }),
        };
        match c {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_property_list() {
        let source = r#"<?xml version="1.0"?><!DOCTYPE plist PUBLIC "x" "y"><plist version="1.0">
            <!-- a <dict> in a comment --><dict><key>name</key><string>A &amp; B &#x3c;</string>
            <key>list</key><array><integer>3</integer><true/><dict/></array><key>raw</key><string><![CDATA[<x>]]></string></dict></plist>"#;
        assert_eq!(parse(source).unwrap(), serde_json::json!({"name": "A & B <", "list": [3, true, {}], "raw": "<x>"}));
    }
}
