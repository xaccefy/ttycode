//! Source control: the repositories of the workspace, their changes, and the history.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use super::documents::Show;
use super::field::{Field, Look};
use super::list::ROW;
use super::popups::Entry;
use super::quick::{Action, Item};
use super::tree::{Opened, Row, RowIcon};
use super::{App, Area, FieldId, Focus, Hit, now_ms};
use crate::editor::DocumentId;
use super::multidiff::{FileDiff, Source, versions_between, versions_of};
use crate::git::{self, Change, Commit, Git, Group, Lanes, RefKind, Reply, State, Status, Unfinished, Version};
use crate::gfx::{Ink, Painter, Pointer, Rect, icons::codicon};
use crate::text::conflicts::{self, Take};
use crate::text::{buffer, diff};

pub struct Repository {
    pub root: PathBuf,
    /// Where git keeps its data.
    pub dir: PathBuf,
    pub state: Arc<State>,
    pub message: Field,
    /// Messages committed before, for going back to them.
    pub said: Vec<String>,
    /// What git is doing at the moment.
    pub running: Vec<&'static str>,
    pub commits: Vec<Commit>,
    /// How many of them git was asked for, and where the branch and the one it follows part.
    asked: usize,
    apart: git::Apart,
    loading: bool,
    pub lanes: Vec<Lanes>,
    /// The commit the history was read for, and whether it was read to its end.
    read_for: Option<(Option<String>, Option<String>)>,
    /// How often the history was asked for.
    reads: u64,
    whole: bool,
    /// The files of commits that were opened in the graph.
    changed: HashMap<String, Vec<Change>>,
}

impl Repository {
    /// The commits between which a row lies that stands for what is on one side only.
    fn between(&self, id: &str) -> Option<(String, String)> {
        let apart = &self.apart;
        match id {
            git::INCOMING => Some((apart.base.clone(), apart.there.clone())),
            git::OUTGOING => Some((apart.base.clone(), apart.here.clone())),
            _ => None,
        }
    }
}

pub enum ScmRow {
    Repository(usize),
    Message(usize),
    Button(usize),
    Group { repository: usize, group: Group, open: bool, count: usize },
    Folder { repository: usize, group: Group, depth: usize, path: PathBuf, label: String, open: bool },
    File { repository: usize, change: usize, depth: usize, label: String, folder: String },
}

pub enum GraphRow {
    Commit(usize),
    File { commit: usize, change: usize },
    More,
}

#[derive(Default)]
pub struct Scm {
    pub repositories: Vec<Repository>,
    pub rows: Vec<ScmRow>,
    pub graph_rows: Vec<GraphRow>,
    /// Groups and folders that were closed.
    closed: HashSet<String>,
    opened: HashSet<String>,
    reading: bool,
    again: bool,
    looked: bool,
    /// The way files are listed, once it was chosen here: as a tree or not.
    tree: Option<bool>,
    /// What the text a document is compared with was read for.
    bases: HashMap<DocumentId, String>,
    pub fetching: super::remotes::Fetching,
    sort: Option<String>,
    /// Waits until git was asked again.
    pub after: Vec<Action>,
    /// Waits for an answer from another thread.
    parked: HashMap<u32, Action>,
    /// The branches and tags the graph has: the current one and its upstream if `None`, and all
    /// if there are none in the list.
    shown: Option<Vec<String>>,
    /// Counts what is opened, so that an answer that comes late is dropped.
    opening: u64,
    /// Which versions of files documents show, and what was staged when that was looked at last.
    pub versions: HashMap<DocumentId, (PathBuf, Version)>,
    version_stamps: HashMap<PathBuf, String>,
}

impl Scm {
    /// The repository a path is in, the innermost if several are around it.
    pub fn of(&self, path: &Path) -> Option<usize> {
        let around = self.repositories.iter().enumerate().filter(|(_, r)| path.starts_with(&r.root));
        around.max_by_key(|(_, r)| r.root.as_os_str().len()).map(|(index, _)| index)
    }

    pub fn status(&self, path: &Path) -> Option<(Group, Status)> {
        self.repositories.get(self.of(path)?)?.state.files.get(path).copied()
    }
}

impl App {
    pub fn git_enabled(&self) -> bool {
        self.config.bool("git.enabled")
    }

    pub fn git_at(&self, root: &Path) -> Git {
        let mut env = Vec::new();
        if !self.files.is_remote()
            && let (Some(ipc), Ok(own)) = (&self.ipc, std::env::current_exe())
        {
            let own = own.display().to_string();
            for (name, value) in [
                ("TTYCODE_IPC", ipc.display().to_string()),
                ("GIT_ASKPASS", own.clone()),
                ("SSH_ASKPASS", own.clone()),
                ("SSH_ASKPASS_REQUIRE", "force".into()),
                ("TTYCODE_ASKPASS", "1".into()),
                ("GIT_EDITOR", format!("env -u TTYCODE_ASKPASS {} --wait", crate::files::quote(&own))),
            ] {
                // The terminal of git is ours, so that without these it fails instead of asking.
                if name.contains("ASKPASS") && !self.config.bool("git.useIntegratedAskPass") {
                    continue;
                }
                env.push((name.to_string(), value));
            }
            if !self.config.bool("git.useIntegratedAskPass") {
                env.push(("GIT_TERMINAL_PROMPT".into(), "0".into()));
            }
        } else {
            env.push(("GIT_TERMINAL_PROMPT".into(), "0".into()));
        }
        Git { files: self.files.clone(), root: root.to_path_buf(), program: self.git_program(), env }
    }

    fn git_program(&self) -> String {
        self.config.get("git.path").as_str().filter(|p| !p.is_empty()).unwrap_or("git").to_string()
    }

    pub fn git(&self, repository: usize) -> Option<Git> {
        self.scm.repositories.get(repository).map(|r| self.git_at(&r.root))
    }

    /// The repository commands are for: that of the row or the file in focus.
    pub fn repository(&self) -> Option<usize> {
        if self.scm.repositories.len() <= 1 {
            return (!self.scm.repositories.is_empty()).then_some(0);
        }
        if let Focus::Field(FieldId::Message(index)) = self.focus {
            return Some(index);
        }
        if self.focus == Focus::List(Area::Scm)
            && let Some(index) = self.list(Area::Scm).and_then(|l| l.focus)
        {
            return self.scm.rows.get(index).map(|r| match r {
                ScmRow::Repository(r) | ScmRow::Message(r) | ScmRow::Button(r) => *r,
                ScmRow::Group { repository, .. } | ScmRow::Folder { repository, .. } | ScmRow::File { repository, .. } => *repository,
            });
        }
        self.active_path().and_then(|p| self.scm.of(&p)).or(Some(0))
    }

    // Reading.

    /// Asks git again, on another thread. Calls that come while it works lead to one more round.
    pub fn refresh_git(&mut self) {
        if !self.git_enabled() || self.folders.is_empty() && self.documents.is_empty() {
            return;
        }
        if self.scm.reading {
            self.scm.again = true;
            return;
        }
        self.scm.reading = true;
        let mut places = self.folders.clone();
        // Files opened from elsewhere bring their repositories along.
        places.extend(self.documents.values().filter_map(|d| d.path()?.parent().map(Path::to_path_buf)));
        places.dedup();
        let known: Vec<(PathBuf, PathBuf)> = self.scm.repositories.iter().map(|r| (r.root.clone(), r.dir.clone())).collect();
        let (files, program) = (self.files.clone(), self.git_program());
        let git = self.git_at(Path::new(""));
        self.spawn(
            move || {
                let mut found = known;
                for place in places {
                    if found.iter().any(|(root, _)| place.starts_with(root)) {
                        continue;
                    }
                    match Git::discover(&files, &program, &place) {
                        Some(one) if !found.contains(&one) => found.push(one),
                        Some(_) => {}
                        None => {
                            // Repositories right below a folder count too.
                            for entry in files.list(&place).unwrap_or_default().into_iter().filter(|e| e.is_dir).take(200) {
                                let folder = place.join(&entry.name);
                                if files.exists(&folder.join(".git")) && let Some(one) = Git::discover(&files, &program, &folder).filter(|o| !found.contains(o)) {
                                    found.push(one);
                                }
                            }
                        }
                    }
                }
                std::thread::scope(|scope| {
                    let work: Vec<_> = found
                        .into_iter()
                        .map(|(root, dir)| {
                            let git = Git { root: root.clone(), ..git.clone() };
                            scope.spawn(move || git.state(&dir).map(|state| (root, dir, state)))
                        })
                        .collect();
                    work.into_iter().filter_map(|w| w.join().ok().flatten()).collect::<Vec<_>>()
                })
            },
            App::git_read,
        );
    }

    fn git_read(&mut self, found: Vec<(PathBuf, PathBuf, State)>) {
        self.scm.reading = false;
        self.scm.looked = true;
        let mut old = std::mem::take(&mut self.scm.repositories);
        for (root, dir, state) in found {
            let known = old.iter().position(|r| r.root == root);
            let mut repository = match known {
                Some(at) => old.remove(at),
                None => Repository {
                    root,
                    dir,
                    state: Arc::default(),
                    message: Field::lines(),
                    said: Vec::new(),
                    running: Vec::new(),
                    commits: Vec::new(),
                    asked: 0,
                    apart: Default::default(),
                    loading: false,
                    lanes: Vec::new(),
                    read_for: None,
                    reads: 0,
                    whole: false,
                    changed: HashMap::new(),
                },
            };
            let head = |s: &State| (s.head.branch.clone(), s.head.commit.clone());
            if known.is_some() && head(&repository.state) != head(&state) {
                // Something else is checked out, or was committed: open files may be others now.
                self.index.files = None;
            }
            // A new template takes the place of the last one, but not of what was typed.
            if repository.state.template != state.template && (repository.message.text().is_empty() || repository.message.text() == repository.state.template) {
                repository.message.set(&state.template);
                (repository.message.anchor, repository.message.head) = (0, 0);
            }
            repository.state = Arc::new(state);
            self.scm.repositories.push(repository);
        }
        self.scm_changed();
        self.read_bases();
        self.read_versions();
        self.refresh_multis();
        self.read_history(false);
        self.refresh_timeline();
        self.fetch_tick();
        if self.scm.again {
            self.scm.again = false;
            return self.refresh_git();
        }
        for then in std::mem::take(&mut self.scm.after) {
            then(self);
        }
    }

    /// Reads what open files are compared with for the marks beside changed lines: what is staged
    /// of them.
    pub fn read_bases(&mut self) {
        self.scm.bases.retain(|id, _| self.documents.contains_key(id));
        let wanted: Vec<(DocumentId, PathBuf, usize)> = self
            .documents
            .values()
            .filter_map(|d| match &d.origin {
                crate::editor::document::Origin::File(path) => Some((d.id, path.clone(), self.scm.of(path)?)),
                _ => None,
            })
            .collect();
        for (id, path, repository) in wanted {
            let Some(git) = self.git(repository) else { continue };
            let entry = &self.scm.repositories[repository];
            let status = entry.state.files.get(&path);
            let untracked = matches!(status, Some((Group::Untracked, _))) || entry.state.is_ignored(&path);
            // The index file changes whenever something is staged or checked out.
            let stamp = self.files.meta(&entry.dir.join("index")).ok().and_then(|m| m.modified);
            let key = format!("{:?} {:?} {untracked}", stamp, entry.state.head.commit);
            if self.scm.bases.get(&id) == Some(&key) {
                continue;
            }
            self.scm.bases.insert(id, key);
            if untracked {
                if let Some(document) = self.documents.get_mut(&id) {
                    document.set_base(None);
                }
                continue;
            }
            self.spawn(
                move || git.show("", &path),
                move |app, bytes: Option<Vec<u8>>| {
                    let Some(document) = app.documents.get_mut(&id) else { return };
                    let base = bytes.filter(|b| !crate::text::encoding::is_binary(b)).map(|b| crate::text::encoding::decode(&b, document.encoding).0);
                    document.set_base(base.map(|text| Rc::from(&*buffer::normalize(&text))));
                },
            );
        }
    }

