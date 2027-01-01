//! Opening, saving and closing documents, and the tabs and groups they are shown in.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::groups::{Content, Group, GroupId, Side, Spot, Tab, TabId};
use super::{App, Focus};
use crate::editor::document::{Opened, Origin};
use crate::editor::view::{Reveal, View};
use crate::editor::{Document, DocumentId};
use crate::text::encoding::{self, Encoding};
use crate::text::{Position, Selection, Selections};

/// How a file is to be shown.
#[derive(Debug, Clone, Default)]
pub struct Show {
    /// Replaced by the next file looked at.
    pub preview: bool,
    /// Zero based line and column to go to, and optionally where a selection from there ends.
    pub at: Option<(usize, usize)>,
    pub until: Option<(usize, usize)>,
    /// Leaves the keyboard where it is.
    pub keep_focus: bool,
    /// Opens in a group beside this one.
    pub beside: bool,
    /// Columns count UTF-16 units, as those of language servers do.
    pub utf16: bool,
    /// Opens a tab without going to it.
    pub background: bool,
    /// Opens it in the active group, wherever else it is open.
    pub here: bool,
    /// Before which tab it goes, instead of where the settings have new ones.
    pub place: Option<usize>,
}

/// Places visited, for going back and forward.
#[derive(Default)]
pub struct History {
    places: Vec<(PathBuf, usize)>,
    at: usize,
    /// Going back does not count as going somewhere.
    moving: bool,
}

impl History {
    pub fn can_go(&self, back: bool) -> bool {
        if back { self.at > 0 } else { self.at + 1 < self.places.len() }
    }
}

impl App {
    /// Opens a file, or a folder in the tree.
    pub fn open(&mut self, path: &Path, show: Show) {
        if let Some((group, index)) = self.find_open(path).filter(|(g, _)| if show.here { *g == self.active_group } else { !show.beside || *g != self.active_group }) {
            self.active_group = group;
            self.group_mut().activate(index);
            if let Some(place) = show.place {
                self.group_mut().shift(index, place - usize::from(index < place));
            }
            if !show.preview && let Some(tab) = self.group_mut().tab_mut() {
                tab.preview = false;
            }
            return self.shown(&show);
        }
        if let Some(id) = self.document_at(path) {
            return self.open_document(id, &show);
        }
        if is_image(path) {
            let view = super::image::ImageView::load(&self.files, path);
            return self.open_content(Content::Image(Box::new(view)), &show);
        }
        match self.files.meta(path) {
            Ok(meta) if meta.is_dir => {
                self.show_viewlet(super::Viewlet::Explorer, true);
                self.explorer.expanded.insert(path.to_path_buf());
                self.reveal_in_explorer(path);
            }
            // A pipe in a project would be waited for without an end. Those a shell makes for what a
            // command writes are elsewhere.
            Ok(meta) if !meta.is_file && self.folders.iter().any(|f| path.starts_with(f)) => self.error(&format!("Unable to open '{}': File is not a regular file", self.relative(path))),
            Ok(meta) if meta.size > 1 << 30 => self.error(&format!("Unable to open '{}': the file is too large", self.relative(path))),
            Ok(meta) => match self.files.read(path) {
                Ok(bytes) if encoding::is_binary(&bytes) => self.open_content(Content::Binary(path.to_path_buf()), &show),
                Ok(bytes) => {
                    let fallback = Encoding::from_setting(self.config.str("files.encoding"));
                    let (text, encoding) = encoding::decode(&bytes, fallback);
                    let opened = Opened { origin: Origin::File(path.to_path_buf()), text, encoding, modified: meta.modified, language: None };
                    let id = self.add_document(opened);
                    if meta.read_only && let Some(document) = self.documents.get_mut(&id) {
                        document.read_only = true;
                    }
                    self.open_document(id, &show);
                }
                Err(error) => self.error(&format!("Unable to open '{}': {error}", self.relative(path))),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // Like vim: a file that does not exist yet opens empty, and is made when saved.
                let opened = Opened { origin: Origin::New(path.to_path_buf()), text: String::new(), encoding: Encoding::Utf8, modified: None, language: None };
                let id = self.add_document(opened);
                self.open_document(id, &show);
            }
            Err(error) => self.error(&format!("Unable to open '{}': {error}", self.relative(path))),
        }
    }

