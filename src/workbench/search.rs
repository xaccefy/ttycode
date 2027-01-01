//! Looking for text in all files of the workspace: what to look for and where, and the files that
//! have it. What the view makes of them is in `results` and `searchview`.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::SystemTime;

use super::App;
use super::find::Options;
use super::globs::Globs;
use crate::config::Config;
use crate::files::Files;

/// Files larger than this are not looked into.
const LARGEST: u64 = 64 << 20;

/// More than this much of a line is not shown.
const LONGEST: usize = 250;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Match {
    /// Where it is in the text of the file, in bytes.
    pub range: Range<usize>,
    pub line: usize,
    /// Characters into the line, and how many it takes.
    pub column: usize,
    pub length: usize,
    /// How many lines more than one it goes over.
    pub more: usize,
    /// The line around it, shortened, and where in that it is.
    pub text: String,
    pub within: Range<usize>,
    /// The start of the line where `text` leaves some of it out.
    pub before: Option<Box<str>>,
    /// All that was found, where that is more than `within` has of it.
    pub whole: Option<Box<str>>,
}

impl Match {
    /// All of what was found.
    pub fn found(&self) -> &str {
        self.whole.as_deref().unwrap_or(&self.text[self.within.clone()])
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    pub path: PathBuf,
    pub matches: Vec<Match>,
    pub modified: Option<SystemTime>,
}

/// What to look for, and where.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Query {
    pub text: String,
    pub options: Options,
    pub include: String,
    pub exclude: String,
    /// Leave out what settings and `.gitignore` leave out.
    pub ignore: bool,
    /// Nothing but these files is looked into.
    pub only: Option<Vec<PathBuf>>,
    /// Files outside of the folders that are looked into as well.
    pub also: Vec<PathBuf>,
}

/// What the settings say about searching.
#[derive(Debug, Clone, Default)]
pub struct Rules {
    pub excluded: Globs,
    pub follow: bool,
    /// Whether ignore files are read at all, those above the folders, and that of the user.
    pub ignore: bool,
    pub parents: bool,
    pub global: bool,
    /// Not more than this is found.
    pub most: usize,
}

impl Rules {
    pub fn read(config: &Config) -> Rules {
        Rules {
            excluded: Globs::new([config.get("files.exclude"), config.get("search.exclude")]),
            follow: config.bool("search.followSymlinks"),
            ignore: config.bool("search.useIgnoreFiles"),
            parents: config.bool("search.useParentIgnoreFiles"),
            global: config.bool("search.useGlobalIgnoreFiles"),
            most: config.get("search.maxResults").as_u64().map_or(usize::MAX, |n| (n as usize).max(1)),
        }
    }
}

/// The patterns of the fields for files to include and exclude: `src`, `*.rs, ./docs`.
#[derive(Debug, Default)]
pub struct Patterns {
    /// For a path from the folder it is in.
    any: globset::GlobSet,
    /// For whole paths: what begins with `./`, `../`, `~` or `/`.
    near: globset::GlobSet,
    /// Folders named so that are outside of the workspace.
    elsewhere: Vec<PathBuf>,
}

