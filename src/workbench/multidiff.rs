//! All changed files of something below one another, each a comparison of its own below its name:
//! what git has changed, a commit, a stash, or two states of a repository.

use std::path::{Path, PathBuf};

use super::diff::{Deed, DiffView};
use super::documents::Show;
use super::groups::{Content, GroupId};
use super::list::{Bar, BarState, scrollbar};
use super::sides::Look;
use super::{App, Area, Focus, Hit, code, paint_file_icon};
use crate::editor::DocumentId;
use crate::editor::view::{Reveal, View};
use crate::git::{Change, Group, Status, Version};
use crate::gfx::{Ink, Painter, Pointer, Rect, icons::codicon};
use crate::text::diff::Hunk;
use crate::text::{Position, Selection, Selections};

/// What a tab with changed files is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A list of changes of a repository, which goes on changing.
    Group { root: PathBuf, group: Group },
    /// Two states of a repository, by a name that tells them from others.
    States { root: PathBuf, name: String },
    /// What was put aside, by its commit.
    Stash { root: PathBuf, commit: String },
}

impl Source {
    pub fn root(&self) -> &Path {
        match self {
            Source::Group { root, .. } | Source::States { root, .. } | Source::Stash { root, .. } => root,
        }
    }
}

/// One of the files.
pub struct FileDiff {
    /// The versions that are compared; none where it was not there.
    pub old: Option<Version>,
    pub new: Option<Version>,
    pub path: PathBuf,
    /// Its name before.
    pub from: Option<PathBuf>,
    pub collapsed: bool,
    /// What differs, once both versions were read.
    pub diff: Option<DiffView>,
    asked: bool,
    /// Neither version can be shown as text.
    pub unreadable: bool,
    /// The height below its head, and whether that is more than a guess.
    height: f32,
    measured: bool,
}

pub struct MultiDiff {
    id: u32,
    pub label: String,
    pub source: Source,
    pub files: Vec<FileDiff>,
    /// The file with the keyboard.
    pub active: Option<usize>,
    pub scroll: f32,
    scroll_x: f32,
    /// The height of the part that shows.
    seen: f32,
    /// The files are not known yet.
    pub loading: bool,
    /// Goes to a change once its file was measured: which file, and whether to the last change.
    wanted: Option<(usize, bool)>,
    /// What the heights were measured for.
    measured_for: String,
}

/// The room above the head of a file, and that together with the head.
const ABOVE: f32 = 8.0;
const HEAD: f32 = 40.0;
/// As high as a file is taken to be until it is known.
const GUESS: f32 = 500.0;
/// The room to the right of the texts.
const EDGE: f32 = 18.0;

impl FileDiff {
    pub fn new(old: Option<Version>, new: Option<Version>) -> FileDiff {
        let of = |version: &Option<Version>| version.as_ref().map(|v| match v { Version::File(path) | Version::At(_, path) => path.clone() });
        let (before, now) = (of(&old), of(&new));
        let from = before.clone().filter(|b| now.as_ref().is_some_and(|n| n != b));
        FileDiff { path: now.or(before).unwrap_or_default(), old, new, from, collapsed: false, diff: None, asked: false, unreadable: false, height: GUESS, measured: false }
    }

    /// The letter for what happened to it.
    fn sign(&self) -> &'static str {
        if self.new.is_none() {
            "D"
        } else if self.old.is_none() {
            "A"
        } else if self.from.is_some() {
            "R"
        } else {
            ""
        }
    }

    fn whole(&self) -> f32 {
        if self.unreadable { 0.0 } else { HEAD + if self.collapsed { 0.0 } else { self.height } }
    }
}

impl MultiDiff {
    pub fn new(id: u32, label: String, source: Source, files: Vec<FileDiff>) -> MultiDiff {
        MultiDiff { id, label, source, files, active: None, scroll: 0.0, scroll_x: 0.0, seen: 0.0, loading: false, wanted: Some((0, false)), measured_for: String::new() }
    }

    pub fn title(&self) -> String {
        if self.loading {
            return self.label.clone();
        }
        let count = self.files.len();
        format!("{} ({count} file{})", self.label, if count == 1 { "" } else { "s" })
    }

    pub fn diff_mut(&mut self, file: usize) -> Option<&mut DiffView> {
        self.files.get_mut(file)?.diff.as_mut()
    }

    /// The file with the keyboard.
    pub fn current(&self) -> Option<(usize, &DiffView)> {
        let at = self.active?;
        Some((at, self.files.get(at)?.diff.as_ref()?))
    }

    pub fn side(&self) -> Option<&View> {
        self.current().map(|(_, diff)| diff.side())
    }

    pub fn side_mut(&mut self) -> Option<&mut View> {
        self.diff_mut(self.active?).map(DiffView::side_mut)
    }

    pub fn diffs(&mut self) -> impl Iterator<Item = &mut DiffView> {
        self.files.iter_mut().filter_map(|f| f.diff.as_mut())
    }

    pub fn documents(&self) -> Vec<DocumentId> {
        self.files.iter().filter_map(|f| f.diff.as_ref()).flat_map(|d| [d.view.document, d.original]).collect()
    }