    /// Makes a document of the bytes of a file.
    pub fn add_text(&mut self, path: &Path, bytes: &[u8]) -> DocumentId {
        let (text, encoding) = encoding::decode(bytes, Encoding::from_setting(self.config.str("files.encoding")));
        let modified = self.files.meta(path).ok().and_then(|m| m.modified);
        self.add_document(Opened { origin: Origin::File(path.to_path_buf()), text, encoding, modified, language: None })
    }

    pub fn add_document(&mut self, opened: Opened) -> DocumentId {
        let id = DocumentId(self.next_id());
        let document = Document::new(id, opened, &self.languages, &self.config, &self.theme);
        self.documents.insert(id, document);
        self.document_opened(id);
        id
    }

    pub fn document_at(&self, path: &Path) -> Option<DocumentId> {
        self.documents.values().find(|d| d.path() == Some(path)).map(|d| d.id)
    }

    /// The tab a file is open in, the active group's first.
    fn find_open(&self, path: &Path) -> Option<(GroupId, usize)> {
        let active = std::iter::once(self.group());
        active.chain(self.groups.iter()).find_map(|group| {
            let index = group.tabs.iter().position(|t| !matches!(t.content, Content::Diff(_)) && self.tab_path(t).as_deref() == Some(path))?;
            Some((group.id, index))
        })
    }

    /// Shows a document in a new tab, or in the one it has.
    pub fn open_document(&mut self, id: DocumentId, show: &Show) {
        if show.beside {
            self.beside();
        }
        let open = self.group().tabs.iter().position(|t| matches!(&t.content, Content::Code(v) if v.document == id));
        match open {
            Some(index) => {
                self.group_mut().activate(index);
                self.shown(show);
            }
            None => self.open_content(Content::Code(Box::new(View::new(id))), show),
        }
    }

    pub fn open_content(&mut self, content: Content, show: &Show) {
        if show.beside {
            self.beside();
        }
        if !show.here {
            self.leave_locked_group();
        }
        let preview = show.preview && self.config.bool("workbench.editor.enablePreview");
        let tab = Tab { id: TabId(self.next_id()), content, preview, pinned: false };
        self.tab_came(&tab);
        let position = self.config.str("workbench.editor.openPositioning").to_string();
        let active = self.group().tab().map(|t| t.id);
        let spot = show.place.map_or(Spot::By(&position), Spot::Before);
        if let Some(old) = self.group_mut().insert(tab, spot) {
            self.tab_gone(old);
        }
        if show.background && let Some(at) = active.and_then(|id| self.group().find(id)) {
            self.group_mut().activate(at);
            return;
        }
        self.shown(show);
    }

    /// Makes the group beside the active one active, splitting if there is none.
    fn beside(&mut self) {
        let from = self.active_group;
        self.active_group = match self.group_beside(from, Side::Right) {
            Some(id) => id,
            None => self.split_group(from, Side::Right),
        };
    }

    /// The active tab is another one: goes to the place asked for and lets the rest know.
    fn shown(&mut self, show: &Show) {
        if !show.keep_focus {
            self.modal = None;
        }
        self.close_hover();
        self.close_suggest();
        if let Some((line, column)) = show.at
            && let Some((view, document)) = self.active_mut()
        {
            let buffer = &document.buffer;
            let offset = |(line, column): (usize, usize)| if show.utf16 { buffer.offset_utf16(line, column) } else { buffer.offset(Position::new(line, column)) };
            let start = offset((line, column));
            let end = show.until.map_or(start, offset);
            view.select(Selections::single(Selection::new(start, end)));
            view.folded.reveal(line);
            view.reveal = Some(Reveal::CenterIfOutside);
        }
        if !show.keep_focus {
            self.focus_editor();
        }
        self.tab_shown();
    }