    /// Reads the commits of the graph when it shows, and more of them when asked to.
    pub fn read_history(&mut self, more: bool) {
        let shows = self.shows(super::Viewlet::Scm) && self.sidebar.open.contains(&"graph");
        if !shows {
            return;
        }
        let Some(index) = self.repository() else { return };
        let Some(git) = self.git(index) else { return };
        let repository = &mut self.scm.repositories[index];
        let head = &repository.state.head;
        let key = (head.commit.clone(), head.upstream.as_ref().map(|u| format!("{u} {} {}", head.ahead, head.behind)));
        if head.commit.is_none() || repository.read_for.as_ref() == Some(&key) && !more || more && repository.loading {
            return;
        }
        repository.loading = true;
        repository.reads += 1;
        let read = repository.reads;
        let (skip, page) = (if more { repository.asked } else { 0 }, self.config.number("scm.graph.pageSize").clamp(1.0, 1000.0) as usize);
        let follows = head.upstream.clone().filter(|_| head.ahead + head.behind > 0);
        let mut from: Vec<String> = match &self.scm.shown {
            None => std::iter::once("HEAD".to_string()).chain(head.upstream.clone()).collect(),
            Some(refs) if refs.is_empty() => ["HEAD", "--branches", "--remotes", "--tags"].map(String::from).to_vec(),
            Some(refs) => refs.clone(),
        };
        from.dedup();
        repository.read_for = Some(key);
        let root = repository.root.clone();
        self.spawn(
            move || {
                let from: Vec<&str> = from.iter().map(String::as_str).collect();
                let one = |args: &[&str]| git.run(args).text().trim().to_string();
                let apart = follows.map(|there| git::Apart { here: one(&["rev-parse", "HEAD"]), there: one(&["rev-parse", &there]), base: one(&["merge-base", "HEAD", &there]) });
                (git.log(&from, page, skip, None), apart.unwrap_or_default())
            },
            move |app, (commits, apart): (Vec<Commit>, git::Apart)| {
                let shown = (app.config.bool("scm.graph.showIncomingChanges"), app.config.bool("scm.graph.showOutgoingChanges"));
                // What was asked for before the last reading no longer fits to it.
                let Some(repository) = app.scm.repositories.iter_mut().find(|r| r.root == root && r.reads == read) else { return };
                (repository.whole, repository.loading, repository.asked) = (commits.len() < page, false, skip + commits.len());
                if skip == 0 {
                    repository.commits = commits;
                } else {
                    repository.commits.retain(|c| c.id != git::INCOMING && c.id != git::OUTGOING);
                    repository.commits.extend(commits);
                }
                // What is on one side only goes on changing.
                repository.changed.retain(|id, _| id != git::INCOMING && id != git::OUTGOING);
                app.scm.opened.retain(|id| id != git::INCOMING && id != git::OUTGOING);
                let head = repository.state.head.clone();
                repository.lanes = git::graph(&repository.commits, head.branch.as_deref(), head.upstream.as_deref());
                let names = (head.branch.clone().unwrap_or_default(), head.upstream.clone().unwrap_or_default());
                git::add_apart(&mut repository.commits, &mut repository.lanes, &apart, (&names.0, &names.1), shown);
                repository.apart = apart;
                app.graph_changed();
            },
        );
    }

    /// Asks which branches and tags the graph is to show.
    fn pick_history(&mut self) {
        let Some(git) = self.repository().and_then(|r| self.git(r)) else { return };
        self.spawn(
            move || git.refs(),
            |app, refs| {
                let show = |shown: Option<Vec<String>>| {
                    move |app: &mut App| {
                        app.scm.shown = shown.clone();
                        app.scm.repositories.iter_mut().for_each(|r| r.read_for = None);
                        app.read_history(false);
                    }
                };
                let mark = |on: bool| if on { "✓" } else { "" };
                let now = app.scm.shown.clone();
                let mut items = vec![
                    Item::new("Auto", show(None)).describe(format!("{} Show history item references for the current branch", mark(now.is_none())).trim_start().to_string()).icon("git-branch"),
                    Item::new("All", show(Some(Vec::new()))).describe(format!("{} All history item references", mark(now.as_ref().is_some_and(Vec::is_empty))).trim_start().to_string()).icon("list-flat"),
                ];
                for (index, one) in refs.into_iter().enumerate() {
                    let on = now.as_ref().is_some_and(|n| n.contains(&one.name));
                    // Choosing one adds it to those that show, or takes it away.
                    let mut next = now.clone().unwrap_or_default();
                    if on { next.retain(|n| *n != one.name) } else { next.push(one.name.clone()) }
                    let next = (!next.is_empty()).then_some(next);
                    let item = Item::new(one.name.clone(), show(next)).describe(mark(on)).icon(match one.kind {
                        git::RefKind::Remote => "cloud",
                        git::RefKind::Tag => "tag",
                        _ => "git-branch",
                    });
                    items.push(if index == 0 { item.heading("branches and tags") } else { item });
                }
                app.pick("Select one/more history item references to view, type to filter", items);
            },
        );
    }

    // Rows.

    pub fn scm_tree(&self) -> bool {
        self.scm.tree.unwrap_or(self.config.str("scm.defaultViewMode") == "tree")
    }

    /// What files are sorted by where they are listed without folders: name, path or status.
    pub fn scm_sort(&self) -> String {
        self.scm.sort.clone().unwrap_or_else(|| self.config.str("scm.defaultViewSortKey").to_string())
    }

    /// Lists the changes anew.
    pub fn scm_changed(&mut self) {
        let tree = self.scm_tree();
        let separate = self.config.str("git.untrackedChanges").to_string();
        let sort = self.scm_sort();
        let mut rows = Vec::new();
        let several = self.scm.repositories.len() > 1;
        for (index, repository) in self.scm.repositories.iter().enumerate() {
            if several {
                rows.push(ScmRow::Repository(index));
                if self.scm.closed.contains(&format!("{index}")) {
                    continue;
                }
            }
            rows.push(ScmRow::Message(index));
            rows.push(ScmRow::Button(index));
            // Nothing changed: the list stays empty.
            if repository.state.changes.iter().all(|c| c.group == Group::Untracked && separate == "hidden") {
                continue;
            }
            for group in [Group::Merge, Group::Index, Group::Working, Group::Untracked] {
                let belongs = |c: &Change| c.group == group || group == Group::Working && c.group == Group::Untracked && separate == "mixed";
                if group == Group::Untracked && separate != "separate" {
                    continue;
                }
                let mut changes: Vec<(usize, &Change)> = repository.state.changes.iter().enumerate().filter(|(_, c)| belongs(c)).collect();
                changes.retain(|(_, c)| !self.filtered_out(Area::Scm, &super::editors::file_name(&c.path)));
                if changes.is_empty() && group != Group::Working {
                    continue;
                }
                changes.sort_by(|(_, a), (_, b)| {
                    let name = |c: &Change| super::editors::file_name(&c.path);
                    let first = match sort.as_str() {
                        "name" => super::explorer::compare_names(&name(a), &name(b)),
                        "status" => a.status.describe(group == Group::Index).cmp(&b.status.describe(group == Group::Index)),
                        _ => std::cmp::Ordering::Equal,
                    };
                    first.then_with(|| super::multidiff::compare_paths(&a.path, &b.path))
                });
                let key = format!("{index}:{group:?}");
                let open = !self.scm.closed.contains(&key);
                rows.push(ScmRow::Group { repository: index, group, open, count: changes.len() });
                if !open {
                    continue;
                }
                if tree {
                    let mut folder = Folder::default();
                    for (at, change) in &changes {
                        folder.add(change.path.strip_prefix(&repository.root).unwrap_or(&change.path), *at);
                    }
                    folder.list(1, index, group, &repository.root, &key, &self.scm.closed, &mut rows);
                } else {
                    for (at, change) in changes {
                        let relative = change.path.strip_prefix(&repository.root).unwrap_or(&change.path);
                        let folder = relative.parent().map(|p| p.display().to_string()).unwrap_or_default();
                        rows.push(ScmRow::File { repository: index, change: at, depth: 1, label: super::editors::file_name(&change.path), folder });
                    }
                }
            }
        }
        self.scm.rows = rows;
        self.graph_changed();
    }

    fn graph_changed(&mut self) {
        let mut rows = Vec::new();
        if let Some(repository) = self.repository().and_then(|r| self.scm.repositories.get(r)) {
            for (index, commit) in repository.commits.iter().enumerate() {
                rows.push(GraphRow::Commit(index));
                if self.scm.opened.contains(&commit.id) {
                    let count = repository.changed.get(&commit.id).map_or(0, Vec::len);
                    rows.extend((0..count).map(|change| GraphRow::File { commit: index, change }));
                }
            }
            if !repository.whole && !repository.commits.is_empty() {
                rows.push(GraphRow::More);
            }
        }
        self.scm.graph_rows = rows;
    }

    /// How many changes the badge of the view counts.
    pub fn scm_count(&self) -> usize {
        if self.config.str("scm.countBadge") == "off" {
            return 0;
        }
        let hidden = self.config.str("git.untrackedChanges") == "hidden";
        self.scm.repositories.iter().flat_map(|r| &r.state.changes).filter(|c| !hidden || c.group != Group::Untracked).count()
    }

    pub fn scm_depth(&self, index: usize) -> (usize, bool) {
        match self.scm.rows.get(index) {
            Some(ScmRow::Repository(at)) => (0, !self.scm.closed.contains(&format!("{at}"))),
            Some(ScmRow::Group { open, .. }) => (0, *open),
            Some(ScmRow::Folder { depth, open, .. }) => (*depth, *open),
            Some(ScmRow::File { depth, .. }) => (*depth, false),
            _ => (0, false),
        }
    }

    pub fn scm_row(&self, index: usize) -> Option<Row> {
        Some(match self.scm.rows.get(index)? {
            ScmRow::Repository(at) => {
                let repository = self.scm.repositories.get(*at)?;
                Row {
                    open: Some(!self.scm.closed.contains(&format!("{at}"))),
                    description: repository.state.label(&repository.root),
                    count: Some(repository.state.changes.len()).filter(|c| *c > 0),
                    ..Row::new(0, super::editors::file_name(&repository.root))
                }
            }
            ScmRow::Message(_) | ScmRow::Button(_) => return None,
            ScmRow::Group { group, open, count, .. } => {
                let mixed = self.config.str("git.untrackedChanges") == "mixed";
                let actions = match group {
                    Group::Merge => vec![("add", "Stage All Merge Changes", "git.stageAllMerge")],
                    Group::Index => vec![("diff-multiple", "Open Staged Changes", "git.viewStagedChanges"), ("remove", "Unstage All Changes", "git.unstageAll")],
                    Group::Untracked => vec![("diff-multiple", "Open Untracked Changes", "git.viewUntrackedChanges"), ("discard", "Discard All Untracked Changes", "git.cleanAllUntracked"), ("add", "Stage All Untracked Changes", "git.stageAllUntracked")],
                    _ if !mixed => vec![("diff-multiple", "Open Changes", "git.viewChanges"), ("discard", "Discard All Tracked Changes", "git.cleanAllTracked"), ("add", "Stage All Tracked Changes", "git.stageAllTracked")],
                    _ => vec![("diff-multiple", "Open Changes", "git.viewChanges"), ("discard", "Discard All Changes", "git.cleanAll"), ("add", "Stage All Changes", "git.stageAll")],
                };
                Row { open: Some(*open), count: Some(*count), actions, ..Row::new(0, group.title()) }
            }
            ScmRow::Folder { repository, group, depth, path, label, open } => {
                let state = &self.scm.repositories.get(*repository)?.state;
                let dot = state.folders.get(path).map(|(group, status)| self.color(status.color(*group == Group::Index)));
                let actions = match group {
                    Group::Index => vec![("remove", "Unstage Changes", "git.unstage")],
                    Group::Merge => vec![("add", "Stage Changes", "git.stage")],
                    _ => vec![("discard", "Discard Changes", "git.clean"), ("add", "Stage Changes", "git.stage")],
                };
                Row { open: Some(*open), dot, actions, tooltip: path.display().to_string(), ..Row::new(*depth, label) }
            }
            ScmRow::File { repository, change, depth, label, folder } => {
                let change = self.scm.repositories.get(*repository)?.state.changes.get(*change)?;
                let staged = change.group == Group::Index;
                let open = ("go-to-file", "Open File", "git.openFile");
                let actions = match change.group {
                    Group::Index => vec![open, ("remove", "Unstage Changes", "git.unstage")],
                    Group::Merge => vec![open, ("add", "Stage Changes", "git.stage")],
                    _ => vec![open, ("discard", "Discard Changes", "git.clean"), ("add", "Stage Changes", "git.stage")],
                };
                Row {
                    icon: RowIcon::File(change.path.clone()),
                    description: folder.clone(),
                    letter: Some((change.status.letter().into(), self.color(change.status.color(staged)))),
                    strike: matches!(change.status, Status::Deleted | Status::Conflict("Both Deleted" | "Deleted By Us" | "Deleted By Them")),
                    faded: change.status == Status::Deleted,
                    actions,
                    tooltip: format!("{} • {}", crate::paths::tildify(&change.path), change.status.describe(staged)),
                    ..Row::new(*depth, label)
                }
            }
        })
    }