    pub fn all_collapsed(&self) -> bool {
        self.files.iter().all(|f| f.collapsed)
    }

    fn total(&self) -> f32 {
        self.files.iter().map(FileDiff::whole).sum()
    }

    fn top_of(&self, file: usize) -> f32 {
        self.files[..file.min(self.files.len())].iter().map(FileDiff::whole).sum()
    }

    fn most(&self) -> f32 {
        (self.total() - self.seen).max(0.0)
    }

    pub fn scroll_by(&mut self, by: f32) {
        self.scroll = (self.scroll + by).clamp(0.0, self.most());
    }

    pub fn bar(&self) -> Bar {
        Bar { content: self.total(), scroll: self.scroll, width: 10.0 }
    }

    fn sideways(&mut self, by: f32) {
        let most = self.diffs().map(|d| code::max_scroll_x(&d.view)).fold(0.0, f32::max);
        self.scroll_x = (self.scroll_x + by).clamp(0.0, most);
    }

    /// Keeps what shows in its place when a file above it became higher or lower.
    fn set_height(&mut self, file: usize, height: f32) {
        let Some(one) = self.files.get(file) else { return };
        let (before, top) = (one.whole(), self.top_of(file));
        let one = &mut self.files[file];
        (one.height, one.measured) = (height, true);
        let more = one.whole() - before;
        if top + before <= self.scroll {
            self.scroll = (self.scroll + more).max(0.0);
        }
    }
}

/// Files by folders, those in a folder before those in folders below it, as VS Code sorts them.
pub fn compare_paths(a: &Path, b: &Path) -> std::cmp::Ordering {
    let parts = |p: &Path| -> Vec<String> { p.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect() };
    let (a, b) = (parts(a), parts(b));
    for at in 0.. {
        let (last_a, last_b) = (at + 1 >= a.len(), at + 1 >= b.len());
        match (last_a, last_b) {
            (true, false) => return std::cmp::Ordering::Less,
            (false, true) => return std::cmp::Ordering::Greater,
            _ => {}
        }
        let order = match (a.get(at), b.get(at)) {
            (Some(x), Some(y)) => super::explorer::compare_names(x, y),
            _ => std::cmp::Ordering::Equal,
        };
        if last_a || order.is_ne() {
            return order;
        }
    }
    std::cmp::Ordering::Equal
}

/// Both versions of a file that a change of the working tree or of what is staged compares.
pub fn versions_of(change: &Change) -> (Option<Version>, Option<Version>) {
    let at = |name: &str, path: &Path| Some(Version::At(name.into(), path.to_path_buf()));
    let before = change.from.as_deref().unwrap_or(&change.path);
    let file = Some(Version::File(change.path.clone()));
    match (change.group, change.status) {
        (Group::Index, Status::Added | Status::Copied) => (None, at("", &change.path)),
        (_, Status::Deleted) => (at("HEAD", &change.path), None),
        (Group::Index, _) => (at("HEAD", before), at("", &change.path)),
        // Compared with what is staged, which is what was committed where nothing is.
        (Group::Working, Status::Modified) => (at("", &change.path), file),
        (Group::Working, Status::Renamed | Status::TypeChanged) => (at("HEAD", before), file),
        (Group::Merge, Status::Conflict("Deleted By Us")) => (at(":1", &change.path), at(":3", &change.path)),
        (Group::Merge, Status::Conflict("Deleted By Them")) => (at(":1", &change.path), at(":2", &change.path)),
        _ => (None, file),
    }
}

/// The same for what is different between two commits.
pub fn versions_between(change: &Change, old: Option<&str>, new: &str) -> (Option<Version>, Option<Version>) {
    let before = change.from.clone().filter(|_| change.status == Status::Renamed).unwrap_or_else(|| change.path.clone());
    let left = old.map(|old| Version::At(old.into(), before)).filter(|_| !matches!(change.status, Status::Added | Status::Copied));
    let right = (change.status != Status::Deleted).then(|| Version::At(new.into(), change.path.clone()));
    (left, right)
}

/// The change of a file after a line or before it. Lines that are only gone take none themselves.
fn change_from(hunks: &[Hunk], line: usize, forward: bool) -> Option<usize> {
    if forward {
        return hunks.iter().position(|h| h.new.start > line);
    }
    hunks.iter().rposition(|h| h.new.start < line).filter(|_| hunks.iter().any(|h| h.new.end <= line))
}

impl App {
    /// Which file has the keyboard in a tab with several.
    pub fn current_file(&self, group: GroupId) -> Option<usize> {
        match &self.groups.iter().find(|g| g.id == group)?.tab()?.content {
            // While it is painted the tab is empty: the painter tells it itself.
            Content::Multi(multi) => multi.active,
            _ => self.painted_file,
        }
    }

    pub fn multi(&self) -> Option<&MultiDiff> {
        match &self.group().tab()?.content {
            Content::Multi(multi) => Some(multi),
            _ => None,
        }
    }

    pub fn multi_mut(&mut self) -> Option<&mut MultiDiff> {
        match &mut self.group_mut().tab_mut()?.content {
            Content::Multi(multi) => Some(multi),
            _ => None,
        }
    }