impl Patterns {
    /// Reads what was typed. Fails for a folder the workspace does not have.
    pub fn read(text: &str, folders: &[PathBuf]) -> Result<Patterns, String> {
        let (mut any, mut near, mut elsewhere) = (Vec::new(), Vec::new(), Vec::new());
        for part in split(text) {
            let part = if part == "~" || part.starts_with("~/") { crate::paths::home().join(part.trim_start_matches(['~', '/'])).display().to_string() } else { part.to_string() };
            let relative = part == "." || part == ".." || part.starts_with("./") || part.starts_with("../");
            if !relative && !part.starts_with('/') {
                let part = part.trim_end_matches('/');
                let part = if part.starts_with('.') { format!("*{part}") } else { part.to_string() };
                let part = part.strip_prefix("**/").unwrap_or(&part);
                any.extend([format!("**/{part}/**"), format!("**/{part}")]);
                continue;
            }
            for (base, rest) in bases(&part, folders)? {
                // The part without a pattern is a folder or file, and may lie elsewhere.
                let glob = rest.find(['*', '{', '}', '(', ')', '[', ']', '?']);
                let plain = glob.map_or(rest.as_str(), |at| rest[..at].rsplit_once('/').map_or("", |(folder, _)| folder));
                let place = normal(&base.join(plain));
                let pattern = rest[plain.len()..].trim_matches('/');
                let start = globset::escape(place.to_str().unwrap_or_default().trim_end_matches('/'));
                let start = if pattern.is_empty() { start } else { format!("{start}/{pattern}") };
                near.extend([start.clone(), format!("{}/**", start.trim_end_matches("/**"))]);
                if !folders.iter().any(|f| place.starts_with(f)) {
                    elsewhere.push(place);
                }
            }
        }
        Ok(Patterns { any: glob_set(any), near: glob_set(near), elsewhere })
    }

    /// Whether one of the patterns is for a path.
    fn meets(&self, root: &Path, path: &Path) -> bool {
        self.any.is_match(path.strip_prefix(root).unwrap_or(path)) || self.near.is_match(path)
    }

    /// Whether a file is to be looked into: places and names have to fit both.
    fn takes(&self, root: &Path, path: &Path) -> bool {
        (self.any.is_empty() || self.any.is_match(path.strip_prefix(root).unwrap_or(path))) && (self.near.is_empty() || self.near.is_match(path))
    }
}

/// The parts between commas. Those within braces belong to the pattern.
fn split(text: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0;
    let parts = text.split(move |c: char| {
        match c {
            '{' | '[' => depth += 1,
            '}' | ']' => depth -= 1,
            _ => {}
        }
        c == ',' && depth <= 0
    });
    parts.map(str::trim).filter(|p| !p.is_empty())
}

/// Where a path that was typed begins, and what follows there. With several folders the first name
/// is that of one of them.
fn bases(part: &str, folders: &[PathBuf]) -> Result<Vec<(PathBuf, String)>, String> {
    if part.starts_with('/') {
        return Ok(vec![(PathBuf::from("/"), part.trim_start_matches('/').to_string())]);
    }
    if let [folder] = folders {
        return Ok(vec![(folder.clone(), part.to_string())]);
    }
    let rest = part.trim_start_matches("./").trim_end_matches('/');
    if rest.is_empty() || rest == "." || folders.is_empty() {
        return Ok(Vec::new());
    }
    let (first, inside) = rest.split_once('/').unwrap_or((rest, ""));
    let named = folders.iter().filter(|f| f.file_name().is_some_and(|n| n.to_string_lossy() == first));
    let found: Vec<(PathBuf, String)> = named.map(|f| (f.clone(), inside.to_string())).collect();
    if found.is_empty() { Err(format!("Workspace folder does not exist: {rest}")) } else { Ok(found) }
}