    /// Follows a change of the active tab: the tree shows its file, and it counts as visited.
    pub fn tab_shown(&mut self) {
        self.follow_in_explorer();
        let Some(path) = self.active_path() else { return };
        self.recent_files.retain(|p| *p != path);
        self.recent_files.insert(0, path.clone());
        self.recent_files.truncate(200);
        self.visited();
        self.look_at(&path);
    }

    /// Reads a file again if it changed on disk since it was read.
    pub fn look_at(&mut self, path: &Path) {
        if self.files.is_remote() {
            return;
        }
        let Some(document) = self.document_at(path).and_then(|id| self.documents.get(&id)) else { return };
        let (id, known) = (document.id, document.modified);
        let now = std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
        if now.is_some() && now != known {
            self.reload_document(id);
        } else if now.is_none() && matches!(document.origin, Origin::File(_)) && let Some(document) = self.documents.get_mut(&id) {
            document.deleted = true;
        }
    }

    pub fn look_for_changes(&mut self) {
        let paths: Vec<PathBuf> = self.documents.values().filter_map(|d| d.path().map(Path::to_path_buf)).collect();
        paths.iter().for_each(|p| self.look_at(p));
    }

    /// Takes over what a file now holds, unless there are changes that would be lost.
    pub fn reload_document(&mut self, id: DocumentId) {
        let Some(document) = self.documents.get(&id) else { return };
        let Some(path) = document.path().map(Path::to_path_buf) else { return };
        if document.is_dirty() {
            return;
        }
        let encoding = document.encoding;
        let Ok(bytes) = self.files.read(&path) else { return };
        let modified = self.files.meta(&path).ok().and_then(|m| m.modified);
        let (text, _) = encoding::decode(&bytes, encoding);
        if let Some(document) = self.documents.get_mut(&id) {
            document.modified = modified;
            document.reload(&text);
        }
        self.document_changed(id, None);
    }

    // Changes.

    /// Lets everything that follows a document know that it changed. `by` is the tab whose view
    /// has followed already.
    pub fn document_changed(&mut self, id: DocumentId, by: Option<TabId>) {
        let Some(document) = self.documents.get_mut(&id) else { return };
        let changes = document.take_changes();
        if changes.is_empty() {
            return;
        }
        for group in &mut self.groups {
            for tab in &mut group.tabs {
                // The view that was typed in has moved along; a comparison may show the text twice.
                let own = if Some(tab.id) == by { tab.view_mut().map(|v| std::ptr::from_mut(v).cast_const()) } else { None };
                for view in tab.views_mut() {
                    if view.document == id && own != Some(std::ptr::from_ref(view)) {
                        view.text_changed(&changes, false);
                    }
                }
            }
        }
        self.sync_changes(id, &changes);
        self.find.stale = true;
        self.result_changed(id);
        self.want_backup();
        if self.config.str("files.autoSave") == "afterDelay" {
            let delay = self.config.number("files.autoSaveDelay").max(100.0) as u64;
            self.auto_save = Some(std::time::Instant::now() + std::time::Duration::from_millis(delay));
        }
    }

    fn document_opened(&mut self, id: DocumentId) {
        let Some(path) = self.documents.get(&id).filter(|d| matches!(d.origin, Origin::File(_))).and_then(|d| d.path()).map(Path::to_path_buf) else { return };
        self.watch_beside(&path);
        if self.scm.of(&path).is_some() { self.read_bases() } else { self.refresh_git() }
        self.serve(id);
    }

    fn document_closed(&mut self, document: &Document) {
        self.forget_document(document.id);
    }

