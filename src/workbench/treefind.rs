//! Finding rows of a tree: by typing while it has the keyboard, and with the box in its corner.
//! Also what stays at the top of a tree while it scrolls.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::field::{Field, Letters, Look};
use super::fuzzy;
use super::globs::Globs;
use super::past::Past;
use super::{App, Area, FieldId, Focus, Hit};
use crate::gfx::{Ink, Painter, Pointer, Rect};

/// What was found among all files.
#[derive(Debug, Default)]
pub struct Findings {
    /// The files that were found, and how many are in each folder.
    pub found: BTreeSet<PathBuf>,
    pub around: HashMap<PathBuf, usize>,
    /// There are more than are listed.
    limited: bool,
}

/// The box in the corner of a tree.
pub struct TreeFind {
    pub area: Area,
    pub open: bool,
    pub field: Field,
    /// Nothing but what was found is listed.
    pub filter: bool,
    /// The letters may be apart from each other.
    pub fuzzy: bool,
    past: Past,
    /// Every file there is, for the tree that does not know them all.
    files: Option<Arc<Vec<PathBuf>>>,
    pub findings: Findings,
    /// Folders closed by hand while only what was found is listed, and those that were found
    /// themselves and opened.
    pub closed: HashSet<PathBuf>,
    pub opened: HashSet<PathBuf>,
    /// Whether anything was found; not known while other threads look.
    some: Option<bool>,
    /// What was typed since a thread began to look does not count.
    round: u64,
}

/// More files than this are looked through on another thread.
const FEW: usize = 20_000;
/// No more files than this are listed, as in the original.
const MOST: usize = 512;

/// Looks through all files.
fn look(files: &[PathBuf], text: &str, fuzzy: bool) -> Findings {
    let mut out = Findings::default();
    for path in files {
        let Some(name) = path.file_name().map(|n| n.to_string_lossy()) else { continue };
        if marks(text, &name, fuzzy).is_none() {
            continue;
        }
        if out.found.len() == MOST {
            out.limited = true;
            break;
        }
        for folder in path.ancestors().skip(1) {
            *out.around.entry(folder.to_path_buf()).or_default() += 1;
        }
        out.found.insert(path.clone());
    }
    out
}

impl TreeFind {
    fn new(area: Area, filter: bool, fuzzy: bool) -> TreeFind {
        TreeFind { area, open: true, field: Field::default(), filter, fuzzy, past: Past::default(), files: None, findings: Findings::default(), closed: HashSet::new(), opened: HashSet::new(), some: None, round: 0 }
    }

    pub fn text(&self) -> &str {
        if self.open { self.field.text().trim() } else { "" }
    }

    /// Which characters of a label are what is looked for.
    pub fn marks(&self, label: &str) -> Option<Vec<usize>> {
        marks(self.text(), label, self.fuzzy)
    }

    /// Whether only what was found is listed.
    pub fn filters(&self) -> bool {
        self.filter && !self.text().is_empty()
    }

    /// The same once it is known what was found.
    pub fn has_filtered(&self) -> bool {
        self.filters() && self.some.is_some()
    }
}

fn marks(text: &str, label: &str, fuzzy: bool) -> Option<Vec<usize>> {
    if text.is_empty() {
        return None;
    }
    if fuzzy {
        return fuzzy::score(text, label).map(|(_, marks)| marks);
    }
    let (label, text): (Vec<char>, Vec<char>) = (label.to_lowercase().chars().collect(), text.to_lowercase().chars().collect());
    let at = label.windows(text.len()).position(|w| w == text)?;
    Some((at..at + text.len()).collect())
}

/// What was typed in a tree lately.
#[derive(Debug, Default)]
pub struct Typed {
    text: String,
    at: Option<Instant>,
    /// Letters go to rows because a command asked for that, where settings have it so.
    pub asked: bool,
}

/// How far down the rows begin while the box is open.
pub const ROOM: f32 = 30.0;

/// The trees with the box.
fn has_find(area: Area) -> bool {
    matches!(area, Area::Explorer | Area::Scm | Area::Search | Area::Problems | Area::Outline | Area::References)
}