/// A path without `.` and `..`.
fn normal(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

fn glob_set(patterns: Vec<String>) -> globset::GlobSet {
    let mut set = globset::GlobSetBuilder::new();
    for pattern in patterns {
        if let Ok(glob) = globset::GlobBuilder::new(&pattern).literal_separator(true).build() {
            set.add(glob);
        }
    }
    set.build().unwrap_or_default()
}

/// Shortens the text before a match to its last words, as VS Code does.
fn cut_left(text: &str, most: usize) -> String {
    let trimmed = text.trim_start();
    let count = trimmed.chars().count();
    if count < most {
        return trimmed.to_string();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut from = 0;
    for at in 1..count {
        if word(chars[at - 1]) == word(chars[at]) {
            continue;
        }
        if count - at < most {
            break;
        }
        from = at;
    }
    if from == 0 {
        return trimmed.to_string();
    }
    format!("…{}", chars[from..].iter().collect::<String>().trim_start())
}

/// A match with the line around it.
fn make_match(text: &str, range: Range<usize>, line: usize, line_start: usize) -> Match {
    let line_end = text[line_start..].find('\n').map_or(text.len(), |e| line_start + e);
    let line_text = text[line_start..line_end].trim_end_matches('\r');
    let start = (range.start - line_start).min(line_text.len());
    let end = (range.end - line_start).clamp(start, line_text.len());
    let column = line_text[..start].chars().count();
    let shown = cut_left(&line_text[..start], 26);
    let room = LONGEST.saturating_sub(shown.chars().count());
    let found: String = line_text[start..end].chars().take(room).collect();
    let after: String = line_text[end..].chars().take(room.saturating_sub(found.chars().count())).collect();
    let within = shown.len()..shown.len() + found.len();
    let all = &text[range.clone()];
    let before = shown.starts_with('…').then(|| line_text[..start].trim_start().into());
    let whole = (all.len() != found.len()).then(|| all.into());
    let text = format!("{shown}{found}{after}").replace('\t', " ");
    Match { range, line, column, length: all.chars().count(), more: all.matches('\n').count(), text, within, before, whole }
}

/// Every match in a text.
pub fn matches_in(text: &str, pattern: &regex::Regex, most: usize) -> Vec<Match> {
    let mut out = Vec::new();
    let (mut line, mut line_start, mut at) = (0, 0, 0);
    for found in pattern.find_iter(text).filter(|m| !m.is_empty()).take(most) {
        for (index, _) in text[at..found.start()].match_indices('\n') {
            line += 1;
            line_start = at + index + 1;
        }
        at = found.start();
        out.push(make_match(text, found.range(), line, line_start));
    }
    out
}

/// The expression for a query. Whole words are bounded where they begin and end with a letter.
pub fn compile(query: &Query) -> Result<regex::Regex, regex::Error> {
    if !query.options.word {
        return super::find::pattern(&query.text, query.options);
    }
    let source = if query.options.regex { query.text.clone() } else { regex::escape(&query.text) };
    let bound = |c: Option<char>| if c.is_some_and(|c| c.is_alphanumeric() || c == '_') { "\\b" } else { "" };
    let source = format!("{}(?:{source}){}", bound(query.text.chars().next()), bound(query.text.chars().next_back()));
    super::find::pattern(&source, Options { regex: true, ..query.options })
}

/// What is wrong with an expression, in the words of JavaScript where it has some for it.
fn wrong_expression(text: &str, error: &regex::Error) -> String {
    let error = error.to_string();
    let said = error.lines().last().unwrap_or_default().trim_start_matches("error: ");
    let known = [
        ("unclosed group", "Unterminated group"),
        ("unopened group", "Unmatched ')'"),
        ("repetition operator missing expression", "Nothing to repeat"),
        ("unclosed character class", "Unterminated character class"),
        ("incomplete escape sequence", "\\ at end of pattern"),
        ("unrecognized escape sequence", "Invalid escape"),
        ("invalid character class range", "Range out of order in character class"),
    ];
    let said = known.iter().find(|(ours, _)| said.starts_with(ours)).map_or(said, |(_, theirs)| theirs);
    format!("Invalid regular expression: /{text}/u: {said}")
}

/// Ranges in bytes, which come one after another, in characters.
pub fn in_chars(text: &str, ranges: impl Iterator<Item = Range<usize>>) -> Vec<Range<usize>> {
    if text.is_ascii() {
        return ranges.collect();
    }
    let (mut bytes, mut chars) = (0, 0);
    ranges
        .map(|range| {
            chars += text[bytes..range.start].chars().count();
            bytes = range.start;
            chars..chars + text[range].chars().count()
        })
        .collect()
}

/// What a file says, if it is text.
fn read_text(bytes: Vec<u8>) -> Option<String> {
    let marked = bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]);
    if marked {
        return Some(crate::text::encoding::decode(&bytes, crate::text::encoding::Encoding::Utf8).0);
    }
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return None;
    }
    Some(String::from_utf8(bytes).unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned()))
}

