//! Git, asked through its command line: what changed, what there is to check out, and the history.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use crate::files::Files;

/// Where a change is listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    Merge,
    Index,
    Working,
    Untracked,
}

impl Group {
    pub fn title(self) -> &'static str {
        match self {
            Group::Merge => "Merge Changes",
            Group::Index => "Staged Changes",
            Group::Working => "Changes",
            Group::Untracked => "Untracked Changes",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Untracked,
    IntentToAdd,
    /// Two sides changed it, in the way described.
    Conflict(&'static str),
}

impl Status {
    pub fn letter(self) -> &'static str {
        match self {
            Status::Modified => "M",
            Status::Added | Status::IntentToAdd => "A",
            Status::Deleted => "D",
            Status::Renamed => "R",
            Status::Copied => "C",
            Status::TypeChanged => "T",
            Status::Untracked => "U",
            Status::Conflict(_) => "!",
        }
    }

    pub fn describe(self, staged: bool) -> String {
        let text = match self {
            Status::Modified => "Modified",
            Status::Added => "Added",
            Status::Deleted => "Deleted",
            Status::Renamed => "Renamed",
            Status::Copied => "Copied",
            Status::TypeChanged => return "Type Changed".into(),
            Status::Untracked => return "Untracked".into(),
            Status::IntentToAdd => return "Intent to Add".into(),
            Status::Conflict(how) => return format!("Conflict: {how}"),
        };
        if staged { format!("Index {text}") } else { text.into() }
    }

    /// The theme's color for it.
    pub fn color(self, staged: bool) -> &'static str {
        match self {
            Status::Modified if staged => "gitDecoration.stageModifiedResourceForeground",
            Status::Modified | Status::TypeChanged => "gitDecoration.modifiedResourceForeground",
            Status::Deleted if staged => "gitDecoration.stageDeletedResourceForeground",
            Status::Deleted => "gitDecoration.deletedResourceForeground",
            Status::Added | Status::IntentToAdd => "gitDecoration.addedResourceForeground",
            Status::Copied | Status::Renamed => "gitDecoration.renamedResourceForeground",
            Status::Untracked => "gitDecoration.untrackedResourceForeground",
            Status::Conflict(_) => "gitDecoration.conflictingResourceForeground",
        }
    }

    /// Which of several changes in a folder decides its color.
    fn weight(self) -> u8 {
        match self {
            Status::Conflict(_) => 4,
            Status::Modified | Status::TypeChanged | Status::Renamed | Status::Copied => 2,
            _ => 1,
        }
    }

    /// Whether the folders around show it as well.
    fn spreads(self) -> bool {
        self != Status::Deleted
    }