    // Saving.

    /// Saves the document of the active tab; one without a file asks for a name.
    pub fn save_active(&mut self) {
        let Some(tab) = self.group().tab() else { return };
        if matches!(tab.content, Content::Multi(_)) {
            // All of its files that were changed.
            let dirty: Vec<DocumentId> = tab.documents().into_iter().filter(|id| self.documents.get(id).is_some_and(|d| d.is_dirty())).collect();
            return dirty.into_iter().for_each(|id| self.save(id, true));
        }
        let Some(id) = tab.documents().first().copied() else { return };
        self.save(id, true);
    }

    /// Writes a document to its file. `asked` is whether a person asked for it, rather than a
    /// timer.
    pub fn save(&mut self, id: DocumentId, asked: bool) {
        let Some(document) = self.documents.get(&id) else { return };
        if document.path().is_none() {
            if asked && matches!(document.origin, Origin::Untitled(_)) {
                self.save_as(id);
            }
            return;
        }
        if asked && !self.saving.iter().any(|(s, _)| *s == id) && self.config.bool_for("editor.formatOnSave", &document.language) {
            // Saved once it is formatted, or when that takes too long.
            self.saving.push((id, std::time::Instant::now() + std::time::Duration::from_millis(1500)));
            if self.format(id, None, move |app| app.finish_save(id)) {
                return self.wake_in(std::time::Duration::from_millis(1500));
            }
            self.saving.retain(|(s, _)| *s != id);
        }
        if asked {
            self.clean_up(id);
        }
        self.write(id, asked);
    }

    /// Goes on with saving after formatting, unless that was given up on already.
    pub fn finish_save(&mut self, id: DocumentId) {
        if let Some(at) = self.saving.iter().position(|(s, _)| *s == id) {
            self.saving.remove(at);
            self.clean_up(id);
            self.write(id, true);
        }
    }

    /// Applies the clean-ups done on saving.
    fn clean_up(&mut self, id: DocumentId) {
        let selections = self.active().filter(|(v, _)| v.document == id).map(|(v, _)| v.selections.clone()).unwrap_or_default();
        let Some(document) = self.documents.get_mut(&id) else { return };
        let after = document.clean_up(&self.config, &selections);
        self.document_changed(id, None);
        if let Some((view, _)) = self.active_mut().filter(|(v, _)| v.document == id) {
            view.selections = after;
        }
    }

    fn write(&mut self, id: DocumentId, asked: bool) {
        let Some(document) = self.documents.get(&id) else { return };
        let Some(path) = document.path().map(Path::to_path_buf) else { return };
        // Someone else changed the file meanwhile: ask before writing over it.
        let on_disk = if self.files.is_remote() { None } else { std::fs::metadata(&path).ok().and_then(|m| m.modified().ok()) };
        if document.modified.is_some() && on_disk.is_some() && on_disk != document.modified && document.is_dirty() {
            if !asked {
                return;
            }
            let name = document.name();
            let compare = path.clone();
            self.notify(
                "error",
                &format!("Failed to save '{name}': The content of the file is newer. Please compare your version with the file contents or overwrite the content of the file with your changes."),
                vec![
                    ("Compare", Rc::new(move |app: &mut App| app.compare_with_saved(&compare))),
                    (
                        "Overwrite",
                        Rc::new(move |app: &mut App| {
                            if let Some(document) = app.documents.get_mut(&id) {
                                document.modified = None;
                            }
                            app.write(id, true);
                        }),
                    ),
                ],
            );
            return;
        }
        let bytes = document.encoding.encode(&document.buffer.text());
        match self.files.write(&path, &bytes) {
            Ok(()) => {
                let modified = self.files.meta(&path).ok().and_then(|m| m.modified);
                let Some(document) = self.documents.get_mut(&id) else { return };
                let new = matches!(document.origin, Origin::New(_));
                document.origin = Origin::File(path.clone());
                document.modified = modified;
                document.deleted = false;
                document.buffer.mark_saved();
                self.want_backup();
                if new {
                    self.explorer.forget(path.parent());
                    self.refresh_explorer();
                }
                self.saved(&path);
            }
            Err(error) => self.error(&format!("Failed to save '{}': {error}", self.relative(&path))),
        }
    }

