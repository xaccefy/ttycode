//! What tabs are called, and what is said beside a name to tell it from others.

use std::path::Path;

use serde_json::Value;

/// How much of the first line names a file that was never saved.
const NAME: usize = 40;

/// The name a file without one takes from its first line.
pub fn from_first_line(line: &str) -> Option<String> {
    let line: String = line.chars().take(NAME * 10).collect();
    let words = line.split_whitespace().collect::<Vec<_>>().join(" ").replace('\u{202e}', "");
    let name: String = words.chars().take(NAME).collect();
    name.chars().any(|c| c.is_alphanumeric() || c == '_').then_some(name)
}

/// Cuts folders down to the parts that tell them apart; what is left out becomes an ellipsis.
pub fn shorten(paths: &[String]) -> Vec<String> {
    paths.iter().enumerate().map(|(at, path)| if path.is_empty() { "./".to_string() } else { shorten_one(paths, at) }).collect()
}

fn shorten_one(paths: &[String], at: usize) -> String {
    let path = &paths[at];
    // What a path begins with stays where it is.
    let (prefix, rest) = match path.chars().next() {
        Some(first @ ('/' | '~')) => (first.to_string(), &path[1..]),
        _ => (String::new(), path.as_str()),
    };
    let segments: Vec<&str> = rest.split('/').collect();
    let taken = |start: usize, end: usize, part: &str| {
        paths.iter().enumerate().any(|(other, text)| {
            if other == at || !text.contains(part) {
                return false;
            }
            // At the end of a path it only counts when others end in it, too.
            let whole = if start > 0 && text.contains('/') { format!("/{part}") } else { part.to_string() };
            end < segments.len() || text.ends_with(&whole)
        })
    };
    for length in 1..=segments.len() {
        for from in (0..=segments.len() - length).rev() {
            let (mut start, end) = (from, from + length);
            let mut part = segments[start..end].join("/");
            if taken(start, end, &part) {
                continue;
            }
            let mut out = String::new();
            if !prefix.is_empty() {
                if start == 1 {
                    start = 0;
                    part = format!("{}/{part}", segments[0]);
                }
                out.push_str(&prefix);
                if start > 0 {
                    out.push_str(segments[0]);
                    out.push('/');
                }
            }
            if start > 0 {
                out.push_str("…/");
            }
            out.push_str(&part);
            if end < segments.len() {
                out.push_str(if end + 1 == segments.len() && segments[end].is_empty() { "/" } else { "/…" });
            }
            return out;
        }
    }
    path.clone()
}

/// Names files by the patterns of `workbench.editor.customLabels.patterns`, the closest fitting
/// one first. `relative` is the path from the folder around the workspace.
pub fn custom(patterns: &Value, path: &Path, relative: &str) -> Option<String> {
    let weight = |pattern: &str| -> usize {
        let of = |part: &str| match part {
            "" => 0,
            "**" => 1,
            "*" => 10,
            _ if part.contains(['*', '?']) => 50,
            _ => 100,
        };
        pattern.split('/').map(of).sum()
    };
    let mut all: Vec<(&String, &str)> = patterns.as_object()?.iter().filter_map(|(pattern, name)| Some((pattern, name.as_str()?))).collect();
    all.retain(|(_, name)| name.contains(|c: char| c.is_ascii_alphanumeric()));
    all.sort_by_key(|(pattern, _)| std::cmp::Reverse(weight(pattern)));
    all.into_iter().find_map(|(pattern, name)| {
        let whole = path.to_string_lossy();
        let place = if pattern.starts_with('/') { &*whole } else { relative };
        let glob = globset::GlobBuilder::new(pattern).literal_separator(true).case_insensitive(true).build().ok()?;
        glob.compile_matcher().is_match(place).then(|| fill(name, &path.file_name().unwrap_or_default().to_string_lossy(), place))
    })
}

