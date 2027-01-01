//! What is done to files from the tree: making, naming, moving, copying and deleting them, and
//! taking that back.

use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::json;

use super::documents::Show;
use super::editors::file_name;
use super::explorer::{Drop, Naming};
use super::field::Field;
use super::quick::Action;
use super::{App, Area, Focus, Hit, Viewlet};
use crate::files::Files;

/// The text of larger files is not kept when they are deleted.
const LARGEST: u64 = 5_000_000;
/// How much can be taken back.
const MOST: usize = 50;

/// One thing done to a file.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Make { path: PathBuf, is_dir: bool, contents: Option<Vec<u8>> },
    Move { from: PathBuf, to: PathBuf, over: bool },
    Copy { from: PathBuf, to: PathBuf, over: bool },
    /// `for_good` does not use the trash, and `forget` keeps nothing of it to bring it back.
    Delete { path: PathBuf, for_good: bool, forget: bool },
}

fn taken(path: &Path) -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, format!("Unable to move/copy '{0}' because target '{0}' already exists at destination.", path.display()))
}

impl Step {
    /// Does it. Returns what takes it back, where that is possible.
    fn run(self, files: &Files) -> io::Result<Option<Step>> {
        let there = |path: &Path| files.is_there(path);
        let clear = |path: &Path, over: bool| match there(path) {
            true if over => files.delete(path),
            true => Err(taken(path)),
            false => Ok(()),
        };
        Ok(Some(match self {
            Step::Make { path, is_dir, contents } => {
                if there(&path) {
                    return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("Unable to create file '{}' that already exists when overwrite flag is not set", path.display())));
                }
                if is_dir { files.create_dir(&path)? } else { files.write(&path, contents.as_deref().unwrap_or_default())? }
                Step::Delete { path, for_good: false, forget: !is_dir && contents.is_none() }
            }
            Step::Move { from, to, over } => {
                // Another case of the same name is not in the way of itself.
                if !same_file(files, &from, &to) {
                    clear(&to, over)?;
                }
                files.rename(&from, &to)?;
                Step::Move { from: to, to: from, over }
            }
            Step::Copy { from, to, over } => {
                clear(&to, over)?;
                files.copy(&from, &to)?;
                Step::Delete { path: to, for_good: false, forget: false }
            }
            Step::Delete { path, for_good, forget } => {
                let meta = files.meta(&path).ok();
                let is_dir = meta.is_some_and(|m| m.is_dir);
                let contents = if is_dir || forget || meta.is_none_or(|m| !m.is_file || m.size > LARGEST) { None } else { files.read(&path).ok() };
                if for_good {
                    files.delete(&path)?;
                } else {
                    files.trash(&path)?;
                }
                if !is_dir && contents.is_none() && !forget {
                    return Ok(None);
                }
                Step::Make { path, is_dir, contents }
            }
        }))
    }

    /// Whether it is done in no time.
    fn is_quick(&self, files: &Files) -> bool {
        match self {
            _ if files.is_remote() => false,
            Step::Make { contents, .. } => contents.is_none(),
            Step::Move { .. } => true,
            Step::Copy { from, .. } => std::fs::symlink_metadata(from).is_ok_and(|m| !m.is_dir() && m.len() < 1 << 20),
            Step::Delete { for_good, .. } => *for_good,
        }
    }
}

fn same_file(files: &Files, a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    if files.is_remote() || a.to_string_lossy().to_lowercase() != b.to_string_lossy().to_lowercase() {
        return false;
    }
    let id = |path: &Path| std::fs::symlink_metadata(path).ok().map(|m| (m.dev(), m.ino()));
    id(a).is_some() && id(a) == id(b)
}

/// Something that was done, by its name, with what takes it back.
#[derive(Debug, Clone, PartialEq)]
pub struct Deed {
    label: String,
    steps: Vec<Step>,
    /// It is asked about before it is taken back.
    confirm: bool,
}

#[derive(Default)]
pub struct Done {
    past: Vec<Deed>,
    future: Vec<Deed>,
}

impl Done {
    fn add(&mut self, deed: Deed) {
        self.past.push(deed);
        self.past.drain(..self.past.len().saturating_sub(MOST));
    }
}

/// What came of some steps.
#[derive(Default)]
struct Outcome {
    back: Vec<Step>,
    done: Vec<Step>,
    /// The step that failed, and why.
    failed: Option<(Step, io::Error)>,
}

fn run(files: &Files, steps: Vec<Step>) -> Outcome {
    let mut out = Outcome::default();
    for step in steps {
        match step.clone().run(files) {
            Ok(back) => {
                out.back.extend(back);
                out.done.push(match step {
                    Step::Make { path, is_dir, .. } => Step::Make { path, is_dir, contents: None },
                    step => step,
                });
            }
            Err(error) => {
                out.failed = Some((step, error));
                break;
            }
        }
    }
    out
}