    /// A file was written: settings and shortcuts take effect at once.
    fn saved(&mut self, path: &Path) {
        self.refresh_git();
        self.sync_saved(path);
        if path == crate::paths::settings_file() || self.folders.iter().any(|f| path == f.join(".vscode/settings.json")) {
            self.reload_settings();
        } else if path == crate::paths::keybindings_file() {
            self.load_keybindings();
        } else if path.starts_with(crate::paths::snippets_dir()) || path.extension().is_some_and(|e| e == "code-snippets") {
            self.forget_snippets();
        }
    }

    pub fn save_all(&mut self, asked: bool) {
        let dirty: Vec<DocumentId> = self.documents.values().filter(|d| d.is_dirty() && (asked || d.path().is_some())).map(|d| d.id).collect();
        for id in dirty {
            self.save(id, asked);
        }
    }

    pub fn save_as(&mut self, id: DocumentId) {
        let Some(document) = self.documents.get(&id) else { return };
        let suggestion = match document.path() {
            Some(path) => path.to_path_buf(),
            None => self.root().join(document.name()),
        };
        let wanted = super::filedialog::Wanted { title: "Save As", ok: "OK", files: true, folders: true, save: true, start: suggestion };
        self.ask_file(wanted, move |app, path| app.move_document(id, path));
    }

    /// A path as typed: `~` is the home directory, and the workspace what others start from.
    pub fn resolve(&self, text: &str) -> PathBuf {
        let text = text.trim();
        if let Some(rest) = text.strip_prefix('~').filter(|_| !self.files.is_remote()) {
            return crate::paths::home().join(rest.trim_start_matches('/'));
        }
        crate::paths::absolute(Path::new(text), &self.root())
    }

    /// Saves a document at another path, which becomes its file.
    fn move_document(&mut self, id: DocumentId, path: PathBuf) {
        let language = self.languages.detect(&path, "");
        let Some(document) = self.documents.get_mut(&id) else { return };
        document.origin = Origin::New(path.clone());
        document.modified = None;
        document.buffer.mark_dirty();
        if document.language != language && language != "plaintext" {
            document.set_language(&language, &self.languages, &self.config, &self.theme);
        }
        self.save(id, true);
    }

    pub fn new_untitled(&mut self, text: &str, language: Option<String>) -> DocumentId {
        self.untitled += 1;
        let opened = Opened { origin: Origin::Untitled(self.untitled), text: text.to_string(), encoding: Encoding::Utf8, modified: None, language };
        let id = self.add_document(opened);
        self.open_document(id, &Show::default());
        id
    }

    /// Shows text nobody edits, such as an older version of a file.
    pub fn virtual_document(&mut self, title: &str, path: &Path, text: &str) -> DocumentId {
        let opened = Opened { origin: Origin::Virtual { title: title.into(), path: path.to_path_buf() }, text: text.into(), encoding: Encoding::Utf8, modified: None, language: None };
        self.add_document(opened)
    }

    // Closing.

    /// Closes a tab, asking what to do with changes nothing else shows.
    pub fn close_tab(&mut self, group: GroupId, index: usize) {
        let Some(tab) = self.groups.iter().find(|g| g.id == group).and_then(|g| g.tabs.get(index)) else { return };
        let id = tab.id;
        if !self.may_close_terminals(&[id], Rc::new(move |app: &mut App| app.close_tab_now(id))) {
            return;
        }
        let Some(tab) = self.groups.iter().find(|g| g.id == group).and_then(|g| g.tabs.get(index)) else { return };
        let lost: Vec<DocumentId> = tab.documents().into_iter().filter(|d| self.documents.get(d).is_some_and(|d| d.is_dirty() && d.viewers <= 1)).collect();
        if lost.is_empty() {
            return self.close_tab_now(id);
        }
        if let Some(group) = self.group_by_id(group) {
            group.activate(index);
        }
        self.active_group = group;
        self.confirm_save(lost, move |app| app.close_tab_now(id));
    }