/// A search on this machine.
struct Work<'a> {
    query: &'a Query,
    rules: &'a Rules,
    pattern: &'a regex::Regex,
    include: Patterns,
    exclude: Patterns,
    /// Contents that are not saved yet.
    texts: &'a HashMap<PathBuf, String>,
    count: AtomicUsize,
    each: &'a (dyn Fn(Found) + Sync),
}

impl Work<'_> {
    fn is_full(&self) -> bool {
        self.count.load(Ordering::Relaxed) >= self.rules.most
    }

    fn look_into(&self, path: &Path) {
        let meta = std::fs::metadata(path).ok();
        let matches = match self.texts.get(path) {
            Some(text) => matches_in(text, self.pattern, self.rules.most),
            None => {
                if meta.as_ref().is_none_or(|m| !m.is_file() || m.len() > LARGEST) {
                    return;
                }
                let Some(text) = std::fs::read(path).ok().and_then(read_text) else { return };
                matches_in(&text, self.pattern, self.rules.most)
            }
        };
        if matches.is_empty() {
            return;
        }
        let before = self.count.fetch_add(matches.len(), Ordering::Relaxed);
        let room = self.rules.most.saturating_sub(before);
        if room > 0 {
            (self.each)(Found { path: path.to_path_buf(), matches: matches.into_iter().take(room).collect(), modified: meta.and_then(|m| m.modified().ok()) });
        }
    }

    fn walk(&self, root: &Path, stop: &AtomicBool) {
        let on = self.query.ignore && self.rules.ignore;
        let settings = self.query.ignore;
        let place = root.to_path_buf();
        let walk = ignore::WalkBuilder::new(root)
            .hidden(false)
            .follow_links(self.rules.follow)
            .git_ignore(on)
            .git_exclude(on)
            .ignore(on)
            .parents(on && self.rules.parents)
            .git_global(on && self.rules.global)
            .require_git(false)
            .threads(std::thread::available_parallelism().map_or(4, |n| n.get().min(8)))
            .filter_entry({
                let excluded = self.rules.excluded.clone();
                let exclude = Patterns { any: self.exclude.any.clone(), near: self.exclude.near.clone(), elsewhere: Vec::new() };
                move |entry| {
                    let path = entry.path();
                    if path == place {
                        return true;
                    }
                    let relative = path.strip_prefix(&place).unwrap_or(path);
                    entry.file_name() != ".git" && !(settings && excluded.matches_in(&place, relative)) && !exclude.meets(&place, path)
                }
            })
            .build_parallel();
        walk.run(|| {
            Box::new(|entry| {
                if stop.load(Ordering::Relaxed) || self.is_full() {
                    return ignore::WalkState::Quit;
                }
                if let Ok(entry) = entry
                    && entry.file_type().is_some_and(|t| t.is_file())
                    && self.include.takes(root, entry.path())
                {
                    self.look_into(entry.path());
                }
                ignore::WalkState::Continue
            })
        });
    }
}