    fn multi_by_id(&mut self, id: u32) -> Option<&mut MultiDiff> {
        self.groups.iter_mut().flat_map(|g| &mut g.tabs).find_map(|t| match &mut t.content {
            Content::Multi(multi) if multi.id == id => Some(&mut **multi),
            _ => None,
        })
    }

    /// Opens a tab with changed files, or goes to the one there is about the same.
    pub fn open_multi(&mut self, label: String, source: Source, files: Vec<FileDiff>, show: &Show) {
        let open = self.group().tabs.iter().position(|t| matches!(&t.content, Content::Multi(m) if m.source == source));
        if let Some(index) = open {
            self.group_mut().activate(index);
            if !show.preview && let Some(tab) = self.group_mut().tab_mut() {
                tab.preview = false;
            }
            if !show.keep_focus {
                self.focus_editor();
            }
            return;
        }
        let multi = MultiDiff::new(self.next_id(), label, source, files);
        self.open_content(Content::Multi(Box::new(multi)), show);
    }

    /// Opens all changes of a list of a repository.
    pub fn view_group(&mut self, repository: usize, group: Group) {
        let files = self.files_of(repository, group);
        if files.is_empty() {
            let what = match group {
                Group::Index => "staged changes",
                Group::Untracked => "untracked changes",
                _ => "changes",
            };
            self.notify_from("Git", "info", &format!("The repository does not have any {what}."), Vec::new());
            return;
        }
        let root = self.scm.repositories[repository].root.clone();
        let show = Show { preview: true, ..Show::default() };
        self.open_multi(format!("Git: {}", group.title()), Source::Group { root, group }, files, &show);
    }

    fn files_of(&self, repository: usize, group: Group) -> Vec<FileDiff> {
        let Some(repository) = self.scm.repositories.get(repository) else { return Vec::new() };
        let mixed = self.config.str("git.untrackedChanges") == "mixed";
        let all = &repository.state.changes;
        let mut changes: Vec<&Change> = all.iter().filter(|c| c.group == group || mixed && group == Group::Working && c.group == Group::Untracked).collect();
        changes.sort_by(|a, b| compare_paths(&a.path, &b.path));
        changes.into_iter().map(|c| versions_of(c)).map(|(old, new)| FileDiff::new(old, new)).collect()
    }

    /// Git was asked again: lists of changes that show are brought up to date.
    pub fn refresh_multis(&mut self) {
        let sources: Vec<(u32, Source)> = self.groups.iter().flat_map(|g| &g.tabs).filter_map(|t| match &t.content { Content::Multi(m) => Some((m.id, m.source.clone())), _ => None }).collect();
        for (id, source) in sources {
            let Source::Group { root, group } = source else { continue };
            let Some(repository) = self.scm.repositories.iter().position(|r| r.root == root) else { continue };
            let fresh = self.files_of(repository, group);
            let Some(multi) = self.multi_by_id(id) else { continue };
            let same = |a: &FileDiff, b: &FileDiff| a.old == b.old && a.new == b.new;
            let mut before = std::mem::take(&mut multi.files);
            let active = multi.active.and_then(|at| before.get(at)).map(|f| (f.old.clone(), f.new.clone()));
            for one in fresh {
                match before.iter().position(|f| same(f, &one)) {
                    Some(at) => multi.files.push(before.remove(at)),
                    None => multi.files.push(one),
                }
            }
            multi.active = active.and_then(|(old, new)| multi.files.iter().position(|f| f.old == old && f.new == new));
            if multi.active.is_none() && !multi.files.is_empty() {
                multi.wanted = Some((0, false));
            }
            multi.scroll_by(0.0);
            let gone: Vec<DocumentId> = before.iter().filter_map(|f| f.diff.as_ref()).flat_map(|d| [d.view.document, d.original]).collect();
            gone.into_iter().for_each(|id| self.let_go(id));
        }
    }

    /// One tab less shows a document.
    fn let_go(&mut self, id: DocumentId) {
        if let Some(document) = self.documents.get_mut(&id) {
            document.viewers = document.viewers.saturating_sub(1);
        }
        self.release_document(id);
    }

