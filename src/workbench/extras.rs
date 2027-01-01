//! Commands that belong to no part of the window in particular: opening a file in another way, the
//! folders there were.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::documents::Show;
use super::groups::{Content, Side};
use super::popups::Entry;
use super::quick::{Item, Quick};
use super::{App, Viewlet, editors::file_name};

/// The ways a file can be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Text,
    Preview,
    Image,
}

impl Way {
    fn label(self) -> &'static str {
        match self {
            Way::Text => "Text Editor",
            Way::Preview => "Markdown Preview",
            Way::Image => "Image Preview",
        }
    }
}

impl App {
    /// Asks how a file is to be shown.
    fn open_with(&mut self, path: &Path) {
        let image = super::documents::is_image(path);
        let markdown = self.languages.detect(path, "") == "markdown";
        let mut ways = vec![];
        if image {
            ways.push(Way::Image);
        }
        ways.push(Way::Text);
        if markdown {
            ways.push(Way::Preview);
        }
        let shown = match self.group().tab().filter(|t| self.tab_path(t).as_deref() == Some(path)).map(|t| &t.content) {
            Some(Content::Image(_)) => Some(Way::Image),
            Some(Content::Markdown(_)) => Some(Way::Preview),
            Some(_) => Some(Way::Text),
            None => None,
        };
        let items = ways
            .iter()
            .enumerate()
            .map(|(at, way)| {
                let (way, path) = (*way, path.to_path_buf());
                let state = match (shown == Some(way), at == 0) {
                    (true, true) => "Active and Default",
                    (true, false) => "Active",
                    (false, true) => "Default",
                    _ => "",
                };
                Item::new(way.label(), move |app: &mut App| app.show_as(&path, way)).describe(state).detail("Built-in")
            })
            .collect();
        let kind = path.extension().map_or_else(|| file_name(path), |e| format!("*.{}", e.to_string_lossy()));
        self.pick(&format!("Select editor for '{kind}'"), items);
    }

    fn show_as(&mut self, path: &Path, way: Way) {
        // It takes the place of what shows the file now.
        let same = self.group().tab().is_some_and(|t| self.tab_path(t).as_deref() == Some(path) && !matches!((&t.content, way), (Content::Code(_), Way::Text) | (Content::Image(_), Way::Image)));
        let old = self.group().tab().map(|t| t.id).filter(|_| same);
        match way {
            Way::Image => {
                let view = super::image::ImageView::load(&self.files, path);
                self.open_content(Content::Image(Box::new(view)), &Show::default());
            }
            Way::Text => self.open_as_text(path),
            Way::Preview => {
                self.open(path, Show::default());
                return self.show_preview(false);
            }
        }
        if let Some(old) = old.filter(|_| way != Way::Preview) {
            self.close_tabs(vec![old]);
        }
    }

    /// The folders and files there were lately.
    fn pick_recent(&mut self) {
        let mut items: Vec<Item> = Vec::new();
        for (at, folder) in self.recent_folders().into_iter().enumerate() {
            let place = folder.parent().map(crate::paths::tildify).unwrap_or_default();
            let (target, gone) = (folder.clone(), folder.clone());
            let item = Item::new(file_name(&folder), move |app: &mut App| app.open_folder(target.clone())).describe(place).icon("folder").button("close", "Remove from Recently Opened", move |app| {
                app.forget_recent(Some(&gone));
                app.pick_recent();
            });
            items.push(if at == 0 { item.heading("folders & workspaces") } else { item });
        }
        for (at, file) in self.recent_files.clone().into_iter().enumerate() {
            let place = file.parent().map(crate::paths::tildify).unwrap_or_default();
            let file_icon = self.icons.file(&file, &self.languages.detect(&file, ""));
            let (target, gone) = (file.clone(), file.clone());
            let item = Item::new(file_name(&file), move |app: &mut App| app.open(&target, Show::default())).describe(place).button("close", "Remove from Recently Opened", move |app| {
                app.recent_files.retain(|f| *f != gone);
                app.pick_recent();
            });
            let item = Item { file_icon, ..item };
            items.push(if at == 0 { item.heading("files") } else { item });
        }
        if items.is_empty() {
            items.push(Item::note("No recently opened folders or files"));
        }
        self.open_quick(Quick::pick("Select to open", items));
    }