/// Looks through all files below the folders. Files are handed to `each` as they are found. Whether
/// there was more than is wanted, or what is wrong with the patterns.
pub fn search(folders: &[PathBuf], query: &Query, rules: &Rules, pattern: &regex::Regex, texts: &HashMap<PathBuf, String>, stop: &AtomicBool, each: &(dyn Fn(Found) + Sync)) -> Result<bool, String> {
    let (include, exclude) = (Patterns::read(&query.include, folders)?, Patterns::read(&query.exclude, folders)?);
    let work = Work { query, rules, pattern, include, exclude, texts, count: AtomicUsize::new(0), each };
    let root_of = |path: &Path| folders.iter().filter(|f| path.starts_with(f)).max_by_key(|f| f.as_os_str().len()).cloned();
    let alone = |path: &PathBuf| {
        let root = root_of(path).unwrap_or_default();
        let relative = path.strip_prefix(&root).unwrap_or(path);
        let left_out = query.ignore && relative.ancestors().filter(|a| !a.as_os_str().is_empty()).any(|a| rules.excluded.matches_in(&root, a));
        if !left_out && !work.exclude.meets(&root, path) && work.include.takes(&root, path) {
            work.look_into(path);
        }
    };
    match &query.only {
        Some(files) => files.iter().for_each(alone),
        None => {
            let elsewhere: Vec<PathBuf> = work.include.elsewhere.clone();
            // One folder in another is looked through along with it.
            let roots = folders.iter().filter(|f| !folders.iter().any(|o| o != *f && f.starts_with(o))).chain(&elsewhere);
            roots.for_each(|root| work.walk(root, stop));
            query.also.iter().filter(|p| root_of(p).is_none() && !elsewhere.iter().any(|e| p.starts_with(e))).for_each(alone);
        }
    }
    Ok(work.is_full())
}

/// The most that is taken from another machine.
const REMOTE: usize = 20_000;

/// The same on another machine, with the ripgrep or grep there.
pub fn search_remote(files: &Files, folders: &[PathBuf], query: &Query, pattern: &regex::Regex) -> Vec<Found> {
    let mut out: BTreeMap<PathBuf, Vec<Match>> = BTreeMap::new();
    for root in folders {
        let mut args = vec!["-c", "if command -v rg >/dev/null 2>&1; then rg --no-heading --color never -nH --hidden -g '!.git' \"$@\" .; else grep -rnIH --exclude-dir=.git \"$@\" .; fi", "sh"];
        if !query.options.case {
            args.push("-i");
        }
        if query.options.word {
            args.push("-w");
        }
        if !query.options.regex {
            args.push("-F");
        }
        args.extend(["-e", &query.text]);
        let Ok(output) = files.command("sh", &args, root).output() else { continue };
        for line in String::from_utf8_lossy(&output.stdout).lines().take(REMOTE) {
            let mut parts = line.splitn(3, ':');
            let (Some(path), Some(number), Some(text)) = (parts.next(), parts.next().and_then(|n| n.parse::<usize>().ok()), parts.next()) else { continue };
            let list = out.entry(root.join(path.trim_start_matches("./"))).or_default();
            for found in matches_in(text, pattern, 100) {
                // Only the place in the line is known; it is found again when the file is opened.
                list.push(Match { line: number - 1, ..found });
            }
        }
    }
    out.into_iter().map(|(path, matches)| Found { path, matches, modified: None }).collect()
}

/// A search and all it needs, for another thread.
pub struct Job {
    pub files: Files,
    pub folders: Vec<PathBuf>,
    pub query: Query,
    pub rules: Rules,
    pub pattern: regex::Regex,
    pub texts: HashMap<PathBuf, String>,
}

impl Job {
    pub fn run(&self, stop: &AtomicBool, each: &(dyn Fn(Found) + Sync)) -> Result<bool, String> {
        if self.files.is_remote() {
            search_remote(&self.files, &self.folders, &self.query, &self.pattern).into_iter().for_each(each);
            return Ok(false);
        }
        search(&self.folders, &self.query, &self.rules, &self.pattern, &self.texts, stop, each)
    }

    /// All at once.
    pub fn collect(&self, stop: &AtomicBool) -> Result<(Vec<Found>, bool), String> {
        let found = Mutex::new(Vec::new());
        let limited = self.run(stop, &|one| found.lock().unwrap_or_else(|e| e.into_inner()).push(one))?;
        Ok((found.into_inner().unwrap_or_default(), limited))
    }
}

