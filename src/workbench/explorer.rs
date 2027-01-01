//! The tree of files in the side bar: what is in the folders, and the rows that makes of them.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use ignore::gitignore::{Gitignore, GitignoreBuilder};

use super::field::Field;
use super::globs::Globs;
use super::list::List;
use super::names::Case;
use super::nesting::Nester;
use crate::config::Config;
use crate::files::{Entry, Files};

pub use super::names::compare as compare_names;

/// Folders with more in them than this are read and sorted on another thread.
const FEW: usize = 3000;

/// How deep the tree goes, for links that lead back up.
const DEEPEST: usize = 64;

#[derive(Debug, Clone, Default)]
pub struct Node {
    pub path: PathBuf,
    /// What the row says: the name, or several of them for folders that hold only a folder.
    pub label: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub is_other: bool,
    pub depth: usize,
    /// Whether what is below it shows; `None` when nothing is.
    pub open: Option<bool>,
    /// It is below another file.
    pub nested: bool,
    /// Left out by the settings, and only here because it is open in an editor.
    pub excluded: bool,
    /// It is being read, since when.
    pub busy: Option<Instant>,
    /// Its name is being typed.
    pub naming: bool,
}

/// Naming a new file or renaming one, in place of its row.
pub struct Naming {
    pub field: Field,
    pub parent: PathBuf,
    /// The file renamed; `None` for a new one.
    pub existing: Option<PathBuf>,
    pub is_dir: bool,
    /// What is wrong with the name, and whether that is only a warning.
    pub said: Option<(String, bool)>,
    /// What was selected last: the name without its ending, all of it, or the ending.
    pub turn: u8,
}

/// Where a drag would drop what is dragged.
#[derive(Debug, Clone, PartialEq)]
pub struct Drop {
    pub folder: PathBuf,
    /// Since when the mouse is over this folder, which opens after a while.
    pub since: Instant,
    /// A line shows where a folder of the workspace would go: before this one of them.
    pub before: Option<usize>,
}

#[derive(Default)]
pub struct Explorer {
    pub list: List,
    pub rows: Vec<Node>,
    pub expanded: BTreeSet<PathBuf>,
    /// Files with others below them that are not open or closed as the settings have them.
    pub turned: BTreeSet<PathBuf>,
    pub naming: Option<Naming>,
    /// Files cut or copied, and whether they are to be moved.
    pub clipboard: Option<(Vec<PathBuf>, bool)>,
    pub drop: Option<Drop>,
    /// The files that are being dragged.
    pub dragged: Vec<PathBuf>,
    /// Which of several folders in one row is meant, counted from the last, and in which row.
    pub part: (usize, usize),
    /// A file to be shown once the folders it is in are read.
    pub awaited: Option<PathBuf>,
    /// The files that showed in editors when the rows were made.
    pub shown_for: Vec<PathBuf>,
    pub done: super::fileops::Done,
    /// Files are being copied or moved, since when.
    pub working: Option<Instant>,
    folders: HashMap<PathBuf, Folder>,
    /// Folders another thread has to read, those it reads, and since when.
    pub wanted: Vec<PathBuf>,
    reading: HashMap<PathBuf, Instant>,
    pub rules: Arc<Rules>,
}

/// What the settings say about the tree.
#[derive(Default)]
pub struct Rules {
    /// The settings all this was made of, to tell whether they are others now.
    made_of: String,
    sort: String,
    case: Case,
    reverse: bool,
    pub compact: bool,
    exclude: Globs,
    gitignore: bool,
    nester: Option<Nester>,
    nests_open: bool,
}

const SETTINGS: [&str; 9] = [
    "explorer.sortOrder",
    "explorer.sortOrderLexicographicOptions",
    "explorer.sortOrderReverse",
    "explorer.compactFolders",
    "files.exclude",
    "explorer.excludeGitIgnore",
    "explorer.fileNesting.enabled",
    "explorer.fileNesting.expand",
    "explorer.fileNesting.patterns",
];

