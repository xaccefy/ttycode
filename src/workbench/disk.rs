//! What happens on disk without us: files that others change, and unsaved text that has to outlive
//! a terminal that is closed or a program that fails.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

use super::App;
use super::documents::Show;
use super::groups::Content;
use crate::editor::DocumentId;
use crate::editor::document::Origin;
use crate::text::{EditKind, Selections};
use crate::watch::Watcher;

/// What is watched, and what is put off for a moment.
#[derive(Default)]
pub struct Disk {
    watcher: Option<Watcher>,
    /// Folders of files that were opened from elsewhere.
    elsewhere: Vec<PathBuf>,
    git_due: Option<Instant>,
    backup_due: Option<Instant>,
    /// The version of each document that was backed up.
    kept: HashMap<DocumentId, u64>,
}

/// Longer texts are not backed up.
const LARGEST: usize = 32 << 20;

fn backups() -> PathBuf {
    crate::paths::state_dir().join("backups")
}

fn backup_of(process: u32, id: DocumentId) -> PathBuf {
    backups().join(format!("{process}-{}.json", id.0))
}

impl App {
    /// Starts to watch the folders that are open, in place of what was watched before.
    pub fn watch_files(&mut self) {
        if self.files.is_remote() {
            return;
        }
        let jobs = self.jobs.clone();
        let watcher = self.disk.watcher.get_or_insert_with(|| {
            Watcher::new(move |paths| {
                let _ = jobs.send(super::Message::Finish(Box::new(move |app| app.changed_on_disk(&paths))));
            })
        });
        let mut single = vec![crate::paths::user_dir(), crate::paths::data_dir()];
        single.extend(self.folders.iter().map(|f| f.join(".vscode")));
        single.extend(self.disk.elsewhere.iter().cloned());
        watcher.watch(self.folders.clone(), single, super::globs::Globs::new([self.config.get("files.watcherExclude")]));
    }

    /// Watches the folder of a file that is outside of those that are open.
    pub fn watch_beside(&mut self, path: &Path) {
        let Some(folder) = path.parent().filter(|f| !self.folders.iter().any(|own| f.starts_with(own))) else { return };
        if !self.disk.elsewhere.iter().any(|f| f == folder) {
            self.disk.elsewhere.push(folder.to_path_buf());
            if let Some(watcher) = &self.disk.watcher {
                watcher.add(folder);
            }
        }
    }

    /// Follows changes others made to files.
    pub fn changed_on_disk(&mut self, paths: &[PathBuf]) {
        let (mut tree, mut git) = (false, false);
        let mut told: Vec<(PathBuf, u8)> = Vec::new();
        for path in paths {
            if path.components().any(|c| c.as_os_str() == ".git") {
                git = true;
                continue;
            }
            if self.folders.contains(path) {
                // Too much happened to tell what.
                self.explorer.forget(None);
                self.index.stale = true;
                self.look_for_changes();
                (tree, git) = (true, true);
                continue;
            }
            let meta = std::fs::symlink_metadata(path).ok();
            let listed = self.explorer.lists(path);
            if self.explorer.rules.ignores_as_git() && path.file_name().is_some_and(|n| n == ".gitignore") {
                // It may say something about any folder below.
                self.explorer.forget(None);
                tree = true;
            }
            // Where the latest comes first a file moves when it is written.
            if listed.is_some_and(|listed| listed != meta.is_some() || self.explorer.rules.by_time()) {
                self.explorer.forget(path.parent());
                tree = true;
            }
            if meta.is_none() {
                self.explorer.forget(Some(path));
                tree |= self.explorer.knows(path);
            }
            let known = self.index.files.is_some() && meta.as_ref().is_none_or(|m| m.is_dir() || m.created().is_ok_and(recently));
            self.index.stale |= known;
            let inside = self.folders.iter().any(|f| path.starts_with(f));
            git |= inside;
            if inside && meta.as_ref().is_none_or(|m| m.is_file()) {
                let kind = match &meta {
                    None => 3,
                    Some(meta) if meta.created().is_ok_and(recently) => 1,
                    Some(_) => 2,
                };
                told.push((path.clone(), kind));
            }
            self.look_at(path);
            self.follow_own_files(path);
            self.reload_pictures(path);
        }
        if tree && self.explorer.naming.is_none() {
            self.refresh_explorer();
        }
        if git && self.window_focused {
            let at = Instant::now() + Duration::from_millis(400);
            self.disk.git_due.get_or_insert(at);
        }
        if !told.is_empty() {
            self.files_changed(&told);
        }
    }