    fn of(letter: u8) -> Option<Status> {
        Some(match letter {
            b'M' => Status::Modified,
            b'A' => Status::Added,
            b'D' => Status::Deleted,
            b'R' => Status::Renamed,
            b'C' => Status::Copied,
            b'T' => Status::TypeChanged,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: PathBuf,
    /// What it was called before.
    pub from: Option<PathBuf>,
    pub group: Group,
    pub status: Status,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Head {
    /// `None` when a commit is checked out instead.
    pub branch: Option<String>,
    /// `None` before the first commit.
    pub commit: Option<String>,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
}

/// Where a version of a file is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Version {
    /// On the disk.
    File(PathBuf),
    /// In a commit, or as it is staged if that is empty.
    At(String, PathBuf),
}

/// Something begun and not yet finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unfinished {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

/// What `git status` and its like say of a repository.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub head: Head,
    pub changes: Vec<Change>,
    /// Files and folders that are ignored, folders without what is in them.
    pub ignored: HashSet<PathBuf>,
    pub remotes: Vec<String>,
    pub unfinished: Option<Unfinished>,
    /// What the next commit message begins as: what a merge wrote, or the user's template.
    pub template: String,
    /// The change that decides the look of a file.
    pub files: HashMap<PathBuf, (Group, Status)>,
    /// The same for folders with changes in them.
    pub folders: HashMap<PathBuf, (Group, Status)>,
}

impl State {
    fn index_paths(&mut self, root: &Path) {
        // Later groups win over earlier ones.
        for group in [Group::Index, Group::Untracked, Group::Working, Group::Merge] {
            for change in self.changes.iter().filter(|c| c.group == group) {
                self.files.insert(change.path.clone(), (group, change.status));
            }
        }
        for (path, (group, status)) in &self.files {
            if !status.spreads() {
                continue;
            }
            let mut folder = path.parent();
            while let Some(at) = folder.filter(|f| f.starts_with(root) && *f != root) {
                let entry = self.folders.entry(at.to_path_buf()).or_insert((*group, *status));
                if status.weight() > entry.1.weight() {
                    *entry = (*group, *status);
                }
                folder = at.parent();
            }
        }
    }

    pub fn is_ignored(&self, path: &Path) -> bool {
        !self.ignored.is_empty() && path.ancestors().any(|p| self.ignored.contains(p))
    }

    pub fn count(&self, group: Group) -> usize {
        self.changes.iter().filter(|c| c.group == group).count()
    }

    /// The name of what is checked out, as the status bar has it: `main*`.
    pub fn label(&self, root: &Path) -> String {
        let _ = root;
        let name = match (&self.head.branch, &self.head.commit) {
            (Some(branch), _) => branch.clone(),
            (None, Some(commit)) => commit.chars().take(8).collect(),
            (None, None) => String::new(),
        };
        let mut marks = String::new();
        if self.changes.iter().any(|c| matches!(c.group, Group::Working | Group::Untracked)) {
            marks.push('*');
        }
        if self.count(Group::Index) > 0 {
            marks.push('+');
        }
        if self.count(Group::Merge) > 0 {
            marks.push('!');
        }
        let rebasing = if self.unfinished == Some(Unfinished::Rebase) { " (Rebasing)" } else { "" };
        format!("{name}{marks}{rebasing}")
    }
}

/// Reads the output of `git status --porcelain=v2 --branch -z`.
pub fn parse_status(root: &Path, bytes: &[u8]) -> State {
    let mut state = State::default();
    let text = String::from_utf8_lossy(bytes);
    let mut parts = text.split('\0');
    while let Some(entry) = parts.next() {
        if entry.is_empty() {
            continue;
        }
        let (kind, rest) = entry.split_at(1);
        let rest = rest.strip_prefix(' ').unwrap_or(rest);
        match kind {
            "#" => {
                let (key, value) = rest.split_once(' ').unwrap_or((rest, ""));
                match key {
                    "branch.oid" if value != "(initial)" => state.head.commit = Some(value.into()),
                    "branch.head" if value != "(detached)" => state.head.branch = Some(value.into()),
                    "branch.upstream" => state.head.upstream = Some(value.into()),
                    "branch.ab" => {
                        for part in value.split(' ') {
                            let count = part[1..].parse().unwrap_or(0);
                            if part.starts_with('+') { state.head.ahead = count } else { state.head.behind = count }
                        }
                    }
                    _ => {}
                }
            }
            "1" | "2" => {
                let skip = if kind == "1" { 7 } else { 8 };
                let mut fields = rest.splitn(skip + 1, ' ');
                let codes = fields.next().unwrap_or("..").as_bytes().to_vec();
                let Some(path) = fields.nth(skip - 1) else { continue };
                let path = root.join(path);
                let from = if kind == "2" { parts.next().map(|f| root.join(f)) } else { None };
                let at = |index: usize| codes.get(index).copied().and_then(Status::of);
                if let Some(status) = at(0) {
                    state.changes.push(Change { path: path.clone(), from: from.clone(), group: Group::Index, status });
                }
                if let Some(status) = at(1) {
                    // `git add -N`: known, but without contents.
                    let status = if status == Status::Added { Status::IntentToAdd } else { status };
                    let from = from.filter(|_| status == Status::Renamed);
                    state.changes.push(Change { path, from, group: Group::Working, status });
                }
            }
            "u" => {
                let mut fields = rest.splitn(10, ' ');
                let how = match fields.next().unwrap_or_default() {
                    "DD" => "Both Deleted",
                    "AU" => "Added By Us",
                    "UD" => "Deleted By Them",
                    "UA" => "Added By Them",
                    "DU" => "Deleted By Us",
                    "AA" => "Both Added",
                    _ => "Both Modified",
                };
                if let Some(path) = fields.nth(8) {
                    state.changes.push(Change { path: root.join(path), from: None, group: Group::Merge, status: Status::Conflict(how) });
                }
            }
            "?" => state.changes.push(Change { path: root.join(rest), from: None, group: Group::Untracked, status: Status::Untracked }),
            "!" => {
                state.ignored.insert(root.join(rest.trim_end_matches('/')));
            }
            _ => {}
        }
    }
    state.index_paths(root);
    state
}

/// A commit message without the lines git ignores.
fn without_comments(text: &str) -> String {
    text.lines().filter(|l| !l.trim_start().starts_with('#')).collect::<Vec<_>>().join("\n").trim().to_string()
}

/// What a command answered.
#[derive(Debug, Clone, Default)]
pub struct Reply {
    pub ok: bool,
    pub code: i32,
    pub out: Vec<u8>,
    pub err: String,
    pub took: Duration,
    /// What git was asked.
    pub asked: String,
}

impl Reply {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.out).into_owned()
    }
}

/// Runs git in one repository. Cheap to copy to another thread.
#[derive(Debug, Clone)]
pub struct Git {
    pub files: Files,
    pub root: PathBuf,
    pub program: String,
    /// Passed on to git, for it to ask for passwords and commit messages here.
    pub env: Vec<(String, String)>,
}

impl Git {
    pub fn run(&self, args: &[&str]) -> Reply {
        self.run_with(args, None)
    }

    pub fn run_with(&self, args: &[&str], input: Option<&[u8]>) -> Reply {
        let reply = self.answer(args, input);
        Reply { asked: args.join(" "), ..reply }
    }