    pub fn toggle_scm_row(&mut self, index: usize) {
        let key = match self.scm.rows.get(index) {
            Some(ScmRow::Repository(at)) => format!("{at}"),
            Some(ScmRow::Group { repository, group, .. }) => format!("{repository}:{group:?}"),
            Some(ScmRow::Folder { repository, group, path, .. }) => format!("{repository}:{group:?}:{}", path.display()),
            _ => return,
        };
        if !self.scm.closed.remove(&key) {
            self.scm.closed.insert(key);
        }
        self.scm_changed();
    }

    pub fn open_scm_row(&mut self, index: usize, how: Opened) {
        if let Some(ScmRow::File { repository, change, .. }) = self.scm.rows.get(index) {
            let change = self.scm.repositories[*repository].state.changes[*change].clone();
            let show = Show { preview: how == Opened::Preview, keep_focus: how == Opened::Preview, beside: how == Opened::Beside, ..Show::default() };
            self.open_change(*repository, &change, show);
        }
    }

    /// The files a row stands for.
    fn row_changes(&self, index: usize) -> Vec<(usize, Change)> {
        let pick = |repository: usize, keep: &dyn Fn(&Change) -> bool| {
            let changes = self.scm.repositories.get(repository).map(|r| r.state.changes.iter().filter(|c| keep(c)).cloned().collect::<Vec<_>>()).unwrap_or_default();
            changes.into_iter().map(|c| (repository, c)).collect()
        };
        let mixed = self.config.str("git.untrackedChanges") == "mixed";
        let within = |c: &Change, group: Group| c.group == group || mixed && group == Group::Working && c.group == Group::Untracked;
        match self.scm.rows.get(index) {
            Some(ScmRow::Group { repository, group, .. }) => pick(*repository, &|c| within(c, *group)),
            Some(ScmRow::Folder { repository, group, path, .. }) => pick(*repository, &|c| within(c, *group) && c.path.starts_with(path)),
            Some(ScmRow::File { repository, change, .. }) => vec![(*repository, self.scm.repositories[*repository].state.changes[*change].clone())],
            _ => Vec::new(),
        }
    }

    pub fn scm_action(&mut self, index: usize, action: &str) {
        // All rows that are chosen, if this one is among them.
        let rows = self.list(Area::Scm).map_or(vec![index], |l| l.meant(index));
        let mut changes: Vec<(usize, Change)> = Vec::new();
        for (at, change) in rows.into_iter().flat_map(|row| self.row_changes(row)) {
            if changes.first().is_none_or(|(first, _)| *first == at) && !changes.iter().any(|(_, c)| *c == change) {
                changes.push((at, change));
            }
        }
        let Some(repository) = changes.first().map(|(r, _)| *r) else { return };
        let changes: Vec<Change> = changes.into_iter().map(|(_, c)| c).collect();
        self.change_action(repository, changes, action);
    }

    fn change_action(&mut self, repository: usize, changes: Vec<Change>, action: &str) {
        match action {
            "git.stageAllMerge" => {
                let (questions, rest) = changes.into_iter().partition(|c| matches!(c.status, Status::Conflict("Deleted By Us" | "Deleted By Them")));
                self.stage_deleted(repository, questions, rest, false);
            }
            "git.stage" | "git.stageAll" | "git.stageAllTracked" | "git.stageAllUntracked" => self.stage(repository, &changes),
            "merge-conflict.accept.all-current" | "merge-conflict.accept.all-incoming" => {
                let take = if action.ends_with("current") { Take::Current } else { Take::Incoming };
                self.decide_files(changes.into_iter().map(|c| c.path).collect(), take);
            }
            "git.unstage" | "git.unstageAll" => self.unstage(repository, &changes),
            "git.clean" | "git.cleanAll" | "git.cleanAllTracked" | "git.cleanAllUntracked" => self.discard(repository, changes),
            "git.openFile" => {
                for change in changes {
                    self.open(&change.path, Show::default());
                }
            }
            "git.openHEADFile" => {
                if let Some(change) = changes.first() {
                    self.open_at_commit(repository, "HEAD", &change.path.clone(), "HEAD");
                }
            }
            "git.openChange" => {
                for change in changes.iter().take(20) {
                    self.open_change(repository, change, Show::default());
                }
            }
            "git.viewChanges" => self.view_group(repository, Group::Working),
            "git.viewStagedChanges" => self.view_group(repository, Group::Index),
            "git.viewUntrackedChanges" => self.view_group(repository, Group::Untracked),
            "git.ignore" => self.ignore_files(repository, &changes),
            "git.revealInExplorer" => {
                if let Some(change) = changes.first() {
                    self.show_viewlet(super::Viewlet::Explorer, true);
                    self.reveal_in_explorer(&change.path.clone());
                }
            }
            _ => {}
        }
    }

    pub fn scm_menu(&mut self, index: usize) -> Vec<Entry> {
        let on_row = |label: &str, action: &'static str| Entry::action(label, move |app: &mut App| app.scm_action(index, action));
        match self.scm.rows.get(index) {
            Some(ScmRow::Group { group, .. }) => {
                let mut out = match group {
                    Group::Index => vec![on_row("Unstage All Changes", "git.unstageAll")],
                    Group::Merge => vec![on_row("Stage All Merge Changes", "git.stageAllMerge")],
                    Group::Untracked => vec![on_row("Discard All Untracked Changes", "git.cleanAllUntracked"), on_row("Stage All Untracked Changes", "git.stageAllUntracked")],
                    _ if self.config.str("git.untrackedChanges") != "mixed" => vec![on_row("Discard All Tracked Changes", "git.cleanAllTracked"), on_row("Stage All Tracked Changes", "git.stageAllTracked")],
                    _ => vec![on_row("Discard All Changes", "git.cleanAll"), on_row("Stage All Changes", "git.stageAll")],
                };
                if self.scm_tree() {
                    out.extend([Entry::Separator, Entry::action("Collapse All", |app: &mut App| app.close_scm_folders())]);
                }
                out
            }
            Some(ScmRow::File { repository, change, .. }) => {
                let group = self.scm.repositories[*repository].state.changes[*change].group;
                let mut out = match group {
                    Group::Merge => vec![on_row("Open File", "git.openFile"), Entry::Separator],
                    _ => vec![on_row("Open Changes", "git.openChange"), on_row("Open File", "git.openFile"), on_row("Open File (HEAD)", "git.openHEADFile"), Entry::Separator],
                };
                match group {
                    Group::Index => out.push(on_row("Unstage Changes", "git.unstage")),
                    Group::Merge => out.extend([
                        on_row("Accept All Current", "merge-conflict.accept.all-current"),
                        on_row("Accept All Incoming", "merge-conflict.accept.all-incoming"),
                        on_row("Stage Changes", "git.stage"),
                    ]),
                    _ => out.extend([on_row("Discard Changes", "git.clean"), on_row("Stage Changes", "git.stage"), on_row("Add to .gitignore", "git.ignore")]),
                }
                out.extend([Entry::Separator, on_row("Reveal in Explorer View", "git.revealInExplorer")]);
                out
            }
            Some(ScmRow::Folder { group, .. }) => match group {
                Group::Index => vec![on_row("Unstage Changes", "git.unstage")],
                Group::Merge => vec![on_row("Stage Changes", "git.stage")],
                _ => vec![on_row("Discard Changes", "git.clean"), on_row("Stage Changes", "git.stage"), on_row("Add to .gitignore", "git.ignore")],
            },
            _ => Vec::new(),
        }
    }

    /// Closes every folder in the list of changes.
    pub fn close_scm_folders(&mut self) {
        loop {
            // Closing one hides those in it, so that they are closed first.
            let open = self.scm.rows.iter().rposition(|row| matches!(row, ScmRow::Folder { open: true, .. }));
            let Some(at) = open else { return };
            self.toggle_scm_row(at);
        }
    }

    // What is done with changes.

    /// Shows a change side by side with what it is compared to, or the file alone where only one
    /// version of it is there.
    pub fn open_change(&mut self, repository: usize, change: &Change, show: Show) {
        let Some(entry) = self.scm.repositories.get(repository) else { return };
        let (old, new) = versions_of(change);
        let root = entry.root.clone();
        let name = super::editors::file_name(&change.path);
        let what = match (change.group, change.status) {
            (_, Status::Deleted) => "Deleted",
            (Group::Index, _) => "Index",
            (_, Status::Untracked) => "Untracked",
            (_, Status::IntentToAdd | Status::Renamed) => "Intent to add",
            (_, Status::TypeChanged) => "Type changed",
            (_, Status::Conflict("Deleted By Us")) => "Theirs",
            (_, Status::Conflict("Deleted By Them")) => "Ours",
            _ => "Working Tree",
        };
        self.open_versions(&root, format!("{name} ({what})"), old, new, show);
    }

    /// Opens two versions of a file beside each other, or the one there is by itself.
    pub fn open_versions(&mut self, root: &Path, title: String, old: Option<Version>, new: Option<Version>, show: Show) {
        if let (None, Some(Version::File(path))) = (&old, &new) {
            return self.open(&path.clone(), show);
        }
        // Going through a list quickly only the last one asked for opens.
        self.scm.opening += 1;
        let round = self.scm.opening;
        if self.go_to_versions(&title, &old, &new, &show) {
            return;
        }
        let git = self.git_at(root);
        let root = root.to_path_buf();
        self.spawn(
            move || {
                let read = |v: &Option<Version>| v.as_ref().map(|v| git.version(v).unwrap_or_default());
                let bytes = (read(&old), read(&new));
                (old, new, bytes)
            },
            move |app, (old, new, (before, now))| {
                if app.scm.opening != round {
                    return;
                }
                let binary = |b: &Option<Vec<u8>>| b.as_ref().is_some_and(|b| crate::text::encoding::is_binary(b));
                if binary(&before) || binary(&now) {
                    let path = new.as_ref().or(old.as_ref()).map(|v| match v { Version::File(p) | Version::At(_, p) => p.clone() }).unwrap_or_default();
                    return app.open_content(super::groups::Content::Binary(path), &show);
                }
                match (before, now) {
                    (Some(before), Some(now)) => {
                        let (left, right) = (app.document_of(&root, &old, &before), app.document_of(&root, &new, &now));
                        let mut diff = super::diff::DiffView::new(title, left, right);
                        diff.stages = matches!((&old, &new), (Some(Version::At(name, _)), Some(Version::File(_))) if name.is_empty());
                        diff.versions = (old, new);
                        app.open_content(super::groups::Content::Diff(Box::new(diff)), &show);
                    }
                    (one, other) => {
                        let (version, bytes) = if one.is_some() { (old, one) } else { (new, other) };
                        let id = app.document_of(&root, &version, &bytes.unwrap_or_default());
                        if let Some(document) = app.documents.get_mut(&id)
                            && let crate::editor::document::Origin::Virtual { title: own, .. } = &mut document.origin
                        {
                            *own = title;
                        }
                        app.open_document(id, &show);
                    }
                }
            },
        );
    }

