//! What VS Code knows about languages: which file is written in which, how it is colored, and how
//! its comments, brackets and indentation work.

pub mod config;
pub mod grammar;
pub mod selector;
pub mod tokenizer;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::Value;

use config::LanguageConfig;
use grammar::{Grammar, Library, RawGrammar};

/// A file of an extension: in the built-in pack or on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resource {
    Builtin(String),
    File(PathBuf),
}

impl Resource {
    pub fn read(&self) -> Option<Vec<u8>> {
        match self {
            Resource::Builtin(path) => crate::assets::read(path),
            Resource::File(path) => std::fs::read(path).ok(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Language {
    pub id: String,
    /// What people call it, such as `Plain Text`.
    pub name: String,
    pub aliases: Vec<String>,
    pub extensions: Vec<String>,
    pub filenames: Vec<String>,
    pub patterns: Vec<String>,
    pub first_line: Option<String>,
    config: Option<Resource>,
}

struct GrammarEntry {
    resource: Resource,
    inject_to: Vec<String>,
}

/// Snippets an extension or the user contributes: the file and the languages it is for.
#[derive(Debug, Clone)]
pub struct SnippetSource {
    pub resource: Resource,
    pub language: Option<String>,
}

struct Grammars {
    entries: HashMap<String, GrammarEntry>,
    loaded: RefCell<HashMap<String, Option<Rc<RawGrammar>>>>,
}

impl Library for Grammars {
    fn grammar(&self, scope: &str) -> Option<Rc<RawGrammar>> {
        if let Some(found) = self.loaded.borrow().get(scope) {
            return found.clone();
        }
        let found = self.entries.get(scope).and_then(|e| e.resource.read()).and_then(|b| RawGrammar::from_bytes(&b)).map(Rc::new);
        self.loaded.borrow_mut().insert(scope.to_string(), found.clone());
        found
    }

    fn injections(&self, scope: &str) -> Vec<String> {
        // A grammar for `source.ts.embedded` also takes what is injected into `source.ts`.
        let parts: Vec<&str> = scope.split('.').collect();
        let mut out = Vec::new();
        for length in 1..=parts.len() {
            let prefix = parts[..length].join(".");
            let mut scopes: Vec<&String> =
                self.entries.iter().filter(|(_, e)| e.inject_to.contains(&prefix)).map(|(scope, _)| scope).collect();
            scopes.sort();
            out.extend(scopes.into_iter().cloned());
        }
        out
    }
}

pub struct Languages {
    list: Vec<Language>,
    by_id: HashMap<String, usize>,
    grammars: Rc<Grammars>,
    /// The scope of each language's grammar, and the scopes in which its brackets are not
    /// matched up.
    scopes: HashMap<String, (String, Vec<String>)>,
    compiled: RefCell<HashMap<String, Option<Rc<Grammar>>>>,
    configs: RefCell<HashMap<String, Rc<LanguageConfig>>>,
    pub snippets: Vec<SnippetSource>,
    /// `files.associations`: glob and language.
    associations: Vec<(globset::GlobMatcher, String)>,
    first_lines: RefCell<HashMap<usize, Option<Rc<onig::Regex>>>>,
    /// The patterns for names of all languages, and which language each is of. Made when first
    /// needed.
    patterns: RefCell<Option<(globset::GlobSet, Vec<usize>)>>,
}

impl Languages {
    /// The languages VS Code ships.
    pub fn builtin() -> Languages {
        let mut languages = Languages {
            list: Vec::new(),
            by_id: HashMap::new(),
            grammars: Rc::new(Grammars { entries: HashMap::new(), loaded: RefCell::default() }),
            scopes: HashMap::new(),
            compiled: RefCell::default(),
            configs: RefCell::default(),
            snippets: Vec::new(),
            associations: Vec::new(),
            first_lines: RefCell::default(),
            patterns: RefCell::default(),
        };
        languages.add_language(Language {
            id: "plaintext".into(),
            name: "Plain Text".into(),
            aliases: vec!["Plain Text".into(), "text".into()],
            extensions: vec![".txt".into()],
            ..Language::default()
        });
        for (extension, manifest) in crate::assets::manifests().iter() {
            languages.add_extension(&manifest["contributes"], &|path| Resource::Builtin(format!("{extension}/{path}")));
        }
        languages
    }

    /// Adds what an extension installed at `root` contributes.
    pub fn add_installed(&mut self, contributes: &Value, root: &Path) {
        self.add_extension(contributes, &|path| Resource::File(crate::paths::absolute(Path::new(path), root)));
    }

    fn add_extension(&mut self, contributes: &Value, resource: &dyn Fn(&str) -> Resource) {
        let at = |value: &Value| value.as_str().map(|path| resource(path.trim_start_matches("./")));
        let strings = |value: &Value| -> Vec<String> { value.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect() };
        for item in contributes["languages"].as_array().into_iter().flatten() {
            let Some(id) = item["id"].as_str() else { continue };
            let aliases = strings(&item["aliases"]);
            self.add_language(Language {
                id: id.to_string(),
                name: aliases.first().cloned().unwrap_or_default(),
                aliases,
                extensions: strings(&item["extensions"]).into_iter().map(|e| e.to_lowercase()).collect(),
                filenames: strings(&item["filenames"]),
                patterns: strings(&item["filenamePatterns"]),
                first_line: item["firstLine"].as_str().map(str::to_string),
                config: at(&item["configuration"]),
            });
        }
        for item in contributes["grammars"].as_array().into_iter().flatten() {
            let (Some(scope), Some(resource)) = (item["scopeName"].as_str(), at(&item["path"])) else { continue };
            if let Some(language) = item["language"].as_str() {
                self.scopes.insert(language.to_string(), (scope.to_string(), strings(&item["unbalancedBracketScopes"])));
            }
            let entry = GrammarEntry { resource, inject_to: strings(&item["injectTo"]) };
            if let Some(grammars) = Rc::get_mut(&mut self.grammars) {
                grammars.entries.insert(scope.to_string(), entry);
            }
        }
        for item in contributes["snippets"].as_array().into_iter().flatten() {
            if let Some(resource) = at(&item["path"]) {
                self.snippets.push(SnippetSource { resource, language: item["language"].as_str().map(str::to_string) });
            }
        }
    }

    /// Adds a language, or adds to one that is known already.
    fn add_language(&mut self, new: Language) {
        self.patterns = RefCell::default();
        match self.by_id.get(&new.id) {
            Some(&at) => {
                let known = &mut self.list[at];
                if known.name.is_empty() {
                    known.name = new.name;
                }
                known.aliases.extend(new.aliases);
                known.extensions.extend(new.extensions);
                known.filenames.extend(new.filenames);
                known.patterns.extend(new.patterns);
                known.first_line = known.first_line.take().or(new.first_line);
                known.config = new.config.or(known.config.take());
            }
            None => {
                self.by_id.insert(new.id.clone(), self.list.len());
                self.list.push(new);
            }
        }
    }

    /// Takes `files.associations` from the settings.
    pub fn associate(&mut self, value: &Value) {
        self.associations = value
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(pattern, id)| {
                let whole = if pattern.contains('/') { pattern.clone() } else { format!("**/{pattern}") };
                Some((globset::Glob::new(&whole).ok()?.compile_matcher(), id.as_str()?.to_string()))
            })
            .collect();
    }

    pub fn get(&self, id: &str) -> Option<&Language> {
        self.by_id.get(id).map(|&at| &self.list[at])
    }

    /// The name shown for a language.
    pub fn name(&self, id: &str) -> String {
        self.get(id).map(|l| l.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| id.to_string())
    }

    /// The languages with a name, sorted by it.
    pub fn named(&self) -> Vec<&Language> {
        let mut list: Vec<&Language> = self.list.iter().filter(|l| !l.name.is_empty()).collect();
        list.sort_by_key(|l| l.name.to_lowercase());
        list
    }

    /// Finds the language of a file by its name, then by its first line.
    pub fn detect(&self, path: &Path, first_line: &str) -> String {
        if let Some((_, id)) = self.associations.iter().rev().find(|(glob, _)| glob.is_match(path)) {
            return id.clone();
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let lower = name.to_lowercase();
        // The last one registered wins, as an extension may take over a file type.
        if let Some(l) = self.list.iter().rev().find(|l| l.filenames.iter().any(|f| f.eq_ignore_ascii_case(&name))) {
            return l.id.clone();
        }
        if let Some(at) = self.by_pattern(path) {
            return self.list[at].id.clone();
        }
        let mut best: Option<(usize, usize)> = None;
        for (at, language) in self.list.iter().enumerate() {
            for extension in &language.extensions {
                if lower.ends_with(extension.as_str()) && best.is_none_or(|(length, _)| extension.len() >= length) {
                    best = Some((extension.len(), at));
                }
            }
        }
        if let Some((_, at)) = best {
            return self.list[at].id.clone();
        }
        if !first_line.is_empty() {
            for at in (0..self.list.len()).rev() {
                if self.list[at].first_line.is_none() {
                    continue;
                }
                let mut compiled = self.first_lines.borrow_mut();
                let regex = compiled
                    .entry(at)
                    .or_insert_with(|| self.list[at].first_line.as_deref().and_then(|s| onig::Regex::new(s).ok()).map(Rc::new));
                if regex.as_ref().is_some_and(|r| r.is_match(first_line) || r.find(first_line).is_some_and(|(from, _)| from == 0)) {
                    return self.list[at].id.clone();
                }
            }
        }
        "plaintext".into()
    }

    /// The last language with a pattern the path matches.
    fn by_pattern(&self, path: &Path) -> Option<usize> {
        let mut patterns = self.patterns.borrow_mut();
        let (set, of) = patterns.get_or_insert_with(|| {
            let mut set = globset::GlobSetBuilder::new();
            let mut of = Vec::new();
            for (at, language) in self.list.iter().enumerate() {
                for pattern in &language.patterns {
                    let whole = if pattern.contains('/') { pattern.clone() } else { format!("**/{pattern}") };
                    if let Ok(glob) = globset::Glob::new(&whole) {
                        set.add(glob);
                        of.push(at);
                    }
                }
            }
            (set.build().unwrap_or_else(|_| globset::GlobSet::empty()), of)
        });
        set.matches(path).into_iter().map(|i| of[i]).max()
    }

    /// The id for a name written after ` ``` ` in Markdown, or given by an extension.
    pub fn by_name(&self, name: &str) -> Option<&Language> {
        let name = name.trim();
        self.get(name).or_else(|| {
            self.list.iter().find(|l| {
                l.aliases.iter().any(|a| a.eq_ignore_ascii_case(name))
                    || l.extensions.iter().any(|e| e.trim_start_matches('.').eq_ignore_ascii_case(name))
            })
        })
    }

    pub fn grammar_scope(&self, language: &str) -> Option<&str> {
        self.scopes.get(language).map(|(scope, _)| scope.as_str())
    }

    /// The compiled grammar of a language.
    pub fn grammar(&self, language: &str) -> Option<Rc<Grammar>> {
        if let Some(found) = self.compiled.borrow().get(language) {
            return found.clone();
        }
        let found = self
            .grammar_scope(language)
            .and_then(|scope| self.grammars.grammar(scope))
            .map(|raw| Rc::new(Grammar::new(raw, self.grammars.clone())));
        self.compiled.borrow_mut().insert(language.to_string(), found.clone());
        found
    }

    /// Scopes in which the brackets of a language are not matched up.
    pub fn unbalanced_scopes(&self, language: &str) -> &[String] {
        self.scopes.get(language).map_or(&[], |(_, scopes)| scopes)
    }

    pub fn config(&self, language: &str) -> Rc<LanguageConfig> {
        if let Some(found) = self.configs.borrow().get(language) {
            return found.clone();
        }
        let value = self
            .get(language)
            .and_then(|l| l.config.as_ref())
            .and_then(Resource::read)
            .and_then(|b| String::from_utf8(b).ok())
            .and_then(|text| crate::jsonc::parse(&text))
            .unwrap_or(Value::Null);
        let config = Rc::new(LanguageConfig::from_value(&value));
        self.configs.borrow_mut().insert(language.to_string(), config.clone());
        config
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::tokenizer::{State, TokenKind, Tokenizer};
    use crate::theme::{Customizations, builtin_themes};

    fn detect(name: &str, first: &str) -> String {
        Languages::builtin().detect(Path::new(name), first)
    }

    #[test]
    fn files_are_recognized_by_name_and_by_first_line() {
        assert_eq!(detect("/a/main.rs", ""), "rust");
        assert_eq!(detect("/a/App.TSX", ""), "typescriptreact");
        assert_eq!(detect("/a/Dockerfile", ""), "dockerfile");
        assert_eq!(detect("/a/Makefile", ""), "makefile");
        assert_eq!(detect("/a/x.d.ts", ""), "typescript");
        assert_eq!(detect("/a/tsconfig.json", ""), "jsonc");
        assert_eq!(detect("/a/package.json", ""), "json");
        assert_eq!(detect("/a/script", "#!/usr/bin/env python3"), "python");
        assert_eq!(detect("/a/script", "#!/bin/bash"), "shellscript");
        assert_eq!(detect("/a/.gitignore", ""), "ignore");
        assert_eq!(detect("/a/whatever", ""), "plaintext");
        assert_eq!(detect("/a/notes.txt", ""), "plaintext");
    }

    #[test]
    fn settings_can_say_what_a_file_is() {
        let mut languages = Languages::builtin();
        languages.associate(&serde_json::json!({"*.foo": "rust", "**/conf/*.txt": "ini"}));
        assert_eq!(languages.detect(Path::new("/a/b.foo"), ""), "rust");
        assert_eq!(languages.detect(Path::new("/a/conf/b.txt"), ""), "ini");
        assert_eq!(languages.detect(Path::new("/a/b.txt"), ""), "plaintext");
    }

    /// `tests/golden/tokens` holds what `vscode-textmate` makes of each sample: a line of text
    /// follows `>`, and each of its tokens `end scope scope...`.
    #[test]
    fn tokens_match_vscode_textmate() {
        let languages = Languages::builtin();
        let theme = builtin_themes().into_iter().find(|t| t.path.ends_with("dark_plus.json")).unwrap();
        let theme = Rc::new(theme.load(&Customizations::default()).unwrap());
        let mut files: Vec<_> = std::fs::read_dir("tests/golden/tokens").unwrap().map(|e| e.unwrap().path()).collect();
        files.sort();
        assert!(files.len() >= 20, "golden files are missing");
        let mut wrong = Vec::new();
        for file in files {
            let language = file.file_stem().unwrap().to_string_lossy().into_owned();
            let grammar = languages.grammar(&language).unwrap_or_else(|| panic!("no grammar for {language}"));
            let mut tokenizer = Tokenizer::new(grammar, theme.clone());
            let mut state = tokenizer.start();
            let text = std::fs::read_to_string(&file).unwrap();
            let mut first = true;
            let mut lines = text.lines().peekable();
            while let Some(line) = lines.next() {
                let source = line.strip_prefix('>').expect("a line of the sample");
                let mut expected = Vec::new();
                while let Some(token) = lines.next_if(|l| !l.starts_with('>')) {
                    expected.push(token.to_string());
                }
                let (found, next) = tokenizer.scopes(source, first, &state);
                let found: Vec<String> = found.into_iter().map(|(end, path)| format!("{end} {}", path.join(" "))).collect();
                // An empty line has nothing to color; the state after it still counts.
                if !source.is_empty() && found != expected && wrong.len() < 6 {
                    wrong.push(format!("{language}: {source:?}\n  found    {found:#?}\n  expected {expected:#?}"));
                }
                state = next;
                first = false;
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn states_compare_equal_when_lines_start_alike() {
        let languages = Languages::builtin();
        let theme = Rc::new(builtin_themes()[0].load(&Customizations::default()).unwrap());
        let mut tokenizer = Tokenizer::new(languages.grammar("rust").unwrap(), theme);
        let start = tokenizer.start();
        let (_, a) = tokenizer.line("let x = 1;", true, &start);
        let (_, b) = tokenizer.line("fn main() {}", true, &start);
        assert!(State::same(&a, &b));
        let (tokens, inside) = tokenizer.line("/* open", false, &a);
        assert!(!State::same(&a, &inside));
        assert_eq!(tokens.last().unwrap().kind, TokenKind::Comment);
        let (_, closed) = tokenizer.line("closed */", false, &inside);
        assert!(State::same(&a, &closed));
    }
}