impl Rules {
    /// Reads the settings again; `None` when they still say the same.
    pub fn read(&self, config: &Config) -> Option<Rules> {
        let made_of = SETTINGS.map(|key| config.get(key).to_string()).join("\n");
        (made_of != self.made_of).then(|| Rules {
            made_of,
            sort: config.str("explorer.sortOrder").to_string(),
            case: Case::from_setting(config.str("explorer.sortOrderLexicographicOptions")),
            reverse: config.bool("explorer.sortOrderReverse"),
            compact: config.bool("explorer.compactFolders"),
            exclude: Globs::new([config.get("files.exclude")]),
            gitignore: config.bool("explorer.excludeGitIgnore"),
            nester: config.bool("explorer.fileNesting.enabled").then(|| Nester::new(config.get("explorer.fileNesting.patterns"))),
            nests_open: config.bool("explorer.fileNesting.expand"),
        })
    }

    pub fn by_time(&self) -> bool {
        self.sort == "modified"
    }

    pub fn nests(&self) -> bool {
        self.nester.is_some()
    }

    /// Whether what git ignores is left out.
    pub fn ignores_as_git(&self) -> bool {
        self.gitignore
    }

    fn compare(&self, a: &Entry, a_nests: bool, b: &Entry, b_nests: bool) -> Ordering {
        let ((a, a_nests), (b, b_nests)) = if self.reverse { ((b, b_nests), (a, a_nests)) } else { ((a, a_nests), (b, b_nests)) };
        let by_name = || self.case.names(&a.name, &b.name);
        match self.sort.as_str() {
            "mixed" => by_name(),
            "filesFirst" => a.is_dir.cmp(&b.is_dir).then_with(by_name),
            "foldersNestsFiles" => b.is_dir.cmp(&a.is_dir).then(b_nests.cmp(&a_nests)).then_with(by_name),
            "type" if !a.is_dir && !b.is_dir => self.case.extensions(&a.name, &b.name),
            "modified" => b.is_dir.cmp(&a.is_dir).then(b.modified.cmp(&a.modified)).then_with(by_name),
            _ => b.is_dir.cmp(&a.is_dir).then_with(by_name),
        }
    }
}

/// An entry of a folder as it is listed: by its number, with those that go below it.
struct Listed {
    at: u32,
    hidden: bool,
    nests: Vec<u32>,
}

/// What was read of a folder.
pub struct Folder {
    entries: Vec<Entry>,
    listed: Vec<Listed>,
    ignore: Option<Arc<Gitignore>>,
    /// Something changed in it since.
    stale: bool,
}

impl Folder {
    /// Reads and sorts a folder. `above` are the files with ignored names of the folders it is in,
    /// the nearest last; `most` keeps from reading large ones.
    pub fn read(files: &Files, path: &Path, root: &Path, above: &[Arc<Gitignore>], rules: &Rules, most: Option<usize>) -> Option<Folder> {
        let entries = match most {
            Some(most) => files.list_few(path, rules.by_time(), most)?,
            None => files.list_with(path, rules.by_time()),
        };
        // One that cannot be read shows as an empty one, as in the original.
        let entries = entries.unwrap_or_default();
        let ignore = entries.iter().find(|e| rules.gitignore && e.name == ".gitignore").and_then(|e| {
            let text = files.read(&path.join(&e.name)).ok()?;
            let mut builder = GitignoreBuilder::new(path);
            for line in String::from_utf8_lossy(&text).lines() {
                let _ = builder.add_line(None, line);
            }
            builder.build().ok().map(Arc::new)
        });
        let place = path.strip_prefix(root).unwrap_or(path);
        let names: HashSet<&str> = if rules.exclude.is_empty() { HashSet::new() } else { entries.iter().map(|e| e.name.as_str()).collect() };
        let ignored = |entry: &Entry| {
            let full = path.join(&entry.name);
            ignore.iter().chain(above.iter().rev()).find_map(|own| match own.matched(&full, entry.is_dir) {
                ignore::Match::None => None,
                found => Some(found.is_ignore()),
            })
        };
        let hides = |entry: &Entry| {
            if rules.gitignore && entry.name == ".gitignore" {
                return false;
            }
            rules.exclude.matches(&place.join(&entry.name), |name| names.contains(name)) || rules.gitignore && ignored(entry) == Some(true)
        };
        let one = |at: usize, nests: Vec<usize>| Listed { at: at as u32, hidden: hides(&entries[at]), nests: nests.into_iter().map(|n| n as u32).collect() };
        let mut listed: Vec<Listed> = match &rules.nester {
            None => (0..entries.len()).map(|at| one(at, Vec::new())).collect(),
            Some(nester) => {
                let (folders, plain): (Vec<usize>, Vec<usize>) = (0..entries.len()).partition(|at| entries[*at].is_dir);
                let names: Vec<&str> = plain.iter().map(|at| entries[*at].name.as_str()).collect();
                let called = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
                let nested = nester.nest(&names, &called).into_iter().map(|(at, below)| (plain[at], below.into_iter().map(|b| plain[b]).collect()));
                folders.into_iter().map(|at| (at, Vec::new())).chain(nested).map(|(at, below)| one(at, below)).collect()
            }
        };
        let entry = |at: u32| &entries[at as usize];
        listed.sort_by(|a, b| rules.compare(entry(a.at), !a.nests.is_empty(), entry(b.at), !b.nests.is_empty()));
        for one in &mut listed {
            one.nests.retain(|at| !hides(entry(*at)));
            one.nests.sort_by(|a, b| rules.compare(entry(*a), false, entry(*b), false));
        }
        Some(Folder { entries, listed, ignore, stale: false })
    }
}