    /// Goes to the tab that shows some versions already. False when there is none.
    fn go_to_versions(&mut self, title: &str, old: &Option<Version>, new: &Option<Version>, show: &Show) -> bool {
        use super::groups::Content;
        let named = |id: &DocumentId| self.documents.get(id).is_some_and(|d| matches!(&d.origin, crate::editor::document::Origin::Virtual { title: own, .. } if own == title));
        let single = if old.is_none() { new } else { old };
        let index = self.group().tabs.iter().position(|t| match &t.content {
            Content::Diff(diff) => (&diff.versions.0, &diff.versions.1) == (old, new) && old.is_some() && new.is_some(),
            Content::Code(view) => (old.is_none() || new.is_none()) && named(&view.document) && self.scm.versions.get(&view.document).map(|(_, v)| v) == single.as_ref(),
            _ => false,
        });
        let Some(index) = index.filter(|_| !show.beside) else { return false };
        self.group_mut().activate(index);
        if !show.preview && let Some(tab) = self.group_mut().tab_mut() {
            tab.preview = false;
        }
        if !show.keep_focus {
            self.focus_editor();
        }
        self.tab_shown();
        true
    }

    /// The document of a version of a file.
    pub fn document_of(&mut self, root: &Path, version: &Option<Version>, bytes: &[u8]) -> DocumentId {
        match version {
            Some(Version::File(path)) => self.document_at(path).unwrap_or_else(|| self.add_text(path, bytes)),
            Some(Version::At(name, path)) => {
                let title = self.version_name(path, name);
                let id = self.blob(&title, path, bytes);
                self.scm.versions.insert(id, (root.to_path_buf(), Version::At(name.clone(), path.clone())));
                id
            }
            None => self.blob("", Path::new(""), &[]),
        }
    }

    /// What an older version of a file is called.
    fn version_name(&self, path: &Path, at: &str) -> String {
        let name = super::editors::file_name(path);
        match at {
            "" => format!("{name} (Index)"),
            "HEAD" => format!("{name} (HEAD)"),
            at => format!("{name} ({})", at.chars().take(self.hash_length()).collect::<String>()),
        }
    }

    /// How many letters of the name of a commit are shown.
    pub fn hash_length(&self) -> usize {
        self.config.number("git.commitShortHashLength").clamp(4.0, 40.0) as usize
    }

    /// A document for a version of a file that is not on disk.
    fn blob(&mut self, title: &str, path: &Path, bytes: &[u8]) -> DocumentId {
        let (text, _) = crate::text::encoding::decode(bytes, crate::text::encoding::Encoding::Utf8);
        self.virtual_document(title, path, &text)
    }

    /// Something else is staged or checked out: texts that show what is there are read again.
    fn read_versions(&mut self) {
        self.scm.versions.retain(|id, _| self.documents.contains_key(id));
        let mut stamps = std::mem::take(&mut self.scm.version_stamps);
        for repository in &self.scm.repositories {
            let stamp = format!("{:?} {:?}", self.files.meta(&repository.dir.join("index")).ok().and_then(|m| m.modified), repository.state.head.commit);
            if stamps.insert(repository.root.clone(), stamp.clone()).is_none_or(|before| before == stamp) {
                continue;
            }
            let moving = |v: &Version| matches!(v, Version::At(name, _) if name.is_empty() || name == "HEAD" || name.starts_with(':'));
            let wanted: Vec<(DocumentId, Version)> = self.scm.versions.iter().filter(|(_, (root, v))| *root == repository.root && moving(v)).map(|(id, (_, v))| (*id, v.clone())).collect();
            if wanted.is_empty() {
                continue;
            }
            let git = self.git_at(&repository.root);
            self.spawn(
                move || wanted.into_iter().filter_map(|(id, v)| Some((id, git.version(&v)?))).collect::<Vec<_>>(),
                |app, found| {
                    for (id, bytes) in found {
                        let Some(document) = app.documents.get_mut(&id) else { continue };
                        let (text, _) = crate::text::encoding::decode(&bytes, document.encoding);
                        if document.buffer.plain() != *buffer::normalize(&text) {
                            document.reload(&text);
                            app.document_changed(id, None);
                        }
                    }
                },
            );
        }
        self.scm.version_stamps = stamps;
    }

    fn open_at_commit(&mut self, repository: usize, commit: &str, path: &Path, name: &str) {
        let Some(root) = self.scm.repositories.get(repository).map(|r| r.root.clone()) else { return };
        let title = format!("{} ({name})", super::editors::file_name(path));
        self.open_versions(&root, title, Some(Version::At(commit.into(), path.to_path_buf())), None, Show::default());
    }

    /// Runs git for a repository and looks at everything again afterwards. `name` is what the
    /// status bar says meanwhile.
    pub fn git_run(&mut self, repository: usize, name: &'static str, args: Vec<String>, then: impl FnOnce(&mut App, &Reply) + Send + 'static) {
        self.git_work(repository, name, move |git| git.run(&args.iter().map(String::as_str).collect::<Vec<_>>()), then);
    }

    pub fn git_work(&mut self, repository: usize, name: &'static str, work: impl FnOnce(&Git) -> Reply + Send + 'static, then: impl FnOnce(&mut App, &Reply) + Send + 'static) {
        self.git_task(repository, name, work, move |app, reply| {
            if !reply.ok {
                app.git_failed(reply);
            }
            then(app, reply);
        });
    }

    /// The same, leaving it to `then` to tell what went wrong.
    pub fn git_quietly(&mut self, repository: usize, name: &'static str, args: Vec<String>, then: impl FnOnce(&mut App, &Reply) + Send + 'static) {
        self.git_task(repository, name, move |git| git.run(&args.iter().map(String::as_str).collect::<Vec<_>>()), then);
    }

    /// The same for what nobody waits for: git fails where it would ask for a password.
    pub fn git_silently(&mut self, repository: usize, name: &'static str, args: Vec<String>, then: impl FnOnce(&mut App, &Reply) + Send + 'static) {
        let work = move |git: &Git| {
            let mut git = git.clone();
            git.env.retain(|(name, _)| !name.contains("ASKPASS"));
            git.env.extend([("GIT_ASKPASS", "false"), ("SSH_ASKPASS", "false"), ("SSH_ASKPASS_REQUIRE", "force"), ("GIT_TERMINAL_PROMPT", "0")].map(|(a, b)| (a.to_string(), b.to_string())));
            git.run(&args.iter().map(String::as_str).collect::<Vec<_>>())
        };
        self.git_task(repository, name, work, then);
    }

    fn git_task(&mut self, repository: usize, name: &'static str, work: impl FnOnce(&Git) -> Reply + Send + 'static, then: impl FnOnce(&mut App, &Reply) + Send + 'static) {
        let Some(git) = self.git(repository) else { return };
        let root = git.root.clone();
        self.scm.repositories[repository].running.push(name);
        self.spawn(
            move || work(&git),
            move |app, reply| {
                if let Some(repository) = app.scm.repositories.iter_mut().find(|r| r.root == root)
                    && let Some(at) = repository.running.iter().position(|r| *r == name)
                {
                    repository.running.remove(at);
                }
                app.log_git(name, &reply);
                if reply.ok && matches!(name, "Fetch" | "Pull" | "Push" | "Sync") {
                    app.offer_fetching();
                }
                then(app, &reply);
                app.refresh_git();
                app.look_for_changes();
                app.refresh_explorer();
            },
        );
    }

    /// Notes in the log what git was asked and what it answered.
    pub fn log_git(&mut self, name: &str, reply: &Reply) {
        let level = if reply.ok { "info" } else { "error" };
        let asked = if reply.asked.is_empty() { name.to_lowercase() } else { reply.asked.clone() };
        let mut log = format!("[{level}] > git {asked} [{}ms]\n", reply.took.as_millis());
        if !reply.err.is_empty() {
            log.push_str(&reply.err);
            log.push('\n');
        }
        self.output.append("Git", &log);
    }

    /// Keeps something to be done on this thread while others work, and gives it back.
    pub fn park(&mut self, action: Action) -> u32 {
        let id = self.next_id();
        self.scm.parked.insert(id, action);
        id
    }

    pub fn unpark(&mut self, id: u32) -> Option<Action> {
        self.scm.parked.remove(&id)
    }

    pub fn simple(&mut self, name: &'static str, args: &[&str]) {
        let Some(repository) = self.repository() else { return self.no_repository() };
        self.git_run(repository, name, args.iter().map(|a| a.to_string()).collect(), |_, _| {});
    }

    pub fn no_repository(&mut self) {
        self.notify_from("Git", "info", "There are no available repositories", Vec::new());
    }

    fn paths(changes: &[Change]) -> Vec<String> {
        let mut out: Vec<String> = changes.iter().map(|c| c.path.to_string_lossy().into_owned()).collect();
        out.sort();
        out.dedup();
        out
    }

    /// Stages files, after asking about those a merge left undecided.
    pub fn stage(&mut self, repository: usize, changes: &[Change]) {
        let deleted = |c: &Change| matches!(c.status, Status::Conflict("Deleted By Us" | "Deleted By Them"));
        let (questions, rest): (Vec<Change>, Vec<Change>) = changes.iter().cloned().partition(deleted);
        self.with_markers(&rest.clone(), Rc::new(move |app: &mut App| app.stage_deleted(repository, questions.clone(), rest.clone(), true)));
    }

    /// Goes on with staging files, but asks first if there are still markers in them.
    fn with_markers(&mut self, changes: &[Change], then: Action) {
        let undecided = |c: &&Change| matches!(c.status, Status::Conflict("Both Added" | "Both Modified")) && self.files.read(&c.path).is_ok_and(|b| conflicts::has_markers(&String::from_utf8_lossy(&b)));
        let marked: Vec<&Change> = changes.iter().filter(undecided).collect();
        let message = match marked.as_slice() {
            [] => return then(self),
            [one] => format!("Are you sure you want to stage {} with merge conflicts?", super::editors::file_name(&one.path)),
            many => format!("Are you sure you want to stage {} files with merge conflicts?", many.len()),
        };
        self.ask("warning", &message, "", vec![("Yes", then), ("Cancel", Rc::new(|_: &mut App| {}))]);
    }

    /// Asks about each file that is gone on one side, and then stages the others. `asked` tells
    /// that those were asked about already.
    fn stage_deleted(&mut self, repository: usize, mut questions: Vec<Change>, rest: Vec<Change>, asked: bool) {
        if questions.is_empty() {
            if !asked {
                return self.with_markers(&rest.clone(), Rc::new(move |app: &mut App| app.stage_deleted(repository, Vec::new(), rest.clone(), true)));
            }
            if !rest.is_empty() {
                let mut args: Vec<String> = ["add", "-A", "--"].map(String::from).to_vec();
                args.extend(Self::paths(&rest));
                self.git_run(repository, "Add", args, |_, _| {});
            }
            return;
        }
        let one = questions.remove(0);
        let ours = one.status == Status::Conflict("Deleted By Them");
        let (by, side, keep) = if ours { ("them", "us", "Keep Our Version") } else { ("us", "them", "Keep Their Version") };
        let message = format!("File \"{}\" was deleted by {by} and modified by {side}.\n\nWhat would you like to do?", super::editors::file_name(&one.path));
        let go = |what: &[&str]| -> Action {
            let mut args: Vec<String> = what.iter().map(|a| a.to_string()).collect();
            args.push(one.path.to_string_lossy().into_owned());
            let (questions, rest) = (questions.clone(), rest.clone());
            Rc::new(move |app: &mut App| {
                app.git_run(repository, "Add", args.clone(), |_, _| {});
                app.stage_deleted(repository, questions.clone(), rest.clone(), asked);
            })
        };
        self.ask("info", &message, "", vec![(keep, go(&["add", "-A", "--"])), ("Delete File", go(&["rm", "-q", "--"])), ("Cancel", Rc::new(|_: &mut App| {}))]);
    }

    pub fn unstage(&mut self, repository: usize, changes: &[Change]) {
        if changes.is_empty() {
            return;
        }
        let fresh = self.scm.repositories[repository].state.head.commit.is_none();
        let mut args: Vec<String> = if fresh { vec!["rm", "--cached", "-r", "--"] } else { vec!["reset", "-q", "HEAD", "--"] }.into_iter().map(String::from).collect();
        args.extend(Self::paths(changes));
        // A renamed file goes back to being two.
        args.extend(changes.iter().filter_map(|c| c.from.as_ref()).map(|p| p.to_string_lossy().into_owned()));
        self.git_run(repository, "Reset", args, |_, _| {});
    }