impl App {
    /// The tree with the keyboard, if it is one.
    pub fn tree_in_focus(&self) -> Option<Area> {
        match self.focus {
            Focus::Explorer => Some(Area::Explorer),
            Focus::List(area) => Some(area),
            _ => None,
        }
    }

    pub fn can_find(&self) -> bool {
        self.tree_in_focus().is_some_and(has_find)
    }

    /// The open box of a tree.
    pub fn finding_in(&self, area: Area) -> Option<&TreeFind> {
        self.finds.get(&area).filter(|f| f.open)
    }

    /// The box that is typed in, or that of the tree with the keyboard.
    pub fn finding(&self) -> Option<&TreeFind> {
        match self.focus {
            Focus::Field(FieldId::Tree(area)) => self.finding_in(area),
            _ => self.finding_in(self.tree_in_focus()?),
        }
    }

    /// Whether a leaf with this label is left out because of what is looked for.
    pub fn filtered_out(&self, area: Area, label: &str) -> bool {
        self.finding_in(area).is_some_and(|f| f.filters() && f.marks(label).is_none())
    }

    /// Whether the arrow keys stop at a row: while something is looked for they go from one that
    /// was found to the next.
    pub fn stops_at(&self, area: Area, index: usize) -> bool {
        let Some(find) = self.finding_in(area).filter(|f| !f.text().is_empty() && f.some == Some(true)) else { return true };
        // Closed folders with something in them count as well.
        let holds = |path: &Path| find.findings.around.contains_key(path) && self.row_open(area, index) == Some(false);
        if area == Area::Explorer && self.explorer.rows.get(index).is_some_and(|n| holds(&n.path)) {
            return true;
        }
        self.row_label(area, index).is_some_and(|l| find.marks(l.rsplit('/').next().unwrap_or(&l)).is_some())
    }

    /// Letters typed in a tree go to the next row that begins with them, or has them in it.
    pub fn type_in_tree(&mut self, area: Area, text: &str) {
        let typing = |c: char| c.is_alphanumeric() || ";=,-./`[\\]'".contains(c);
        let by_itself = self.config.str("workbench.list.typeNavigationMode") != "trigger";
        if !text.chars().all(typing) || !(by_itself || self.typed_row.asked) {
            return;
        }
        let now = Instant::now();
        let going_on = self.typed_row.at.is_some_and(|at| now.duration_since(at) < Duration::from_millis(800));
        if !going_on {
            self.typed_row.text.clear();
        }
        self.typed_row.text.push_str(text);
        self.typed_row.at = Some(now);
        let word = self.typed_row.text.to_lowercase();
        let count = self.row_count(area);
        let from = self.list(area).and_then(|l| l.focus).unwrap_or(0);
        let first = from + usize::from(!going_on);
        let found = (0..count).map(|i| (first + i) % count).find(|i| {
            let Some(label) = self.row_label(area, *i).map(|l| l.to_lowercase()) else { return false };
            label.starts_with(&word) || word.chars().count() > 1 && label.contains(&word)
        });
        if let Some(at) = found {
            self.focus_row(area, at, false);
        }
    }

    /// Commands of the box. False when `id` is not one.
    pub fn tree_find_command(&mut self, id: &str) -> bool {
        let area = match self.focus {
            Focus::Field(FieldId::Tree(area)) => Some(area),
            _ => self.tree_in_focus(),
        };
        match id {
            "list.find" => {
                if let Some(area) = area.filter(|a| has_find(*a)) {
                    self.open_tree_find(area);
                }
            }
            "list.closeFind" => area.into_iter().for_each(|a| self.close_tree_find(a)),
            "list.toggleFindMode" | "list.toggleFilterOnType" | "list.toggleFindMatchType" => {
                let Some(area) = area.filter(|a| has_find(*a)) else { return true };
                let find = self.tree_find(area);
                if id.ends_with("Type") && !id.contains("Filter") { find.fuzzy ^= true } else { find.filter ^= true }
                find.closed.clear();
                find.opened.clear();
                if find.open {
                    self.tree_find_changed(area);
                }
            }
            "tree.toggleStickyScroll" => {
                let on = !self.config.bool("workbench.tree.enableStickyScroll");
                self.write_setting("workbench.tree.enableStickyScroll", serde_json::json!(on));
            }
            _ => return false,
        }
        true
    }