/// With `search.smartCase` an upper case letter asks for the exact case. In an expression those
/// after a backslash do not count.
pub fn smart_case(text: &str, regex: bool) -> bool {
    let mut escaped = false;
    text.chars().any(|c| {
        let counts = c.is_uppercase() && !(regex && escaped);
        escaped = c == '\\' && !escaped;
        counts
    })
}

impl App {
    /// Makes a search ready to run; fails where the expression is none.
    pub fn search_job(&self, mut query: Query) -> Result<Job, String> {
        if self.config.bool("search.smartCase") {
            query.options.case |= smart_case(&query.text, query.options.regex);
        }
        let pattern = compile(&query).map_err(|error| wrong_expression(&query.text, &error))?;
        let open = |d: &&crate::editor::Document| matches!(d.origin, crate::editor::document::Origin::File(_));
        let texts = self.documents.values().filter(open).filter(|d| d.is_dirty()).filter_map(|d| Some((d.path()?.to_path_buf(), d.buffer.plain()))).collect();
        query.also = self.documents.values().filter(open).filter_map(|d| d.path()).filter(|p| !self.folders.iter().any(|f| p.starts_with(f))).map(Path::to_path_buf).collect();
        Ok(Job { files: self.files.clone(), folders: self.folders.clone(), query, rules: Rules::read(&self.config), pattern, texts })
    }