    /// Settings, shortcuts and themes take effect whoever writes them.
    fn follow_own_files(&mut self, path: &Path) {
        if path == crate::paths::settings_file() || self.folders.iter().any(|f| path == f.join(".vscode/settings.json")) {
            self.reload_settings();
        } else if path == crate::paths::keybindings_file() {
            self.load_keybindings();
        } else if path == crate::paths::live_theme_file() {
            self.load_theme();
        }
    }

    fn reload_pictures(&mut self, path: &Path) {
        for tab in self.groups.iter_mut().flat_map(|g| &mut g.tabs) {
            if let Content::Image(view) = &mut tab.content
                && view.path == path
                && path.exists()
            {
                let zoom = view.zoom;
                **view = super::image::ImageView::load(&self.files, path);
                view.zoom = zoom;
            }
        }
    }

    /// Does what was put off until now.
    pub fn disk_tick(&mut self) {
        let now = Instant::now();
        if self.disk.git_due.is_some_and(|at| at <= now) {
            self.disk.git_due = None;
            self.refresh_git();
        }
        if self.disk.backup_due.is_some_and(|at| at <= now) {
            self.disk.backup_due = None;
            self.back_up();
        }
        for at in [self.disk.git_due, self.disk.backup_due].into_iter().flatten() {
            self.wake_in(at.saturating_duration_since(now));
        }
    }

    /// When the next of these things is to be done.
    pub fn disk_wake(&self) -> Option<Instant> {
        [self.disk.git_due, self.disk.backup_due].into_iter().flatten().min()
    }

    // Backups.

    /// A document changed: it is backed up once typing pauses.
    pub fn want_backup(&mut self) {
        if !self.files.is_remote() {
            self.disk.backup_due.get_or_insert(Instant::now() + Duration::from_secs(1));
        }
    }

    /// Writes down all text that is not saved, and drops what was saved since.
    pub fn back_up(&mut self) {
        let process = std::process::id();
        let folder = self.folders.first().map(|f| f.display().to_string());
        let mut kept = HashMap::new();
        for document in self.documents.values().filter(|d| d.is_dirty() && d.buffer.len() < LARGEST) {
            let version = document.buffer.version;
            kept.insert(document.id, version);
            if self.disk.kept.get(&document.id) == Some(&version) {
                continue;
            }
            let modified = document.modified.and_then(|m| m.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_nanos() as u64);
            let value = json!({
                "folder": folder,
                "path": document.path().map(|p| p.display().to_string()),
                "language": document.language,
                "modified": modified,
                "text": document.buffer.plain(),
            });
            let _ = write_private(&backup_of(process, document.id), value.to_string().as_bytes());
        }
        for id in self.disk.kept.keys().filter(|id| !kept.contains_key(id)) {
            let _ = std::fs::remove_file(backup_of(process, *id));
        }
        self.disk.kept = kept;
    }

    /// Nothing is lost any more: takes the backups of this window away.
    pub fn drop_backups(&mut self) {
        for (id, _) in self.disk.kept.drain() {
            let _ = std::fs::remove_file(backup_of(std::process::id(), id));
        }
    }

    /// Opens what a window with the same folder left unsaved when it ended without a word.
    pub fn restore_backups(&mut self) {
        if self.files.is_remote() {
            return;
        }
        let own = self.folders.first().map(|f| f.display().to_string());
        let mut restored = 0;
        let entries = std::fs::read_dir(backups()).into_iter().flatten().flatten();
        let mut files: Vec<PathBuf> = entries.map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
        files.sort();
        for file in files {
            let process = file.file_stem().and_then(|n| n.to_string_lossy().split('-').next()?.parse::<i32>().ok());
            // SAFETY: signal 0 only asks whether the process is there.
            if process.is_none_or(|p| p == std::process::id() as i32 || unsafe { libc::kill(p, 0) } == 0) {
                continue;
            }
            let Some(value) = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { continue };
            if value["folder"].as_str() != own.as_deref() {
                continue;
            }
            if self.restore(&value) {
                restored += 1;
            }
            let _ = std::fs::remove_file(&file);
        }
        if restored > 0 {
            self.back_up();
            self.inform(&if restored == 1 { "Unsaved changes of a file were restored.".to_string() } else { format!("Unsaved changes of {restored} files were restored.") });
        }
    }