    fn answer(&self, args: &[&str], input: Option<&[u8]>) -> Reply {
        let began = Instant::now();
        let mut command = self.files.command(&self.program, args, &self.root);
        command.env("GIT_OPTIONAL_LOCKS", "0").env("LC_ALL", "en_US.UTF-8").env("LANG", "en_US.UTF-8").env("GIT_PAGER", "cat");
        command.envs(self.env.iter().map(|(k, v)| (k, v)));
        command.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
        detach(&mut command);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => return Reply { code: -1, err: format!("could not run {}: {error}", self.program), ..Reply::default() },
        };
        let writer = input.map(|input| {
            let (mut stdin, input) = (child.stdin.take(), input.to_vec());
            std::thread::spawn(move || stdin.as_mut().map(|s| s.write_all(&input)))
        });
        let output = child.wait_with_output();
        if let Some(writer) = writer {
            let _ = writer.join();
        }
        match output {
            Ok(output) => Reply {
                ok: output.status.success(),
                code: output.status.code().unwrap_or(-1),
                out: output.stdout,
                err: String::from_utf8_lossy(&output.stderr).trim_end().to_string(),
                took: began.elapsed(),
                ..Reply::default()
            },
            Err(error) => Reply { code: -1, err: error.to_string(), took: began.elapsed(), ..Reply::default() },
        }
    }

    /// The root of the repository a folder is in, with its git directory.
    pub fn discover(files: &Files, program: &str, folder: &Path) -> Option<(PathBuf, PathBuf)> {
        let git = Git { files: files.clone(), root: folder.to_path_buf(), program: program.into(), env: Vec::new() };
        let reply = git.run(&["rev-parse", "--show-toplevel", "--absolute-git-dir"]);
        let text = reply.text();
        let mut lines = text.lines();
        match (reply.ok, lines.next(), lines.next()) {
            (true, Some(root), Some(dir)) => Some((root.into(), dir.into())),
            _ => None,
        }
    }

    pub fn state(&self, git_dir: &Path) -> Option<State> {
        let (status, remotes) = std::thread::scope(|scope| {
            let remotes = scope.spawn(|| self.run(&["remote"]));
            let status = self.run(&["status", "--porcelain=v2", "--branch", "-z", "-uall", "--ignored=matching"]);
            (status, remotes.join().unwrap_or_default())
        });
        if !status.ok {
            return None;
        }
        let mut state = parse_status(&self.root, &status.out);
        state.remotes = remotes.text().lines().map(str::to_string).collect();
        let has = |name: &str| self.files.exists(&git_dir.join(name));
        state.unfinished = if has("rebase-merge") || has("rebase-apply") {
            Some(Unfinished::Rebase)
        } else if has("MERGE_HEAD") {
            Some(Unfinished::Merge)
        } else if has("CHERRY_PICK_HEAD") {
            Some(Unfinished::CherryPick)
        } else if has("REVERT_HEAD") {
            Some(Unfinished::Revert)
        } else {
            None
        };
        state.template = self.template(git_dir);
        Some(state)
    }

    fn template(&self, git_dir: &Path) -> String {
        let read = |path: &Path| self.files.read(path).ok().map(|b| without_comments(&String::from_utf8_lossy(&b)));
        if let Some(text) = ["MERGE_MSG", "SQUASH_MSG"].iter().filter_map(|name| read(&git_dir.join(name))).find(|t| !t.is_empty()) {
            return text;
        }
        let named = self.run(&["config", "--type=path", "--get", "commit.template"]).text();
        let named = named.trim();
        if named.is_empty() { String::new() } else { read(&self.root.join(named)).unwrap_or_default() }
    }

    fn relative(&self, path: &Path) -> String {
        path.strip_prefix(&self.root).unwrap_or(path).to_string_lossy().into_owned()
    }

    /// The contents of a file at a commit, or as it is staged when `at` is empty.
    pub fn show(&self, at: &str, path: &Path) -> Option<Vec<u8>> {
        let reply = self.run(&["show", "--textconv", &format!("{at}:{}", self.relative(path))]);
        reply.ok.then_some(reply.out)
    }

    pub fn version(&self, version: &Version) -> Option<Vec<u8>> {
        match version {
            Version::File(path) => self.files.read(path).ok(),
            Version::At(name, path) => self.show(name, path),
        }
    }

    /// Puts contents into the index without touching the file.
    pub fn stage_contents(&self, path: &Path, contents: &[u8]) -> Reply {
        let name = self.relative(path);
        let hashed = self.run_with(&["hash-object", "--stdin", "-w", "--path", &name], Some(contents));
        if !hashed.ok {
            return hashed;
        }
        let hash = hashed.text().trim().to_string();
        let listed = self.run(&["ls-files", "--stage", "--", &name]).text();
        let mode = listed.split(' ').next().filter(|m| m.len() == 6).unwrap_or("100644").to_string();
        self.run(&["update-index", "--add", "--cacheinfo", &format!("{mode},{hash},{name}")])
    }

    /// Branches and tags, the latest first.
    pub fn refs(&self) -> Vec<Ref> {
        self.refs_by(true)
    }

    pub fn refs_by(&self, date: bool) -> Vec<Ref> {
        const FORMAT: &str = "--format=%(refname)%1f%(upstream:short)%1f%(upstream:track)%1f%(objectname)%1f%(parent)%1f%(authorname)%1f%(committerdate:unix)%1f%(subject)%1f%(*objectname)%1f%(*parent)%1f%(*authorname)%1f%(*committerdate:unix)%1f%(*subject)";
        let mut args = vec!["for-each-ref"];
        if date {
            args.push("--sort=-committerdate");
        }
        args.extend([FORMAT, "refs/heads", "refs/remotes", "refs/tags"]);
        self.run(&args).text().lines().filter_map(Ref::parse).collect()
    }

    /// The other places the repository is at: their names and addresses.
    pub fn remotes(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for line in self.run(&["remote", "--verbose"]).text().lines() {
            let mut parts = line.split_whitespace();
            if let (Some(name), Some(address)) = (parts.next(), parts.next())
                && !out.iter().any(|(n, _)| n == name)
            {
                out.push((name.into(), address.into()));
            }
        }
        out
    }

    /// What was put aside, the latest first: its name, what it is called, when, and on which branch.
    pub fn stashes(&self) -> Vec<Stash> {
        let listed = self.run(&["stash", "list", "--format=%gd%x1f%H%x1f%P%x1f%ct%x1f%gs"]).text();
        listed.lines().filter_map(Stash::parse).collect()
    }

    /// Commits from `from` back, or of everything that is checked out and its upstream.
    pub fn log(&self, from: &[&str], count: usize, skip: usize, path: Option<&Path>) -> Vec<Commit> {
        let count = format!("-n{count}");
        let skip = format!("--skip={skip}");
        let mut args = vec!["log", "-z", FORMAT, "--decorate=full", &count, &skip];
        let name;
        if path.is_none() {
            args.push("--topo-order");
        }
        args.extend(from);
        match path {
            Some(path) => {
                name = self.relative(path);
                args.extend(["--follow", "--", &name]);
            }
            None => args.push("--"),
        }
        self.run(&args).text().split('\0').filter_map(Commit::parse).collect()
    }

    /// Which commit every line of a file is from, as the last commit has it.
    pub fn blame(&self, path: &Path) -> Blamed {
        let name = self.relative(path);
        let reply = self.run(&["blame", "--root", "--porcelain", "HEAD", "--", &name]);
        if reply.code == 0 { Blamed::parse(&reply.text()) } else { Blamed::default() }
    }

    /// The files a commit changed, against its first parent.
    pub fn changed_in(&self, commit: &str) -> Vec<Change> {
        let reply = self.run(&["diff-tree", "--root", "-r", "-M", "-z", "-m", "--first-parent", "--no-commit-id", "--name-status", commit]);
        parse_names(&self.root, &reply.out)
    }

    /// The files that differ between two commits, or all of the second.
    pub fn changed_between(&self, old: Option<&str>, new: &str) -> Vec<Change> {
        // What a repository without anything in it is called.
        const NOTHING: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
        let reply = self.run(&["diff", "--name-status", "-z", "-M", "--diff-filter=ADMRT", old.unwrap_or(NOTHING), new, "--"]);
        parse_names(&self.root, &reply.out)
    }
}