    fn discard(&mut self, repository: usize, changes: Vec<Change>) {
        self.discard_then(repository, changes, None);
    }

    /// Asks, takes changes back, and goes on with `then`.
    pub fn discard_then(&mut self, repository: usize, changes: Vec<Change>, then: Option<Action>) {
        let changes: Vec<Change> = changes.into_iter().filter(|c| c.group != Group::Index).collect();
        let (untracked, tracked): (Vec<Change>, Vec<Change>) = changes.into_iter().partition(|c| c.group == Group::Untracked);
        let count = untracked.len() + tracked.len();
        let name = |c: &Change| super::editors::file_name(&c.path);
        let trash = self.config.bool("git.discardUntrackedChangesToTrash") && !self.files.is_remote();
        const LOST: &str = "This is IRREVERSIBLE!\nYour current working set will be FOREVER LOST if you proceed.";
        // What is said about files git does not know yet.
        let new = |many: &[Change]| -> (String, &'static str, String) {
            let one = many.len() == 1;
            let what = if let [one] = many { format!("Are you sure you want to DELETE the following untracked file: '{}'?", name(one)) } else { format!("Are you sure you want to DELETE the {} untracked files?", many.len()) };
            if trash {
                return (what, if one { "You can restore this file from the Trash." } else { "You can restore these files from the Trash." }, "Move to Trash".into());
            }
            let gone = if one { "This file will be FOREVER LOST if you proceed." } else { "These files will be FOREVER LOST if you proceed." };
            (format!("{what}\n\nThis is IRREVERSIBLE!\n{gone}"), "", if one { "Delete File".into() } else { format!("Delete All {} Files", many.len()) })
        };
        let go = |tracked: &[Change], untracked: &[Change]| -> Action {
            let (tracked, untracked, then) = (tracked.to_vec(), untracked.to_vec(), then.clone());
            Rc::new(move |app: &mut App| app.discard_now(repository, &tracked, &untracked, trash, then.clone()))
        };
        let cancel = || -> (&str, Action) { ("Cancel", Rc::new(|_: &mut App| {})) };
        match (tracked.as_slice(), untracked.as_slice()) {
            ([], []) => {}
            ([], many) => {
                let (message, detail, yes) = new(many);
                self.ask("warning", &message, detail, vec![(&yes, go(&[], many)), cancel()]);
            }
            (many, []) => {
                let restored = many.iter().all(|c| c.status == Status::Deleted);
                let (message, yes) = match (many, restored) {
                    ([one], true) => (format!("Are you sure you want to restore '{}'?", name(one)), "Restore File".to_string()),
                    ([one], false) => (format!("Are you sure you want to discard changes in '{}'?", name(one)), "Discard File".into()),
                    (many, true) => (format!("Are you sure you want to restore ALL {} files?", many.len()), format!("Restore All {} Files", many.len())),
                    (many, false) => (format!("Are you sure you want to discard ALL changes in {} files?\n\n{LOST}", many.len()), format!("Discard All {} Files", many.len())),
                };
                self.ask("warning", &message, "", vec![(&yes, go(many, &[])), cancel()]);
            }
            (known, new_ones) => {
                let (message, detail, _) = new(new_ones);
                let (rest, only) = match known {
                    [one] => (format!("Are you sure you want to discard changes in '{}'?", name(one)), "Discard 1 Tracked File".to_string()),
                    many => (format!("Are you sure you want to discard ALL changes in {} files?", many.len()), format!("Discard All {} Tracked Files", many.len())),
                };
                let message = format!("{message} {detail}\n\n{rest}\n\n{LOST}");
                let all = format!("Discard All {count} Files");
                self.ask("warning", &message, "", vec![(&only, go(known, &[])), (&all, go(known, new_ones)), cancel()]);
            }
        }
    }

    fn discard_now(&mut self, repository: usize, tracked: &[Change], untracked: &[Change], trash: bool, then: Option<Action>) {
        for change in untracked {
            let done = if trash { self.files.trash(&change.path) } else { self.files.delete(&change.path) };
            if let Err(error) = done {
                self.error(&format!("Unable to delete '{}': {error}", self.relative(&change.path)));
            }
        }
        // Text that was changed here and not saved goes as well.
        for change in tracked {
            if let Some(id) = self.document_at(&change.path) && let Some(document) = self.documents.get_mut(&id) {
                document.buffer.mark_saved();
            }
        }
        let then = then.map(|then| self.park(then));
        let go_on = move |app: &mut App| {
            if let Some(then) = then.and_then(|key| app.unpark(key)) {
                then(app);
            }
        };
        if tracked.is_empty() {
            self.refresh_git();
            self.refresh_explorer();
            return go_on(self);
        }
        let mut args: Vec<String> = ["checkout", "-q", "--"].map(String::from).to_vec();
        args.extend(App::paths(tracked));
        self.git_run(repository, "Checkout", args, move |app, reply| {
            if reply.ok {
                go_on(app);
            }
        });
    }

    fn ignore_files(&mut self, repository: usize, changes: &[Change]) {
        let root = self.scm.repositories[repository].root.clone();
        let file = root.join(".gitignore");
        let mut text = self.files.read(&file).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        for change in changes {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            let relative = change.path.strip_prefix(&root).unwrap_or(&change.path).to_string_lossy().replace(['[', ']'], "?");
            text.push_str(&format!("{relative}\n"));
        }
        match self.files.write(&file, text.as_bytes()) {
            Ok(()) => self.open(&file, Show::default()),
            Err(error) => self.error(&format!("Could not write .gitignore: {error}")),
        }
        self.refresh_git();
    }

    /// Keeps what was typed for the next commit over the end of the program, as VS Code does.
    pub fn save_message(&mut self, root: &Path) {
        let Some(repository) = self.scm.repositories.iter().find(|r| r.root == *root) else { return };
        let text = repository.message.text().to_string();
        self.remember(&format!("scm.message:{}", root.display()), serde_json::json!(text));
    }

    /// The change of the active file, if git knows of one.
    fn active_change(&self, group: impl Fn(Group) -> bool) -> Option<(usize, Change)> {
        let path = self.active_path()?;
        let at = self.scm.of(&path)?;
        let changes = &self.scm.repositories[at].state.changes;
        changes.iter().find(|c| c.path == path && group(c.group)).cloned().map(|c| (at, c))
    }

    /// Puts the changed lines the selection touches into the index, or takes them back.
    fn selected_ranges(&mut self, revert: bool) {
        let Some((view, document)) = self.active() else { return };
        let (Some(path), Some(base)) = (document.path().map(Path::to_path_buf), document.base.clone()) else { return };
        let lines: Vec<(usize, usize)> = view.selections.iter().map(|s| (document.buffer.line_of(s.start()), document.buffer.line_of(s.end()))).collect();
        let now = document.buffer.plain();
        let id = document.id;
        let hunks = diff::lines(&base, &now, false);
        let touched = |h: &diff::Hunk| lines.iter().any(|(from, to)| if h.new.is_empty() { *from <= h.new.start && h.new.start <= *to + 1 } else { *from < h.new.end && h.new.start <= *to });
        self.apply_hunks(&path, id, &base, &now, &hunks.into_iter().filter(touched).collect::<Vec<_>>(), revert);
    }

    /// Stages some of the changes of a file, or undoes them in the text.
    pub fn apply_hunks(&mut self, path: &Path, id: DocumentId, base: &str, now: &str, hunks: &[diff::Hunk], revert: bool) {
        if hunks.is_empty() {
            return;
        }
        let text = super::diff::with_lines(base, now, hunks, revert);
        if revert { self.replace_text(id, &text) } else { self.stage_text(path, id, &text) }
    }

    /// Makes a text what is staged of a file, written the way the document is.
    pub fn stage_text(&mut self, path: &Path, id: DocumentId, text: &str) {
        let Some(at) = self.scm.of(path) else { return };
        let Some(document) = self.documents.get(&id) else { return };
        let text = if document.buffer.eol == buffer::Eol::Crlf { text.replace('\n', "\r\n") } else { text.to_string() };
        let bytes = document.encoding.encode(&text);
        let path = path.to_path_buf();
        self.git_work(at, "Add", move |git| git.stage_contents(&path, &bytes), |_, _| {});
    }

    /// Runs a command of source control. False when `id` is not one.
    pub fn git_command(&mut self, id: &str) -> bool {
        if (id.starts_with("git.") || id == "scm.acceptInput") && self.git_flow_command(id) {
            return true;
        }
        let staged = |g: Group| g == Group::Index;
        let unstaged = |g: Group| g != Group::Index;
        match id {
            "git.refresh" => {
                self.scm.repositories.iter_mut().for_each(|r| r.read_for = None);
                self.scm.bases.clear();
                self.refresh_git();
            }
            "workbench.scm.action.graph.pickHistoryItemRefs" => self.pick_history(),
            "workbench.scm.action.graph.revealCurrentHistoryItem" => {
                let commits = self.repository().and_then(|r| self.scm.repositories.get(r)).map(|r| &r.commits);
                let at = commits.and_then(|commits| self.scm.graph_rows.iter().position(|row| matches!(row, GraphRow::Commit(c) if commits.get(*c).is_some_and(|c| c.head))));
                if let Some(at) = at {
                    self.list_mut(Area::Graph).focus_on(at);
                }
            }
            "git.viewChanges" | "git.viewStagedChanges" | "git.viewUntrackedChanges" => {
                let Some(at) = self.repository() else { self.no_repository(); return true };
                self.change_action(at, Vec::new(), id);
            }
            "git.stageAll" | "git.stageAllTracked" | "git.stageAllUntracked" | "git.stageAllMerge" | "git.unstageAll" | "git.cleanAll" | "git.cleanAllTracked" | "git.cleanAllUntracked" => {
                let Some(at) = self.repository() else { self.no_repository(); return true };
                let wanted = |c: &&Change| match id {
                    "git.unstageAll" => staged(c.group),
                    "git.stageAllMerge" => c.group == Group::Merge,
                    _ if id.ends_with("Tracked") => c.group == Group::Working,
                    _ if id.ends_with("Untracked") => c.group == Group::Untracked,
                    _ => matches!(c.group, Group::Working | Group::Untracked),
                };
                let changes: Vec<Change> = self.scm.repositories[at].state.changes.iter().filter(wanted).cloned().collect();
                self.change_action(at, changes, id);
            }
            "git.stage" | "git.clean" | "git.openChange" | "git.openHEADFile" | "git.ignore" => {
                match self.active_change(unstaged).or_else(|| self.active_change(staged).filter(|_| id != "git.clean")) {
                    Some((at, change)) => self.change_action(at, vec![change], id),
                    None if id == "git.openHEADFile" => {
                        if let Some((at, path)) = self.active_path().and_then(|p| Some((self.scm.of(&p)?, p))) {
                            self.open_at_commit(at, "HEAD", &path, "HEAD");
                        }
                    }
                    None => self.inform("There are no changes in the active file."),
                }
            }
            "git.unstage" => {
                if let Some((at, change)) = self.active_change(staged) {
                    self.change_action(at, vec![change], id);
                }
            }
            "git.openFile" => {
                if let Some(path) = self.active_path() {
                    let at = self.active().map(|(v, d)| d.buffer.position(v.head())).map(|p| (p.line, p.column));
                    self.open_from_diff(&path, at);
                }
            }
            "git.stageSelectedRanges" => self.selected_ranges(false),
            "git.revertSelectedRanges" => self.selected_ranges(true),
            "git.openAllChanges" => {
                let Some(at) = self.repository() else { self.no_repository(); return true };
                let changes: Vec<Change> = self.scm.repositories[at].state.changes.iter().filter(|c| unstaged(c.group)).cloned().collect();
                self.change_action(at, changes, "git.openChange");
            }
            "workbench.scm.action.setTreeViewMode" | "workbench.scm.action.setListViewMode" => {
                self.scm.tree = Some(id.contains("Tree"));
                self.scm_changed();
            }
            _ if id.starts_with("workbench.scm.action.setSortKey.") => {
                self.scm.sort = id.rsplit('.').next().map(str::to_string);
                self.scm_changed();
            }
            _ => return false,
        }
        true
    }