/// How the rows are to be made.
pub struct Look<'a> {
    pub files: &'a Files,
    pub roots: &'a [PathBuf],
    /// Nothing but what was found is listed, with the folders it is in.
    pub found: Option<&'a super::treefind::TreeFind>,
    /// Files open in editors, which show whatever the settings say.
    pub open: &'a [PathBuf],
}

impl Look<'_> {
    fn lists(&self, path: &Path) -> bool {
        self.found.is_none_or(|f| f.findings.found.contains(path) || f.findings.around.contains_key(path) || super::treefind::within(path, &f.opened))
    }

    /// Whether a folder shows what is in it.
    fn opens(&self, path: &Path, expanded: &BTreeSet<PathBuf>) -> bool {
        match self.found {
            Some(find) if find.findings.around.contains_key(path) => !find.closed.contains(path),
            Some(find) => find.opened.contains(path),
            None => expanded.contains(path),
        }
    }

    fn root_of(&self, path: &Path) -> &Path {
        self.roots.iter().filter(|r| path.starts_with(r)).max_by_key(|r| r.as_os_str().len()).map_or(Path::new("/"), |r| r.as_path())
    }
}

impl Explorer {
    /// Something changed in a folder, or in any: they are read again when they are listed next.
    pub fn forget(&mut self, folder: Option<&Path>) {
        match folder {
            Some(folder) => {
                self.folders.get_mut(folder).into_iter().for_each(|f| f.stale = true);
            }
            None => self.folders.values_mut().for_each(|f| f.stale = true),
        }
    }

    /// Lets go of what was read, so that nothing of it shows any more.
    pub fn forget_all(&mut self) {
        self.folders.clear();
        self.reading.clear();
    }

    /// Whether a file is among those last read of its folder; `None` when that was not read.
    pub fn lists(&self, path: &Path) -> Option<bool> {
        let name = path.file_name()?.to_string_lossy();
        let folder = self.folders.get(path.parent()?)?;
        Some(!folder.stale && folder.entries.iter().any(|e| e.name == name))
    }

    /// Whether the tree has shown what is in this folder.
    pub fn knows(&self, folder: &Path) -> bool {
        self.folders.contains_key(folder)
    }

    /// Since when folders are read or files copied, for a sign that this goes on.
    pub fn busy_since(&self) -> Option<Instant> {
        self.reading.values().copied().chain(self.working).min()
    }

    /// Files with others below them are all closed.
    pub fn close_nests(&mut self) {
        self.turned.clear();
        if self.rules.nests_open {
            let nests = self.folders.iter().flat_map(|(path, folder)| folder.listed.iter().filter(|l| !l.nests.is_empty()).map(|l| path.join(&folder.entries[l.at as usize].name)));
            self.turned = nests.collect();
        }
    }

    /// What the files with ignored names above a folder say.
    pub fn ignores(&self, folder: &Path, root: &Path) -> Vec<Arc<Gitignore>> {
        let mut out: Vec<Arc<Gitignore>> = folder.ancestors().skip(1).take_while(|f| f.starts_with(root)).filter_map(|f| self.folders.get(f)?.ignore.clone()).collect();
        out.reverse();
        out
    }

    /// Another thread has read a folder.
    pub fn arrived(&mut self, path: &Path, folder: Folder) {
        if self.reading.remove(path).is_some() {
            self.folders.insert(path.to_path_buf(), folder);
        }
    }

    /// Notes that another thread reads a folder now.
    pub fn reads(&mut self, path: &Path) {
        self.reading.insert(path.to_path_buf(), Instant::now());
    }

