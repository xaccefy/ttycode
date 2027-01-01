//! What text in a terminal leads to: addresses, files as compilers and other tools write them,
//! folders, and any word, which is looked for among the files.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use regex::Regex;

use super::Terminal;
use super::find::Place;
use super::screen::Screen;
use crate::workbench::quick::{Action, Item};
use crate::workbench::App;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    Url(String),
    /// With a line and a column, counted from one.
    File { path: PathBuf, line: Option<usize>, column: Option<usize> },
    /// A folder, and whether it is one of those that are open.
    Folder { path: PathBuf, inside: bool },
    /// Something that is no file, but may be the name of one.
    Word(String),
}

impl Link {
    /// What following it does.
    pub fn said(&self) -> &'static str {
        match self {
            Link::Url(_) => "Follow link",
            Link::File { .. } => "Open file in editor",
            Link::Folder { inside: true, .. } => "Focus folder in explorer",
            Link::Folder { inside: false, .. } => "Open folder in new window",
            Link::Word(_) => "Search workspace",
        }
    }
}

/// A link in a line of text, from one character up to another.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub range: Range<usize>,
    pub link: Link,
}

/// What a name stands for: where it is, and whether it is a folder.
pub type Resolve<'a> = &'a dyn Fn(&str) -> Option<(PathBuf, bool)>;

/// How many files are asked for in one line, and how long that may be.
const MOST: usize = 10;
const LONGEST: usize = 2000;

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a pattern of ours is right")
}