    /// Asks whether to save documents before `then` happens.
    pub fn confirm_save(&mut self, lost: Vec<DocumentId>, then: impl Fn(&mut App) + 'static) {
        // What would save itself in a moment is saved now, without asking.
        if self.config.str("files.autoSave") == "afterDelay" && self.config.number("files.autoSaveDelay") <= 1000.0 {
            for id in &lost {
                if self.documents.get(id).is_some_and(|d| d.path().is_some()) {
                    self.save(*id, true);
                }
            }
            let dirty = |id: &DocumentId| self.documents.get(id).is_some_and(|d| d.is_dirty());
            if !lost.iter().any(dirty) {
                return then(self);
            }
        }
        let then = Rc::new(then);
        let names: Vec<String> = lost.iter().filter_map(|id| self.documents.get(id)).map(|d| self.document_name(d)).collect();
        let warning = "Your changes will be lost if you don't save them.";
        let (message, detail) = match names.as_slice() {
            [one] => (format!("Do you want to save the changes you made to {one}?"), warning.to_string()),
            many => (format!("Do you want to save the changes to the following {} files?", many.len()), format!("{}\n\n{warning}", some_names(many))),
        };
        let (saving, dropping) = (lost.clone(), lost);
        let after = then.clone();
        self.ask(
            "warning",
            &message,
            &detail,
            vec![
                (
                    if names.len() > 1 { "Save All" } else { "Save" },
                    Rc::new(move |app: &mut App| {
                        saving.iter().for_each(|id| app.save(*id, true));
                        // A document that asked for a name, or failed to save, stays open.
                        if saving.iter().all(|id| app.documents.get(id).is_none_or(|d| !d.is_dirty())) {
                            after(app);
                        }
                    }),
                ),
                (
                    "Don't Save",
                    Rc::new(move |app: &mut App| {
                        for id in &dropping {
                            if let Some(document) = app.documents.get_mut(id) {
                                document.buffer.mark_saved();
                            }
                        }
                        then(app);
                    }),
                ),
                ("Cancel", Rc::new(|_: &mut App| {})),
            ],
        );
    }

    pub(super) fn close_tab_now(&mut self, id: TabId) {
        let Some((group, index)) = self.tab_by_id(id) else { return };
        let recent = self.config.bool("workbench.editor.focusRecentEditorAfterClose");
        let Some(tab) = self.group_by_id(group).and_then(|g| g.remove(index, recent)) else { return };
        if let Some(path) = self.tab_path(&tab) {
            self.closed.retain(|p| *p != path);
            self.closed.push(path);
        }
        self.tab_gone(tab);
        let empty = self.group_by_id(group).is_some_and(|g| g.tabs.is_empty());
        if empty && self.groups.len() > 1 && self.config.bool("workbench.editor.closeEmptyGroups") {
            self.remove_group(group);
        }
        if matches!(self.focus, Focus::Editor | Focus::Terminal | Focus::Nowhere | Focus::Find | Focus::Replace | Focus::SettingsField | Focus::KeybindingsField) {
            self.focus_editor();
        }
        self.tell_waiting();
        self.tab_shown();
    }

    /// Counts a new tab as one more that shows its documents.
    pub fn tab_came(&mut self, tab: &Tab) {
        for id in tab.documents() {
            if let Some(document) = self.documents.get_mut(&id) {
                document.viewers += 1;
            }
        }
    }

