//! Patterns for paths as settings have them: `{"**/dist": true, "**/*.js": {"when": "$(basename).ts"}}`.

use std::path::Path;

use globset::{GlobBuilder, GlobMatcher, GlobSet, GlobSetBuilder};
use serde_json::Value;

#[derive(Debug, Clone, Default)]
pub struct Globs {
    all: GlobSet,
    /// Patterns that only count beside another file, which is named after the one they are for.
    beside: Vec<(GlobMatcher, String)>,
}

fn glob(pattern: &str) -> Option<globset::Glob> {
    GlobBuilder::new(pattern).literal_separator(true).build().ok()
}

impl Globs {
    /// Takes the patterns that are on. A pattern for a folder is one for all that is in it, too.
    pub fn new<'a>(settings: impl IntoIterator<Item = &'a Value>) -> Globs {
        let mut all = GlobSetBuilder::new();
        let mut beside = Vec::new();
        for (pattern, on) in settings.into_iter().flat_map(|s| s.as_object().into_iter().flatten()) {
            for pattern in [pattern.trim_end_matches('/').to_string(), format!("{}/**", pattern.trim_end_matches('/'))] {
                let Some(glob) = glob(&pattern) else { continue };
                match on {
                    Value::Bool(false) | Value::Null => {}
                    Value::Object(terms) => beside.extend(terms.get("when").and_then(Value::as_str).map(|when| (glob.compile_matcher(), when.to_string()))),
                    _ => {
                        all.add(glob);
                    }
                }
            }
        }
        Globs { all: all.build().unwrap_or_default(), beside }
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty() && self.beside.is_empty()
    }

    /// Whether a path below a folder of the workspace is meant. `there` tells whether a file of
    /// some name is beside it.
    pub fn matches(&self, path: &Path, there: impl Fn(&str) -> bool) -> bool {
        if self.all.is_match(path) {
            return true;
        }
        if self.beside.is_empty() {
            return false;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let stem = name.rfind('.').filter(|at| *at > 0).map_or(name.as_str(), |at| &name[..at]);
        self.beside.iter().any(|(glob, when)| glob.is_match(path) && there(&when.replace("$(basename)", stem)))
    }

    /// The same, looking at the disk for what is beside it.
    pub fn matches_in(&self, root: &Path, path: &Path) -> bool {
        self.matches(path, |name| root.join(path).with_file_name(name).exists())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn patterns_can_be_off_or_depend_on_a_file_beside() {
        let globs = Globs::new([&json!({"**/.git": true, "**/*.md": false, "*.log": true}), &json!({"**/*.js": {"when": "$(basename).ts"}})]);
        let matches = |path: &str| globs.matches(Path::new(path), |name| name == "made.ts");
        assert!(matches(".git") && matches("a/.git") && matches("a/.git/config"));
        assert!(!matches("a.md"));
        assert!(matches("x.log") && !matches("a/x.log"));
        assert!(matches("src/made.js") && !matches("src/own.js"));
    }
}