/// A commit that lines are from.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Origin {
    pub id: String,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub subject: String,
}

/// The commits a file's lines are from, and for each line which of them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Blamed {
    pub lines: Vec<u32>,
    pub commits: Vec<Origin>,
}

impl Blamed {
    fn parse(text: &str) -> Blamed {
        let mut out = Blamed::default();
        let mut known: std::collections::HashMap<&str, u32> = std::collections::HashMap::new();
        let mut current = 0u32;
        for line in text.lines() {
            // The text of a line follows what is said about it.
            if line.starts_with('\t') {
                out.lines.push(current);
                continue;
            }
            let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
            if word.len() >= 40 && word.bytes().all(|b| b.is_ascii_hexdigit()) {
                current = *known.entry(word).or_insert_with(|| {
                    out.commits.push(Origin { id: word.to_string(), ..Origin::default() });
                    out.commits.len() as u32 - 1
                });
                continue;
            }
            let Some(commit) = out.commits.get_mut(current as usize) else { continue };
            match word {
                "author" => commit.author = rest.to_string(),
                "author-mail" => commit.email = rest.trim_matches(['<', '>']).to_string(),
                "author-time" => commit.time = rest.parse().unwrap_or(0),
                "summary" => commit.subject = rest.to_string(),
                _ => {}
            }
        }
        out
    }
}

/// Reads the output of `--name-status -z`.
pub fn parse_names(root: &Path, bytes: &[u8]) -> Vec<Change> {
    let text = String::from_utf8_lossy(bytes);
    let mut parts = text.split('\0');
    let mut out = Vec::new();
    while let Some(code) = parts.next().filter(|c| !c.is_empty()) {
        let Some(first) = parts.next() else { break };
        let status = Status::of(code.as_bytes()[0]).unwrap_or(Status::Modified);
        let (path, from) = match status {
            Status::Renamed | Status::Copied => (parts.next().unwrap_or(first), Some(root.join(first))),
            _ => (first, None),
        };
        out.push(Change { path: root.join(path), from, group: Group::Index, status });
    }
    out
}

/// Lets a program have no terminal, so that it cannot ask for anything on ours.
pub fn detach(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid is safe to call between fork and exec.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefKind {
    Branch,
    Remote,
    Tag,
}

/// A name for a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ref {
    pub kind: RefKind,
    /// Without `refs/heads/` and the like.
    pub name: String,
    /// The whole name of the commit.
    pub commit: String,
    pub parents: Vec<String>,
    pub author: String,
    pub time: i64,
    pub subject: String,
    pub upstream: String,
    /// How many commits it is behind the branch it follows, and ahead of it.
    pub track: Option<(usize, usize)>,
}