    /// Drops the documents of a closed tab that nothing else shows.
    pub fn tab_gone(&mut self, tab: Tab) {
        if let Content::Terminal(id) = tab.content {
            // Unless it was only moved to the panel.
            if self.terminals.get(id).is_some() && self.terminals.in_editor(id) {
                self.kill_terminal(id);
            }
            return;
        }
        if matches!(tab.content, Content::Extension(_) | Content::Markdown(_) | Content::Image(_)) {
            drop(tab);
            return self.forget_images();
        }
        for id in tab.documents() {
            let Some(document) = self.documents.get_mut(&id) else { continue };
            document.viewers = document.viewers.saturating_sub(1);
            if document.viewers == 0 && let Some(document) = self.documents.remove(&id) {
                self.document_closed(&document);
            }
        }
    }

    pub fn close_tabs(&mut self, tabs: Vec<TabId>) {
        let all = tabs.clone();
        if !self.may_close_terminals(&tabs, Rc::new(move |app: &mut App| all.iter().for_each(|id| app.close_tab_now(*id)))) {
            return;
        }
        let lost: Vec<DocumentId> = tabs
            .iter()
            .filter_map(|id| self.tab_by_id(*id))
            .filter_map(|(g, i)| self.groups.iter().find(|x| x.id == g)?.tabs.get(i))
            .flat_map(Tab::documents)
            .filter(|d| self.documents.get(d).is_some_and(|d| d.is_dirty()))
            .collect();
        if lost.is_empty() {
            tabs.into_iter().for_each(|id| self.close_tab_now(id));
        } else {
            self.confirm_save(lost, move |app| tabs.iter().for_each(|id| app.close_tab_now(*id)));
        }
    }

    pub fn is_open(&self, path: &Path) -> bool {
        self.document_at(path).is_some()
    }

    /// Answers those who wait for files to be closed.
    fn tell_waiting(&mut self) {
        let waiting = std::mem::take(&mut self.waiting);
        for (paths, reply) in waiting {
            if paths.iter().any(|p| self.is_open(p)) {
                self.waiting.push((paths, reply));
            } else {
                reply.done();
            }
        }
    }

    // Groups.

    pub fn activate_group(&mut self, id: GroupId) {
        if self.groups.iter().any(|g| g.id == id) {
            self.active_group = id;
        }
    }

    pub fn split_group(&mut self, at: GroupId, side: Side) -> GroupId {
        let id = GroupId(self.next_id());
        let sizing = self.config.str("workbench.editor.splitSizing").to_string();
        self.pane.split(at, id, side, &sizing);
        self.groups.push(Group::new(id));
        id
    }

    /// The same as a tab shows, at the same place, for another group. `None` for what there is only
    /// one of.
    pub fn copy_of(&self, tab: &Tab) -> Option<Content> {
        Some(match &tab.content {
            Content::Code(view) => Content::Code(Box::new(view.copy())),
            Content::Diff(diff) => {
                let mut copy = super::diff::DiffView::new(diff.title.clone(), diff.original, diff.view.document);
                (copy.view, copy.stages) = (diff.view.copy(), diff.stages);
                Content::Diff(Box::new(copy))
            }
            Content::Image(view) => Content::Image(Box::new(super::image::ImageView::load(&self.files, &view.path))),
            Content::Binary(path) => Content::Binary(path.clone()),
            _ => return None,
        })
    }

    /// Whether two tabs show the same thing, so that one group has no use for both.
    pub fn shows_same(&self, one: &Content, other: &Content) -> bool {
        match (one, other) {
            (Content::Code(a), Content::Code(b)) => a.document == b.document,
            (Content::Diff(a), Content::Diff(b)) => a.original == b.original && a.view.document == b.view.document,
            (Content::Image(a), Content::Image(b)) => a.path == b.path,
            (Content::Binary(a), Content::Binary(b)) => a == b,
            (Content::Markdown(a), Content::Markdown(b)) => a.document == b.document,
            (Content::Settings(_), Content::Settings(_)) | (Content::Keybindings(_), Content::Keybindings(_)) => true,
            _ => false,
        }
    }