/// What another copy of a file is called: `a copy.txt`, or `a.1.txt`.
pub fn next_name(name: &str, is_dir: bool, smart: bool) -> String {
    let (stem, ending) = match name.rfind('.').filter(|at| *at > 0 && !is_dir) {
        Some(at) => (&name[..at], &name[at..]),
        None => (name, ""),
    };
    if !smart {
        // `name copy 5` goes on to `name copy 6`.
        let number = stem.rsplit_once(" copy ").and_then(|(before, n)| Some((before, n.parse::<u64>().ok().filter(|_| !before.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))?)));
        return match number {
            Some((before, 0)) => format!("{before} copy{ending}"),
            Some((before, n)) => format!("{before} copy {}{ending}", n + 1),
            None if stem.strip_suffix(" copy").is_some_and(|before| !before.is_empty()) => format!("{stem} 2{ending}"),
            None => format!("{stem} copy{ending}"),
        };
    }
    let counted = |digits: &str| match digits.parse::<u64>() {
        Ok(n) if n < 1 << 30 => format!("{:0width$}", n + 1, width = digits.len()),
        _ => format!("{digits}.1"),
    };
    // Where the numbers in the name are.
    let mut numbers: Vec<std::ops::Range<usize>> = Vec::new();
    for (at, _) in name.char_indices().filter(|(_, c)| c.is_ascii_digit()) {
        match numbers.last_mut() {
            Some(last) if last.end == at => last.end = at + 1,
            _ => numbers.push(at..at + 1),
        }
    }
    let raise = |at: &std::ops::Range<usize>| format!("{}{}{}", &name[..at.start], counted(&name[at.clone()]), &name[at.end..]);
    let dot = name.rfind('.');
    if is_dir || dot.is_none() {
        // The number at the end, or that a folder begins with.
        let own = numbers.iter().rev().find(|n| n.end == name.len() || is_dir && n.start == 0);
        return own.map(raise).unwrap_or_else(|| format!("{name}{}", if is_dir { ".1" } else { "1" }));
    }
    let (before, after) = (|n: &std::ops::Range<usize>| name[..n.start].chars().next_back(), |n: &std::ops::Range<usize>| name[n.end..].chars().next());
    let separates = |c: Option<char>| matches!(c, Some('.' | '-' | '_'));
    // `file.1.txt`, then `1.file.txt`, then `1.txt`.
    let own = (numbers.iter().rev().find(|n| separates(before(n)) && after(n) == Some('.')))
        .or_else(|| numbers.iter().find(|n| separates(after(n)) && name[n.end + 1..].contains('.')))
        .or_else(|| numbers.iter().find(|n| after(n) == Some('.')));
    let dot = dot.unwrap_or(name.len());
    own.map(raise).unwrap_or_else(|| format!("{}.1{}", &name[..dot], &name[dot..]))
}

/// The names of files, one below another, as questions list them.
fn list_names(paths: &[PathBuf]) -> String {
    const SHOWN: usize = 10;
    let mut lines: Vec<String> = paths.iter().take(SHOWN).map(|p| file_name(p)).collect();
    match paths.len().saturating_sub(SHOWN) {
        0 => {}
        1 => lines.push("...1 additional file not shown".into()),
        more => lines.push(format!("...{more} additional files not shown")),
    }
    lines.join("\n") + "\n"
}

/// What is wrong with a name, and whether it can be taken all the same.
fn check_name(name: &str, own: Option<&str>, taken: impl Fn(&str) -> bool) -> Option<(String, bool)> {
    let plain = name.trim_matches('\t').trim_end_matches('/').trim_end_matches('\\');
    if plain.trim().is_empty() {
        return Some(("A file or folder name must be provided.".into(), false));
    }
    if plain.starts_with(['/', '\\']) {
        return Some(("A file or folder name cannot start with a slash.".into(), false));
    }
    if own != Some(plain) && taken(plain) {
        return Some((format!("A file or folder {plain} already exists at this location. Please choose a different name."), false));
    }
    let parts = || plain.split(['/', '\\']).filter(|p| !p.is_empty());
    if parts().any(|p| p == "." || p == ".." || p.contains('\0') || p.len() > 255) {
        let shown: String = plain.chars().take(255).collect();
        let more = if plain.chars().count() > 255 { "..." } else { "" };
        return Some((format!("The name {shown}{more} is not valid as a file or folder name. Please choose a different name."), false));
    }
    parts().any(|p| p.starts_with(char::is_whitespace) || p.ends_with(char::is_whitespace)).then(|| ("Leading or trailing whitespace detected in file or folder name.".into(), true))
}

fn nothing() -> Action {
    Rc::new(|_: &mut App| {})
}

/// `3 files`, or the name of a single one.
fn many(paths: &[PathBuf], files: &Files) -> String {
    match paths {
        [one] => file_name(one),
        several if several.iter().all(|p| files.is_dir(p)) => format!("{} folders", several.len()),
        several if several.iter().all(|p| !files.is_dir(p)) => format!("{} files", several.len()),
        several => format!("{} files and folders", several.len()),
    }
}

impl App {
    /// Does something to files, on another thread where that may take long, and then `then` with
    /// the step that failed. It can be taken back by its `label`.
    fn carry_out(&mut self, label: String, confirm: bool, steps: Vec<Step>, then: impl FnOnce(&mut App, Option<(Step, io::Error)>) + Send + 'static) {
        let finish = move |app: &mut App, outcome: Outcome| {
            app.follow_steps(&outcome.done);
            if !outcome.back.is_empty() {
                app.explorer.done.add(Deed { label, steps: outcome.back, confirm });
                app.explorer.done.future.clear();
            }
            then(app, outcome.failed);
        };
        if steps.len() < 20 && steps.iter().all(|s| s.is_quick(&self.files)) {
            let outcome = run(&self.files, steps);
            return finish(self, outcome);
        }
        self.explorer.working.get_or_insert_with(std::time::Instant::now);
        let files = self.files.clone();
        self.spawn(move || run(&files, steps), move |app, outcome| {
            app.explorer.working = None;
            finish(app, outcome);
        });
    }