/// A line and maybe a column after the name of a file, in all the ways tools write them:
/// `:339:12`, `", line 339, col 12`, `(339,12)` and more.
static SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
    let clauses = [
        r#"(?::|#| |['"],|, )(?P<row0>\d+)(?:[:.](?P<col0>\d+)(?:-(?:\d+\.)?\d+)?)?"#,
        r#"['"]?(?:,? |: ?| on )lines? (?P<row1>\d+)(?:-\d+)?(?:,? (?:col(?:umn)?|characters?) (?P<col1>\d+)(?:-\d+)?)?"#,
        r":? ?[\[\(](?P<row2>\d+)(?:(?:, ?|:)(?P<col2>\d+))?[\]\)]",
    ];
    regex(&clauses.join("|").replace(' ', "[\u{a0} ]"))
});
/// What may stand before that.
static BEFORE: LazyLock<Regex> = LazyLock::new(|| regex(r"(?:file:///)?[^\s|<>\[\({][^\s|<>]*$"));
/// A path that nothing follows has at least one slash.
static PATH: LazyLock<Regex> = LazyLock::new(|| {
    let part = r#"[^\x00<>?\s!`&*()'":;\\]"#;
    let first = r#"[^\x00<>?\s!`&*()\[\]'":;\\]"#;
    regex(&format!(r"(?:(?:\.\.?|~|file://)|(?:{first}{part}*))?(?:/{part}+)+"))
});
static URL: LazyLock<Regex> = LazyLock::new(|| regex(r#"\b(?:https?|file|vscode|vscode-insiders|mailto):[^\s"'<>`|\\^{}\[\]…]+"#));
/// Names with spaces, which only the line as a whole tells.
static WHOLE: LazyLock<[Regex; 6]> = LazyLock::new(|| {
    [
        regex(r#"^ *File (?P<link>"(?P<path>.+)"(?:, line (?P<line>\d+))?)"#),
        regex(r"^ +FILE +(?P<link>(?P<path>.+?)(?::(?P<line>\d+)(?::(?P<col>\d+))?)?)$"),
        regex(r"^(?P<link>(?P<path>.+)\((?P<line>\d+)(?:, ?(?P<col>\d+))?\)) ?:"),
        regex(r"^(?P<link>(?P<path>.+?):(?P<line>\d+)(?::(?P<col>\d+))?) ?:"),
        regex(r"^(?:PS\s+)?(?P<link>(?P<path>[^>]+))>"),
        regex(r"^ *(?P<link>(?P<path>.+))"),
    ]
});
/// A line under the name of a file: `16:searchresult`, `  16:5  error`, and the head of a part of
/// a difference.
static UNDER: LazyLock<[Regex; 2]> = LazyLock::new(|| [regex(r"^ *(?P<link>(?P<line>\d+):(?P<col>\d+)?)"), regex(r"^(?P<link>@@ .+ \+(?P<line>\d+),\d+ @@)")]);

/// A name of a file in a line before it was looked for: what is marked, the name, line and column.
struct Candidate {
    marked: Range<usize>,
    path: String,
    line: Option<usize>,
    column: Option<usize>,
}

/// Every name in a line that may be one of a file. Places are bytes.
fn candidates(text: &str) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    for found in SUFFIX.captures_iter(text) {
        let Some(whole) = found.get(0) else { continue };
        // `1/` in a difference is the beginning of a path.
        if text[whole.end()..].starts_with('/') {
            continue;
        }
        let number = |names: [&str; 3]| names.iter().find_map(|n| found.name(n)).and_then(|m| m.as_str().parse().ok());
        let (line, column) = (number(["row0", "row1", "row2"]), number(["col0", "col1", "col2"]));
        let Some(before) = BEFORE.find(&text[..whole.start()]) else { continue };
        let quotes = before.as_str().len() - before.as_str().trim_start_matches(['"', '\'']).len();
        let path = &before.as_str()[quotes..];
        if path.trim().is_empty() {
            continue;
        }
        // Of several quotes only the one that is closed belongs to it.
        let start = before.start() + if quotes > 1 && whole.as_str().starts_with(['"', '\'']) { quotes - 1 } else { 0 };
        let begins = before.start() + quotes;
        out.push(Candidate { marked: start..whole.end(), path: path.to_string(), line, column });
        for (at, bracket) in path.match_indices(['[', '(']) {
            let after = at + bracket.len();
            if !path[after..].starts_with([']', ')']) && after < path.len() {
                out.push(Candidate { marked: begins + after..whole.end(), path: path[after..].to_string(), line, column });
            }
        }
    }
    let difference = ["--- ", "+++ "].iter().any(|p| text.starts_with(p));
    for found in PATH.find_iter(text) {
        let (mut start, mut path) = (found.start(), found.as_str());
        let prefixed = path.len() > 2 && path.as_bytes()[1] == b'/' && b"abciow12".contains(&path.as_bytes()[0]);
        if prefixed && (difference && start == 4 || text.starts_with("diff --git")) {
            (start, path) = (start + 2, &path[2..]);
        }
        let own = start..found.end();
        if !out.iter().any(|c| c.marked.start < own.end && own.start < c.marked.end) {
            out.push(Candidate { marked: own, path: path.to_string(), line: None, column: None });
        }
    }
    out.sort_by_key(|c| c.marked.start);
    out
}

/// Finds what `resolve` knows of a candidate, without what may have ended up at its end.
fn resolved(candidate: Candidate, resolve: Resolve<'_>) -> Option<(Range<usize>, Link)> {
    let Candidate { mut marked, path, line, column } = candidate;
    let bare = |path: &str| path.split('?').next().unwrap_or(path).to_string();
    let mut own = bare(&path);
    loop {
        if let Some((path, folder)) = resolve(&own) {
            let link = if folder { Link::Folder { path, inside: false } } else { Link::File { path, line, column } };
            return Some((marked, link));
        }
        let shorter = own.strip_suffix(['[', ']', '"', '\'', '.']).filter(|s| !s.is_empty())?.to_string();
        if line.is_none() {
            marked.end -= own.len() - shorter.len();
        }
        own = shorter;
    }
}

/// The links of a line. `above` gives the lines before it, the nearest first, and `separators`
/// says what ends a word.
pub fn find_links(text: &str, resolve: Resolve<'_>, above: &mut dyn Iterator<Item = String>, separators: &str) -> Vec<Found> {
    let mut out: Vec<(Range<usize>, Link)> = Vec::new();
    let free = |out: &[(Range<usize>, Link)], range: &Range<usize>| !range.is_empty() && !out.iter().any(|(r, _)| r.start < range.end && range.start < r.end);
    if text.len() <= LONGEST {
        if let Some(found) = UNDER.iter().enumerate().find_map(|(kind, pattern)| under(text, kind, pattern, resolve, above)) {
            out.push(found);
        }
        for candidate in candidates(text).into_iter().take(MOST) {
            if let Some(found) = resolved(candidate, resolve).filter(|(range, _)| free(&out, range)) {
                out.push(found);
            }
        }
        if out.is_empty() {
            for found in WHOLE.iter().filter_map(|w| w.captures(text)) {
                let (Some(link), Some(path)) = (found.name("link"), found.name("path")) else { continue };
                let number = |name: &str| found.name(name).and_then(|m| m.as_str().parse().ok());
                let candidate = Candidate { marked: link.range(), path: path.as_str().trim_end().to_string(), line: number("line"), column: number("col") };
                let end = link.start() + link.as_str().trim_end().len();
                if let Some((range, link)) = resolved(candidate, resolve) {
                    out.push((range.start..range.end.min(end), link));
                    break;
                }
            }
        }
    }
    for found in URL.find_iter(text) {
        let end = found.start() + address(found.as_str()).len();
        let range = found.start()..end;
        if free(&out, &range) {
            let url = &text[range.clone()];
            // One that names a file has to lead to it.
            let link = match url.strip_prefix("file://") {
                Some(path) => resolve(path).map(|(path, folder)| if folder { Link::Folder { path, inside: false } } else { Link::File { path, line: None, column: None } }),
                None => Some(Link::Url(url.to_string())),
            };
            out.extend(link.map(|l| (range, l)));
        }
    }
    let ends = |c: char| separators.contains(c) || c.is_control() || matches!(c, '\u{e0a0}'..='\u{e0d7}');
    for word in text.split(ends).filter(|w| !w.trim().is_empty()) {
        let start = word.as_ptr() as usize - text.as_ptr() as usize;
        let word = word.trim_end_matches(':');
        let range = start..start + word.len();
        if free(&out, &range) {
            out.push((range, Link::Word(word.to_string())));
        }
    }
    let count = |byte: usize| text[..byte].chars().count();
    let mut out: Vec<Found> = out.into_iter().map(|(range, link)| Found { range: count(range.start)..count(range.end), link }).collect();
    out.sort_by_key(|f| f.range.start);
    out
}

/// A number of a line whose file is named somewhere above.
fn under(text: &str, kind: usize, pattern: &Regex, resolve: Resolve<'_>, above: &mut dyn Iterator<Item = String>) -> Option<(Range<usize>, Link)> {
    let found = pattern.captures(text)?;
    let number = |name: &str| found.name(name).and_then(|m| m.as_str().parse::<usize>().ok());
    let name = if kind == 0 {
        above.take(1000).find(|line| !pattern.is_match(line) && !line.trim().is_empty())?
    } else {
        above.take(1000).find_map(|line| line.strip_prefix("+++ ").map(|l| l.strip_prefix(|c: char| "abciow12".contains(c)).and_then(|l| l.strip_prefix('/')).unwrap_or(l).to_string()))?
    };
    let (path, folder) = resolve(name.trim())?;
    (!folder).then(|| (found.name("link").map_or(0..0, |m| m.range()), Link::File { path, line: number("line"), column: number("col") }))
}

/// An address without what belongs to the sentence around it.
fn address(found: &str) -> &str {
    let mut url = found;
    while let Some(c) = url.chars().next_back() {
        let open = c == ')' && url.matches('(').count() < url.matches(')').count();
        if !matches!(c, '.' | ',' | ';' | ':' | '!' | '?') && !open {
            break;
        }
        url = &url[..url.len() - c.len_utf8()];
    }
    url
}

impl Screen {
    /// The rows that make up the line a row is part of.
    fn rows_of(&self, line: Line) -> std::ops::RangeInclusive<i32> {
        let grid = self.grid();
        let wraps = |line: i32| line >= grid.topmost_line().0 && line < grid.bottommost_line().0 && grid[Line(line)][grid.last_column()].flags.contains(Flags::WRAPLINE);
        let (mut first, mut last) = (line.0, line.0);
        while wraps(first - 1) {
            first -= 1;
        }
        while wraps(last) {
            last += 1;
        }
        first..=last
    }

    /// The text of a line that may go over several rows, and which row and column every character
    /// is in. Rows are counted from the first there ever was.
    pub fn line_text(&self, line: Line) -> (String, Vec<(usize, usize)>) {
        let grid = self.grid();
        let (mut text, mut places) = (String::new(), Vec::new());
        for row in self.rows_of(line) {
            let number = self.number(Line(row));
            for column in 0..grid.columns() {
                let cell = &grid[Line(row)][Column(column)];
                if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    text.push(cell.c);
                    places.push((number, column));
                }
            }
        }
        let length = text.trim_end().chars().count();
        text.truncate(text.trim_end().len());
        places.truncate(length + 1);
        (text, places)
    }
}

/// The line the mouse was on last, and what was found in it.
#[derive(Default)]
pub struct Hovered {
    of: Option<(u32, usize, String)>,
    links: Vec<Found>,
}

impl App {
    /// Finds what names in a terminal stand for. Those of files elsewhere are not looked for, as
    /// that would take too long.
    pub(super) fn resolver(&self, folder: Option<PathBuf>) -> impl Fn(&str) -> Option<(PathBuf, bool)> + use<> {
        let local = !self.files.is_remote() && self.config.str("terminal.integrated.enableFileLinks") != "off" && self.config.get("terminal.integrated.enableFileLinks") != false;
        move |name: &str| {
            if !local || name.is_empty() || name.len() > 1024 {
                return None;
            }
            let name = name.strip_prefix("file://").unwrap_or(name);
            let path = match name.strip_prefix("~/") {
                Some(rest) => crate::paths::home().join(rest),
                None if name == "~" => crate::paths::home(),
                None => folder.as_ref().map_or_else(|| PathBuf::from(name), |f| f.join(name)),
            };
            let meta = std::fs::metadata(&path).ok()?;
            Some((crate::paths::absolute(&path, Path::new("/")), meta.is_dir()))
        }
    }

    /// The link under the mouse: where it is, whether it shows that it is one, and where it leads.
    pub(super) fn link_under(&self, id: u32) -> Option<(Place, bool, Link)> {
        let terminal = self.terminals.get(id)?;
        let (point, _) = terminal.point_at(self.mouse.0, self.mouse.1);
        if self.mouse.0 < terminal.place.x || self.mouse.0 > terminal.place.right() || self.mouse.1 < terminal.place.y {
            return None;
        }
        let screen = terminal.screen();
        let grid = screen.grid();
        // An address the program itself put there.
        if let Some(own) = grid[point].hyperlink() {
            let row = screen.number(point.line);
            let same = |column: usize| grid[point.line][Column(column)].hyperlink().is_some_and(|h| h.id() == own.id() && h.uri() == own.uri());
            let from = (0..=point.column.0).rev().take_while(|c| same(*c)).last()?;
            let to = (point.column.0..grid.columns()).take_while(|c| same(*c)).last()?;
            return Some((Place { start: (row, from), end: (row, to) }, true, Link::Url(own.uri().to_string())));
        }
        let (text, places) = screen.line_text(point.line);
        let number = screen.number(point.line);
        let at = places.iter().rposition(|(row, column)| (*row, *column) <= (number, point.column.0) && *row == number)?;
        let first = places.first()?.0;
        let mut hovered = self.terminals.hovered.borrow_mut();
        let of = (id, first, text);
        if hovered.of.as_ref() != Some(&of) {
            let folder = screen.marks.at(number).and_then(|r| r.folder.clone());
            let top = screen.line_numbered(first)?;
            let mut above = (grid.topmost_line().0..top.0).rev().map(|row| screen.line_text(Line(row)).0);
            let resolve = self.resolver(folder.or_else(|| screen.marks.folder.clone()).or_else(|| terminal.process_folder()));
            let mut links = find_links(&of.2, &resolve, &mut above, self.config.str("terminal.integrated.wordSeparators"));
            for found in &mut links {
                if let Link::Folder { path, inside } = &mut found.link {
                    *inside = self.folders.iter().any(|f| path.starts_with(f));
                }
            }
            *hovered = Hovered { of: Some(of), links };
        }
        let found = hovered.links.iter().find(|f| f.range.contains(&at))?;
        let place = Place { start: *places.get(found.range.start)?, end: *places.get(found.range.end.checked_sub(1)?)? };
        let held = if self.config.str("editor.multiCursorModifier") == "ctrlCmd" { self.held.alt } else { self.held.ctrl };
        Some((place, held || !matches!(found.link, Link::Word(_)), found.link.clone()))
    }

    pub fn open_link(&mut self, link: &Link) {
        match link {
            Link::Url(url) => self.open_scheme(url),
            Link::File { path, line, column } => self.open_file(&crate::ipc::OpenFile { path: path.clone(), line: *line, column: *column }),
            Link::Folder { path, inside: true } => self.reveal_in_explorer(path),
            Link::Folder { path, .. } => self.open_folder(path.clone()),
            Link::Word(word) => self.search_word(word),
        }
    }

    /// Opens an address if its kind may be opened, and asks otherwise.
    fn open_scheme(&mut self, url: &str) {
        let Some((scheme, _)) = url.split_once(':') else {
            return self.error(&format!("Could not find scheme in link \"{url}\""));
        };
        let allowed = self.config.get("terminal.integrated.allowedLinkSchemes").as_array().cloned().unwrap_or_default();
        if allowed.iter().any(|a| a.as_str() == Some(scheme)) {
            return self.open_address(url);
        }
        let (own, allow) = (url.to_string(), scheme.to_string());
        let mut more = allowed;
        more.push(serde_json::json!(allow));
        let action: Action = std::rc::Rc::new(move |app: &mut App| {
            app.write_setting("terminal.integrated.allowedLinkSchemes", serde_json::Value::Array(more.clone()));
            app.open_address(&own);
        });
        self.notify("warning", &format!("Opening URIs can be insecure, do you want to allow opening links with the scheme {scheme}?"), vec![(&format!("Allow {scheme}"), action)]);
    }

    /// Opens an address with what the system opens it with.
    pub fn open_url(&mut self, url: &str) {
        if self.remote {
            // The browser is on the other side of the connection.
            self.clipboard.write_text(url);
            return self.inform("The address was copied to the clipboard.");
        }
        let program = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        let mut command = std::process::Command::new(program);
        command.arg(url).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        crate::git::detach(&mut command);
        match command.spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
            }
            Err(error) => self.warn(&format!("Could not open {url}: {error}")),
        }
    }

    /// Opens the file a word means if there is just one, and shows what could be meant otherwise.
    fn search_word(&mut self, word: &str) {
        let line = self.terminals.hovered.borrow().of.as_ref().map(|(_, _, text)| text.clone()).unwrap_or_default();
        let mut text = word.trim_start_matches("./").trim_start_matches("../").to_string();
        let mut place = (None, None);
        if let Some(own) = candidates(&line).into_iter().find(|c| c.line.is_some() && word.starts_with(&c.path)) {
            (text, place) = (own.path, (own.line, own.column));
        }
        // `grep` writes a colon and the text of the line after a name.
        if let Some((name, rest)) = text.split_once(':')
            && place.0.is_none()
        {
            let mut numbers = rest.split(':').map(|n| n.parse().ok());
            place = (numbers.next().flatten(), numbers.next().flatten());
            text = name.to_string();
        }
        let text = text.trim_end_matches('.').to_string();
        let folder = self.terminals.active().and_then(Terminal::folder);
        let resolve = self.resolver(folder);
        let indexed = || {
            let files = self.index.files.as_ref()?;
            let mut same = files.iter().filter(|(_, f)| f == &text || f.ends_with(&text) && f[..f.len() - text.len()].ends_with('/'));
            let (at, one) = same.next()?;
            same.next().is_none().then(|| self.folders.get(*at).map(|f| f.join(one))).flatten()
        };
        let exact = resolve(&text).filter(|(_, folder)| !folder).map(|(path, _)| path).or_else(indexed);
        match exact {
            Some(path) => self.open_file(&crate::ipc::OpenFile { path, line: place.0, column: place.1 }),
            None => {
                let number = |n: Option<usize>| n.map(|n| format!(":{n}")).unwrap_or_default();
                self.quick_open(&format!("{text}{}{}", number(place.0), number(place.1)));
            }
        }
    }

    /// The links on the screen to choose from, the last first.
    pub(super) fn pick_link(&mut self) {
        let Some(terminal) = self.terminals.active() else { return };
        let folder = terminal.folder();
        let screen = terminal.screen();
        let resolve = self.resolver(folder);
        let (top, rows) = (-(screen.grid().display_offset() as i32), screen.grid().screen_lines() as i32);
        let separators = self.config.str("terminal.integrated.wordSeparators").to_string();
        let mut found: Vec<(String, Link)> = Vec::new();
        let mut row = top + rows - 1;
        while row >= top {
            let line = Line(row);
            let text = screen.line_text(line).0;
            let first = *screen.rows_of(line).start();
            let mut above = (screen.grid().topmost_line().0..first).rev().map(|row| screen.line_text(Line(row)).0);
            for one in find_links(&text, &resolve, &mut above, &separators).into_iter().rev() {
                let shown: String = text.chars().skip(one.range.start).take(one.range.len()).collect();
                if !found.iter().any(|(s, _)| *s == shown) {
                    found.push((shown, one.link));
                }
            }
            row = first - 1;
        }
        drop(screen);
        let kind = |link: &Link| match link {
            Link::Url(_) => 1,
            Link::File { .. } => 0,
            Link::Folder { .. } => 2,
            Link::Word(_) => 3,
        };
        let mut items = Vec::new();
        for (index, heading) in ["file", "url", "folder", "workspace search"].into_iter().enumerate() {
            let some = found.iter().filter(|(_, link)| kind(link) == index);
            for (at, (shown, link)) in some.enumerate() {
                let (link, name) = (link.clone(), shown.clone());
                let item = Item::new(name, move |app: &mut App| app.open_link(&link));
                items.push(if at == 0 { item.heading(heading) } else { item });
            }
        }
        if items.is_empty() {
            return self.inform("There are no detected links in the terminal.");
        }
        self.pick("Select the link to open, type to filter all links", items);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEPARATORS: &str = " ()[]{}',\"`─‘’“”|";

    fn resolve(name: &str) -> Option<(PathBuf, bool)> {
        let name = name.trim_start_matches("./");
        let known = ["src/main.rs", "a.rs", "src/a.ts", "b b.txt", "src", "x.py", "/w/lib.rs"];
        known.contains(&name).then(|| (Path::new("/w").join(name), !name.contains('.')))
    }

    /// The link a part of a line belongs to: its text, and where it leads.
    fn find(text: &str, part: &str) -> Option<(String, Link)> {
        let at = text[..text.find(part).unwrap()].chars().count();
        let found = find_links(text, &resolve, &mut std::iter::empty(), SEPARATORS).into_iter().find(|f| f.range.contains(&at))?;
        Some((text.chars().skip(found.range.start).take(found.range.len()).collect(), found.link))
    }

    fn file(path: &str, line: impl Into<Option<usize>>, column: impl Into<Option<usize>>) -> Link {
        Link::File { path: Path::new("/w").join(path), line: line.into(), column: column.into() }
    }

    #[test]
    fn files_are_found_however_tools_write_them() {
        for (text, marked, link) in [
            ("  --> src/main.rs:12:5", "src/main.rs:12:5", file("src/main.rs", 12, 5)),
            ("src/a.ts(3,7): error TS2322", "src/a.ts(3,7)", file("src/a.ts", 3, 7)),
            ("src/a.ts:3:7 - error", "src/a.ts:3:7", file("src/a.ts", 3, 7)),
            ("a.rs 339", "a.rs 339", file("a.rs", 339, None)),
            ("in \"a.rs\", line 4, column 2", "\"a.rs\", line 4, column 2", file("a.rs", 4, 2)),
            ("  File \"x.py\", line 7, in f", "\"x.py\", line 7", file("x.py", 7, None)),
            ("a.rs:5.6-9: warning", "a.rs:5.6-9", file("a.rs", 5, 6)),
            ("see ./src/main.rs for more", "./src/main.rs", file("src/main.rs", None, None)),
            ("diff --git a/src/a.ts b/src/a.ts", "src/a.ts", file("src/a.ts", None, None)),
            ("+++ b/src/a.ts", "src/a.ts", file("src/a.ts", None, None)),
            ("at f (src/main.rs:1:2)", "src/main.rs:1:2", file("src/main.rs", 1, 2)),
            ("b b.txt", "b b.txt", file("b b.txt", None, None)),
            ("/w/lib.rs.", "/w/lib.rs", file("/w/lib.rs", None, None)),
        ] {
            let part = marked.trim_start_matches(['.', '/', '"']);
            assert_eq!(find(text, part), Some((marked.to_string(), link)), "{text}");
        }
        assert_eq!(find("cd ./src now", "src"), Some(("./src".into(), Link::Folder { path: "/w/src".into(), inside: false })));
    }

    #[test]
    fn everything_else_is_an_address_or_a_word() {
        assert_eq!(find("é see (https://example.com/a_(b)).", "example"), Some(("https://example.com/a_(b)".into(), Link::Url("https://example.com/a_(b)".into()))));
        assert_eq!(find("open README.md: now", "README"), Some(("README.md".into(), Link::Word("README.md".into()))));
        assert_eq!(find("nothing here", "here"), Some(("here".into(), Link::Word("here".into()))));
        assert_eq!(find("src/other.rs:3", "other"), Some(("src/other.rs:3".into(), Link::Word("src/other.rs:3".into()))));
    }

    #[test]
    fn numbers_belong_to_the_file_named_above() {
        let above = ["  2:1  error  x", "src/a.ts", "a.rs"].map(String::from);
        let found = find_links("  16:5  error  y", &resolve, &mut above.clone().into_iter(), SEPARATORS);
        assert_eq!(found[0], Found { range: 2..6, link: file("src/a.ts", 16, 5) });
        let above = [" one", "+++ b/a.rs", "--- a/src/a.ts"].map(String::from);
        let found = find_links("@@ -8,11 +9,11 @@ fn x", &resolve, &mut above.into_iter(), SEPARATORS);
        assert_eq!(found[0].link, file("a.rs", 9, None));
    }
}