/// Puts the parts of a path in the places of `${filename}`, `${extname}`, `${dirname(1)}` and so on.
fn fill(template: &str, base: &str, place: &str) -> String {
    let nth = |parts: &[&str], n: i64| -> Option<String> {
        let at = if n < 0 { (-n - 1) as usize } else { parts.len().checked_sub(n as usize + 1)? };
        parts.get(at).filter(|p| !p.is_empty()).map(|p| p.to_string())
    };
    let folders: Vec<&str> = place.trim_start_matches('/').rsplit_once('/').map_or(Vec::new(), |(folder, _)| folder.split('/').collect());
    let dots = base.len() - base.trim_start_matches('.').len();
    let extensions: Vec<&str> = base[dots..].split('.').skip(1).collect();
    let value = |variable: &str| -> Option<String> {
        let (name, n) = match variable.split_once('(') {
            Some((name, rest)) => (name, rest.strip_suffix(')')?.trim_start_matches('+').parse::<i64>().ok()?),
            None => (variable, 0),
        };
        match name {
            "filename" => Some(base[..dots].to_string() + base[dots..].split('.').next().unwrap_or_default()).filter(|n| !n.is_empty()),
            "extname" if !variable.contains('(') => Some(extensions.join(".")).filter(|e| !e.is_empty()),
            "extname" => nth(&extensions, n),
            "dirname" => nth(&folders, n),
            _ => None,
        }
    };
    let mut out = String::new();
    let mut rest = template;
    while let Some(at) = rest.find("${") {
        out.push_str(&rest[..at]);
        let Some(end) = rest[at..].find('}').map(|n| at + n) else { break };
        // What is not known stays as it was written.
        out.push_str(&value(&rest[at + 2..end]).unwrap_or_else(|| rest[at..=end].to_string()));
        rest = &rest[end + 1..];
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn short(paths: &[&str]) -> Vec<String> {
        shorten(&paths.iter().map(|p| p.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn folders_are_cut_to_what_tells_them_apart() {
        assert_eq!(short(&["a/b/c/d", "a/f/b/c/d"]), ["a/b/…", "…/f/…"]);
        assert_eq!(short(&["a/b", "a/b/c"]), ["…/b", "…/c"]);
        assert_eq!(short(&["", "src"]), ["./", "src"]);
        assert_eq!(short(&["src", "tests"]), ["src", "tests"]);
        assert_eq!(short(&["~/one/x/src", "~/two/x/src"]), ["~/one/…", "~/two/…"]);
        assert_eq!(short(&["/etc", "a"]), ["/etc", "a"]);
        assert_eq!(short(&["a/x", "b/x", "c/x"]), ["a/…", "b/…", "c/…"]);
    }

    #[test]
    fn the_first_line_names_what_was_never_saved() {
        assert_eq!(from_first_line("  let a =   1").as_deref(), Some("let a = 1"));
        assert_eq!(from_first_line(" --- "), None);
        assert_eq!(from_first_line(&"word ".repeat(20)).unwrap().chars().count(), 40);
    }

    #[test]
    fn patterns_name_files() {
        let patterns = json!({"**/index.*": "${dirname}/${filename}.${extname}", "**/pages/**/index.*": "page ${dirname(1)}", "**/.*": "[${filename}]", "/abs/*": "${extname(1)} ${nothing}", "**/x": "--"});
        let name = |path: &str| custom(&patterns, Path::new(path), path.trim_start_matches("/w/"));
        assert_eq!(name("/w/app/src/index.test.ts").as_deref(), Some("src/index.test.ts"));
        assert_eq!(name("/w/app/pages/a/index.ts").as_deref(), Some("page pages"));
        assert_eq!(name("/w/app/.env.local").as_deref(), Some("[.env]"));
        assert_eq!(name("/abs/a.b.c").as_deref(), Some("b ${nothing}"));
        assert_eq!(name("/w/app/x"), None);
    }
}