    fn restore(&mut self, value: &Value) -> bool {
        let Some(text) = value["text"].as_str() else { return false };
        let Some(path) = value["path"].as_str().map(PathBuf::from) else {
            self.new_untitled(text, value["language"].as_str().map(str::to_string));
            return true;
        };
        self.open(&path, Show::default());
        let Some(id) = self.document_at(&path) else { return false };
        let Some(document) = self.documents.get_mut(&id) else { return false };
        if document.is_dirty() {
            return false;
        }
        let edits = document.buffer.edits_to(text);
        let here = Selections::default();
        document.edit(edits, EditKind::Other, &here, |_| here.clone());
        // Whether someone wrote to the file meanwhile is told when it is saved.
        if let Some(modified) = value["modified"].as_u64().filter(|_| matches!(document.origin, Origin::File(_))) {
            document.modified = Some(SystemTime::UNIX_EPOCH + Duration::from_nanos(modified));
        }
        self.document_changed(id, None);
        true
    }
}

fn recently(time: SystemTime) -> bool {
    time.elapsed().is_ok_and(|e| e < Duration::from_secs(3))
}

/// Writes a file nobody else may read: it holds the text of files that may be secret.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let folder = path.parent().unwrap_or(Path::new("/"));
    std::fs::create_dir_all(folder)?;
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
    let temporary = path.with_extension("tmp");
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&temporary)?;
    std::io::Write::write_all(&mut file, bytes)?;
    std::fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workbench::tests::app;

    #[test]
    fn unsaved_text_outlives_its_window() {
        let folder = std::env::temp_dir().join(format!("ttycode-backup-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("a.txt");
        std::fs::write(&file, "one\ntwo\n").unwrap();
        let mut first = app();
        first.folders = vec![folder.clone()];
        first.open(&file, Show::default());
        first.edit(|editor| editor.type_text("new "));
        first.new_untitled("scratch", None);
        first.back_up();
        // As if the process that wrote them were gone.
        let mut names = Vec::new();
        for id in first.disk.kept.keys() {
            let (from, to) = (backup_of(std::process::id(), *id), backups().join(format!("999999999-{}.json", id.0)));
            std::fs::rename(&from, &to).unwrap();
            names.push(to);
        }
        assert_eq!(names.len(), 2);
        let mut second = app();
        second.folders = vec![folder.clone()];
        second.restore_backups();
        let texts: Vec<String> = second.documents.values().map(|d| d.buffer.plain().to_string()).collect();
        assert_eq!(texts, ["new one\ntwo\n", "scratch"]);
        assert!(second.documents.values().all(|d| d.is_dirty()));
        assert!(names.iter().all(|n| !n.exists()), "they are used once");
        second.drop_backups();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\ntwo\n");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn files_are_read_again_when_others_write_them() {
        let folder = std::env::temp_dir().join(format!("ttycode-disk-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("a.txt");
        std::fs::write(&file, "one").unwrap();
        let mut app = app();
        app.folders = vec![folder.clone()];
        app.refresh_explorer();
        app.open(&file, Show::default());
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&file, "other").unwrap();
        std::fs::write(folder.join("b.txt"), "").unwrap();
        app.changed_on_disk(&[file.clone(), folder.join("b.txt")]);
        let (_, document) = app.active().unwrap();
        assert_eq!(document.buffer.plain(), "other");
        assert!(!document.is_dirty());
        assert!(app.explorer.rows.iter().any(|r| r.label == "b.txt"), "the tree shows it");
        let _ = std::fs::remove_dir_all(&folder);
    }
}