/// Changes that were put aside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stash {
    pub index: usize,
    pub commit: String,
    pub parents: Vec<String>,
    pub time: i64,
    pub branch: String,
    pub label: String,
}

impl Stash {
    fn parse(line: &str) -> Option<Stash> {
        let mut parts = line.splitn(5, '\x1f');
        let name = parts.next()?;
        let index = name.strip_prefix("stash@{")?.trim_end_matches('}').parse().ok()?;
        let (commit, parents, time, said) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        // "On main: message", or "WIP on main: commit" when there is none.
        let (branch, label) = match said.strip_prefix("WIP on ").or_else(|| said.strip_prefix("On ")).and_then(|rest| rest.split_once(": ")) {
            Some((branch, label)) if branch != "(no branch)" => (branch, if said.starts_with("WIP") { format!("WIP ({label})") } else { label.to_string() }),
            _ => ("", said.to_string()),
        };
        Some(Stash { index, commit: commit.into(), parents: parents.split(' ').filter(|p| !p.is_empty()).map(String::from).collect(), time: time.parse().unwrap_or(0), branch: branch.into(), label })
    }
}

impl Ref {
    fn split(name: &str) -> Option<(RefKind, &str)> {
        [("refs/heads/", RefKind::Branch), ("refs/remotes/", RefKind::Remote), ("refs/tags/", RefKind::Tag)]
            .into_iter()
            .find_map(|(prefix, kind)| name.strip_prefix(prefix).map(|rest| (kind, rest)))
    }

    fn parse(line: &str) -> Option<Ref> {
        let mut parts = line.split('\x1f');
        let (kind, name) = Ref::split(parts.next()?)?;
        if name.ends_with("/HEAD") {
            return None;
        }
        let (upstream, track) = (parts.next()?, parts.next()?);
        let own: Vec<&str> = parts.collect();
        // A tag with a message stands for the commit it is on.
        let of = |at: usize| own.get(at + 5).filter(|v| !v.is_empty()).or(own.get(at)).copied().unwrap_or_default();
        let count = |what: &str| track.split(what).nth(1).and_then(|rest| rest.split([',', ']']).next()).and_then(|n| n.trim().parse().ok()).unwrap_or(0);
        Some(Ref {
            kind,
            name: name.into(),
            commit: of(0).into(),
            parents: of(1).split(' ').filter(|p| !p.is_empty()).map(String::from).collect(),
            author: of(2).into(),
            time: of(3).parse().unwrap_or(0),
            subject: of(4).into(),
            upstream: upstream.into(),
            track: (!track.is_empty()).then(|| (count("behind "), count("ahead "))),
        })
    }
}

const FORMAT: &str = "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%D%x1f%B";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Commit {
    pub id: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub refs: Vec<(RefKind, String)>,
    /// Whether it is what is checked out.
    pub head: bool,
    pub message: String,
}

impl Commit {
    fn parse(text: &str) -> Option<Commit> {
        let mut parts = text.trim_start_matches('\n').splitn(7, '\x1f');
        let id = parts.next().filter(|id| id.len() >= 40)?.to_string();
        let parents = parts.next()?.split(' ').filter(|p| !p.is_empty()).map(str::to_string).collect();
        let (author, email) = (parts.next()?.to_string(), parts.next()?.to_string());
        let time = parts.next()?.parse().unwrap_or(0);
        let names = parts.next()?;
        let mut commit = Commit { id, parents, author, email, time, message: parts.next().unwrap_or_default().trim_end().to_string(), ..Commit::default() };
        for name in names.split(", ").filter(|n| !n.is_empty()) {
            let name = match name.strip_prefix("HEAD -> ") {
                Some(rest) => {
                    commit.head = true;
                    rest
                }
                None if name == "HEAD" => {
                    commit.head = true;
                    continue;
                }
                None => name.strip_prefix("tag: ").unwrap_or(name),
            };
            if let Some((kind, name)) = Ref::split(name).filter(|(_, n)| !n.ends_with("/HEAD")) {
                commit.refs.push((kind, name.to_string()));
            }
        }
        Some(commit)
    }

    pub fn subject(&self) -> &str {
        self.message.lines().next().unwrap_or_default()
    }

    pub fn short(&self) -> &str {
        &self.id[..self.id.len().min(8)]
    }
}

/// One of the lines that run through the graph of commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lane {
    /// The commit it leads to.
    pub id: String,
    pub color: &'static str,
}

/// The lanes that come into the row of a commit from above and leave it below.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lanes {
    pub before: Vec<Lane>,
    pub after: Vec<Lane>,
}

impl Lanes {
    /// The lane the commit itself is on.
    pub fn own(&self, id: &str) -> usize {
        self.before.iter().position(|l| l.id == id).unwrap_or(self.before.len())
    }

    pub fn color(&self, id: &str) -> &'static str {
        let own = self.own(id);
        self.after.get(own).or(self.before.get(own)).map_or(LOCAL, |l| l.color)
    }
}