    /// The box of a tree, which keeps its buttons as they were left.
    fn tree_find(&mut self, area: Area) -> &mut TreeFind {
        let filter = self.config.str("workbench.list.defaultFindMode") == "filter";
        let fuzzy = self.config.str("workbench.list.defaultFindMatchType") != "contiguous";
        self.finds.entry(area).or_insert_with(|| TreeFind { open: false, ..TreeFind::new(area, filter, fuzzy) })
    }

    fn open_tree_find(&mut self, area: Area) {
        let find = self.tree_find(area);
        let fresh = !std::mem::replace(&mut find.open, true);
        // What was looked for last is there again.
        find.field.select_all();
        let text = find.text().to_string();
        find.past.add(&text);
        self.focus = Focus::Field(FieldId::Tree(area));
        if fresh {
            self.list_mut(area).pad = ROOM;
            if area == Area::Explorer {
                self.read_every_file();
            }
            self.tree_find_changed(area);
        }
    }

    pub fn close_tree_find(&mut self, area: Area) {
        let Some(find) = self.finds.get_mut(&area).filter(|f| f.open) else { return };
        let filtered = find.filters();
        let text = find.text().to_string();
        find.past.add(&text);
        find.open = false;
        find.round += 1;
        (find.files, find.findings) = (None, Findings::default());
        find.closed.clear();
        find.opened.clear();
        self.list_mut(area).pad = 0.0;
        if self.focus == Focus::Field(FieldId::Tree(area)) {
            self.focus = Self::focus_of(area);
        }
        // The file that was found is still in sight in the whole tree.
        let path = self.explorer.focused().filter(|_| filtered && area == Area::Explorer).map(|n| n.path.clone());
        self.tree_changed(area);
        if let Some(path) = path {
            self.show_in_explorer(&path, false);
        }
    }

    /// Lists the rows of a tree again.
    fn tree_changed(&mut self, area: Area) {
        self.keep_rows(area, |app| match area {
            Area::Explorer => app.refresh_explorer(),
            Area::Scm => app.scm_changed(),
            Area::Search => app.search_rows(),
            Area::Problems => app.problems_changed(),
            Area::Outline => app.outline_rows(),
            _ => {}
        });
    }

    /// Finds out what files there are, but for those the settings leave out.
    fn read_every_file(&mut self) {
        let folders = self.folders.clone();
        if self.files.is_remote() {
            // What the box to open files knows has to do.
            let known = self.index.files.clone();
            if let (Some(files), Some(find)) = (known, self.finds.get_mut(&Area::Explorer)) {
                find.files = Some(Arc::new(files.iter().filter_map(|(at, name)| Some(folders.get(*at)?.join(name))).collect()));
            }
            return;
        }
        let exclude = Globs::new([self.config.get("files.exclude"), self.config.get("search.exclude")]);
        let ignored = self.config.bool("explorer.excludeGitIgnore");
        self.spawn(
            move || {
                let mut out: Vec<PathBuf> = Vec::new();
                for folder in &folders {
                    let (root, skip) = (folder.clone(), exclude.clone());
                    let mut walk = ignore::WalkBuilder::new(folder);
                    walk.standard_filters(false).git_ignore(ignored).require_git(false);
                    let walk = walk.filter_entry(move |e| e.path().strip_prefix(&root).is_ok_and(|rest| rest.as_os_str().is_empty() || !skip.matches_in(&root, rest))).build();
                    out.extend(walk.flatten().skip(1).take(500_000).map(|e| e.into_path()));
                }
                out
            },
            |app, files| {
                if let Some(find) = app.finds.get_mut(&Area::Explorer).filter(|f| f.open) {
                    find.files = Some(Arc::new(files));
                    if !find.text().is_empty() {
                        app.tree_find_changed(Area::Explorer);
                    }
                }
            },
        );
    }