    /// Goes from a comparison to the file itself.
    fn open_from_diff(&mut self, path: &Path, at: Option<(usize, usize)>) {
        match self.document_at(path).filter(|id| self.documents[id].path() == Some(path) && !matches!(self.documents[id].origin, crate::editor::document::Origin::Virtual { .. })) {
            Some(id) => self.open_document(id, &Show { at, ..Show::default() }),
            None => self.open(path, Show { at, ..Show::default() }),
        }
    }

    // Painting.

    pub fn paint_scm(&mut self, p: &mut Painter<Hit>, rect: Rect) {
        if self.scm.repositories.is_empty() {
            return self.paint_no_repository(p, rect);
        }
        let there = |name: &str| !self.sidebar.hidden.iter().any(|h| h == name);
        let (has_changes, has_graph) = (there("changes") || !there("graph"), there("graph"));
        let changes = has_changes && self.sidebar.open.contains(&"changes");
        let graph = has_graph && self.sidebar.open.contains(&"graph");
        let heads = (u8::from(has_changes) + u8::from(has_graph)) as f32 * ROW;
        let half = ((rect.h - heads) / 2.0).floor();
        let (upper, lower) = match (changes, graph) {
            (true, true) => (half, rect.h - heads - half),
            (true, false) => (rect.h - heads, 0.0),
            (false, true) => (0.0, rect.h - heads),
            _ => (0.0, 0.0),
        };
        let head = Rect::new(rect.x, rect.y, rect.w, ROW);
        if has_changes {
            self.paint_section(p, head, ("changes", "Changes"), changes, true, if changes { 82.0 } else { 0.0 });
        }
        let ink = self.color("icon.foreground");
        if changes {
            let mut x = head.right() - 33.0;
            for (icon, tooltip, hit) in [
                ("ellipsis", "More Actions...", Hit::command("ttycode.scm.more")),
                ("refresh", "Refresh", Hit::command("git.refresh")),
                ("check", "Commit", Hit::command("git.commit")),
            ] {
                self.paint_action(p, Rect::new(x, head.y, 22.0, 22.0), icon, ink, tooltip, hit);
                x -= 24.0;
            }
            self.paint_changes(p, Rect::new(rect.x, head.bottom(), rect.w, upper));
        }
        if !has_graph {
            return;
        }
        let above = if has_changes { ROW + upper } else { 0.0 };
        let head = Rect::new(rect.x, if graph { rect.y + above } else if has_changes { rect.bottom() - ROW } else { rect.y }, rect.w, ROW);
        let published = self.repository().and_then(|r| self.scm.repositories.get(r)).is_some_and(|r| r.state.head.upstream.is_some());
        let push = if published { ("repo-push", "Push", "git.push") } else { ("cloud-upload", "Publish Branch", "git.publish") };
        let mut actions = vec![
            ("ellipsis", "More Actions...", "ttycode.scm.more"),
            ("refresh", "Refresh", "git.refresh"),
            push,
            ("repo-pull", "Pull", "git.pull"),
            ("repo-fetch", "Fetch From All Remotes", "git.fetchAll"),
            ("target", "Go to Current History Item", "workbench.scm.action.graph.revealCurrentHistoryItem"),
        ];
        let least = 24.0 + p.measure("G…", Ink::new(11.0, ink).font);
        actions.truncate(if graph { ((head.w - 9.0 - least) / 24.0).max(0.0) as usize } else { 0 });
        self.paint_section(p, head, ("graph", "Graph"), graph, !has_changes, 24.0 * actions.len() as f32 + if graph { 9.0 } else { 0.0 });
        if graph {
            let mut x = head.right() - 33.0;
            for (icon, tooltip, command) in actions {
                // Nothing can be pulled from nowhere.
                let off = command == "git.pull" && !published;
                self.paint_action(p, Rect::new(x, head.y, 22.0, 22.0), icon, if off { ink.alpha(ink.a * 0.6) } else { ink }, tooltip, if off { Hit::Nothing } else { Hit::command(command) });
                x -= 24.0;
            }
            // Which branches the graph has.
            let label = match &self.scm.shown {
                None => "Auto".to_string(),
                Some(refs) if refs.is_empty() => "All".into(),
                Some(refs) => refs.len().to_string(),
            };
            let text = Ink::new(11.0, ink);
            let width = p.measure(&label, text.font);
            let place = Rect::new(x + 22.0 - width - 20.0, head.y + 1.0, width + 22.0, 20.0);
            if place.x > head.x + 70.0 {
                if self.hovered(place) {
                    p.rounded(place, 6.0, self.color("toolbar.hoverBackground"));
                }
                p.icon(Rect::new(place.x + 2.0, place.y, 16.0, place.h), codicon("git-branch"), 16.0, ink);
                p.text(Rect::new(place.x + 18.0, place.y, width, place.h), &label, text);
                p.region_with(place, Hit::command("workbench.scm.action.graph.pickHistoryItemRefs"), Pointer::Hand, Some("Select History Item References to view".into()));
            }
            self.read_history(false);
            self.paint_graph(p, Rect::new(rect.x, head.bottom(), rect.w, lower));
        }
    }

    fn paint_changes(&mut self, p: &mut Painter<Hit>, rect: Rect) {
        let lines = |r: &Repository| r.message.text().split('\n').count().clamp(1, 10) as f32;
        let heights: Vec<f32> = self
            .scm
            .rows
            .iter()
            .map(|row| match row {
                ScmRow::Message(at) => 17.0 + 18.0 * self.scm.repositories.get(*at).map_or(1.0, lines),
                ScmRow::Button(_) => 35.0,
                _ => ROW,
            })
            .collect();
        self.list_mut(Area::Scm).layout_rows(heights.into_iter(), rect.h);
        let special: Vec<usize> = self.scm.rows.iter().enumerate().filter(|(_, r)| matches!(r, ScmRow::Message(_) | ScmRow::Button(_))).map(|(i, _)| i).collect();
        self.paint_laid_out(p, Area::Scm, rect, &|index| !special.contains(&index));
        p.clipped(rect, |p| {
            for index in special {
                let Some(place) = self.list(Area::Scm).map(|l| l.rect(rect, index)) else { continue };
                if place.bottom() < rect.y || place.y > rect.bottom() {
                    continue;
                }
                match self.scm.rows[index] {
                    ScmRow::Message(at) => self.paint_message(p, at, Rect::new(place.x + 19.0, place.y + 4.0, place.w - 31.0, place.h - 9.0)),
                    ScmRow::Button(at) => self.paint_commit(p, at, Rect::new(place.x + 19.0, place.y + 5.0, place.w - 31.0, 24.0)),
                    _ => {}
                }
            }
        });
    }

    fn paint_message(&mut self, p: &mut Painter<Hit>, at: usize, place: Rect) {
        let theme = self.theme.clone();
        let focused = self.focus == Focus::Field(FieldId::Message(at));
        let Some(repository) = self.scm.repositories.get_mut(at) else { return };
        let branch = repository.state.head.branch.clone().unwrap_or_else(|| "HEAD".into());
        let placeholder = format!("Message (Ctrl+Enter to commit on \"{branch}\")");
        let look = Look { placeholder: &placeholder, focused, size: 13.0, invalid: false, right: 0.0, letters: if self.config.str("scm.inputFontFamily") == "editor" { super::field::Letters::Own } else { super::field::Letters::System } };
        repository.message.paint(p, place, &theme, look, Hit::Field(FieldId::Message(at)));
    }

    /// Whether there is something a commit would take, by what the settings let it take.
    fn has_to_commit(&self, state: &State) -> bool {
        let (smart, suggest) = (self.config.bool("git.enableSmartCommit"), self.config.bool("git.suggestSmartCommit"));
        let tracked = self.config.str("git.smartCommitChanges") == "tracked";
        let mixed = self.config.str("git.untrackedChanges") == "mixed";
        state.changes.iter().any(|c| match c.group {
            Group::Index => true,
            Group::Working => smart || suggest,
            Group::Untracked => mixed && if smart { !tracked } else { suggest },
            Group::Merge => false,
        })
    }

    /// The button below the message: commit, publish or synchronize, whatever is next.
    fn paint_commit(&mut self, p: &mut Painter<Hit>, at: usize, place: Rect) {
        let Some(repository) = self.scm.repositories.get(at) else { return };
        let state = repository.state.clone();
        let busy = !repository.running.is_empty();
        let head = &state.head;
        let shows = |what: &str| self.config.get("git.showActionButton").get(what).and_then(|v| v.as_bool()).unwrap_or(true);
        let ready = self.has_to_commit(&state);
        let begun = matches!(state.unfinished, Some(Unfinished::Merge | Unfinished::Rebase));
        let branch = head.branch.clone().unwrap_or_default();
        let (icon, label, command, more, tooltip) = if !ready && !begun && head.branch.is_some() && head.upstream.is_none() && shows("publish") {
            ("cloud-upload", "Publish Branch".to_string(), "git.publish", false, format!("Publish Branch \"{branch}\""))
        } else if !ready && !begun && head.ahead + head.behind > 0 && shows("sync") {
            let mut label = "Sync Changes".to_string();
            if head.behind > 0 {
                label.push_str(&format!(" {}\u{2193}", head.behind));
            }
            if head.ahead > 0 {
                label.push_str(&format!("{}{}\u{2191}", if head.behind > 0 { "" } else { " " }, head.ahead));
            }
            ("sync", label, "git.sync", false, self.sync_tooltip(head))
        } else if !shows("commit") {
            return;
        } else {
            let command = if ready || begun && state.count(Group::Merge) == 0 { "git.commit" } else { "" };
            match state.unfinished {
                Some(Unfinished::Rebase) => ("check", "Continue".to_string(), command, false, "Continue Rebase".to_string()),
                Some(Unfinished::Merge) => ("check", "Continue".to_string(), command, false, "Continue Merge".to_string()),
                _ if head.branch.is_none() => ("check", "Commit".to_string(), command, false, "Commit Changes".to_string()),
                _ => ("check", "Commit".to_string(), command, true, format!("Commit Changes on \"{branch}\"")),
            }
        };
        let enabled = !busy && !command.is_empty();
        let place = if command == "git.sync" { Rect { y: place.y - 2.0, h: place.h + 4.0, ..place } } else { place };
        let theme = self.theme.clone();
        let fade = if enabled { 1.0 } else { 0.4 };
        let back = theme.color("button.background");
        let ink = theme.color("button.foreground");
        let hovered = enabled && self.hovered(place);
        p.rounded(place, 4.0, if hovered { theme.color("button.hoverBackground") } else { back.alpha(back.a * fade) });
        let main = Rect::new(place.x, place.y, place.w - if more { 25.0 } else { 0.0 }, place.h);
        let text = Ink::new(11.7, ink.alpha(ink.a * fade));
        let icon = if busy { "loading" } else { icon };
        // Arrows in it are icons, which make it higher.
        let sync = command == "git.sync";
        let text = if sync { Ink::new(12.0, text.color) } else { text };
        let arrows = label.matches(['\u{2193}', '\u{2191}']).count();
        let words: Vec<&str> = label.split_inclusive(['\u{2193}', '\u{2191}']).collect();
        let gap = if sync { 20.0 } else { 18.5 };
        let width = gap + words.iter().map(|w| p.measure(w.trim_end_matches(['\u{2193}', '\u{2191}']), text.font)).sum::<f32>() + 17.0 * arrows as f32;
        let x = (main.x + (main.w - width) / 2.0).ceil();
        p.icon(Rect::new(x, main.y, 16.0, main.h), codicon(icon), 16.0, text.color);
        let mut at = x + gap;
        for word in words {
            let said = word.trim_end_matches(['\u{2193}', '\u{2191}']);
            at += p.text(Rect::new(at, main.y, width, main.h), said, text);
            if said.len() < word.len() {
                p.icon(Rect::new(at, main.y, 13.0, main.h), codicon(if word.ends_with('\u{2193}') { "arrow-down" } else { "arrow-up" }), 13.0, text.color);
                at += 17.0;
            }
        }
        if enabled {
            p.region_with(main, Hit::command(command), Pointer::Hand, Some(tooltip));
        }
        if more {
            p.vline(place.right() - 25.0, place.y + 4.0, 16.0, theme.get("button.separator").unwrap_or(ink.alpha(0.4)));
            let spot = Rect::new(place.right() - 24.0, place.y, 24.0, place.h);
            p.icon(spot, codicon("chevron-down"), 16.0, text.color);
            p.region_with(spot, Hit::command("ttycode.scm.commitActions"), Pointer::Hand, Some("More Actions...".into()));
        }
    }