const COLORS: [&str; 5] = ["scmGraph.foreground1", "scmGraph.foreground2", "scmGraph.foreground3", "scmGraph.foreground4", "scmGraph.foreground5"];
pub const LOCAL: &str = "scmGraph.historyItemRefColor";
pub const REMOTE: &str = "scmGraph.historyItemRemoteRefColor";

/// Lays out the graph as VS Code does: each lane ends at a commit, and goes on to its first
/// parent; further parents begin lanes of their own.
pub fn graph(commits: &[Commit], branch: Option<&str>, upstream: Option<&str>) -> Vec<Lanes> {
    let label = |commit: &Commit| {
        let has = |kind: RefKind, name: Option<&str>| name.is_some_and(|name| commit.refs.iter().any(|(k, n)| *k == kind && n == name));
        if has(RefKind::Branch, branch) || branch.is_none() && commit.head {
            Some(LOCAL)
        } else if has(RefKind::Remote, upstream) {
            Some(REMOTE)
        } else {
            None
        }
    };
    let mut out: Vec<Lanes> = Vec::with_capacity(commits.len());
    let mut next = 0;
    for commit in commits {
        let before = out.last().map(|l| l.after.clone()).unwrap_or_default();
        let mut after = Vec::new();
        let mut placed = false;
        if let Some(first) = commit.parents.first() {
            for lane in &before {
                if lane.id != commit.id {
                    after.push(lane.clone());
                } else if !placed {
                    after.push(Lane { id: first.clone(), color: label(commit).unwrap_or(lane.color) });
                    placed = true;
                }
            }
        }
        for (index, parent) in commit.parents.iter().enumerate().skip(usize::from(placed)) {
            let color = if index == 0 { label(commit) } else { commits.iter().find(|c| c.id == *parent).and_then(label) };
            let color = color.unwrap_or_else(|| {
                next += 1;
                COLORS[(next - 1) % COLORS.len()]
            });
            after.push(Lane { id: parent.clone(), color });
        }
        out.push(Lanes { before, after });
    }
    out
}

/// The rows between commits that stand for what is only at the remote, and for what is only here.
pub const INCOMING: &str = "incoming-changes";
pub const OUTGOING: &str = "outgoing-changes";

/// What is checked out, the branch there it follows, and the commit both have in common.
#[derive(Debug, Clone, Default)]
pub struct Apart {
    pub here: String,
    pub there: String,
    pub base: String,
}

/// Adds those rows, as VS Code does: they are put on the lanes that are there already.
pub fn add_apart(commits: &mut Vec<Commit>, lanes: &mut Vec<Lanes>, apart: &Apart, names: (&str, &str), shown: (bool, bool)) {
    if apart.base.is_empty() || apart.here == apart.there {
        return;
    }
    let row = |id: &str, parent: &str, name: &str, message: &str| Commit { id: id.into(), parents: vec![parent.into()], author: name.into(), message: message.into(), ..Commit::default() };
    if shown.0 && apart.there != apart.base {
        let above = lanes.iter().rposition(|l| l.after.iter().any(|lane| lane.id == apart.base));
        let below = commits.iter().position(|c| c.id == apart.base);
        // What was merged already is not coming in any more.
        let merged = |c: &Commit| c.parents.len() == 2 && c.parents.contains(&apart.base);
        if let (Some(above), Some(below)) = (above, below)
            && !merged(&commits[above])
        {
            let own = &mut lanes[above];
            own.before.iter_mut().chain(&mut own.after).filter(|l| l.id == apart.base && l.color == REMOTE).for_each(|l| l.id = INCOMING.into());
            let new = Lanes { before: own.after.clone(), after: lanes[below].before.clone() };
            lanes.insert(below, new);
            commits.insert(below, row(INCOMING, &apart.base, names.1, "Incoming Changes"));
        }
    }
    if shown.1 && apart.here != apart.base
        && let Some(at) = commits.iter().position(|c| c.id == apart.here)
    {
        let before = lanes[at].before.clone();
        let own = Lane { id: apart.here.clone(), color: LOCAL };
        let mut after = before.clone();
        after.push(own.clone());
        lanes[at].before.push(own);
        lanes.insert(at, Lanes { before, after });
        commits.insert(at, row(OUTGOING, &apart.here, names.0, "Outgoing Changes"));
    }
}

/// How long ago something was, in words: `3 days ago`.
/// A moment in the time of this place.
pub fn date(time: i64) -> String {
    // SAFETY: localtime_r fills the structure it is given.
    let at = unsafe {
        let mut out: libc::tm = std::mem::zeroed();
        libc::localtime_r(&(time as libc::time_t), &mut out);
        out
    };
    const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let (hour, half) = (if at.tm_hour % 12 == 0 { 12 } else { at.tm_hour % 12 }, if at.tm_hour < 12 { "AM" } else { "PM" });
    format!("{} {}, {} at {hour}:{:02} {half}", MONTHS[(at.tm_mon.clamp(0, 11)) as usize], at.tm_mday, at.tm_year + 1900, at.tm_min)
}