    /// Something else is looked for.
    pub fn tree_find_changed(&mut self, area: Area) {
        let Some(find) = self.finds.get_mut(&area) else { return };
        find.some = None;
        find.round += 1;
        if area != Area::Explorer {
            return self.tree_find_done(area);
        }
        find.closed.clear();
        find.opened.clear();
        find.findings = Findings::default();
        let (round, text, fuzzy) = (find.round, find.text().to_string(), find.fuzzy);
        match find.files.clone() {
            _ if text.is_empty() => self.tree_find_done(area),
            Some(files) if files.len() < FEW => {
                find.findings = look(&files, &text, fuzzy);
                self.tree_find_done(area);
            }
            Some(files) => self.spawn(
                move || look(&files, &text, fuzzy),
                move |app, findings| {
                    if let Some(find) = app.finds.get_mut(&area).filter(|f| f.round == round && f.open) {
                        find.findings = findings;
                        app.tree_find_done(area);
                    }
                },
            ),
            // They are read at the moment.
            None => {}
        }
    }

    /// What was looked for is known: shows it, and goes to the first from here on.
    fn tree_find_done(&mut self, area: Area) {
        let found = |f: &TreeFind| !f.findings.found.is_empty();
        self.finds.entry(area).and_modify(|f| f.some = Some(found(f)));
        self.tree_changed(area);
        let count = self.row_count(area);
        let Some(find) = self.finds.get(&area).filter(|f| !f.text().is_empty()) else { return };
        let some = if area == Area::Explorer { found(find) } else { (0..count).any(|i| self.row_label(area, i).is_some_and(|l| find.marks(&l).is_some())) };
        self.finds.entry(area).and_modify(|f| f.some = Some(some));
        if count == 0 || !some {
            return;
        }
        let from = self.list(area).and_then(|l| l.focus).unwrap_or(0);
        if let Some(at) = (0..count).map(|i| (from + i) % count).find(|i| self.stops_at(area, *i)) {
            self.focus_row(area, at, true);
        }
    }

    /// Enter or an arrow in the box goes to the tree, or through what was typed before.
    pub fn tree_find_key(&mut self, area: Area, key: crate::term::input::Key) -> bool {
        use crate::term::input::Key;
        let Some(find) = self.finds.get_mut(&area) else { return false };
        let text = find.field.text().to_string();
        let next = match key {
            Key::Escape => {
                self.close_tree_find(area);
                return true;
            }
            Key::Up => find.past.back(&text),
            Key::Down if !find.past.is_last(&text) => find.past.forward(&text),
            Key::Enter | Key::Down => {
                find.past.add(&text);
                self.focus = Self::focus_of(area);
                return true;
            }
            _ => return false,
        };
        if let Some(text) = next {
            find.field.set(&text);
            self.tree_find_changed(area);
        }
        true
    }

    pub fn paint_tree_find(&mut self, p: &mut Painter<Hit>, area: Area, rect: Rect) {
        let Some(mut find) = self.finds.remove(&area) else { return };
        if find.open {
            let theme = self.theme.clone();
            let place = Rect::new((rect.right() - 218.0).max(rect.x), rect.y, 208.0f32.min(rect.w), 31.0);
            p.shadow(place.inset(-2.0, -2.0), 2.0, 8.0, 0.0, theme.color("listFilterWidget.shadow"));
            p.fill(place, theme.color("editorWidget.background"));
            p.border(place, 0.0, p.hairline(), theme.color("widget.border"));
            p.region(place, Hit::Nothing, Pointer::Default);
            let input = Rect::new(place.x + 4.0, place.y + 4.0, place.w - 32.0, 23.0);
            let focused = self.focus == Focus::Field(FieldId::Tree(area));
            let look = Look { placeholder: if find.filter { "Type to filter" } else { "Type to search" }, focused, size: 13.0, invalid: false, right: 46.0, letters: Letters::Own };
            find.field.paint_in(p, input, 5.0, &theme, look, Hit::Field(FieldId::Tree(area)));
            self.paint_toggle(p, Rect::new(input.right() - 44.0, place.y + 6.0, 20.0, 20.0), "list-filter", "Filter", find.filter, "list.toggleFindMode");
            self.paint_toggle(p, Rect::new(input.right() - 22.0, place.y + 6.0, 20.0, 20.0), "search-fuzzy", "Fuzzy Match", find.fuzzy, "list.toggleFindMatchType");
            self.paint_action(p, Rect::new(place.right() - 24.0, place.y + 5.5, 20.0, 20.0), "close", theme.color("icon.foreground"), "Close", Hit::command("list.closeFind"));
            let said = match find.some {
                _ if find.text().is_empty() => None,
                Some(false) => Some("No results found."),
                _ if find.findings.limited => Some("The result set only contains a subset of all matches. Be more specific in your search to narrow down the results."),
                _ => None,
            };
            if let Some(said) = said {
                p.border(input, 4.0, p.hairline(), theme.color("inputValidation.warningBorder"));
                // The words only show while the box is typed in.
                if focused {
                    self.paint_said_below(p, input, said, "warning");
                }
            }
        }
        self.finds.insert(area, find);
    }