    /// What synchronizing would do, as the status bar and the button tell it.
    pub fn sync_tooltip(&self, head: &git::Head) -> String {
        let (Some(_), Some(there)) = (&head.branch, &head.upstream) else { return "Synchronize Changes".into() };
        match (head.behind, head.ahead) {
            (0, 0) => "Synchronize Changes".into(),
            (0, ahead) => format!("Push {ahead} commits to {there}"),
            (behind, 0) => format!("Pull {behind} commits from {there}"),
            (behind, ahead) => format!("Pull {behind} and push {ahead} commits between {there}"),
        }
    }

    fn paint_no_repository(&mut self, p: &mut Painter<Hit>, rect: Rect) {
        let ink = Ink::new(13.0, self.color("sideBar.foreground"));
        let (text, buttons): (&str, &[(&str, &'static str)]) = if self.folders.is_empty() {
            ("In order to use Git features, you can open a folder containing a Git repository or clone from a URL.", &[("Open Folder", "workbench.action.files.openFolder"), ("Clone Repository", "git.clone")])
        } else if !self.scm.looked {
            ("Scanning folder for Git repositories...", &[])
        } else {
            ("The folder currently open doesn't have a Git repository. You can initialize a repository which will enable source control features powered by Git.", &[("Initialize Repository", "git.init")])
        };
        let mut y = rect.y + 8.0;
        for line in super::popups::wrap(p, text, ink, rect.w - 40.0) {
            p.text(Rect::new(rect.x + 20.0, y, rect.w - 40.0, 18.0), &line, ink);
            y += 18.0;
        }
        y += 10.0;
        for (label, command) in buttons {
            self.paint_button(p, Rect::new(rect.x + 20.0, y, rect.w - 40.0, 26.0), label, true, Hit::command(command));
            y += 36.0;
        }
    }

    // The graph.

    pub fn graph_row(&self, index: usize) -> Option<Row> {
        let repository = self.scm.repositories.get(self.repository()?)?;
        Some(match self.scm.graph_rows.get(index)? {
            // Painted by `paint_graph`; this is for the keyboard.
            GraphRow::Commit(at) => Row { open: Some(self.scm.opened.contains(&repository.commits.get(*at)?.id)), ..Row::new(0, repository.commits.get(*at)?.subject()) },
            GraphRow::File { commit, change } => {
                let change = repository.changed.get(&repository.commits.get(*commit)?.id)?.get(*change)?;
                let relative = change.path.strip_prefix(&repository.root).unwrap_or(&change.path);
                let folder = relative.parent().map(|p| p.display().to_string()).unwrap_or_default();
                Row {
                    icon: RowIcon::File(change.path.clone()),
                    description: folder,
                    letter: Some((change.status.letter().into(), self.color(change.status.color(true)))),
                    strike: change.status == Status::Deleted,
                    tooltip: relative.display().to_string(),
                    ..Row::new(1, super::editors::file_name(&change.path))
                }
            }
            GraphRow::More => Row::new(0, "Load More..."),
        })
    }

    pub fn toggle_graph_row(&mut self, index: usize) {
        let Some(at) = self.repository() else { return };
        let Some(GraphRow::Commit(commit)) = self.scm.graph_rows.get(index) else { return };
        let id = self.scm.repositories[at].commits[*commit].id.clone();
        if self.scm.opened.remove(&id) {
            return self.graph_changed();
        }
        self.scm.opened.insert(id.clone());
        if self.scm.repositories[at].changed.contains_key(&id) {
            return self.graph_changed();
        }
        let Some(git) = self.git(at) else { return };
        let root = git.root.clone();
        let between = self.scm.repositories[at].between(&id);
        self.spawn(
            { let id = id.clone(); move || match between { Some((old, new)) => git.changed_between(Some(&old), &new), None => git.changed_in(&id) } },
            move |app, changes| {
                if let Some(repository) = app.scm.repositories.iter_mut().find(|r| r.root == root) {
                    repository.changed.insert(id, changes);
                }
                app.graph_changed();
            },
        );
    }

    pub fn open_graph_row(&mut self, index: usize, how: Opened) {
        let Some(at) = self.repository() else { return };
        match self.scm.graph_rows.get(index) {
            Some(GraphRow::Commit(_)) if how == Opened::Preview => self.toggle_graph_row(index),
            Some(GraphRow::Commit(commit)) => {
                let commit = self.scm.repositories[at].commits[*commit].clone();
                self.show_commit_as(at, &commit, &Show { preview: true, beside: how == Opened::Beside, ..Show::default() });
            }
            Some(GraphRow::File { commit, change }) => {
                let repository = &self.scm.repositories[at];
                let commit = repository.commits[*commit].clone();
                let Some(change) = repository.changed.get(&commit.id).and_then(|c| c.get(*change)).cloned() else { return };
                let show = Show { preview: how == Opened::Preview, keep_focus: how == Opened::Preview, beside: how == Opened::Beside, ..Show::default() };
                let (old, new) = repository.between(&commit.id).map_or((commit.parents.first().cloned(), commit.id.clone()), |(old, new)| (Some(old), new));
                self.open_commit_change(at, &new, old.as_deref(), &change, &show);
            }
            Some(GraphRow::More) => self.read_history(true),
            None => {}
        }
    }

    /// What a commit did to one file.
    pub fn open_commit_change(&mut self, at: usize, commit: &str, parent: Option<&str>, change: &Change, show: &Show) {
        let Some(root) = self.scm.repositories.get(at).map(|r| r.root.clone()) else { return };
        let (old, new) = versions_between(change, parent, commit);
        let title = [&old, &new].into_iter().flatten().filter_map(|v| match v { Version::At(name, path) => Some(self.version_name(path, name)), Version::File(_) => None }).collect::<Vec<_>>().join(" ↔ ");
        self.open_versions(&root, title, old, new, show.clone());
    }

    /// Opens all that a commit changed.
    pub fn show_commit(&mut self, at: usize, commit: &Commit) {
        self.show_commit_as(at, commit, &Show { preview: true, ..Show::default() });
    }

    pub fn show_commit_as(&mut self, at: usize, commit: &Commit, show: &Show) {
        if let Some((old, new)) = self.scm.repositories.get(at).and_then(|r| r.between(&commit.id)) {
            let short = |id: &str| id.chars().take(self.hash_length()).collect::<String>();
            let title = format!("{} - {} ↔ {}", commit.subject(), short(&old), short(&new));
            return self.open_states(at, title, Some(old), new, show);
        }
        let title = format!("{} - {}", commit.id.chars().take(self.hash_length()).collect::<String>(), commit.subject());
        self.open_states(at, title, commit.parents.first().cloned(), commit.id.clone(), show);
    }

    /// Opens all that is different between two states of a repository; without the first, all that
    /// is in the second.
    fn open_states(&mut self, at: usize, title: String, old: Option<String>, new: String, show: &Show) {
        let Some(git) = self.git(at) else { return };
        let source = Source::States { root: git.root.clone(), name: format!("{}..{new}", old.as_deref().unwrap_or_default()) };
        let show = show.clone();
        self.spawn(
            { let (old, new) = (old.clone(), new.clone()); move || git.changed_between(old.as_deref(), &new) },
            move |app, changes| {
                let files = changes.iter().map(|c| versions_between(c, old.as_deref(), &new)).map(|(a, b)| FileDiff::new(a, b)).collect();
                app.open_multi(title, source, files, &show);
            },
        );
    }

    /// Opens what was put aside.
    pub fn show_stash(&mut self, at: usize, stash: &git::Stash) {
        let Some(git) = self.git(at) else { return };
        let title = format!("Git Stash #{}: {}", stash.index, stash.label);
        let stash = stash.clone();
        self.spawn(
            { let stash = stash.clone(); move || {
                // Files git did not know are in a commit of their own.
                let new = stash.parents.get(2).map(|p| git.changed_between(None, p)).unwrap_or_default();
                (git.changed_between(stash.parents.first().map(String::as_str), &stash.commit), new, git.root)
            } },
            move |app, (changes, new, root)| {
                let old = stash.parents.first().map(String::as_str);
                let mut files: Vec<FileDiff> = changes.iter().map(|c| versions_between(c, old, &stash.commit)).map(|(a, b)| FileDiff::new(a, b)).collect();
                if let Some(untracked) = stash.parents.get(2) {
                    files.extend(new.iter().map(|c| versions_between(c, None, untracked)).map(|(a, b)| FileDiff::new(a, b)));
                }
                // As git lists both together.
                files.sort_by(|a, b| a.path.as_os_str().as_encoded_bytes().cmp(b.path.as_os_str().as_encoded_bytes()));
                if !files.is_empty() {
                    app.open_multi(title, Source::Stash { root, commit: stash.commit }, files, &Show { preview: true, ..Show::default() });
                }
            },
        );
    }

    pub fn graph_menu(&mut self, index: usize) -> Vec<Entry> {
        let Some(at) = self.repository() else { return Vec::new() };
        let Some(GraphRow::Commit(commit)) = self.scm.graph_rows.get(index) else { return Vec::new() };
        let repository = &self.scm.repositories[at];
        let commit = Rc::new(repository.commits[*commit].clone());
        let entry = |label: &str, act: fn(&mut App, usize, &Commit)| {
            let commit = commit.clone();
            Entry::action(label, move |app: &mut App| act(app, at, &commit))
        };
        // The branches and tags on this commit.
        let named = |kinds: &[RefKind], act: fn(&mut App, usize, RefKind, &str)| -> Vec<Entry> {
            let found = commit.refs.iter().filter(|(kind, _)| kinds.contains(kind));
            found.map(|(kind, name)| { let (kind, name) = (*kind, name.clone()); Entry::action(&name.clone(), move |app: &mut App| act(app, at, kind, &name)) }).collect()
        };
        let mut out = vec![entry("Open Changes", |app, at, commit| app.show_commit(at, commit)), Entry::Separator];
        if repository.between(&commit.id).is_some() {
            out.truncate(1);
            return out;
        }
        let checkout = named(&[RefKind::Branch, RefKind::Remote, RefKind::Tag], |app, at, kind, name| {
            let one = app.git(at).and_then(|g| g.refs().into_iter().find(|r| r.kind == kind && r.name == name));
            if let Some(one) = one {
                app.checkout(at, &one, false);
            }
        });
        if !checkout.is_empty() {
            out.push(Entry::submenu("Checkout", checkout));
        }
        out.push(entry("Checkout (Detached)", |app, at, commit| app.checkout_with(at, vec!["checkout".into(), "-q".into(), "--detach".into(), commit.id.clone()], false)));
        out.extend([Entry::Separator, entry("Create Branch...", |app, _, commit| app.create_branch(Some(commit.id.clone()), false))]);
        let branches = named(&[RefKind::Branch, RefKind::Remote], |app, at, kind, name| app.delete_ref(at, kind, name));
        if !branches.is_empty() {
            out.push(Entry::submenu("Delete Branch", branches));
        }
        out.extend([Entry::Separator, entry("Create Tag...", |app, _, commit| app.create_tag(Some(commit.id.clone())))]);
        let tags = named(&[RefKind::Tag], |app, at, _, name| app.git_run(at, "DeleteTag", vec!["tag".into(), "-d".into(), name.into()], |_, _| {}));
        if !tags.is_empty() {
            out.push(Entry::submenu("Delete Tag", tags));
        }
        let upstream = repository.state.head.upstream.clone();
        let with_remote = { let (commit, upstream) = (commit.clone(), upstream.clone()); Entry::action("Compare with Remote", move |app: &mut App| if let Some(remote) = &upstream { app.compare_commits(at, remote, &commit.id, remote, commit.short()) }) };
        let with_base = {
            let commit = commit.clone();
            Entry::action("Compare with Merge Base", move |app: &mut App| {
                let Some(git) = app.git(at) else { return };
                let base = git.run(&["merge-base", "@{upstream}", &commit.id]).text().trim().to_string();
                if !base.is_empty() {
                    app.compare_commits(at, &base, &commit.id, base.get(..7).unwrap_or(&base), commit.short());
                }
            })
        };
        out.extend([
            Entry::Separator,
            entry("Cherry Pick", |app, at, commit| app.git_run(at, "CherryPick", vec!["cherry-pick".into(), commit.id.clone()], |_, _| {})),
            Entry::Separator,
            with_remote.enabled(upstream.is_some()),
            with_base.enabled(upstream.is_some()),
            entry("Compare with...", |app, at, commit| app.compare_with_ref(at, commit)),
            Entry::Separator,
            entry("Copy Commit Hash", |app, _, commit| app.clipboard.write_text(&commit.id)),
            entry("Copy Commit Message", |app, _, commit| app.clipboard.write_text(&commit.message)),
        ]);
        out
    }

    /// Shows what is different between two commits.
    pub fn compare_commits(&mut self, at: usize, left: &str, right: &str, left_name: &str, right_name: &str) {
        let Some(git) = self.git(at) else { return };
        let (old, new) = (left.to_string(), right.to_string());
        let (from, to) = (left_name.to_string(), right_name.to_string());
        self.spawn(
            { let (old, new) = (old.clone(), new.clone()); move || !git.changed_between(Some(&old), &new).is_empty() },
            move |app, changed| {
                if changed {
                    return app.open_states(at, format!("{from} ↔ {to}"), Some(old), new, &Show { preview: true, ..Show::default() });
                }
                app.notify_from("Git", "info", &format!("There are no changes between \"{from}\" and \"{to}\"."), Vec::new());
            },
        );
    }

    fn paint_graph(&mut self, p: &mut Painter<Hit>, rect: Rect) {
        let commits: Vec<bool> = self.scm.graph_rows.iter().map(|r| matches!(r, GraphRow::Commit(_))).collect();
        self.list_mut(Area::Graph).tops.clear();
        let count = commits.len();
        self.list_mut(Area::Graph).layout(count, rect.h);
        // Files of a commit stand beside its lanes, which go on.
        self.paint_laid_out(p, Area::Graph, rect, &|index| !commits.get(index).copied().unwrap_or(false));
        let Some(at) = self.repository() else { return };
        let visible = self.list(Area::Graph).map(|l| l.visible()).unwrap_or_default();
        // The end came in sight: goes on reading.
        if visible.clone().any(|row| matches!(self.scm.graph_rows.get(row), Some(GraphRow::More))) && self.config.bool("scm.graph.pageOnScroll") {
            self.read_history(true);
        }
        p.clipped(rect, |p| {
            for index in visible {
                let Some(place) = self.list(Area::Graph).map(|l| l.rect(rect, index)) else { continue };
                if let Some(GraphRow::Commit(commit)) = self.scm.graph_rows.get(index) {
                    self.paint_commit_row(p, at, *commit, index, place);
                }
            }
        });
    }

    fn paint_commit_row(&self, p: &mut Painter<Hit>, at: usize, index: usize, row: usize, place: Rect) {
        let repository = &self.scm.repositories[at];
        let (Some(commit), Some(lanes)) = (repository.commits.get(index), repository.lanes.get(index)) else { return };
        let theme = &self.theme;
        let focused = self.focus == Focus::List(Area::Graph);
        let on = self.list(Area::Graph).and_then(|l| l.focus) == Some(row);
        let mut back = theme.color("sideBar.background");
        if on {
            back = theme.color(if focused { "list.activeSelectionBackground" } else { "list.inactiveSelectionBackground" });
            p.fill(place, back);
        } else if self.hovered(place) {
            back = theme.color("list.hoverBackground");
            p.fill(place, back);
        }
        let now = (now_ms() / 1000) as i64;
        let tooltip = format!("{} <{}>, {}\n\n{}\n\n{}", commit.author, commit.email, git::ago(commit.time, now), commit.message, commit.short());
        let apart = repository.between(&commit.id).is_some();
        p.region_with(place, Hit::Row(Area::Graph, row), Pointer::Hand, Some(tooltip).filter(|_| !apart));
        // The lanes.
        const LANE: f32 = 11.0;
        let x_of = |lane: usize| place.x + LANE * (lane + 1) as f32;
        let (top, middle, bottom) = (place.y, place.y + LANE, place.y + ROW);
        let own = lanes.own(&commit.id);
        let mut out = 0;
        for (index, lane) in lanes.before.iter().enumerate() {
            let color = theme.color(lane.color);
            if lane.id == commit.id {
                if index == own {
                    out += 1;
                } else {
                    // Another lane that ends here comes in from the right.
                    p.bend((x_of(index), top), (x_of(index), middle), (x_of(index) - LANE, middle), color);
                    p.hline(x_of(own), middle, x_of(index) - LANE - x_of(own), color);
                }
            } else if lanes.after.get(out).is_some_and(|l| l.id == lane.id) {
                if index == out {
                    p.vline(x_of(index), top, ROW, color);
                } else {
                    p.vline(x_of(index), top, LANE - 5.0, color);
                    p.bend((x_of(index), middle - 5.0), (x_of(index), middle), (x_of(index) - 5.0, middle), color);
                    p.hline(x_of(out) + 5.0, middle, x_of(index) - x_of(out) - 10.0, color);
                    p.bend((x_of(out) + 5.0, middle), (x_of(out), middle), (x_of(out), middle + 5.0), color);
                    p.vline(x_of(out), middle + 5.0, bottom - middle - 5.0, color);
                }
                out += 1;
            }
        }
        for parent in commit.parents.iter().skip(1) {
            if let Some(to) = lanes.after.iter().rposition(|l| l.id == *parent) {
                let color = theme.color(lanes.after[to].color);
                p.hline(x_of(own), middle, x_of(to) - LANE - x_of(own), color);
                p.bend((x_of(to) - LANE, middle), (x_of(to), middle), (x_of(to), bottom), color);
            }
        }
        let color = theme.color(lanes.color(&commit.id));
        if own < lanes.before.len() {
            p.vline(x_of(own), top, LANE, theme.color(lanes.before[own].color));
        }
        if !commit.parents.is_empty() {
            p.vline(x_of(own), middle, LANE, color);
        }
        let mut disc = |radius: f32, color| p.rounded(Rect::new(x_of(own) - radius, middle - radius, radius * 2.0, radius * 2.0), radius, color);
        if apart {
            disc(7.0, back);
            ring(p, (x_of(own), middle), color);
        } else if commit.head {
            disc(7.0, back);
            disc(6.0, color);
            disc(4.0, back);
        } else if commit.parents.len() > 1 {
            disc(7.0, back);
            disc(5.0, color);
            disc(4.0, back);
            disc(2.0, color);
        } else {
            disc(6.0, back);
            disc(4.0, color);
        }
        let left = place.x + LANE * (lanes.before.len().max(lanes.after.len()).max(1) + 1) as f32;
        // Names of the commit, from the right.
        let mut right = place.right() - 12.0;
        let current = repository.state.head.branch.as_deref();
        let mut refs: Vec<&(RefKind, String)> = commit.refs.iter().collect();
        refs.sort_by_key(|(kind, name)| (Some(name.as_str()) != current || *kind != RefKind::Branch, *kind as u8));
        for (number, (kind, name)) in refs.iter().enumerate().take(3) {
            let own = *kind == RefKind::Branch && Some(name.as_str()) == current;
            let color = if own {
                theme.color(git::LOCAL)
            } else if repository.state.head.upstream.as_deref() == Some(name) {
                theme.color(git::REMOTE)
            } else {
                color
            };
            let icon = match kind {
                RefKind::Branch if own => "target",
                RefKind::Branch => "git-branch",
                RefKind::Remote => "cloud",
                RefKind::Tag => "tag",
            };
            let ink = Ink::new(12.0, theme.color("scmGraph.historyItemHoverLabelForeground"));
            // Only the first is written out where there is little room.
            let named = number == 0;
            let width = if named { 16.0 + p.measure(name, ink.font).min(100.0) + 6.0 } else { 20.0 };
            if right - width < left + 28.0 {
                break;
            }
            let pill = Rect::new(right - width, place.y + 2.0, width, 18.0);
            p.rounded(pill, 9.0, color);
            p.icon(Rect::new(pill.x + 1.0, pill.y, 16.0, 18.0), codicon(icon), 14.0, ink.color);
            if named {
                p.text_fit(Rect::new(pill.x + 17.5, pill.y, width - 20.0, 18.0), name, ink);
            }
            right -= width + 4.0;
        }
        let ink = Ink::new(13.0, theme.color("sideBar.foreground"));
        let width = p.text_fit(Rect::new(left, place.y, (right - left - 6.0).max(0.0), place.h), commit.subject(), ink);
        let from = left + width + 6.0;
        p.text_more(Rect::new(from, place.y, (right - from - 4.0).max(0.0), place.h), &commit.author, Ink::new(11.7, ink.color.alpha(ink.color.a * 0.7)));
    }

}

/// A dashed ring, for what is not a commit.
fn ring(p: &mut Painter<Hit>, (x, y): (f32, f32), color: crate::gfx::Color) {
    const RADIUS: f32 = 5.0;
    let point = |along: f32, radius: f32| { let angle = along / RADIUS; (x + radius * angle.cos(), y + radius * angle.sin()) };
    let round = 2.0 * std::f32::consts::PI * RADIUS;
    let mut from = 0.0;
    while from < round {
        let to = (from + 4.0).min(round);
        let steps: Vec<f32> = (0..=4).map(|n| from + (to - from) * n as f32 / 4.0).collect();
        let points: Vec<(f32, f32)> = steps.iter().map(|s| point(*s, RADIUS + 0.5)).chain(steps.iter().rev().map(|s| point(*s, RADIUS - 0.5))).collect();
        p.polygon(&points, None, color);
        from += 6.0;
    }
}

/// Files by their folders, for listing them as a tree.
#[derive(Default)]
struct Folder {
    folders: BTreeMap<String, Folder>,
    files: Vec<(String, usize)>,
}

impl Folder {
    fn add(&mut self, path: &Path, change: usize) {
        let mut parts: Vec<String> = path.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        let Some(name) = parts.pop() else { return };
        let folder = parts.into_iter().fold(self, |at, part| at.folders.entry(part).or_default());
        folder.files.push((name, change));
    }

    #[allow(clippy::too_many_arguments)]
    fn list(&self, depth: usize, repository: usize, group: Group, at: &Path, key: &str, closed: &HashSet<String>, rows: &mut Vec<ScmRow>) {
        let mut folders: Vec<(&String, &Folder)> = self.folders.iter().collect();
        folders.sort_by(|a, b| super::explorer::compare_names(a.0, b.0));
        for (name, folder) in folders {
            let (mut path, mut label, mut folder) = (at.join(name), name.clone(), folder);
            // A folder with nothing but one folder in it is written with it.
            while folder.files.is_empty() && folder.folders.len() == 1 {
                let Some((name, inner)) = folder.folders.iter().next() else { break };
                path.push(name);
                label = format!("{label}/{name}");
                folder = inner;
            }
            let open = !closed.contains(&format!("{key}:{}", path.display()));
            rows.push(ScmRow::Folder { repository, group, depth, path: path.clone(), label, open });
            if open {
                folder.list(depth + 1, repository, group, &path, key, closed, rows);
            }
        }
        let mut files: Vec<&(String, usize)> = self.files.iter().collect();
        files.sort_by(|a, b| super::explorer::compare_names(&a.0, &b.0));
        rows.extend(files.into_iter().map(|(name, change)| ScmRow::File { repository, change: *change, depth, label: name.clone(), folder: String::new() }));
    }
}