    /// The files that have a tab.
    pub fn files_in_tabs(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = self.groups.iter().flat_map(|g| &g.tabs).filter_map(|t| self.documents.get(&t.view()?.document)?.path().map(Path::to_path_buf)).collect();
        out.sort();
        out.dedup();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn patterns_of_the_fields_are_for_names_and_places() {
        let folders = [PathBuf::from("/w/one")];
        let matching = |text: &str, path: &str| Patterns::read(text, &folders).unwrap().takes(&folders[0], &folders[0].join(path));
        assert!(matching("*.rs", "src/a.rs") && !matching("*.rs", "src/a.ts"));
        assert!(matching("src", "x/src/a.rs") && matching("./src", "src/a.rs") && !matching("./src", "x/src/a.rs"));
        assert!(matching("*.{rs,ts}, docs", "a.ts") && matching("*.{rs,ts}, docs", "docs/x"));
        assert!(matching("src/**/x.c", "a/src/b/x.c") && matching(".rs", "a.rs"));
        assert!(matching("/w/one/src", "src/a.rs") && matching("./s*/a.rs", "src/a.rs") && !matching("./s*/a.rs", "docs/a.rs"));
        // Names and places have to fit both.
        assert!(matching("./src, *.rs", "src/a.rs") && !matching("./src, *.rs", "src/a.ts") && !matching("./src, *.rs", "b.rs"));
        assert!(matching(" , ", "a.rs"));
        assert_eq!(Patterns::read("../two", &folders).unwrap().elsewhere, [PathBuf::from("/w/two")]);
        let two = [PathBuf::from("/w/one"), PathBuf::from("/w/two")];
        let near = Patterns::read("./two/src", &two).unwrap();
        assert!(near.takes(&two[1], Path::new("/w/two/src/a")) && !near.takes(&two[0], Path::new("/w/one/src/a")));
        assert_eq!(Patterns::read("./three", &two).unwrap_err(), "Workspace folder does not exist: three");
    }

    #[test]
    fn lines_are_shortened_before_what_was_found() {
        let line = r#"    println!("{origin} has {} words", words.len());"#;
        let pattern = regex::Regex::new("words").unwrap();
        let found = matches_in(line, &pattern, 10);
        assert_eq!(found[0].text, r#"println!("{origin} has {} words", words.len());"#);
        assert_eq!(found[1].text, r#"…!("{origin} has {} words", words.len());"#);
        assert_eq!(&found[1].text[found[1].within.clone()], "words");
        assert_eq!((found[1].line, found[1].column), (0, 38));
        let found = matches_in("é words\n  ü words", &pattern, 10);
        assert_eq!((found[1].line, found[1].column, found[1].length), (1, 4, 5));
        assert_eq!(in_chars("é words\n  ü words", found.iter().map(|m| m.range.clone())), [2..7, 12..17]);
        // Over several lines the first of them shows, and the rest is known.
        let found = matches_in("one two\nthree\nfour", &regex::Regex::new(r"two\nthree\nf").unwrap(), 10);
        assert_eq!((found[0].text.as_str(), found[0].within.clone(), found[0].more), ("one two", 4..7, 2));
        assert_eq!(found[0].found(), "two\nthree\nf");
    }

    #[test]
    fn wrong_expressions_are_told_as_in_the_original() {
        let said = |text: &str| wrong_expression(text, &regex::Regex::new(text).unwrap_err());
        assert_eq!(said("fn("), "Invalid regular expression: /fn(/u: Unterminated group");
        assert_eq!(said("a)"), "Invalid regular expression: /a)/u: Unmatched ')'");
        assert_eq!(said("*"), "Invalid regular expression: /*/u: Nothing to repeat");
        assert_eq!(said("[a"), "Invalid regular expression: /[a/u: Unterminated character class");
    }

    #[test]
    fn an_upper_case_letter_asks_for_the_case() {
        assert!(smart_case("aB", false) && !smart_case("ab", false));
        assert!(!smart_case(r"\W\Sa", true) && smart_case(r"\WA", true) && smart_case(r"\\A", true));
    }

    #[test]
    fn files_are_searched_but_for_those_left_out() {
        let root = std::env::temp_dir().join(format!("ttycode-search-{}", std::process::id()));
        for (name, text) in [("a.txt", "one needle\ntwo\nneedle needle\n"), ("skip/b.txt", "needle"), (".gitignore", "skip/\n"), ("c.bin", "needle\0"), ("node_modules/d.txt", "needle")] {
            Files::Local.write(&root.join(name), text.as_bytes()).unwrap();
        }
        let rules = Rules { excluded: Globs::new([&json!({"**/node_modules": true})]), follow: true, ignore: true, most: 100, ..Rules::default() };
        let run = |query: Query, texts: &HashMap<PathBuf, String>| {
            let pattern = compile(&query).unwrap();
            let out = Mutex::new(Vec::new());
            search(std::slice::from_ref(&root), &query, &rules, &pattern, texts, &AtomicBool::new(false), &|f| out.lock().unwrap().push(f)).unwrap();
            let mut out = out.into_inner().unwrap();
            out.sort_by(|a, b| a.path.cmp(&b.path));
            out.iter().map(|f| (f.path.strip_prefix(&root).unwrap().display().to_string(), f.matches.len())).collect::<Vec<_>>()
        };
        let query = Query { text: "needle".into(), ignore: true, ..Query::default() };
        assert_eq!(run(query.clone(), &HashMap::new()), [("a.txt".to_string(), 3)]);
        let word = Options { word: true, ..Options::default() };
        assert_eq!(run(Query { text: "need".into(), options: word, ..query.clone() }, &HashMap::new()).len(), 0);
        assert_eq!(run(Query { text: "needle".into(), options: word, ..query.clone() }, &HashMap::new())[0].1, 3);
        assert_eq!(run(Query { ignore: false, ..query.clone() }, &HashMap::new()).len(), 3);
        assert_eq!(run(Query { exclude: "*.txt".into(), ..query.clone() }, &HashMap::new()).len(), 0);
        // Files alone: those that are open.
        let only = Some(vec![root.join("a.txt"), root.join("node_modules/d.txt")]);
        assert_eq!(run(Query { only, ..query.clone() }, &HashMap::new()), [("a.txt".to_string(), 3)]);
        // What is typed and not saved counts, not what is on disk.
        let texts = HashMap::from([(root.join("a.txt"), "needle".to_string())]);
        assert_eq!(run(query, &texts), [("a.txt".to_string(), 1)]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