    /// What there is to say about a field, in a box below it.
    pub fn paint_said_below(&self, p: &mut Painter<Hit>, field: Rect, text: &str, severity: &str) {
        let (ground, edge) = match severity {
            "warning" => ("inputValidation.warningBackground", "inputValidation.warningBorder"),
            "info" => ("inputValidation.infoBackground", "inputValidation.infoBorder"),
            _ => ("inputValidation.errorBackground", "inputValidation.errorBorder"),
        };
        let words = match severity {
            "warning" => "inputValidation.warningForeground",
            "info" => "inputValidation.infoForeground",
            _ => "inputValidation.errorForeground",
        };
        let ink = Ink::new(12.0, self.theme.get(words).unwrap_or(self.color("foreground")));
        let lines = super::popups::wrap(p, text, ink, field.w - 11.6);
        let place = Rect::new(field.x, field.bottom() - 1.0, field.w, lines.len() as f32 * 17.0 + 11.6);
        p.fill(place, self.color(ground));
        p.border(place, 0.0, p.hairline(), self.color(edge));
        p.region(place, Hit::Nothing, Pointer::Default);
        for (row, line) in lines.iter().enumerate() {
            p.text(Rect::new(place.x + 5.8, place.y + 5.8 + row as f32 * 17.0, place.w, 17.0), line, ink);
        }
    }

    /// The rows that stay at the top of a tree, and how far down.
    pub fn sticky_rows(&self, area: Area) -> Vec<(usize, f32)> {
        let most = self.sticky_most(area);
        if most == 0 || area == Area::Explorer && self.explorer.naming.is_some() {
            return Vec::new();
        }
        self.list(area).map(|l| l.sticky(most, &|index| self.row_depth(area, index))).unwrap_or_default()
    }

    /// A row at the top was pressed: goes to where it belongs.
    pub fn press_sticky(&mut self, area: Area, index: usize) {
        let above = self.row_depth(area, index).0.min(self.sticky_most(area)) as f32;
        let list = self.list_mut(area);
        let (top, height) = list.span(index);
        list.scroll = (top - above * height).max(0.0);
        list.choose(index);
        list.stuck = None;
        self.focus = Self::focus_of(area);
    }
}

/// Whether a path is inside of one of some folders.
pub fn within(path: &Path, folders: &HashSet<PathBuf>) -> bool {
    path.ancestors().skip(1).any(|f| folders.contains(f))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_found_loosely_or_not() {
        assert_eq!(marks("file1", "file01.txt", true), Some(vec![0, 1, 2, 3, 5]));
        assert_eq!(marks("file1", "file01.txt", false), None);
        assert_eq!(marks("ILE0", "file01.txt", false), Some(vec![1, 2, 3, 4]));
        assert_eq!(marks("", "file01.txt", true), None);
    }

    #[test]
    fn folders_count_what_was_found_in_them() {
        let files = ["/a/x/one.txt", "/a/x/y/one.md", "/a/two.txt"].map(PathBuf::from).to_vec();
        let found = look(&files, "one", true);
        assert_eq!(found.found.len(), 2);
        assert_eq!((found.around[Path::new("/a/x")], found.around[Path::new("/a/x/y")]), (2, 1));
        assert!(!found.around.contains_key(Path::new("/b")) && !found.limited);
        let many: Vec<PathBuf> = (0..MOST + 5).map(|n| PathBuf::from(format!("/a/{n}.txt"))).collect();
        assert!(look(&many, "txt", false).limited);
    }
}