    /// Reads a folder unless that is done. A large one, or one on another machine, only shows as it
    /// was last until another thread has read it.
    fn prepare(&mut self, path: &Path, look: &Look<'_>) {
        if self.folders.get(path).is_some_and(|f| !f.stale) || self.reading.contains_key(path) {
            return;
        }
        let root = look.root_of(path);
        match Folder::read(look.files, path, root, &self.ignores(path, root), &self.rules, Some(FEW)) {
            Some(folder) => drop(self.folders.insert(path.to_path_buf(), folder)),
            None if !self.wanted.iter().any(|w| w == path) => self.wanted.push(path.to_path_buf()),
            None => {}
        }
    }

    /// Lays the rows out anew, reading folders that were not read yet.
    pub fn rebuild(&mut self, look: &Look<'_>) {
        let mut rows = Vec::new();
        for root in look.roots {
            // Several folders each get a row; a single one is the heading of the view.
            if look.roots.len() > 1 {
                let open = look.opens(root, &self.expanded);
                let label = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| root.display().to_string());
                let naming = self.renames(root);
                rows.push(Node { path: root.clone(), label, is_dir: true, open: Some(open), naming, ..Node::default() });
                if open {
                    self.walk(root, 1, false, look, &mut rows);
                }
            } else {
                self.walk(root, 0, false, look, &mut rows);
            }
        }
        self.rows = rows;
        self.list.count = self.rows.len();
    }

    /// Whether a file has its name typed anew.
    fn renames(&self, path: &Path) -> bool {
        self.naming.as_ref().is_some_and(|n| n.existing.as_deref() == Some(path))
    }

    /// Whether something new is being named in a folder.
    fn adds_to(&self, folder: &Path) -> bool {
        self.naming.as_ref().is_some_and(|n| n.existing.is_none() && n.parent == folder)
    }

    pub fn nest_opens(&self, path: &Path) -> bool {
        self.rules.nests_open != self.turned.contains(path)
    }

    fn walk(&mut self, path: &Path, depth: usize, excluded: bool, look: &Look<'_>, out: &mut Vec<Node>) {
        self.prepare(path, look);
        // It is not looked into again while its rows are made, and spares a copy.
        let folder = self.folders.remove(path).unwrap_or(Folder { entries: Vec::new(), listed: Vec::new(), ignore: None, stale: true });
        let rules = self.rules.clone();
        let mut new = self.naming.as_ref().filter(|n| n.existing.is_none() && n.parent == path).map(|n| Entry { is_dir: n.is_dir, ..Entry::default() });
        let place = |new: &mut Option<Entry>, before: Option<(&Entry, bool)>, out: &mut Vec<Node>| {
            if let Some(entry) = new.take_if(|new| before.is_none_or(|(entry, nests)| rules.compare(new, false, entry, nests) != Ordering::Greater)) {
                out.push(Node { path: path.join("\0"), is_dir: entry.is_dir, depth, naming: true, ..Node::default() });
            }
        };
        for item in &folder.listed {
            let entry = &folder.entries[item.at as usize];
            place(&mut new, Some((entry, !item.nests.is_empty())), out);
            let full = path.join(&entry.name);
            let hidden = excluded || item.hidden;
            if hidden && !look.open.iter().any(|p| p.starts_with(&full)) || !look.lists(&full) {
                continue;
            }
            if entry.is_dir {
                self.walk_into(full, entry, depth, hidden, look, out);
                continue;
            }
            let below: Vec<&Entry> = item.nests.iter().map(|at| &folder.entries[*at as usize]).filter(|e| look.lists(&path.join(&e.name))).collect();
            let open = (!below.is_empty()).then(|| look.found.is_some() || self.nest_opens(&full));
            let node = |entry: &Entry, full: PathBuf, naming: bool| Node { naming, path: full, label: entry.name.clone(), is_link: entry.is_link, is_other: entry.is_other, depth, excluded: hidden, ..Node::default() };
            let naming = self.renames(&full);
            out.push(Node { open, ..node(entry, full, naming) });
            if open == Some(true) {
                for entry in below {
                    let full = path.join(&entry.name);
                    let naming = self.renames(&full);
                    out.push(Node { depth: depth + 1, nested: true, ..node(entry, full, naming) });
                }
            }
        }
        place(&mut new, None, out);
        if !folder.stale || !folder.entries.is_empty() {
            self.folders.insert(path.to_path_buf(), folder);
        }
    }

    /// The row of a folder, and those of what is in it. Folders that hold nothing but a folder
    /// share its row.
    fn walk_into(&mut self, mut path: PathBuf, entry: &Entry, depth: usize, hidden: bool, look: &Look<'_>, out: &mut Vec<Node>) {
        let mut label = entry.name.clone();
        let mut is_link = entry.is_link;
        let mut naming = self.renames(&path);
        if self.rules.compact {
            for _ in 0..32 {
                if !look.opens(&path, &self.expanded) && !self.folders.contains_key(&path) || self.adds_to(&path) {
                    break;
                }
                self.prepare(&path, look);
                let Some(folder) = self.folders.get(&path) else { break };
                let mut shown = folder.listed.iter().filter(|l| !l.hidden || look.open.iter().any(|p| p.starts_with(path.join(&folder.entries[l.at as usize].name))));
                let (Some(only), None) = (shown.next(), shown.next()) else { break };
                let only = &folder.entries[only.at as usize];
                if !only.is_dir {
                    break;
                }
                let next = path.join(&only.name);
                label = format!("{label}/{}", only.name);
                is_link = only.is_link;
                if self.expanded.contains(&path) {
                    self.expanded.insert(next.clone());
                }
                naming |= self.renames(&next);
                path = next;
                self.prepare(&path, look);
            }
        }
        let open = look.opens(&path, &self.expanded);
        let busy = self.reading.get(&path).copied().or_else(|| self.wanted.contains(&path).then(Instant::now)).filter(|_| open);
        out.push(Node { path: path.clone(), label, is_dir: true, is_link, depth, open: Some(open), excluded: hidden, busy, naming, ..Node::default() });
        if open && depth < DEEPEST {
            self.walk(&path, depth + 1, hidden, look, out);
        }
    }

    pub fn focused(&self) -> Option<&Node> {
        self.rows.get(self.list.focus?).filter(|n| !n.naming)
    }

    /// Which of the folders that share the focused row is meant, counted from the last.
    pub fn part(&self) -> usize {
        if self.list.focus == Some(self.part.0) { self.part.1 } else { 0 }
    }

    /// The file or folder with the focus: of several in one row the one that is meant.
    pub fn focused_path(&self) -> Option<PathBuf> {
        let node = self.focused()?;
        node.path.ancestors().nth(self.part()).map(Path::to_path_buf)
    }

    /// The files a command is about: those selected if the focused one is among them. On wish with
    /// those that are out of sight below them.
    pub fn chosen(&self, nests: bool) -> Vec<PathBuf> {
        let chosen = &self.list.chosen;
        let row = self.list.focus.filter(|f| *f < self.rows.len());
        let rows: Vec<&Node> = if chosen.len() > 1 && row.is_none_or(|r| chosen.contains(&r)) { chosen.iter().filter_map(|c| self.rows.get(*c)).collect() } else { row.and_then(|r| self.rows.get(r)).into_iter().collect() };
        if let ([only], true) = (rows.as_slice(), self.part() > 0) {
            return only.path.ancestors().nth(self.part()).map(Path::to_path_buf).into_iter().collect();
        }
        let mut out: Vec<PathBuf> = Vec::new();
        for node in rows.into_iter().filter(|n| !n.naming) {
            out.push(node.path.clone());
            if nests && !node.is_dir && node.open == Some(false) {
                out.extend(self.below(&node.path));
            }
        }
        out
    }

    /// The same without those that come along with a folder they are in.
    pub fn chosen_tops(&self) -> Vec<PathBuf> {
        let all = self.chosen(true);
        all.iter().filter(|p| !all.iter().any(|o| o != *p && p.starts_with(o))).cloned().collect()
    }

    /// The files that are below another one.
    pub fn below(&self, path: &Path) -> Vec<PathBuf> {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name().map(|n| n.to_string_lossy())) else { return Vec::new() };
        let Some(folder) = self.folders.get(parent) else { return Vec::new() };
        let listed = folder.listed.iter().find(|l| folder.entries[l.at as usize].name == name);
        listed.into_iter().flat_map(|l| &l.nests).map(|at| parent.join(&folder.entries[*at as usize].name)).collect()
    }

    /// The file another one is below.
    pub fn nested_in(&self, path: &Path) -> Option<PathBuf> {
        let (parent, name) = (path.parent()?, path.file_name()?.to_string_lossy());
        let folder = self.folders.get(parent)?;
        let holds = |l: &&Listed| l.nests.iter().any(|at| folder.entries[*at as usize].name == name);
        folder.listed.iter().find(holds).map(|l| parent.join(&folder.entries[l.at as usize].name))
    }

    /// Whether something with this name is in a folder that was read.
    pub fn has(&self, folder: &Path, name: &str) -> bool {
        self.folders.get(folder).is_some_and(|f| f.entries.iter().any(|e| e.name == name))
    }

    pub fn toggle(&mut self, path: &Path, open: Option<bool>) {
        let now = self.expanded.contains(path);
        if open.unwrap_or(!now) {
            self.expanded.insert(path.to_path_buf());
        } else {
            self.expanded.remove(path);
        }
    }

    /// Opens the folders a file is in.
    pub fn expand_to(&mut self, path: &Path, roots: &[PathBuf]) {
        let Some(root) = roots.iter().filter(|r| path.starts_with(r)).max_by_key(|r| r.as_os_str().len()) else { return };
        let mut at = path.parent();
        while let Some(folder) = at.filter(|f| f.starts_with(root)) {
            self.expanded.insert(folder.to_path_buf());
            if folder == root {
                break;
            }
            at = folder.parent();
        }
    }

    /// The row of a file, or the one it shares with the folders in it.
    pub fn row_of(&self, path: &Path) -> Option<usize> {
        self.rows.iter().position(|n| !n.naming && n.path == path).or_else(|| {
            self.rows.iter().position(|n| n.is_dir && n.label.contains('/') && n.path.starts_with(path) && n.path.strip_prefix(path).is_ok_and(|r| r.components().count() < n.label.split('/').count()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A folder with files, gone at the end of a test.
    struct Place(PathBuf);

    impl Place {
        fn new(name: &str, files: &[&str]) -> Place {
            let root = std::env::temp_dir().join(format!("ttycode-tree-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            for file in files {
                Files::Local.write(&root.join(file), b"").unwrap();
            }
            Place(root)
        }
    }

    impl std::ops::Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn show(explorer: &mut Explorer, place: &Place, settings: serde_json::Value, open: &[&str]) -> Vec<String> {
        let mut config = Config::default();
        config.set_user(settings);
        if let Some(rules) = explorer.rules.read(&config) {
            explorer.rules = Arc::new(rules);
            explorer.forget_all();
        }
        let open: Vec<PathBuf> = open.iter().map(|o| place.0.join(o)).collect();
        explorer.rebuild(&Look { files: &Files::Local, roots: std::slice::from_ref(&place.0), found: None, open: &open });
        let name = |n: &Node| if n.naming { "?".to_string() } else { n.label.clone() };
        explorer.rows.iter().map(|n| format!("{}{}", "  ".repeat(n.depth), name(n))).collect()
    }

    #[test]
    fn the_tree_shows_folders_first_and_joins_lonely_ones() {
        let place = Place::new("joined", &["z.txt", "src/main.rs", "java/com/acme/App.java", "node_modules/x"]);
        let mut explorer = Explorer::default();
        let settings = json!({"files.exclude": {"**/node_modules": true}});
        let show = |e: &mut Explorer| show(e, &place, settings.clone(), &[]);
        assert_eq!(show(&mut explorer), ["java", "src", "z.txt"]);
        explorer.toggle(&place.0.join("java"), None);
        assert_eq!(show(&mut explorer), ["java/com/acme", "  App.java", "src", "z.txt"]);
        explorer.expand_to(&place.0.join("src/main.rs"), std::slice::from_ref(&place.0));
        assert_eq!(show(&mut explorer), ["java/com/acme", "  App.java", "src", "  main.rs", "z.txt"]);
        // The folders in a row are told apart by their paths.
        assert_eq!(explorer.row_of(&place.0.join("java/com")), Some(0));
        assert_eq!(explorer.row_of(&place.0.join("java/com/acme")), Some(0));
        assert_eq!(explorer.row_of(&place.0.join("ja")), None);
        // Something new in the middle one takes them apart.
        explorer.naming = Some(Naming { field: Field::default(), parent: place.0.join("java/com"), existing: None, is_dir: false, said: None, turn: 0 });
        assert_eq!(show(&mut explorer), ["java/com", "  acme", "    App.java", "  ?", "src", "  main.rs", "z.txt"]);
    }

    #[test]
    fn settings_leave_files_out_but_for_those_that_are_open() {
        let place = Place::new("hidden", &["a.ts", "a.js", "b.js", "out/x", "out/y", ".gitignore"]);
        std::fs::write(place.0.join(".gitignore"), "out\n").unwrap();
        let mut explorer = Explorer::default();
        let settings = json!({"files.exclude": {"**/*.js": {"when": "$(basename).ts"}}, "explorer.excludeGitIgnore": true});
        assert_eq!(show(&mut explorer, &place, settings.clone(), &[]), [".gitignore", "a.ts", "b.js"]);
        explorer.toggle(&place.0.join("out"), Some(true));
        assert_eq!(show(&mut explorer, &place, settings, &["out/x"]), ["out", "  x", ".gitignore", "a.ts", "b.js"]);
        assert!(explorer.rows[1].excluded);
    }

    #[test]
    fn files_are_sorted_as_the_settings_have_it() {
        let place = Place::new("sorted", &["b.rs", "a.txt", "C.rs", "dir/x", "a.js", "a.ts"]);
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        std::fs::File::open(place.0.join("a.txt")).unwrap().set_modified(old).unwrap();
        let mut explorer = Explorer::default();
        let mut sorted = |settings| show(&mut explorer, &place, settings, &[]).join(" ");
        assert_eq!(sorted(json!({})), "dir a.js a.ts a.txt b.rs C.rs");
        assert_eq!(sorted(json!({"explorer.sortOrder": "mixed"})), "a.js a.ts a.txt b.rs C.rs dir");
        assert_eq!(sorted(json!({"explorer.sortOrder": "filesFirst", "explorer.sortOrderLexicographicOptions": "upper"})), "C.rs a.js a.ts a.txt b.rs dir");
        assert_eq!(sorted(json!({"explorer.sortOrder": "type"})), "dir a.js b.rs C.rs a.ts a.txt");
        assert_eq!(sorted(json!({"explorer.sortOrderReverse": true})), "C.rs b.rs a.txt a.ts a.js dir");
        assert!(sorted(json!({"explorer.sortOrder": "modified"})).ends_with("a.txt"));
        assert_eq!(sorted(json!({"explorer.fileNesting.enabled": true, "explorer.fileNesting.expand": false, "explorer.sortOrder": "foldersNestsFiles"})), "dir a.ts a.txt b.rs C.rs");
    }

    #[test]
    fn files_can_be_below_others() {
        let place = Place::new("nested", &["a.ts", "a.js", "a.js.map", "package.json", "yarn.lock"]);
        let mut explorer = Explorer::default();
        let settings = json!({"explorer.fileNesting.enabled": true});
        assert_eq!(show(&mut explorer, &place, settings.clone(), &[]), ["a.ts", "  a.js", "  a.js.map", "package.json", "  yarn.lock"]);
        explorer.turned.insert(place.0.join("a.ts"));
        assert_eq!(show(&mut explorer, &place, settings, &[]), ["a.ts", "package.json", "  yarn.lock"]);
        assert_eq!(explorer.nested_in(&place.0.join("a.js")), Some(place.0.join("a.ts")));
        explorer.list.choose(0);
        assert_eq!(explorer.chosen(false).len(), 1);
        assert_eq!(explorer.chosen(true).len(), 3, "what cannot be seen is meant as well");
    }

    #[test]
    fn large_folders_are_left_to_another_thread() {
        let place = Place::new("large", &["a", "dir/x"]);
        for n in 0..FEW {
            std::fs::write(place.0.join(format!("f{n}")), "").unwrap();
        }
        let mut explorer = Explorer::default();
        assert!(show(&mut explorer, &place, json!({}), &[]).is_empty());
        assert_eq!(std::mem::take(&mut explorer.wanted), [place.0.clone()]);
        explorer.reads(&place.0);
        let folder = Folder::read(&Files::Local, &place.0, &place.0, &[], &explorer.rules, None).unwrap();
        explorer.arrived(&place.0, folder);
        assert_eq!(show(&mut explorer, &place, json!({}), &[]).len(), FEW + 2);
        // What was read shows on while it is read again.
        explorer.forget(None);
        assert_eq!(show(&mut explorer, &place, json!({}), &[]).len(), FEW + 2);
        assert_eq!(explorer.wanted.len(), 1);
    }
}