    /// Lets everyone know what was done to files.
    fn follow_steps(&mut self, done: &[Step]) {
        let mut gone = Vec::new();
        for step in done {
            let changed: Vec<&PathBuf> = match step {
                Step::Move { from, to, .. } => {
                    self.file_moved(from, to);
                    vec![from, to]
                }
                Step::Copy { to, .. } => vec![to],
                Step::Make { path, .. } => vec![path],
                Step::Delete { path, .. } => {
                    gone.push(path.clone());
                    vec![path]
                }
            };
            // Folders on the way may be new as well.
            for path in changed {
                path.ancestors().for_each(|folder| self.explorer.forget(Some(folder)));
            }
        }
        self.close_deleted(&gone);
        self.index.stale = true;
        self.refresh_explorer();
        self.refresh_git();
    }

    /// Tabs of files that were deleted go, whether they were saved or not.
    fn close_deleted(&mut self, gone: &[PathBuf]) {
        if gone.is_empty() {
            return;
        }
        let of_gone = |path: Option<PathBuf>| path.is_some_and(|p| gone.iter().any(|g| p.starts_with(g)));
        let tabs: Vec<_> = self.groups.iter().flat_map(|g| &g.tabs).filter(|t| of_gone(self.tab_path(t))).map(|t| t.id).collect();
        for document in self.documents.values_mut().filter(|d| of_gone(d.path().map(Path::to_path_buf))) {
            document.buffer.mark_saved();
        }
        let focus = self.focus;
        self.close_tabs(tabs);
        self.focus = if focus == Focus::Editor { self.editor_focus() } else { focus };
    }

    /// Takes back what was done to files last, or does it again. False when that is not possible.
    pub fn undo_files(&mut self, again: bool) -> bool {
        if self.focus != Focus::Explorer || !self.config.bool("explorer.enableUndo") {
            return false;
        }
        let done = &mut self.explorer.done;
        let Some(deed) = (if again { done.future.last() } else { done.past.last() }).cloned() else { return false };
        if deed.confirm && !again {
            let question = format!("Would you like to undo '{}'?", deed.label);
            self.ask("info", &question, "", vec![("Yes", Rc::new(|app: &mut App| app.turn_back(false))), ("No", nothing())]);
        } else {
            self.turn_back(again);
        }
        true
    }

    fn turn_back(&mut self, again: bool) {
        let done = &mut self.explorer.done;
        let Some(mut deed) = (if again { done.future.pop() } else { done.past.pop() }) else { return };
        let (files, steps) = (self.files.clone(), std::mem::take(&mut deed.steps));
        self.explorer.working.get_or_insert_with(std::time::Instant::now);
        self.spawn(
            move || {
                // What cannot go to the trash is deleted.
                let steps = steps.into_iter().map(|step| match step {
                    Step::Delete { path, for_good: false, forget } if files.is_remote() || !Files::has_trash() => Step::Delete { path, for_good: true, forget },
                    step => step,
                });
                run(&files, steps.collect())
            },
            move |app, outcome| {
                app.explorer.working = None;
                app.follow_steps(&outcome.done);
                let shown = outcome.done.iter().find_map(|s| match s {
                    Step::Make { path, .. } | Step::Move { to: path, .. } | Step::Copy { to: path, .. } => Some(path.clone()),
                    Step::Delete { .. } => None,
                });
                if let Some(path) = shown {
                    app.show_in_explorer(&path, true);
                }
                deed.steps = outcome.back;
                if !deed.steps.is_empty() {
                    let done = &mut app.explorer.done;
                    if again { done.past.push(deed) } else { done.future.push(deed) }
                }
                if let Some((_, error)) = outcome.failed {
                    app.error(&error.to_string());
                }
            },
        );
    }

    // Names.

    /// The folder new files go into: the focused one, or the one its file is in.
    pub fn target_folder(&self) -> Option<PathBuf> {
        match self.explorer.focused() {
            Some(node) if node.is_dir => self.explorer.focused_path(),
            Some(node) => node.path.parent().map(Path::to_path_buf),
            None => self.folders.first().cloned(),
        }
    }

    pub fn begin_naming(&mut self, is_dir: bool) {
        if self.folders.is_empty() {
            return if is_dir { self.error("Open a folder or workspace first.") } else { self.run("workbench.action.files.newUntitledFile") };
        }
        self.show_viewlet(Viewlet::Explorer, true);
        self.finish_naming(false);
        let Some(parent) = self.target_folder() else { return };
        self.explorer.toggle(&parent, Some(true));
        self.explorer.naming = Some(Naming { field: Field::default(), parent, existing: None, is_dir, said: None, turn: 0 });
        self.name_here();
    }

    pub fn begin_rename(&mut self) {
        self.finish_naming(false);
        let (Some(path), Some(node)) = (self.explorer.focused_path(), self.explorer.focused()) else { return };
        if self.folders.contains(&path) {
            return;
        }
        let (name, is_dir) = (file_name(&path), node.is_dir);
        let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
        self.explorer.naming = Some(Naming { field: Field::new(&name), parent, existing: Some(path), is_dir, said: None, turn: 2 });
        self.turn_naming();
        self.name_here();
    }

    /// The row with the box for the name comes into view, and the keyboard goes to it.
    fn name_here(&mut self) {
        self.refresh_explorer();
        self.focus = Focus::Naming;
        let (row, most) = (self.explorer.rows.iter().position(|n| n.naming), self.sticky_most(Area::Explorer));
        if let Some(row) = row {
            let depth = self.explorer.rows[row].depth;
            self.explorer.list.bring(row, depth.min(most), false);
        }
    }