    /// Splits the active group and shows the active tab in the new one, too, with those chosen
    /// beside it.
    pub fn split_editor(&mut self, side: Side) {
        let group = self.group();
        let active = group.tab().map(|t| t.id);
        let copies: Vec<(bool, Content)> = group.chosen().into_iter().filter_map(|id| Some((Some(id) == active, self.copy_of(&group.tabs[group.find(id)?])?))).collect();
        let new = self.split_group(self.active_group, side);
        self.active_group = new;
        let mut shown = 0;
        for (at, (active, content)) in copies.into_iter().enumerate() {
            let tab = Tab { id: TabId(self.next_id()), content, preview: false, pinned: false };
            self.tab_came(&tab);
            self.group_mut().insert(tab, Spot::Before(at));
            shown = if active { at } else { shown };
        }
        self.group_mut().activate(shown);
        self.focus_editor();
        self.tab_shown();
    }

    /// Takes a group away. The one used before it comes into use.
    pub fn remove_group(&mut self, id: GroupId) {
        let sizing = self.config.str("workbench.editor.splitSizing").to_string();
        self.pane.remove(id, &sizing);
        self.groups.retain(|g| g.id != id);
        if self.active_group == id {
            self.active_group = self.groups.iter().max_by_key(|g| g.used).map_or(self.active_group, |g| g.id);
        }
    }

    /// Takes note of which group is in use.
    pub fn follow_group(&mut self) {
        let latest = self.groups.iter().map(|g| g.used).max().unwrap_or(0);
        let id = self.active_group;
        if let Some(group) = self.group_by_id(id).filter(|g| g.used < latest || g.used == 0) {
            group.used = latest + 1;
        }
    }

    /// Moves to the group that lies in a direction.
    pub fn go_to_group(&mut self, side: Side) {
        if let Some(id) = self.group_beside(self.active_group, side) {
            self.active_group = id;
            self.focus_editor();
        }
    }

    // Going back and forward.

    /// Remembers where the cursor is as a place to come back to.
    pub fn visited(&mut self) {
        if self.history.moving {
            return;
        }
        let Some((view, document)) = self.active() else { return };
        let Some(path) = document.path().map(Path::to_path_buf) else { return };
        let line = document.buffer.line_of(view.head());
        let history = &mut self.history;
        // Moving a few lines is not going somewhere else.
        if let Some((last, at)) = history.places.get_mut(history.at)
            && *last == path
            && at.abs_diff(line) < 10
        {
            *at = line;
            return;
        }
        history.places.truncate(history.at + 1);
        history.places.push((path, line));
        if history.places.len() > 100 {
            history.places.remove(0);
        }
        history.at = history.places.len() - 1;
    }

    pub fn go(&mut self, back: bool) {
        self.visited();
        let history = &mut self.history;
        let to = if back { history.at.checked_sub(1) } else { Some(history.at + 1) };
        let Some((path, line)) = to.and_then(|to| history.places.get(to)).cloned() else { return };
        history.at = to.unwrap_or(0);
        history.moving = true;
        self.open(&path, Show { at: Some((line, 0)), ..Show::default() });
        self.history.moving = false;
    }
}

/// The first ten names of a list, one below the other, and how many more there are.
fn some_names(names: &[String]) -> String {
    let mut out: Vec<String> = names.iter().take(10).cloned().collect();
    match names.len().saturating_sub(10) {
        0 => {}
        1 => out.push("...1 additional file not shown".into()),
        more => out.push(format!("...{more} additional files not shown")),
    }
    out.join("\n")
}

pub fn is_image(path: &Path) -> bool {
    let extension = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    matches!(extension.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico")
}