    /// Commands of this part. False when `id` is not one.
    pub fn extra_command(&mut self, id: &str) -> bool {
        match id {
            "explorer.openWith" => {
                if let Some(path) = self.explorer.focused().filter(|n| !n.is_dir).map(|n| n.path.clone()) {
                    self.open_with(&path);
                }
            }
            "workbench.action.reopenWithEditor" => {
                if let Some(path) = self.active_path() {
                    self.open_with(&path);
                }
            }
            "compareSelected" => {
                if let [left, right] = &self.explorer.chosen(false)[..] {
                    let (left, right) = (left.clone(), right.clone());
                    self.compare(&left, &right);
                }
            }
            "files.openTimeline" => {
                if let Some(path) = self.explorer.focused().filter(|n| !n.is_dir).map(|n| n.path.clone()) {
                    self.show_timeline_of(&path);
                }
            }
            "breadcrumbs.copyPath" => {
                let head = self.active().map(|(view, _)| view.head()).unwrap_or(0);
                let names: Vec<String> = self.symbols_at(head).into_iter().map(|s| s.name).collect();
                if !names.is_empty() {
                    let separator = self.config.str("breadcrumbs.symbolPathSeparator").to_string();
                    self.clipboard.write_text(&names.join(if separator.is_empty() { "." } else { &separator }));
                }
            }
            "workbench.action.openRecent" => self.pick_recent(),
            "workbench.action.clearRecentFiles" => {
                let clear = Rc::new(|app: &mut App| {
                    app.recent_files.clear();
                    app.forget_recent(None);
                });
                self.ask("warning", "Do you want to clear all recently opened files and workspaces?", "This action is irreversible!", vec![("Clear", clear), ("Cancel", Rc::new(|_: &mut App| {}))]);
            }
            "workbench.action.openFolderSettings" => self.open_workspace_settings(),
            "workbench.action.removeRootFolder" => {
                let folder = self.explorer.focused().map(|n| n.path.clone()).filter(|p| self.folders.contains(p));
                match folder {
                    Some(folder) => self.remove_folder(&folder),
                    None => {
                        let items = self.folders.iter().cloned().map(|f| Item::new(file_name(&f), move |app: &mut App| app.remove_folder(&f)).icon("folder")).collect();
                        self.pick("Select workspace folder", items);
                    }
                }
            }
            "workbench.action.tasks.openUserTasks" => {
                let file = crate::paths::settings_file().with_file_name("tasks.json");
                if !file.exists() {
                    let _ = crate::paths::write_atomic(&file, b"{\n    // See https://go.microsoft.com/fwlink/?LinkId=733558\n    // for the documentation about the tasks.json format\n    \"version\": \"2.0.0\",\n    \"tasks\": []\n}\n");
                }
                self.open(&file, Show::default());
            }
            "workbench.action.keybindingsReference" => self.open_url(if cfg!(target_os = "macos") { "https://go.microsoft.com/fwlink/?linkid=832143" } else { "https://go.microsoft.com/fwlink/?linkid=832144" }),
            _ => return false,
        }
        true
    }

    /// Opens a file as text, whatever it is.
    fn open_as_text(&mut self, path: &Path) {
        if let Some(id) = self.document_at(path) {
            return self.open_document(id, &Show::default());
        }
        match self.files.read(path) {
            Ok(bytes) => {
                let id = self.add_text(path, &bytes);
                self.open_document(id, &Show::default());
            }
            Err(error) => self.error(&format!("Unable to open '{}': {error}", self.relative(path))),
        }
    }

    fn remove_folder(&mut self, folder: &PathBuf) {
        self.folders.retain(|f| f != folder);
        self.folders_changed();
    }

    /// Where a new tab goes when the group in focus is locked: to another one, or a new one.
    pub fn leave_locked_group(&mut self) {
        if !self.group().locked {
            return;
        }
        let from = self.active_group;
        self.active_group = match self.groups.iter().rev().find(|g| g.id != from && !g.locked).map(|g| g.id) {
            Some(other) => other,
            None => self.split_group(from, Side::Right),
        };
    }

    fn show_timeline_of(&mut self, path: &Path) {
        self.show_viewlet(Viewlet::Explorer, false);
        self.sidebar.hidden.retain(|h| h != "timeline");
        if !self.sidebar.open.contains(&"timeline") {
            self.sidebar.open.push("timeline");
        }
        self.timeline_of(path);
    }

    /// What can be done with a problem of the list.
    pub fn problem_entries(&self, text: String, message: String, fixes: Vec<Entry>) -> Vec<Entry> {
        let mut out = fixes;
        if !out.is_empty() {
            out.push(Entry::Separator);
        }
        out.push(Entry::action("Copy", move |app: &mut App| app.clipboard.write_text(&text)));
        out.push(Entry::action("Copy Message", move |app: &mut App| app.clipboard.write_text(&message)));
        out
    }
}