pub fn ago(time: i64, now: i64) -> String {
    let seconds = (now - time).max(0);
    let (count, unit) = match seconds {
        0..=29 => return "now".into(),
        30..=59 => (seconds, "second"),
        60..=3599 => (seconds / 60, "minute"),
        3600..=86_399 => (seconds / 3600, "hour"),
        86_400..=604_799 => (seconds / 86_400, "day"),
        604_800..=2_591_999 => (seconds / 604_800, "week"),
        2_592_000..=31_535_999 => (seconds / 2_592_000, "month"),
        _ => (seconds / 31_536_000, "year"),
    };
    format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_told_who_wrote_them() {
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let text = format!("{a} 1 1 2\nauthor Ann\nauthor-mail <ann@example.com>\nauthor-time 100\nsummary First\nfilename x\n\tone\n{a} 2 2\n\ttwo\n{b} 1 3 1\nauthor Bo\nauthor-time 200\nsummary Second\n\tauthor of three\n");
        let found = Blamed::parse(&text);
        assert_eq!(found.lines, [0, 0, 1]);
        assert_eq!((found.commits[0].author.as_str(), found.commits[0].email.as_str(), found.commits[1].time), ("Ann", "ann@example.com", 200));
        assert_eq!(found.commits[1].subject, "Second");
    }

    fn repository(name: &str) -> Git {
        let root = std::env::temp_dir().join(format!("ttycode-git-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let env = [("GIT_CONFIG_GLOBAL", "/dev/null"), ("GIT_CONFIG_SYSTEM", "/dev/null"), ("GIT_AUTHOR_NAME", "A"), ("GIT_AUTHOR_EMAIL", "a@example.com"), ("GIT_COMMITTER_NAME", "A"), ("GIT_COMMITTER_EMAIL", "a@example.com")];
        let git = Git { files: Files::Local, root, program: "git".into(), env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() };
        assert!(git.run(&["init", "-q", "-b", "main"]).ok);
        git
    }

    fn write(git: &Git, name: &str, text: &str) {
        git.files.write(&git.root.join(name), text.as_bytes()).unwrap();
    }

    #[test]
    fn the_state_of_a_real_repository_is_read() {
        let git = repository("state");
        let dir = git.root.join(".git");
        write(&git, "a b.txt", "one\n");
        write(&git, "src/old name.rs", "fn main() {}\nfn other() {}\n");
        write(&git, "gone.txt", "x\n");
        write(&git, ".gitignore", "target/\n*.log\n");
        assert!(git.state(&dir).unwrap().head.commit.is_none());
        assert!(git.run(&["add", "-A"]).ok && git.run(&["commit", "-qm", "First"]).ok);
        write(&git, "a b.txt", "two\n");
        write(&git, "new é.txt", "n\n");
        write(&git, "target/debug/x", "bin");
        write(&git, "src/build.log", "log");
        std::fs::remove_file(git.root.join("gone.txt")).unwrap();
        assert!(git.run(&["mv", "src/old name.rs", "src/new.rs"]).ok);
        let state = git.state(&dir).unwrap();
        let change = |name: &str| state.changes.iter().find(|c| c.path == git.root.join(name)).map(|c| (c.group, c.status));
        assert_eq!(change("a b.txt"), Some((Group::Working, Status::Modified)));
        assert_eq!(change("new é.txt"), Some((Group::Untracked, Status::Untracked)));
        assert_eq!(change("gone.txt"), Some((Group::Working, Status::Deleted)));
        assert_eq!(change("src/new.rs"), Some((Group::Index, Status::Renamed)));
        let renamed = state.changes.iter().find(|c| c.status == Status::Renamed).unwrap();
        assert_eq!(renamed.from, Some(git.root.join("src/old name.rs")));
        assert!(state.is_ignored(&git.root.join("target/debug/x")) && state.is_ignored(&git.root.join("src/build.log")));
        assert!(!state.is_ignored(&git.root.join("src/new.rs")));
        assert_eq!(state.folders[&git.root.join("src")], (Group::Index, Status::Renamed));
        assert_eq!(state.label(&git.root), "main*+");
        assert_eq!(git.show("HEAD", &git.root.join("a b.txt")).unwrap(), b"one\n");

        // Staging a part of a file leaves the file alone.
        assert!(git.stage_contents(&git.root.join("a b.txt"), b"staged\n").ok);
        assert_eq!(git.show("", &git.root.join("a b.txt")).unwrap(), b"staged\n");
        assert_eq!(std::fs::read(git.root.join("a b.txt")).unwrap(), b"two\n");
        std::fs::remove_dir_all(&git.root).unwrap();
    }

    #[test]
    fn conflicts_history_and_refs_are_read() {
        let git = repository("merge");
        let dir = git.root.join(".git");
        write(&git, "f", "base\n");
        git.run(&["add", "-A"]);
        git.run(&["commit", "-qm", "Base\n\nWith a body"]);
        git.run(&["checkout", "-qb", "side"]);
        write(&git, "f", "side\n");
        git.run(&["commit", "-qam", "Side"]);
        git.run(&["checkout", "-q", "main"]);
        write(&git, "f", "main\n");
        git.run(&["commit", "-qam", "Main"]);
        git.run(&["tag", "-a", "v1", "-m", "tagged"]);
        assert!(!git.run(&["merge", "side"]).ok);
        let state = git.state(&dir).unwrap();
        assert_eq!(state.unfinished, Some(Unfinished::Merge));
        assert_eq!(state.changes[0].status, Status::Conflict("Both Modified"));
        write(&git, "f", "both\n");
        git.run(&["commit", "-qam", "Merge side"]);

        let commits = git.log(&["HEAD"], 10, 0, None);
        assert_eq!(commits.len(), 4);
        assert_eq!((commits[0].subject(), commits[0].parents.len(), commits[0].head), ("Merge side", 2, true));
        assert_eq!(commits[3].message, "Base\n\nWith a body");
        assert!(commits.iter().any(|c| c.refs == [(RefKind::Tag, "v1".to_string())]));
        let refs = git.refs();
        assert!(refs.iter().any(|r| r.kind == RefKind::Branch && r.name == "side"));
        let tag = refs.iter().find(|r| r.kind == RefKind::Tag).unwrap();
        assert!(commits.iter().any(|c| c.id == tag.commit), "a tag stands for its commit");
        assert_eq!((tag.subject.as_str(), tag.parents.len(), tag.track), ("Main", 1, None));
        assert_eq!(git.changed_in(&commits[1].id).len(), 1);

        // Two lanes run between the merge and where the branches parted.
        let lanes = graph(&commits, Some("main"), None);
        assert_eq!(lanes[0].before.len(), 0);
        assert_eq!(lanes[0].after.len(), 2);
        assert_eq!(lanes[0].after[0].color, LOCAL);
        assert_eq!(lanes[2].after.len(), 2, "both lead to the base");
        assert_eq!(lanes[3].after.len(), 0);
        std::fs::remove_dir_all(&git.root).unwrap();
    }

    #[test]
    fn what_is_on_one_side_only_has_a_row() {
        let commit = |id: &str, parent: &str, kind: Option<(RefKind, &str)>| Commit { id: id.into(), parents: vec![parent.into()], refs: kind.map(|(k, n)| (k, n.to_string())).into_iter().collect(), ..Commit::default() };
        let mut commits = vec![commit("h", "b", Some((RefKind::Branch, "main"))), commit("t", "b", Some((RefKind::Remote, "origin/main"))), commit("b", "a", None)];
        let mut lanes = graph(&commits, Some("main"), Some("origin/main"));
        let apart = Apart { here: "h".into(), there: "t".into(), base: "b".into() };
        add_apart(&mut commits, &mut lanes, &apart, ("main", "origin/main"), (true, true));
        assert_eq!(commits.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), [OUTGOING, "h", "t", INCOMING, "b"]);
        let ids = |lanes: &[Lane]| lanes.iter().map(|l| l.id.clone()).collect::<Vec<_>>().join(" ");
        assert_eq!(lanes.iter().map(|l| (ids(&l.before), ids(&l.after))).collect::<Vec<_>>(), [
            ("".into(), "h".into()),
            ("h".into(), "b".to_string()),
            ("b".into(), format!("b {INCOMING}")),
            (format!("b {INCOMING}"), "b b".into()),
            ("b b".into(), "a".into()),
        ]);
    }

    #[test]
    fn a_message_comes_without_its_comments() {
        assert_eq!(without_comments("Merge branch 'topic'\n\n# Conflicts:\n#\tlist.txt\n"), "Merge branch 'topic'");
    }

    #[test]
    fn stashes_and_refs_are_told_apart() {
        let stash = Stash::parse("stash@{2}\x1fabc\x1fp1 p2\x1f1700000000\x1fOn main: tried: this").unwrap();
        assert_eq!((stash.index, stash.branch.as_str(), stash.label.as_str(), stash.parents.len()), (2, "main", "tried: this", 2));
        let stash = Stash::parse("stash@{0}\x1fabc\x1fp1\x1f0\x1fWIP on main: 1234567 First").unwrap();
        assert_eq!((stash.branch.as_str(), stash.label.as_str()), ("main", "WIP (1234567 First)"));
        let line = ["refs/heads/topic", "origin/topic", "[ahead 2, behind 13]", "c1", "p1", "Ann", "5", "Said", "", "", "", "", ""].join("\x1f");
        let branch = Ref::parse(&line).unwrap();
        assert_eq!((branch.kind, branch.name.as_str(), branch.track, branch.commit.as_str()), (RefKind::Branch, "topic", Some((13, 2)), "c1"));
        let line = ["refs/tags/v1", "", "", "t1", "", "Tim", "9", "Tagged", "c1", "p1", "Ann", "5", "Said"].join("\x1f");
        let tag = Ref::parse(&line).unwrap();
        assert_eq!((tag.commit.as_str(), tag.author.as_str(), tag.time, tag.subject.as_str(), tag.track), ("c1", "Ann", 5, "Said", None));
    }

    #[test]
    fn times_read_like_those_of_the_original() {
        assert_eq!(ago(100, 129), "now");
        assert_eq!(ago(100, 130), "30 seconds ago");
        assert_eq!(ago(0, 60), "1 minute ago");
        assert_eq!(ago(0, 7300), "2 hours ago");
        assert_eq!(ago(0, 86_400 * 8), "1 week ago");
    }
}