    /// F2 again selects something else: the name without its ending, all of it, the ending.
    pub fn turn_naming(&mut self) {
        let Some(naming) = &mut self.explorer.naming else { return };
        let text = naming.field.text();
        let (whole, dot) = (text.len(), text.rfind('.'));
        let Some(dot) = dot.filter(|_| !naming.is_dir) else { return naming.field.select(0..whole) };
        naming.turn = (naming.turn + 1) % 3;
        naming.field.select(match naming.turn {
            // A name that only is an ending is selected as a whole.
            0 => 0..if dot > 0 { dot } else { whole },
            1 => 0..whole,
            _ => dot + 1..whole,
        });
    }

    pub fn naming_changed(&mut self) {
        let Some(naming) = &self.explorer.naming else { return };
        let own = naming.existing.as_ref().map(|p| file_name(p));
        let said = check_name(naming.field.text(), own.as_deref(), |name| self.files.is_there(&naming.parent.join(name)));
        if let Some(naming) = &mut self.explorer.naming {
            naming.said = said;
        }
    }

    /// The keyboard went elsewhere while something was named: a name that will do is taken.
    pub fn leave_naming(&mut self) {
        if self.explorer.naming.is_some() && !matches!(self.focus, Focus::Naming | Focus::Menu) {
            let focus = self.focus;
            self.naming_changed();
            let fine = self.explorer.naming.as_ref().is_some_and(|n| n.said.as_ref().is_none_or(|(_, warning)| *warning));
            self.finish_naming(fine);
            if focus != Focus::Explorer && self.dialog.is_none() {
                self.focus = focus;
            }
        }
    }

    pub fn finish_naming(&mut self, accept: bool) {
        if accept {
            self.naming_changed();
            if self.explorer.naming.as_ref().is_some_and(|n| n.said.as_ref().is_some_and(|(_, warning)| !*warning)) {
                return;
            }
        }
        let Some(naming) = self.explorer.naming.take() else { return };
        self.focus = Focus::Explorer;
        self.refresh_explorer();
        if !accept {
            return;
        }
        let name = naming.field.text().to_string();
        let path = naming.parent.join(name.trim_matches('\t').trim_end_matches('/'));
        if let Some(old) = naming.existing {
            if old != path {
                self.rename_file(old, path, &name);
            }
            return;
        }
        self.make_file(path, naming.is_dir || name.ends_with('/'), name);
    }

    fn make_file(&mut self, path: PathBuf, is_dir: bool, name: String) {
        let step = Step::Make { path: path.clone(), is_dir, contents: None };
        self.carry_out(format!("Create {name}"), true, vec![step], move |app, failed| match failed {
            Some((_, error)) => {
                let again: Action = Rc::new(move |app: &mut App| app.make_file(path.clone(), is_dir, name.clone()));
                app.notify("error", &error.to_string(), vec![("Retry", again)]);
            }
            None if is_dir => app.show_in_explorer(&path, true),
            None => app.open(&path, Show::default()),
        });
    }

    fn rename_file(&mut self, from: PathBuf, to: PathBuf, name: &str) {
        let label = format!("Rename {} to {name}", file_name(&from));
        let confirm = self.config.str("explorer.confirmUndo") == "verbose";
        self.carry_out(label, confirm, vec![Step::Move { from, to: to.clone(), over: false }], move |app, failed| match failed {
            Some((_, error)) => app.error(&error.to_string()),
            None => {
                app.show_in_explorer(&to, true);
                app.focus = Focus::Explorer;
            }
        });
    }

    /// Open documents follow their files to a new place.
    pub fn file_moved(&mut self, from: &Path, to: &Path) {
        use crate::editor::document::Origin;
        let moved = |path: &Path| path.strip_prefix(from).ok().map(|rest| if rest.as_os_str().is_empty() { to.to_path_buf() } else { to.join(rest) });
        let mut changed = Vec::new();
        for document in self.documents.values_mut() {
            let Some(path) = document.path().and_then(moved) else { continue };
            document.origin = Origin::File(path);
            document.deleted = false;
            changed.push(document.id);
        }
        for id in changed {
            let Some(document) = self.documents.get_mut(&id) else { continue };
            let Some(path) = document.path().map(Path::to_path_buf) else { continue };
            let language = self.languages.detect(&path, &document.buffer.line(0));
            if language != document.language {
                document.set_language(&language, &self.languages, &self.config, &self.theme);
            }
            self.forget_document(id);
            self.serve(id);
        }
        // So do folders that are open in the tree.
        for set in [&mut self.explorer.expanded, &mut self.explorer.turned] {
            let own: Vec<PathBuf> = set.iter().filter(|p| p.starts_with(from)).cloned().collect();
            for path in own {
                set.remove(&path);
                set.extend(moved(&path));
            }
        }
        for path in &mut self.recent_files {
            if let Some(new) = moved(path) {
                *path = new;
            }
        }
    }

    // Deleting.

