//! Files shown below others they belong to, such as `a.js` below `a.ts`: `explorer.fileNesting`.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

/// Files with a name like `left*right`, and what goes below them.
#[derive(Debug, Clone, PartialEq)]
struct Pattern {
    left: String,
    /// `None` when there is no star: the name is just `left`.
    right: Option<String>,
    children: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Nester {
    patterns: Vec<Pattern>,
}

/// The name of a file without what is after the last dot, and that.
fn parts(name: &str) -> (&str, &str) {
    match name.rfind('.').filter(|at| *at > 0) {
        Some(at) => (&name[..at], &name[at + 1..]),
        None => (name, ""),
    }
}

impl Pattern {
    /// What the star stands for in a name; empty when there is none.
    fn capture<'a>(&self, name: &'a str) -> Option<&'a str> {
        match &self.right {
            None => (name == self.left).then_some(""),
            Some(right) => name.strip_prefix(self.left.as_str())?.strip_suffix(right.as_str()),
        }
    }
}

impl Nester {
    pub fn new(patterns: &Value) -> Nester {
        let mut out = Vec::new();
        for (parent, children) in patterns.as_object().into_iter().flatten() {
            let (parent, Some(children)) = (parent.trim(), children.as_str()) else { continue };
            let (left, right) = match parent.split_once('*') {
                Some((left, right)) => (left, Some(right.to_string())),
                None => (parent, None),
            };
            let children: Vec<String> = children.split(',').map(|c| c.replace('\u{200b}', "").trim().to_string()).filter(|c| !c.is_empty()).collect();
            if !parent.is_empty() && !children.is_empty() {
                out.push(Pattern { left: left.to_string(), right, children });
            }
        }
        Nester { patterns: out }
    }

    /// Which files stay on their own, each with those that go below it. All are given by their
    /// number among `names`; `folder` is what the folder they are in is called.
    pub fn nest(&self, names: &[&str], folder: &str) -> Vec<(usize, Vec<usize>)> {
        // Who asks for a file of some name, and for those that begin and end in some way.
        let mut exact: HashMap<String, Vec<usize>> = HashMap::new();
        let mut loose: HashMap<String, Vec<(String, usize)>> = HashMap::new();
        for (at, name) in names.iter().enumerate() {
            let (stem, extension) = parts(name);
            for pattern in &self.patterns {
                let Some(capture) = pattern.capture(name) else { continue };
                for child in &pattern.children {
                    let mut child = child.clone();
                    for (token, value) in [("capture", capture), ("basename", stem), ("dirname", folder), ("extname", extension)] {
                        child = child.replace(&format!("${{{token}}}"), value).replace(&format!("$({token})"), value);
                    }
                    match child.split_once('*') {
                        Some((left, right)) => loose.entry(left.to_string()).or_default().push((right.to_string(), at)),
                        None => exact.entry(child).or_default().push(at),
                    }
                }
            }
        }
        let parents: Vec<Vec<usize>> = names
            .iter()
            .map(|name| {
                let mut out = exact.get(*name).cloned().unwrap_or_default();
                if !loose.is_empty() {
                    for end in name.char_indices().map(|(at, _)| at).chain([name.len()]) {
                        out.extend(loose.get(&name[..end]).into_iter().flatten().filter(|(right, _)| name[end..].ends_with(right.as_str())).map(|(_, at)| *at));
                    }
                }
                out
            })
            .collect();
        let mut below: Vec<Option<Vec<usize>>> = vec![None; names.len()];
        for at in 0..names.len() {
            let mut tops = Vec::new();
            ancestors(at, &parents, &mut HashSet::new(), &mut tops);
            if tops.is_empty() {
                tops.push(at);
            }
            for top in tops {
                let list = below[top].get_or_insert_with(Vec::new);
                if top != at && !list.contains(&at) {
                    list.push(at);
                }
            }
        }
        below.into_iter().enumerate().filter_map(|(at, list)| Some((at, list?))).collect()
    }
}

/// The files at the top of all that a file goes below.
fn ancestors(at: usize, parents: &[Vec<usize>], seen: &mut HashSet<usize>, out: &mut Vec<usize>) {
    if !seen.insert(at) {
        return;
    }
    match parents[at].as_slice() {
        [] => out.push(at),
        [only] if *only == at => out.push(at),
        several => several.iter().for_each(|p| ancestors(*p, parents, seen, out)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn nest(patterns: Value, names: &[&str]) -> String {
        let found = Nester::new(&patterns).nest(names, "lib");
        found.into_iter().map(|(at, below)| if below.is_empty() { names[at].to_string() } else { format!("{}({})", names[at], below.iter().map(|b| names[*b]).collect::<Vec<_>>().join(" ")) }).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn files_go_below_those_they_are_made_from() {
        let defaults = json!({"*.ts": "${capture}.js", "*.js": "${capture}.js.map, ${capture}.min.js, ${capture}.d.ts", "tsconfig.json": "tsconfig.*.json", "package.json": "package-lock.json, yarn.lock"});
        let names = ["a.d.ts", "a.js", "a.js.map", "a.ts", "b.js", "c.md", "package-lock.json", "package.json", "tsconfig.build.json", "tsconfig.json"];
        // What is below a file that is below another goes to the top one.
        assert_eq!(nest(defaults, &names), "a.ts(a.d.ts a.js a.js.map) b.js c.md package.json(package-lock.json) tsconfig.json(tsconfig.build.json)");
    }

    #[test]
    fn names_are_put_into_patterns() {
        assert_eq!(nest(json!({"*.go": "${basename}_test.${extname}"}), &["a.go", "a_test.go", "b_test.go"]), "a.go(a_test.go) b_test.go");
        assert_eq!(nest(json!({"index.*": "$(dirname).css"}), &["index.html", "lib.css"]), "index.html(lib.css)");
        assert_eq!(nest(json!({"*": "${capture}.bak"}), &["x", "x.bak", "x.bak.bak"]), "x(x.bak x.bak.bak)");
        // Two that ask for each other stay where they are.
        assert_eq!(nest(json!({"a": "b", "b": "a"}), &["a", "b"]), "a b");
        assert_eq!(nest(json!({}), &["a", "b"]), "a b");
    }
}