    /// Reads both versions of some files, each once it is needed.
    fn read_files(&mut self, id: u32, root: PathBuf, wanted: Vec<(Option<Version>, Option<Version>)>) {
        let git = self.git_at(&root);
        let files = self.files.clone();
        self.spawn(
            move || {
                let read = |version: &Option<Version>| match version {
                    // Files are read into the documents they have.
                    Some(Version::File(path)) => files.read(path).ok(),
                    Some(at) => git.version(at),
                    None => Some(Vec::new()),
                };
                // Several at once: each takes a program of its own.
                let next = std::sync::atomic::AtomicUsize::new(0);
                let out = std::sync::Mutex::new(Vec::new());
                std::thread::scope(|scope| {
                    for _ in 0..wanted.len().min(6) {
                        scope.spawn(|| {
                            while let Some((old, new)) = wanted.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                                let found = (old.clone(), new.clone(), read(old), read(new));
                                if let Ok(mut out) = out.lock() {
                                    out.push(found);
                                }
                            }
                        });
                    }
                });
                out.into_inner().unwrap_or_default()
            },
            move |app, found| {
                for (old, new, before, now) in found {
                    app.file_read(id, &root, (old, new), before.unwrap_or_default(), now.unwrap_or_default());
                }
            },
        );
    }

    fn file_read(&mut self, id: u32, root: &Path, versions: (Option<Version>, Option<Version>), before: Vec<u8>, now: Vec<u8>) {
        let wanted = |f: &FileDiff| f.diff.is_none() && f.old == versions.0 && f.new == versions.1;
        let Some(file) = self.multi_by_id(id).and_then(|m| m.files.iter_mut().find(|f| wanted(f))) else { return };
        if crate::text::encoding::is_binary(&before) || crate::text::encoding::is_binary(&now) {
            file.unreadable = true;
            return;
        }
        let stages = matches!((&versions.0, &versions.1), (Some(Version::At(name, _)), Some(Version::File(_))) if name.is_empty());
        let old = self.document_of(root, &versions.0, &before);
        let new = self.document_of(root, &versions.1, &now);
        for id in [old, new] {
            if let Some(document) = self.documents.get_mut(&id) {
                document.viewers += 1;
            }
        }
        let mut diff = DiffView::new(String::new(), old, new);
        (diff.stages, diff.hides) = (stages, true);
        diff.stay();
        match self.multi_by_id(id).and_then(|m| m.files.iter_mut().find(|f| wanted(f))) {
            Some(file) => file.diff = Some(diff),
            None => [old, new].into_iter().for_each(|id| self.let_go(id)),
        }
    }

    // Commands and the mouse.

    /// Goes to the next change or the one before, in the next file or the one before if need be.
    pub fn go_to_file_change(&mut self, forward: bool) {
        let group = self.active_group;
        let Some(multi) = self.multi_mut() else { return };
        let count = multi.files.len();
        if count == 0 {
            return;
        }
        let Some(at) = multi.active else {
            multi.wanted = Some((0, false));
            return;
        };
        multi.files[at].collapsed = false;
        let next = multi.diff_mut(at).map(|d| (d.view.document, d.view.head(), d.hunks()));
        if let Some((id, head, hunks)) = next
            && let Some(document) = self.documents.remove(&id)
        {
            let line = document.buffer.line_of(head.min(document.buffer.len()));
            let change = change_from(&hunks, line, forward);
            if let (Some(change), Some(diff)) = (change, self.comparison(group, at)) {
                diff.go_to(change, &document);
            }
            self.documents.insert(id, document);
            if change.is_some() {
                return self.focus_editor();
            }
        }
        let Some(multi) = self.multi_mut() else { return };
        let next = if forward { (at + 1) % count } else { (at + count - 1) % count };
        multi.files[next].collapsed = false;
        multi.wanted = Some((next, !forward));
        self.focus_editor();
    }

    /// Commands of tabs with several files. False when `id` is not one.
    pub fn multi_command(&mut self, id: &str) -> bool {
        let Some(multi) = self.multi_mut() else { return false };
        match id {
            "multiDiffEditor.goToNextChange" | "workbench.action.compareEditor.nextChange" => self.go_to_file_change(true),
            "multiDiffEditor.goToPreviousChange" | "workbench.action.compareEditor.previousChange" => self.go_to_file_change(false),
            "multiDiffEditor.collapseAll" | "multiDiffEditor.expandAll" => {
                let collapse = id.ends_with("collapseAll");
                multi.files.iter_mut().for_each(|f| f.collapsed = collapse);
                multi.scroll_by(0.0);
            }
            "multiDiffEditor.goToFile" => {
                if let Some(at) = multi.active {
                    self.open_file_of(at);
                }
            }
            _ => return false,
        }
        true
    }

    /// Opens a file of the active tab by itself, where the cursor is in it.
    fn open_file_of(&mut self, at: usize) {
        let Some(multi) = self.multi() else { return };
        let Some(file) = multi.files.get(at) else { return };
        let (version, path) = (file.new.clone().or(file.old.clone()), file.path.clone());
        let place = file.diff.as_ref().and_then(|d| Some((d.view.head(), self.documents.get(&d.view.document)?))).map(|(head, d)| d.buffer.position(head.min(d.buffer.len()))).map(|p| (p.line, p.column));
        let grouped = matches!(multi.source, Source::Group { .. });
        let root = multi.source.root().to_path_buf();
        let show = Show { at: place, ..Show::default() };
        match version {
            Some(Version::At(name, own)) if !grouped => {
                let title = format!("{} ({})", super::editors::file_name(&own), name.chars().take(self.hash_length()).collect::<String>());
                self.open_versions(&root, title, None, Some(Version::At(name, own)), show);
            }
            _ => self.open(&path, show),
        }
    }

    pub fn press_file(&mut self, group: GroupId, file: usize, deed: Deed) {
        self.activate_group(group);
        let Some(multi) = self.multi_mut() else { return };
        match deed {
            Deed::Collapse => {
                if let Some(one) = multi.files.get_mut(file) {
                    one.collapsed = !one.collapsed;
                }
                multi.scroll_by(0.0);
            }
            Deed::OpenFile => self.open_file_of(file),
            Deed::StageFile => {
                let (Source::Group { root, group }, Some(one)) = (&multi.source, multi.files.get(file)) else { return };
                let (root, group, path) = (root.clone(), *group, one.path.clone());
                let Some(at) = self.scm.repositories.iter().position(|r| r.root == root) else { return };
                let changes: Vec<Change> = self.scm.repositories[at].state.changes.iter().filter(|c| c.path == path && (c.group == Group::Index) == (group == Group::Index)).cloned().collect();
                if group == Group::Index { self.unstage(at, &changes) } else { self.stage(at, &changes) }
            }
            _ => {}
        }
    }

    /// Scrolls a tab with several files. False when a group shows something else.
    pub fn scroll_multi(&mut self, group: GroupId, dx: f32, dy: f32) -> bool {
        let speed = self.config.number("editor.mouseWheelScrollSensitivity") as f32;
        let Some(Content::Multi(multi)) = self.group_by_id(group).and_then(|g| g.tab_mut()).map(|t| &mut t.content) else { return false };
        multi.scroll_by(dy * speed);
        if dx != 0.0 {
            multi.sideways(dx * speed);
        }
        true
    }

    /// The part of a group in which text is selected by dragging: beyond it the view scrolls along.
    pub fn seen_in(&self, group: GroupId, all: Rect) -> Rect {
        let Some(own) = self.groups.iter().find(|g| g.id == group) else { return all };
        match own.tab().map(|t| &t.content) {
            Some(Content::Multi(multi)) => Rect::new(own.rect.x, own.rect.bottom() - multi.seen + HEAD, own.rect.w, multi.seen - HEAD),
            _ => all,
        }
    }

    // Painting.

    /// What the heights of files depend on besides the files.
    fn measure_key(&self, width: f32) -> String {
        let mut key = format!("{width}");
        for name in ["editor.fontSize", "editor.lineHeight", "editor.padding.top", "editor.padding.bottom", "editor.wordWrap", "diffEditor.wordWrap", "diffEditor.renderSideBySide", "diffEditor.useInlineViewWhenSpaceIsLimited", "diffEditor.renderSideBySideInlineBreakpoint", "diffEditor.ignoreTrimWhitespace"] {
            key.push_str(&format!(" {}", self.config.get(name)));
        }
        key
    }

    pub fn paint_multi(&mut self, p: &mut Painter<Hit>, group: GroupId, body: Rect, multi: &mut MultiDiff) {
        let theme = self.theme.clone();
        p.fill(body, theme.color("multiDiffEditor.background"));
        p.region(body, Hit::Scroll(Area::Editor(group)), Pointer::Default);
        multi.seen = body.h;
        self.painted_file = multi.active;
        let width = (body.w - EDGE).max(100.0);
        let key = self.measure_key(width);
        if multi.measured_for != key {
            multi.measured_for = key;
            multi.files.iter_mut().for_each(|f| f.measured = false);
        }
        self.measure_files(p, group, width, multi);
        self.follow_in_multi(multi);
        multi.scroll_by(0.0);

        if multi.files.is_empty() || multi.loading {
            let says = if multi.loading { "Loading..." } else { "No Changed Files" };
            p.text_center(body, says, Ink::new(13.0, theme.color("foreground")));
        }
        p.clipped(body, |p| {
            let mut start = 0.0;
            for at in 0..multi.files.len() {
                let whole = multi.files[at].whole();
                let from = start;
                start += whole;
                if whole <= 0.0 || from + whole <= multi.scroll || from >= multi.scroll + body.h {
                    continue;
                }
                // A file higher than the view scrolls inside of it.
                let height = whole.min(body.h);
                let inside = (multi.scroll - from).clamp(0.0, whole - height);
                let place = Rect::new(body.x, p.snap(body.y + from - multi.scroll + inside), body.w, height);
                self.paint_file_of(p, group, body, place, inside, at, multi);
            }
        });
        let state = self.bar_state(body, &Area::Page(group));
        scrollbar(p, body, &theme, multi.bar(), if multi.most() > 0.0 { state } else { BarState::Hidden }, Hit::Scrollbar(Area::Page(group)));
        // Where typing goes to is known by the text that has the keyboard.
        if let Some((_, diff)) = multi.current() {
            self.geometries.insert(group, diff.place());
        }
        self.painted_file = None;
        if self.active_group == group && self.find.open {
            self.paint_find(p, body);
        }
    }

    /// Reads and measures the files in sight and close to it; all of them if there are few.
    fn measure_files(&mut self, p: &Painter<Hit>, group: GroupId, width: f32, multi: &mut MultiDiff) {
        const FEW: usize = 40;
        let few = multi.files.len() <= FEW;
        let wanted = multi.wanted.map(|(at, _)| at);
        let mut missing = Vec::new();
        for at in 0..multi.files.len() {
            let (top, whole) = (multi.top_of(at), multi.files[at].whole());
            let close = few || Some(at) == wanted || top < multi.scroll + 2.0 * multi.seen && top + whole > multi.scroll - multi.seen;
            let file = &mut multi.files[at];
            if !close || file.unreadable {
                continue;
            }
            let Some(diff) = &mut file.diff else {
                if !std::mem::replace(&mut file.asked, true) {
                    missing.push((file.old.clone(), file.new.clone()));
                }
                continue;
            };
            let sight = top < multi.scroll + multi.seen && top + whole > multi.scroll;
            if file.measured && !sight {
                continue;
            }
            let look = Look { group, file: at, among: true };
            if let Some(height) = self.comparison_height(p, width, diff, &look)
                && (!file.measured || (height - file.height).abs() > 0.1)
            {
                multi.set_height(at, height);
            }
        }
        if !missing.is_empty() {
            self.read_files(multi.id, multi.source.root().to_path_buf(), missing);
        }
    }

    /// Goes to the change that is wanted once it is known where that is, and follows the cursor.
    fn follow_in_multi(&mut self, multi: &mut MultiDiff) {
        if let Some((at, last)) = multi.wanted {
            // Those that cannot be shown are passed over.
            let at = (0..multi.files.len()).map(|i| if last { (at + multi.files.len() - i) % multi.files.len() } else { (at + i) % multi.files.len() }).find(|i| !multi.files[*i].unreadable);
            let ready = at.filter(|at| multi.files[*at].measured && multi.files[*at].diff.is_some());
            if let Some(at) = ready {
                multi.wanted = None;
                multi.active = Some(at);
                multi.scroll = multi.top_of(at).min(multi.most());
                let Some(diff) = multi.diff_mut(at) else { return };
                if let Some(document) = self.documents.get(&diff.view.document) {
                    let change = if last { diff.hunks().len().saturating_sub(1) } else { 0 };
                    diff.go_to(change, document);
                }
                self.painted_file = Some(at);
            } else if at.is_none() {
                multi.wanted = None;
            }
        }
        let Some(at) = multi.active else { return };
        let (top, whole, seen) = (multi.top_of(at), multi.files.get(at).map_or(0.0, FileDiff::whole), multi.seen);
        let padding = self.config.number("editor.padding.top") as f32;
        let Some(diff) = multi.diff_mut(at) else { return };
        if let Some(lines) = diff.center.take() {
            // Only a file that is higher than the view has to be scrolled to its middle.
            let height = diff.view.metrics.line_height;
            let count = self.documents.get(&diff.view.document).map_or(1, |d| d.buffer.line_count());
            let place = |line: usize| diff.view.map.top_of(diff.view.map.row_of(Position::new(line.min(count - 1), 0)), height);
            let (from, to) = (top + HEAD + padding + place(lines.start), top + HEAD + padding + place(lines.end.max(lines.start + 1) - 1) + height);
            let seen_now = from >= multi.scroll + HEAD && to <= multi.scroll + seen;
            if whole > seen || !seen_now {
                multi.scroll = ((from + to) / 2.0 - (seen + HEAD) / 2.0).clamp(top.min(multi.most()), (top + whole - seen).max(top).min(multi.most()).max(top.min(multi.most())));
            }
            return;
        }
        let view = diff.side_mut();
        let Some(reveal) = view.reveal.take() else { return };
        let Some(document) = self.documents.get(&view.document) else { return };
        let place = if let Reveal::At(at) = reveal { at } else { view.head() };
        let (row, cell) = view.cell_of(&document.buffer, document.buffer.position(place.min(document.buffer.len())), document.indent.tab);
        let height = view.metrics.line_height;
        let y = top + HEAD + padding + view.map.top_of(row, height);
        view.follow_sideways(cell, &self.config);
        let x = view.scroll_x;
        let outside = y < multi.scroll + HEAD || y + height > multi.scroll + seen;
        multi.scroll = match reveal {
            Reveal::Center | Reveal::At(_) => y - (seen + HEAD - height) / 2.0,
            Reveal::CenterIfOutside if outside => y - (seen + HEAD - height) / 2.0,
            Reveal::Top => y - HEAD,
            _ if y < multi.scroll + HEAD => y - HEAD,
            _ if y + height > multi.scroll + seen => y + height - seen,
            _ => multi.scroll,
        }
        .clamp(0.0, multi.most());
        multi.scroll_x = x;
    }

    /// Paints a file: its texts, and over them its head, which stays in sight as long as they do.
    #[allow(clippy::too_many_arguments)]
    fn paint_file_of(&mut self, p: &mut Painter<Hit>, group: GroupId, body: Rect, place: Rect, inside: f32, at: usize, multi: &mut MultiDiff) {
        let theme = self.theme.clone();
        let active = multi.active == Some(at);
        let border = theme.color(if active { "focusBorder" } else { "multiDiffEditor.border" });
        // The faint name of a folder makes the line a little higher, at the cost of the texts.
        let more = if place.h > HEAD && self.has_folder(&multi.files[at]) { 1.0 } else { 0.0 };
        let texts = Rect::new(place.x, place.y + HEAD + more, place.w - EDGE, place.h - HEAD);
        let scroll_x = multi.scroll_x;
        if let Some(diff) = multi.diff_mut(at).filter(|_| texts.h > 0.0) {
            for view in [&mut diff.old, &mut diff.view] {
                view.scroll_y = inside;
                view.scroll_x = scroll_x.min(code::max_scroll_x(view));
            }
            let look = Look { group, file: at, among: true };
            let seen = place.y.max(body.y)..place.bottom().min(body.bottom());
            p.clipped(Rect::new(place.x, seen.start, place.w, seen.end - seen.start), |p| self.paint_comparison(p, texts, diff, &look));
        } else if texts.h > 0.0 {
            p.fill(texts, theme.color("editor.background"));
        }
        if texts.h > 0.0 {
            p.fill(Rect::new(place.x, place.bottom() - 1.0, place.w, 1.0), border);
        }
        let head = Rect::new(place.x, place.y.max(body.y).min(place.bottom() - HEAD), place.w, HEAD + more);
        self.paint_head(p, group, head, at, multi, place.h > HEAD && head.bottom() < place.bottom());
    }

    fn paint_head(&self, p: &mut Painter<Hit>, group: GroupId, head: Rect, at: usize, multi: &MultiDiff, open: bool) {
        let theme = &self.theme;
        let file = &multi.files[at];
        let look = |deed: Deed| Hit::Diff(group, at, deed);
        let active = multi.active == Some(at);
        p.region(head, look(Deed::Head), Pointer::Default);
        p.fill(head, theme.color("editor.background"));
        let bar = Rect::new(head.x, head.y + ABOVE, head.w, head.h - ABOVE);
        p.fill(bar, theme.color("multiDiffEditor.headerBackground"));
        p.fill(Rect::new(bar.x, bar.y, bar.w, 1.0), theme.color(if active { "focusBorder" } else { "multiDiffEditor.border" }));
        if open {
            p.fill(Rect::new(bar.x, bar.bottom() - 1.0, bar.w, 1.0), theme.color("sideBarSectionHeader.border"));
        }
        let line = Rect::new(bar.x, bar.y + 5.0 + (head.h - HEAD) / 2.0, bar.w, 22.0);
        let twistie = Rect::new(bar.x + 10.0, line.y + 3.0, 16.0, 16.0);
        p.icon(twistie, codicon(if file.collapsed { "chevron-right" } else { "chevron-down" }), 16.0, theme.color("icon.foreground"));
        p.region(twistie, look(Deed::Collapse), Pointer::Hand);

        // The buttons at the end.
        let mut right = bar.right() - 13.0;
        let mut buttons: Vec<(&str, &str, Deed)> = vec![("go-to-file", "Open File", Deed::OpenFile)];
        if let Source::Group { group, .. } = &multi.source {
            buttons.push(if *group == Group::Index { ("remove", "Unstage Changes", Deed::StageFile) } else { ("add", "Stage Changes", Deed::StageFile) });
        }
        for (icon, tooltip, deed) in buttons {
            right -= 22.0;
            self.paint_action(p, Rect::new(right, line.y, 22.0, 22.0), icon, theme.color("icon.foreground"), tooltip, look(deed));
        }

        let ink = theme.color("foreground");
        let gone = file.new.is_none();
        let mut x = self.paint_file_label(p, Rect::new(bar.x + 31.0, line.y, (right - 8.0 - bar.x - 31.0).max(0.0), 22.0), &file.path, gone);
        let sign = file.sign();
        if !sign.is_empty() {
            x += 10.0 + p.text(Rect::new(x + 10.0, line.y, 20.0, 22.0), sign, Ink::new(13.0, ink).fade(0.75)) + 10.0;
        }
        if let Some(from) = &file.from {
            self.paint_file_label(p, Rect::new(x, line.y, (right - 8.0 - x).max(0.0), 22.0), from, true);
        }
    }

    /// Whether the folder of a file is written beside its name.
    fn has_folder(&self, file: &FileDiff) -> bool {
        [Some(&file.path), file.from.as_ref()].into_iter().flatten().any(|p| p.parent().is_some_and(|f| !self.relative(f).is_empty()))
    }

    /// The icon and the name of a file, and faintly the folder it is in. Returns where it ends.
    fn paint_file_label(&self, p: &mut Painter<Hit>, room: Rect, path: &Path, strike: bool) -> f32 {
        let ink = Ink::new(14.0, self.color("foreground"));
        let mut x = room.x;
        if let Some(icon) = self.icons.file(path, &self.languages.detect(path, "")) {
            paint_file_icon(p, Rect::new(x, room.y, 16.0, room.h), &icon, 14.0, 1.0);
            x += 22.0;
        }
        let from = x;
        x += p.text_fit(Rect::new(x, room.y, (room.right() - x).max(0.0), room.h), &super::editors::file_name(path), ink);
        let folder = path.parent().map(|f| self.relative(f)).unwrap_or_default();
        if !folder.is_empty() && x + 20.0 < room.right() {
            let small = Ink::new(12.6, ink.color).fade(0.7);
            x += 6.3 + p.text_more(Rect::new(x + 6.3, room.y, (room.right() - x - 6.3).max(0.0), room.h), &folder, small);
        }
        if strike {
            p.hline(from, (room.y + room.h / 2.0).round(), x - from, ink.color);
        }
        x
    }

    /// Something was typed into a file that has no tab of its own: it gets one in the background,
    /// for what is not saved to be in sight.
    pub fn show_edited(&mut self, id: DocumentId) {
        let shown = self.groups.iter().flat_map(|g| &g.tabs).any(|t| matches!(&t.content, Content::Code(v) if v.document == id));
        let dirty = self.documents.get(&id).is_some_and(|d| d.is_dirty() && d.path().is_some());
        if self.multi().is_some() && dirty && !shown {
            self.open_document(id, &Show { background: true, keep_focus: true, ..Show::default() });
        }
    }

    /// Puts the cursor of a file of the active tab somewhere, as a click would.
    pub fn select_in_multi(&mut self, file: usize, at: usize) {
        if let Some(multi) = self.multi_mut() {
            multi.active = Some(file);
            if let Some(diff) = multi.diff_mut(file) {
                diff.view.select(Selections::single(Selection::caret(at)));
            }
        }
        self.focus = Focus::Editor;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(old: Option<&str>, new: Option<&str>) -> FileDiff {
        FileDiff::new(old.map(|p| Version::At("HEAD".into(), p.into())), new.map(|p| Version::File(p.into())))
    }

    #[test]
    fn files_are_told_apart_by_what_happened_to_them() {
        assert_eq!(file(None, Some("/a")).sign(), "A");
        assert_eq!(file(Some("/a"), None).sign(), "D");
        assert_eq!(file(Some("/a"), Some("/b")).sign(), "R");
        assert_eq!(file(Some("/a"), Some("/a")).sign(), "");
        assert_eq!(file(Some("/a"), None).path, Path::new("/a"));
    }

    #[test]
    fn files_of_a_folder_come_before_those_in_folders() {
        let mut paths = ["/r/docs/long.txt", "/r/gone.txt", "/r/README.md", "/r/docs/a/b.txt", "/r/fresh.txt", "/r/docs/a10", "/r/docs/a9"].map(PathBuf::from);
        paths.sort_by(|a, b| compare_paths(a, b));
        assert_eq!(paths.map(|p| p.display().to_string()), ["/r/fresh.txt", "/r/gone.txt", "/r/README.md", "/r/docs/a9", "/r/docs/a10", "/r/docs/long.txt", "/r/docs/a/b.txt"]);
    }

    #[test]
    fn what_shows_stays_when_a_file_above_it_is_measured() {
        let mut multi = MultiDiff::new(1, "Git: Changes".into(), Source::States { root: "/r".into(), name: "x".into() }, vec![file(None, Some("/a")), file(None, Some("/b")), file(None, Some("/c"))]);
        multi.seen = 300.0;
        assert_eq!(multi.title(), "Git: Changes (3 files)");
        multi.scroll_by(600.0);
        multi.set_height(0, 100.0);
        assert_eq!(multi.scroll, 200.0, "the second is still 60 above");
        multi.set_height(1, 90.0);
        assert_eq!(multi.scroll, 200.0, "it is in sight and stays where it begins");
        multi.files.iter_mut().for_each(|f| f.collapsed = true);
        multi.scroll_by(0.0);
        assert_eq!((multi.total(), multi.scroll, multi.all_collapsed()), (120.0, 0.0, true));
    }

    #[test]
    fn going_back_does_not_stop_where_lines_are_only_gone() {
        let hunks = [Hunk { old: 9..10, new: 9..10 }, Hunk { old: 29..34, new: 29..29 }, Hunk { old: 49..50, new: 44..45 }];
        assert_eq!([44, 29, 9].map(|line| change_from(&hunks, line, false)), [Some(1), Some(0), None]);
        assert_eq!([0, 9, 29, 44].map(|line| change_from(&hunks, line, true)), [Some(0), Some(1), Some(2), None]);
        // Inside of a change it goes to where that begins, if there is one before it.
        assert_eq!(change_from(&[Hunk { old: 1..2, new: 1..2 }, Hunk { old: 5..9, new: 5..9 }], 7, false), Some(1));
        assert_eq!(change_from(&[Hunk { old: 5..9, new: 5..9 }], 7, false), None);
    }

    #[test]
    fn both_versions_are_found_for_every_kind_of_change() {
        let change = |group, status, from: Option<&str>| Change { path: "/r/a".into(), from: from.map(PathBuf::from), group, status };
        let at = |name: &str, path: &str| Some(Version::At(name.into(), path.into()));
        let here = Some(Version::File("/r/a".into()));
        assert_eq!(versions_of(&change(Group::Working, Status::Modified, None)), (at("", "/r/a"), here.clone()));
        assert_eq!(versions_of(&change(Group::Index, Status::Renamed, Some("/r/b"))), (at("HEAD", "/r/b"), at("", "/r/a")));
        assert_eq!(versions_of(&change(Group::Index, Status::Added, None)), (None, at("", "/r/a")));
        assert_eq!(versions_of(&change(Group::Working, Status::Deleted, None)), (at("HEAD", "/r/a"), None));
        assert_eq!(versions_of(&change(Group::Untracked, Status::Untracked, None)), (None, here));
        assert_eq!(versions_between(&change(Group::Index, Status::Renamed, Some("/r/b")), Some("p"), "c"), (at("p", "/r/b"), at("c", "/r/a")));
        assert_eq!(versions_between(&change(Group::Index, Status::Added, None), None, "c"), (None, at("c", "/r/a")));
    }
}