    pub fn delete_chosen(&mut self, for_good: bool) {
        let paths: Vec<PathBuf> = self.explorer.chosen_tops().into_iter().filter(|p| !self.folders.contains(p)).collect();
        if paths.is_empty() {
            return;
        }
        let for_good = for_good || self.files.is_remote();
        let button = if for_good { "Delete" } else { "Move to Trash" };
        let is_dir: Vec<bool> = paths.iter().map(|p| self.files.is_dir(p)).collect();
        let is_link = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink());
        // Text that was not saved is worth a question of its own.
        let unsaved = self.documents.values().filter(|d| d.is_dirty() && d.path().is_some_and(|p| paths.iter().any(|own| p.starts_with(own)))).count();
        let work: Action = {
            let paths = paths.clone();
            Rc::new(move |app: &mut App| app.delete_files(paths.clone(), for_good))
        };
        if unsaved > 0 {
            let name = file_name(&paths[0]);
            let message = match (paths.len(), is_dir[0], unsaved) {
                (1, true, 1) => format!("You are deleting a folder {name} with unsaved changes in 1 file. Do you want to continue?"),
                (1, true, count) => format!("You are deleting a folder {name} with unsaved changes in {count} files. Do you want to continue?"),
                (1, false, _) => format!("You are deleting {name} with unsaved changes. Do you want to continue?"),
                _ => "You are deleting files with unsaved changes. Do you want to continue?".to_string(),
            };
            return self.ask("warning", &message, "Your changes will be lost if you don't save them.", vec![(button, work), ("Cancel", nothing())]);
        }
        if !self.config.bool("explorer.confirmDelete") {
            return work(self);
        }
        let ever = if for_good { "permanently " } else { "" };
        let count = paths.len();
        let (message, mut detail) = match paths.as_slice() {
            [one] if is_dir[0] && (for_good || !is_link(one)) => (format!("Are you sure you want to {ever}delete '{}' and its contents?", file_name(one)), String::new()),
            [one] => (format!("Are you sure you want to {ever}delete '{}'?", file_name(one)), String::new()),
            many => {
                let what = match (is_dir.contains(&true), is_dir.contains(&false)) {
                    (true, true) => format!("{count} files/directories and their contents"),
                    (true, false) => format!("{count} directories and their contents"),
                    _ => format!("{count} files"),
                };
                (format!("Are you sure you want to {ever}delete the following {what}?"), list_names(many) + "\n")
            }
        };
        if for_good {
            detail += match (is_dir.contains(&true), count) {
                (true, _) => "This action is irreversible!",
                (false, 1) => "You can restore this file using the Undo command.",
                _ => "You can restore these files using the Undo command.",
            };
            return self.ask("warning", &message, &detail, vec![(button, work), ("Cancel", nothing())]);
        }
        detail += if count > 1 { "You can restore these files from the Trash." } else { "You can restore this file from the Trash." };
        let never: Action = Rc::new(|app: &mut App| app.write_setting("explorer.confirmDelete", json!(false)));
        self.ask_until("info", &message, &detail, vec![(button, work), ("Cancel", nothing())], "Do not ask me again", never);
    }

    fn delete_files(&mut self, paths: Vec<PathBuf>, for_good: bool) {
        let label = if let [one] = paths.as_slice() { format!("Delete {}", file_name(one)) } else { format!("Delete {} files", paths.len()) };
        let steps = paths.iter().map(|path| Step::Delete { path: path.clone(), for_good, forget: false }).collect();
        // The row that comes next has the focus then.
        self.explorer.list.chosen.clear();
        self.carry_out(label, false, steps, move |app, failed| {
            let Some((step, error)) = failed else { return };
            let left: Vec<PathBuf> = paths.iter().skip_while(|p| !matches!(&step, Step::Delete { path, .. } if path == *p)).cloned().collect();
            let retry: Action = Rc::new(move |app: &mut App| app.delete_files(left.clone(), true));
            if for_good {
                app.ask("warning", &error.to_string(), "", vec![("Retry", retry), ("Cancel", nothing())]);
            } else {
                app.ask("warning", "Failed to delete using the Trash. Do you want to permanently delete instead?", "This action is irreversible!", vec![("Delete Permanently", retry), ("Cancel", nothing())]);
            }
        });
    }

    // Copying and moving.

    /// Where a file goes in a folder: a copy beside one of the same name gets another.
    fn place_in(&self, folder: &Path, from: &Path, taken: &[Step]) -> PathBuf {
        let smart = self.config.str("explorer.incrementalNaming") == "smart";
        let is_dir = self.files.is_dir(from);
        let mut name = file_name(from);
        loop {
            let to = folder.join(&name);
            let used = taken.iter().any(|s| matches!(s, Step::Copy { to: other, .. } if *other == to));
            if !used && !self.files.is_there(&to) {
                return to;
            }
            name = next_name(&name, is_dir, smart);
        }
    }

    pub fn paste_files(&mut self) {
        if self.explorer.naming.is_some() {
            return;
        }
        let Some((paths, cut)) = self.explorer.clipboard.clone() else { return };
        let Some(element) = self.explorer.focused_path().or_else(|| self.folders.first().cloned()) else { return };
        let into = if self.files.is_dir(&element) { Some(element.clone()) } else { element.parent().map(Path::to_path_buf) };
        let over = self.config.str("explorer.incrementalNaming") == "disabled";
        let lost = |why: &str| format!("The file(s) to paste have been deleted or moved since you copied them. {why}");
        if cut {
            self.explorer.clipboard = None;
        }
        let mut steps: Vec<Step> = Vec::new();
        for from in paths {
            if element != from && element.starts_with(&from) {
                return self.error(&lost("File to paste is an ancestor of the destination folder"));
            }
            if !self.files.is_there(&from) {
                return self.error(&lost(&format!("Unable to resolve nonexistent file '{}'", from.display())));
            }
            // Pasted onto itself it goes beside.
            let folder = if element == from { from.parent().map(Path::to_path_buf) } else { into.clone() };
            let Some(folder) = folder else { continue };
            let to = if cut || over { folder.join(file_name(&from)) } else { self.place_in(&folder, &from, &steps) };
            if to == from {
                continue;
            }
            steps.push(if cut { Step::Move { from, to, over } } else { Step::Copy { from, to, over } });
        }
        if steps.is_empty() {
            return;
        }
        let taken: Vec<PathBuf> = steps.iter().filter_map(|s| match s { Step::Move { to, .. } | Step::Copy { to, .. } => Some(to.clone()), _ => None }).filter(|to| self.files.is_there(to)).collect();
        if over && let Some(first) = taken.first() {
            let message = format!("A file or folder with the name '{}' already exists in the destination folder. Do you want to replace it?", file_name(first));
            let work: Action = Rc::new(move |app: &mut App| app.paste_steps(steps.clone(), cut));
            return self.ask("warning", &message, "", vec![("Replace", work), ("Cancel", nothing())]);
        }
        self.paste_steps(steps, cut);
    }

    fn paste_steps(&mut self, steps: Vec<Step>, cut: bool) {
        let targets: Vec<PathBuf> = steps.iter().filter_map(|s| match s { Step::Move { to, .. } | Step::Copy { to, .. } => Some(to.clone()), _ => None }).collect();
        let what = if let [one] = targets.as_slice() { file_name(one) } else { format!("{} files", targets.len()) };
        let level = self.config.str("explorer.confirmUndo").to_string();
        let (label, confirm) = if cut { (format!("Move {what}"), level == "verbose") } else { (format!("Paste {what}"), level != "light") };
        self.carry_out(label, confirm, steps, move |app, failed| {
            if let Some((_, error)) = failed {
                return app.error(&format!("The file(s) to paste have been deleted or moved since you copied them. {error}"));
            }
            app.show_in_explorer(&targets[0], true);
            if let [one] = targets.as_slice()
                && !app.files.is_dir(one)
            {
                app.open(one, Show { keep_focus: true, ..Show::default() });
            }
        });
    }

    // Dragging.

    /// What a drag that began on a row takes along: all that is chosen if the row is.
    pub fn dragged(&self, row: usize) -> Vec<PathBuf> {
        let chosen = &self.explorer.list.chosen;
        let rows: Vec<usize> = if chosen.len() > 1 && chosen.contains(&row) { chosen.iter().copied().collect() } else { vec![row] };
        rows.into_iter().filter_map(|r| self.explorer.rows.get(r)).filter(|n| !n.naming).map(|n| n.path.clone()).collect()
    }

    /// The same with the files that are out of sight below some of them.
    fn with_nests(&self, paths: &[PathBuf]) -> Vec<PathBuf> {
        let closed = |p: &&PathBuf| self.explorer.rows.iter().any(|n| n.path == **p && !n.is_dir && n.open == Some(false));
        let below: Vec<PathBuf> = paths.iter().filter(closed).flat_map(|p| self.explorer.below(p)).filter(|p| !paths.contains(p)).collect();
        paths.iter().cloned().chain(below).collect()
    }

    /// The folder what is dragged would go into, where the mouse is now.
    fn drop_place(&self) -> Option<Drop> {
        if !self.config.bool("explorer.enableDragAndDrop") {
            return None;
        }
        let paths = &self.explorer.dragged;
        let copy = self.held.ctrl;
        let since = std::time::Instant::now();
        let all_roots = paths.iter().all(|p| self.folders.contains(p));
        let (x, y) = self.mouse;
        let region = self.regions.iter().rev().find(|r| r.rect.contains(x, y))?;
        let node = match region.hit {
            Hit::ExplorerRow(at) | Hit::Sticky(Area::Explorer, at) | Hit::RowPart(Area::Explorer, at, _) | Hit::Twistie(Area::Explorer, at) => self.explorer.rows.get(at)?,
            Hit::Scroll(Area::Explorer) => {
                let last = self.folders.last()?.clone();
                if all_roots {
                    return Some(Drop { folder: last, since, before: Some(self.folders.len()) });
                }
                // Files that are at the top already stay there.
                let there = !copy && paths.iter().all(|p| p.parent().is_some_and(|f| self.folders.iter().any(|r| r == f)));
                return (!there).then_some(Drop { folder: last, since, before: None });
            }
            _ => return None,
        };
        let part = if let Hit::RowPart(_, _, part) = region.hit { part } else { 0 };
        let target = node.path.ancestors().nth(part)?.to_path_buf();
        if all_roots {
            let at = self.folders.iter().position(|f| *f == target)?;
            let below = y > region.rect.y + region.rect.h / 2.0;
            return Some(Drop { folder: target, since, before: Some(at + usize::from(below)) });
        }
        // Not onto itself, nor to where it is, nor into what is inside of it.
        if paths.iter().filter(|p| !self.folders.contains(p)).any(|p| *p == target || !copy && p.parent() == Some(target.as_path()) || target.starts_with(p)) {
            return None;
        }
        let folder = if node.is_dir { target } else { target.parent()?.to_path_buf() };
        Some(Drop { folder, since, before: None })
    }

    /// Whether the mouse is where dropping would move something within the tree.
    pub fn drag_explorer(&mut self) {
        const BEFORE_IT_OPENS: std::time::Duration = std::time::Duration::from_millis(500);
        let next = self.drop_place();
        let since = match (&self.explorer.drop, &next) {
            (Some(old), Some(new)) if old.folder == new.folder => Some(old.since),
            _ => None,
        };
        self.explorer.drop = next.map(|new| Drop { since: since.unwrap_or(new.since), ..new });
        // Near an edge the tree scrolls along.
        let place = self.regions.iter().find(|r| r.hit == Hit::Scroll(Area::Explorer)).map(|r| r.rect);
        if let Some(place) = place.filter(|r| self.mouse.0 >= r.x && self.mouse.0 < r.right() && self.mouse.1 > r.y - 20.0 && self.mouse.1 < r.bottom() + 20.0) {
            let (above, below) = (self.mouse.1 - place.y, place.bottom() - self.mouse.1);
            if above < 35.0 || below < 35.0 {
                let by = if above < 35.0 { above - 35.0 } else { 35.0 - below };
                self.explorer.list.scroll_by((by * 0.3).clamp(-14.0, 14.0));
                self.wake_in(std::time::Duration::from_millis(16));
            }
        }
        // A folder that is hovered for a while opens.
        let Some(drop) = self.explorer.drop.clone().filter(|d| d.before.is_none() && !self.explorer.expanded.contains(&d.folder)) else { return };
        match BEFORE_IT_OPENS.checked_sub(drop.since.elapsed()).filter(|left| !left.is_zero()) {
            Some(left) => self.wake_in(left),
            None => {
                self.explorer.toggle(&drop.folder, Some(true));
                self.refresh_explorer();
            }
        }
    }

    pub fn drop_explorer(&mut self) {
        let place = self.drop_place();
        let paths = std::mem::take(&mut self.explorer.dragged);
        self.explorer.drop = None;
        match place {
            Some(place) => self.drop_in_tree(paths, place),
            None => self.drop_in_terminal(&paths),
        }
    }

    fn drop_in_tree(&mut self, paths: Vec<PathBuf>, place: Drop) {
        if let Some(before) = place.before {
            let message = match paths.as_slice() {
                [one] => format!("Are you sure you want to change the order of root folder '{}' in your workspace?", file_name(one)),
                _ => "Are you sure you want to change the order of multiple root folders in your workspace?".to_string(),
            };
            let work: Action = Rc::new(move |app: &mut App| app.reorder_folders(&paths, before));
            return self.ask_to_move(message, String::new(), work);
        }
        let paths = self.with_nests(&paths);
        let tops: Vec<PathBuf> = paths.iter().filter(|p| !paths.iter().any(|o| o != *p && p.starts_with(o)) && !self.folders.contains(p)).cloned().collect();
        let folder = place.folder;
        if tops.is_empty() {
            return;
        }
        if self.held.ctrl {
            return self.copy_into(&tops, &folder);
        }
        let message = match tops.as_slice() {
            [one] => format!("Are you sure you want to move '{}' into '{}'?", file_name(one), file_name(&folder)),
            several => format!("Are you sure you want to move the following {} files into '{}'?", several.len(), file_name(&folder)),
        };
        let detail = if tops.len() > 1 { list_names(&tops) } else { String::new() };
        self.ask_to_move(message, detail, Rc::new(move |app: &mut App| app.move_into(&tops, &folder, false)));
    }

    fn ask_to_move(&mut self, message: String, detail: String, work: Action) {
        if !self.config.bool("explorer.confirmDragAndDrop") {
            return work(self);
        }
        let never: Action = Rc::new(|app: &mut App| app.write_setting("explorer.confirmDragAndDrop", json!(false)));
        self.ask_until("info", &message, &detail, vec![("Move", work), ("Cancel", nothing())], "Do not ask me again", never);
    }

    fn copy_into(&mut self, paths: &[PathBuf], folder: &Path) {
        let mut steps: Vec<Step> = Vec::new();
        for from in paths {
            let to = self.place_in(folder, from, &steps);
            steps.push(Step::Copy { from: from.clone(), to, over: false });
        }
        let made: Vec<PathBuf> = steps.iter().filter_map(|s| if let Step::Copy { to, .. } = s { Some(to.clone()) } else { None }).collect();
        let confirm = self.config.str("explorer.confirmUndo") != "light";
        self.carry_out(format!("Copy {}", many(paths, &self.files)), confirm, steps, move |app, failed| {
            if let Some((_, error)) = failed {
                return app.fail(&error.to_string());
            }
            app.open_several(made.iter().filter(|p| !app.files.is_dir(p)).cloned().collect());
        });
    }

    fn move_into(&mut self, paths: &[PathBuf], folder: &Path, over: bool) {
        // Those that are there already stay.
        let paths: Vec<PathBuf> = paths.iter().filter(|p| p.parent() != Some(folder)).cloned().collect();
        let Some(first) = paths.first().map(|p| folder.join(file_name(p))) else { return };
        let steps: Vec<Step> = paths.iter().map(|from| Step::Move { from: from.clone(), to: folder.join(file_name(from)), over }).collect();
        let in_the_way: Vec<PathBuf> = steps.iter().filter_map(|s| if let Step::Move { to, .. } = s { Some(to.clone()) } else { None }).filter(|to| !over && self.files.is_there(to)).collect();
        if let Some(first) = in_the_way.first() {
            let (message, detail) = if in_the_way.len() > 1 {
                (format!("The following {} files and/or folders already exist in the destination folder. Do you want to replace them?", in_the_way.len()), list_names(&in_the_way) + "\nThis action is irreversible!")
            } else {
                (format!("A file or folder with the name '{}' already exists in the destination folder. Do you want to replace it?", file_name(first)), "This action is irreversible!".to_string())
            };
            let folder = folder.to_path_buf();
            return self.ask("warning", &message, &detail, vec![("Replace", Rc::new(move |app: &mut App| app.move_into(&paths, &folder, true))), ("Cancel", nothing())]);
        }
        let confirm = self.config.str("explorer.confirmUndo") == "verbose";
        let label = format!("Move {}", many(&paths, &self.files));
        self.carry_out(label, confirm, steps, move |app, failed| match failed {
            Some((_, error)) => app.fail(&error.to_string()),
            None => app.show_in_explorer(&first, true),
        });
    }

    /// Says what went wrong in a box that has to be closed.
    fn fail(&mut self, message: &str) {
        self.ask("error", message, "", vec![("OK", nothing())]);
    }

    /// Moves folders of the workspace before another one.
    fn reorder_folders(&mut self, moved: &[PathBuf], before: usize) {
        let before = before - self.folders[..before.min(self.folders.len())].iter().filter(|f| moved.contains(f)).count();
        let mut rest: Vec<PathBuf> = self.folders.iter().filter(|f| !moved.contains(f)).cloned().collect();
        let own: Vec<PathBuf> = self.folders.iter().filter(|f| moved.contains(f)).cloned().collect();
        let at = before.min(rest.len());
        rest.splice(at..at, own);
        if rest != self.folders {
            self.folders = rest;
            self.folders_changed();
        }
    }

    /// Dropped into a terminal the paths of files are written there.
    fn drop_in_terminal(&mut self, paths: &[PathBuf]) {
        let Some(Hit::Terminal(id)) = self.hit_at(self.mouse.0, self.mouse.1) else { return };
        self.terminals.active = Some(id);
        self.focus = Focus::Terminal;
        let words: Vec<String> = paths.iter().map(|p| crate::files::quote(&p.to_string_lossy())).collect();
        self.terminal_paste(&words.join(" "));
    }

    /// Opens files to stay: the first one shows, and the others are behind it.
    fn open_several(&mut self, files: Vec<PathBuf>) {
        let mut first = None;
        for (index, path) in files.iter().enumerate() {
            self.open(path, Show { background: index > 0, keep_focus: index > 0, place: first.map(|at| at + index), ..Show::default() });
            first = first.or(Some(self.group().active));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_are_called_as_in_the_original() {
        let simple = |name: &str, is_dir: bool| next_name(name, is_dir, false);
        assert_eq!(simple("a.txt", false), "a copy.txt");
        assert_eq!(simple("a copy.txt", false), "a copy 2.txt");
        assert_eq!(simple("a copy 5.txt", false), "a copy 6.txt");
        assert_eq!(simple("a copy 0.txt", false), "a copy.txt");
        assert_eq!(simple("a.b.txt", false), "a.b copy.txt");
        assert_eq!(simple(".env", false), ".env copy");
        assert_eq!(simple("folder.d", true), "folder.d copy");
        assert_eq!(simple("a copyright.txt", false), "a copyright copy.txt");
        // The cases the original tests its own with.
        let smart = |name: &str, is_dir: bool| next_name(name, is_dir, true);
        for (from, to) in [("test.js", "test.1.js"), ("test", "test1"), ("test1", "test2"), ("test.1.js", "test.2.js"), ("test.12.js", "test.13.js"), ("1.test.js", "2.test.js"), ("1.js", "2.js"), ("test_1.js", "test_2.js"), ("test-01.js", "test-02.js"), ("test.123test.js", "test.123test.1.js"), ("001.js", "002.js"), ("123", "124"), ("test1.js", "test2.js"), ("a1.b.js", "a2.b.js"), (".env", ".1.env")] {
            assert_eq!(smart(from, false), to, "{from}");
        }
        for (from, to) in [("test", "test.1"), ("test.1", "test.2"), ("test1", "test2"), ("1.test", "2.test"), ("test_01", "test_02")] {
            assert_eq!(smart(from, true), to, "{from}");
        }
    }

    #[test]
    fn names_are_checked_while_they_are_typed() {
        let said = |name: &str| check_name(name, Some("own.txt"), |n| n == "there" || n == "own.txt").map(|(text, warning)| (text.split(' ').take(6).collect::<Vec<_>>().join(" "), warning));
        assert_eq!(said("fine.txt"), None);
        assert_eq!(said("own.txt"), None);
        assert_eq!(said("deep/er/"), None);
        assert_eq!(said(" "), Some(("A file or folder name must".into(), false)));
        assert_eq!(said("/x"), Some(("A file or folder name cannot".into(), false)));
        assert_eq!(said("there/"), Some(("A file or folder there already".into(), false)));
        assert_eq!(said("a/../b"), Some(("The name a/../b is not valid".into(), false)));
        assert_eq!(said(" x"), Some(("Leading or trailing whitespace detected in".into(), true)));
    }

    #[test]
    fn what_was_done_can_be_taken_back() {
        let root = std::env::temp_dir().join(format!("ttycode-steps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let (a, b) = (root.join("a.txt"), root.join("b.txt"));
        let files = Files::Local;
        let run = |step: Step| step.run(&files);
        let back = run(Step::Make { path: a.clone(), is_dir: false, contents: Some(b"text".to_vec()) }).unwrap().unwrap();
        assert!(run(Step::Make { path: a.clone(), is_dir: false, contents: None }).is_err(), "nothing is written over");
        let moved = run(Step::Move { from: a.clone(), to: b.clone(), over: false }).unwrap().unwrap();
        assert!(b.exists() && !a.exists());
        run(moved).unwrap();
        assert!(a.exists() && !b.exists());
        run(Step::Copy { from: a.clone(), to: b.clone(), over: false }).unwrap();
        assert!(run(Step::Copy { from: a.clone(), to: b.clone(), over: false }).is_err());
        let Step::Delete { path, .. } = back else { panic!("making is taken back by deleting") };
        let again = run(Step::Delete { path, for_good: true, forget: false }).unwrap().unwrap();
        assert!(!a.exists());
        run(again).unwrap();
        assert_eq!(std::fs::read(&a).unwrap(), b"text");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn long_lists_of_names_are_cut() {
        let paths: Vec<PathBuf> = (0..12).map(|n| PathBuf::from(format!("/x/{n}"))).collect();
        assert_eq!(list_names(&paths[..2]), "0\n1\n");
        assert!(list_names(&paths).ends_with("9\n...2 additional files not shown\n"));
    }
}
