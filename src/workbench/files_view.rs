//! What the tree of files does: opening, naming, moving and deleting; and finding files by name.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::parts::{Container, Part};
use super::documents::Show;
use super::globs::Globs;
use super::quick::{Item, Kind};
use super::{App, Focus, Viewlet, editors::file_name, fuzzy};
use crate::files::Files;

/// Every file of the workspace, relative to its folder.
#[derive(Default)]
pub struct Index {
    pub files: Option<Arc<Vec<(usize, String)>>>,
    pub reading: bool,
    /// Files came or went since it was read.
    pub stale: bool,
}

/// Lists the files of folders, leaving out what git ignores and what is excluded.
pub fn list_files(files: &Files, folders: &[PathBuf], exclude: &Globs, ignore: bool) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for (index, folder) in folders.iter().enumerate() {
        if files.is_remote() {
            // Git knows best where there is a repository.
            let script = "git ls-files -co --exclude-standard 2>/dev/null || find . -type f -not -path '*/.*' -not -path '*/node_modules/*' | sed 's|^\\./||'";
            let listed = files.command("sh", &["-c", script], folder).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
            out.extend(listed.lines().filter(|l| !exclude.matches(Path::new(l), |_| false)).take(200_000).map(|l| (index, l.to_string())));
            continue;
        }
        let (tell, told) = std::sync::mpsc::channel();
        let walker = ignore::WalkBuilder::new(folder)
            .hidden(false)
            .git_ignore(ignore)
            .git_exclude(ignore)
            .git_global(ignore)
            .ignore(ignore)
            .require_git(false)
            .threads(4)
            .filter_entry(|e| e.file_name() != ".git")
            .build_parallel();
        walker.run(|| {
            let tell = tell.clone();
            Box::new(move |entry| {
                if let Ok(entry) = entry
                    && entry.file_type().is_some_and(|t| t.is_file())
                    && let Ok(path) = entry.path().strip_prefix(folder)
                {
                    if !exclude.matches_in(folder, path) {
                        let _ = tell.send(path.to_string_lossy().into_owned());
                    }
                }
                ignore::WalkState::Continue
            })
        });
        drop(tell);
        out.extend(told.into_iter().take(500_000).map(|p| (index, p)));
    }
    out.sort_unstable();
    out
}

impl App {
    // The tree.

    /// Lays the tree out anew by the settings, with what changed on disk.
    pub fn refresh_explorer(&mut self) {
        if let Some(rules) = self.explorer.rules.read(&self.config) {
            self.explorer.rules = Arc::new(rules);
            self.explorer.forget_all();
        }
        // The folders of files that show in an editor show, too, whatever the settings leave out.
        let open: Vec<PathBuf> = self.groups.iter().filter_map(|g| self.tab_path(g.tab()?)).collect();
        self.keep_rows(super::Area::Explorer, |app| {
            let mut explorer = std::mem::take(&mut app.explorer);
            let found = app.finding_in(super::Area::Explorer).filter(|f| f.has_filtered());
            explorer.rebuild(&super::explorer::Look { files: &app.files, roots: &app.folders, found, open: &open });
            app.explorer = explorer;
        });
        self.explorer.shown_for = open;
        self.read_folders();
        self.show_awaited();
    }

    /// Has another thread read the large folders the tree wants.
    fn read_folders(&mut self) {
        for path in std::mem::take(&mut self.explorer.wanted) {
            let root = self.folders.iter().filter(|r| path.starts_with(r)).max_by_key(|r| r.as_os_str().len()).cloned().unwrap_or_default();
            let (files, rules, above) = (self.files.clone(), self.explorer.rules.clone(), self.explorer.ignores(&path, &root));
            self.explorer.reads(&path);
            self.spawn(
                move || {
                    let folder = super::explorer::Folder::read(&files, &path, &root, &above, &rules, None);
                    (path, folder)
                },
                |app, (path, folder)| {
                    if let Some(folder) = folder {
                        app.explorer.arrived(&path, folder);
                        app.refresh_explorer();
                    }
                },
            );
        }
    }

    /// Opens or closes a row of the tree.
    pub fn toggle_file_row(&mut self, index: usize) {
        let Some(node) = self.explorer.rows.get(index).cloned() else { return };
        let path = &node.path;
        let filtering = self.finds.get_mut(&super::Area::Explorer).filter(|f| f.has_filtered());
        if let Some(find) = filtering {
            // What was found decides which folders are open, unless they are closed by hand.
            let sets = if find.findings.around.contains_key(path) { &mut find.closed } else { &mut find.opened };
            if !sets.remove(path) {
                sets.insert(path.clone());
            }
        } else if !node.is_dir {
            if !self.explorer.turned.remove(path) {
                self.explorer.turned.insert(path.clone());
            }
        } else {
            let open = node.open != Some(true);
            self.explorer.toggle(path, Some(open));
            // Those that share the row go along.
            for folder in path.ancestors().skip(1).take(node.label.matches('/').count()) {
                self.explorer.toggle(folder, Some(open));
            }
        }
        self.refresh_explorer();
        self.open_lonely(&node);
    }

    /// A folder that is alone in the one that was opened opens as well.
    fn open_lonely(&mut self, node: &super::explorer::Node) {
        let Some(at) = self.explorer.rows.iter().position(|n| n.path == node.path).filter(|_| node.is_dir && node.open == Some(false)) else { return };
        let inside: Vec<&super::explorer::Node> = self.explorer.rows[at + 1..].iter().take_while(|n| n.depth > node.depth).take(2).collect();
        if let [only] = inside.as_slice()
            && only.open == Some(false)
            && only.is_dir
        {
            let only = (*only).clone();
            self.explorer.toggle(&only.path, Some(true));
            self.refresh_explorer();
            self.open_lonely(&only);
        }
    }

    /// A file of the tree was chosen.
    pub fn open_file_row(&mut self, index: usize, how: super::tree::Opened) {
        let Some(node) = self.explorer.rows.get(index).filter(|n| !n.is_dir && !n.naming) else { return };
        let path = node.path.clone();
        self.open_from_list(&path, how.show());
    }

    /// Opens the files that are chosen.
    fn open_chosen(&mut self, show: Show) {
        let paths: Vec<PathBuf> = self.explorer.chosen(true).into_iter().filter(|p| !self.files.is_dir(p)).collect();
        for (index, path) in paths.iter().enumerate() {
            // The side is the same for all of them.
            self.open(path, Show { beside: show.beside && index == 0, ..show.clone() });
        }
    }

    /// Chooses a file in the tree, opening the folders it is in, and brings it into view. When
    /// some of them are still read it is shown after that.
    pub fn show_in_explorer(&mut self, path: &Path, reveal: bool) {
        self.explorer.awaited = None;
        if !self.folders.iter().any(|f| path.starts_with(f)) {
            return;
        }
        if self.folders.len() == 1 && self.folders[0] == path {
            // The folder that is open has no row.
            let list = &mut self.explorer.list;
            list.chosen.clear();
            (list.focus, list.anchor) = (None, None);
            return;
        }
        if self.explorer.row_of(path).is_none() {
            let folders = self.folders.clone();
            self.explorer.expand_to(path, &folders);
            if let Some(parent) = self.explorer.nested_in(path).filter(|p| !self.explorer.nest_opens(p))
                && !self.explorer.turned.remove(&parent)
            {
                self.explorer.turned.insert(parent);
            }
            self.refresh_explorer();
        }
        let Some(row) = self.explorer.row_of(path) else {
            self.explorer.awaited = self.explorer.busy_since().is_some().then(|| path.to_path_buf());
            return;
        };
        self.explorer.list.choose(row);
        if reveal {
            self.focus_row(super::Area::Explorer, row, true);
        }
        // Of several folders in one row the right one is meant.
        let part = self.explorer.rows[row].path.strip_prefix(path).map_or(0, |rest| rest.components().count());
        self.explorer.part = (row, part);
    }

    fn show_awaited(&mut self) {
        if let Some(path) = self.explorer.awaited.take_if(|p| self.explorer.rows.iter().any(|n| n.path == *p)) {
            self.show_in_explorer(&path, true);
        } else if self.explorer.busy_since().is_none() {
            self.explorer.awaited = None;
        } else if let Some(path) = self.explorer.awaited.clone() {
            // One folder further on the way.
            let folders = self.folders.clone();
            self.explorer.expand_to(&path, &folders);
        }
    }

    pub fn reveal_in_explorer(&mut self, path: &Path) {
        self.show_in_explorer(path, true);
    }

    /// The tree follows the active editor, as `explorer.autoReveal` has it.
    pub fn follow_in_explorer(&mut self) {
        let shows = self.shows(Viewlet::Explorer) && self.sidebar.open.contains(&"folders");
        let auto = self.config.get("explorer.autoReveal").clone();
        if !shows || self.explorer.naming.is_some() || auto == false || auto == "false" {
            return;
        }
        // One that the settings leave out may show now, or not any more.
        let open: Vec<PathBuf> = self.groups.iter().filter_map(|g| self.tab_path(g.tab()?)).collect();
        if open != self.explorer.shown_for {
            self.refresh_explorer();
        }
        let Some(path) = self.active_path() else { return };
        let skipped = Globs::new([self.config.get("explorer.autoRevealExclude")]);
        let Some(root) = self.folders.iter().filter(|f| path.starts_with(f)).max_by_key(|f| f.as_os_str().len()) else { return };
        if path.strip_prefix(root).is_ok_and(|rest| skipped.matches_in(root, rest)) {
            return;
        }
        let list = &self.explorer.list;
        let there = list.focus.is_some_and(|f| list.chosen.len() == 1 && list.chosen.contains(&f) && self.explorer.rows.get(f).is_some_and(|n| n.path == path));
        if !there {
            self.show_in_explorer(&path, auto != "focusNoScroll");
        }
    }

    pub fn show_viewlet(&mut self, viewlet: Viewlet, focus: bool) {
        if self.shows(Viewlet::Extensions) && viewlet != Viewlet::Extensions && self.config.bool("extensions.closeExtensionDetailsOnViewChange") {
            self.close_extension_pages();
        }
        let was = self.shows(viewlet);
        self.reveal_view(viewlet);
        if viewlet == Viewlet::Explorer && !was {
            self.follow_in_explorer();
        }
        if focus {
            self.focus = match viewlet {
                Viewlet::Explorer => {
                    if !self.sidebar.open.contains(&"folders") {
                        self.sidebar.open.push("folders");
                        self.follow_in_explorer();
                    }
                    if let Some(row) = self.explorer.list.focus {
                        self.focus_row(super::Area::Explorer, row, true);
                    }
                    Focus::Explorer
                }
                Viewlet::Search => Focus::Field(super::FieldId::Search),
                Viewlet::Scm if self.scm.repositories.is_empty() => Focus::List(super::Area::Scm),
                Viewlet::Scm => Focus::Field(super::FieldId::Message(self.repository().unwrap_or(0))),
                Viewlet::Extensions => Focus::ExtensionsField,
            };
        }
    }

    /// Closes all folders but those of the workspace, and these when nothing else is open.
    fn close_folders(&mut self) {
        let inside = self.explorer.rows.iter().any(|n| n.open == Some(true) && !self.folders.contains(&n.path));
        self.keep_rows(super::Area::Explorer, |app| {
            let folders = &app.folders;
            app.explorer.expanded.retain(|p| inside && folders.contains(p));
            app.explorer.close_nests();
            app.refresh_explorer();
        });
    }

    /// Runs a command of the tree; false when it is not one.
    pub fn explorer_command(&mut self, id: &str) -> bool {
        match id {
            "explorer.openAndPassFocus" => self.open_chosen(Show::default()),
            "filesExplorer.openFilePreserveFocus" => self.open_chosen(Show { preview: true, keep_focus: true, ..Show::default() }),
            "explorer.openToSide" => self.open_chosen(Show { beside: true, ..Show::default() }),
            "workbench.files.action.collapseExplorerFolders" => self.close_folders(),
            "workbench.files.action.refreshFilesExplorer" => {
                self.explorer.forget(None);
                self.index.stale = true;
                self.refresh_explorer();
                self.follow_in_explorer();
            }
            "explorer.newFile" | "workbench.files.action.createFileFromExplorer" => self.begin_naming(false),
            "explorer.newFolder" | "workbench.files.action.createFolderFromExplorer" => self.begin_naming(true),
            "renameFile" => self.begin_rename(),
            "deleteFile" | "moveFileToTrash" => self.delete_chosen(id == "deleteFile"),
            "filesExplorer.copy" | "filesExplorer.cut" => {
                let paths = self.explorer.chosen(true);
                if !paths.is_empty() {
                    self.explorer.clipboard = Some((paths, id.ends_with("cut")));
                }
            }
            "filesExplorer.cancelCut" => self.explorer.clipboard = None,
            "filesExplorer.paste" => self.paste_files(),
            "filesExplorer.findInFolder" => self.find_in_chosen(),
            "undo" | "redo" => return self.undo_files(id == "redo"),
            "copyFilePath" | "copyRelativeFilePath" if self.focus == Focus::Explorer => {
                let paths = self.explorer.chosen(false);
                let paths = if paths.is_empty() { self.active_path().into_iter().collect() } else { paths };
                self.copy_paths(&paths, id.starts_with("copyRelative"));
            }
            _ => return false,
        }
        true
    }

    /// Puts the paths of files on the clipboard, one on each line.
    pub fn copy_paths(&mut self, paths: &[PathBuf], relative: bool) {
        let separator = self.config.str(if relative { "explorer.copyRelativePathSeparator" } else { "explorer.copyPathSeparator" });
        let written = |path: &PathBuf| {
            let text = if relative { self.relative(path) } else { path.display().to_string() };
            if separator == "\\" { text.replace('/', "\\") } else { text }
        };
        let text = paths.iter().map(written).collect::<Vec<_>>().join("\n");
        if !text.is_empty() {
            self.clipboard.write_text(&text);
        }
    }

    /// Searches in the folders that are chosen, or those of the files.
    fn find_in_chosen(&mut self) {
        let mut folders: Vec<PathBuf> = Vec::new();
        for path in self.explorer.chosen(false) {
            let folder = if self.files.is_dir(&path) { path } else { path.parent().map(Path::to_path_buf).unwrap_or_default() };
            if !folders.contains(&folder) {
                folders.push(folder);
            }
        }
        let places: Vec<String> = folders.iter().map(|f| self.relative(f)).collect();
        self.find_in_folders(&places);
    }

    // Finding files by name.

    /// Reads the list of files, if that was not done yet.
    pub fn read_index(&mut self) {
        if self.index.files.is_some() && !self.index.stale || self.index.reading || self.folders.is_empty() {
            return;
        }
        self.index.reading = true;
        self.index.stale = false;
        let exclude = Globs::new([self.config.get("files.exclude"), self.config.get("search.exclude")]);
        let (files, folders, ignore) = (self.files.clone(), self.folders.clone(), self.config.bool("search.useIgnoreFiles"));
        self.spawn(
            move || list_files(&files, &folders, &exclude, ignore),
            |app, found| {
                app.index.files = Some(Arc::new(found));
                app.index.reading = false;
                if app.quick.as_ref().is_some_and(|q| matches!(q.kind, Kind::Anything)) {
                    app.quick_changed();
                }
            },
        );
    }

    /// Fills the box at the top by what its text begins with.
    pub fn find_anything(&mut self) {
        let Some(quick) = &self.quick else { return };
        let text = quick.field.text().to_string();
        if let Some(rest) = text.strip_prefix('>') {
            let items = self.command_items(rest.trim_start());
            return self.show_items(items);
        }
        if let Some(rest) = text.strip_prefix(':') {
            let items = self.line_items(rest);
            return self.show_items(items);
        }
        if text.starts_with('?') {
            let help = [
                ("…", "Go to File", ""),
                ("#", "Go to Symbol in Workspace", "#"),
                (":", "Go to Line/Column", ":"),
                (">", "Show and Run Commands", ">"),
                ("@", "Go to Symbol in Editor", "@"),
                ("edt", "Show All Opened Editors", "edt "),
                ("edt active", "Show Editors in Active Group by Most Recently Used", "edt active "),
                ("edt mru", "Show All Opened Editors By Most Recently Used", "edt mru "),
                ("task", "Run Task", "task "),
                ("term", "Show All Opened Terminals", "term "),
                ("view", "Open View", "view "),
            ];
            let items = help.into_iter().map(|(prefix, what, open)| Item::new(prefix, move |app| app.quick_open(open)).describe(what)).collect();
            return self.show_items(items);
        }
        if let Some(rest) = text.strip_prefix("edt ") {
            let items = self.editor_items(rest);
            return self.show_items(items);
        }
        if let Some(rest) = text.strip_prefix("term ") {
            let items = super::quick::matching(self.terminal_items(), rest);
            return self.show_items(items);
        }
        if let Some(rest) = text.strip_prefix("task ") {
            // Files are read to find them out: once is enough.
            let all = match quick.all.is_empty() {
                true => self.task_items(),
                false => quick.all.clone(),
            };
            let items = super::quick::matching(all.clone(), rest);
            if let Some(quick) = &mut self.quick {
                quick.all = all;
            }
            return self.show_items(items);
        }
        if let Some(rest) = text.strip_prefix("view ") {
            let items = super::quick::matching(self.view_items(), rest);
            return self.show_items(items);
        }
        if let Some(rest) = text.strip_prefix('@') {
            let items = self.symbol_items(rest);
            self.show_items(items);
            // The list begins at the symbol the cursor is in.
            let head = self.active().map(|(view, _)| view.head()).filter(|_| rest.trim().is_empty());
            if let (Some(quick), Some(head)) = (&mut self.quick, head)
                && let Some(at) = quick.items.iter().rposition(|i| i.place.as_ref().is_some_and(|(part, _)| part.start <= head && head <= part.end))
            {
                quick.list.focus_on(at);
                self.quick_focus_changed();
            }
            return;
        }
        if let Some(rest) = text.strip_prefix('#') {
            return self.ask_workspace_symbols(rest);
        }
        self.read_index();
        // `name:12:3` goes to a place in the file.
        let (query, place) = split_place(&text);
        let items = self.file_items(query, place);
        let busy = self.index.reading;
        self.show_items(items);
        if let Some(quick) = &mut self.quick {
            quick.busy = busy;
        }
    }

    /// The views there are, by where they are.
    fn view_items(&self) -> Vec<Item> {
        let mut out: Vec<Item> = Vec::new();
        let mut inside = Vec::new();
        for (part, name) in [(Part::Side, "side bar"), (Part::Panel, "panel"), (Part::Second, "secondary side bar")] {
            for (index, view) in self.views_in(part).into_iter().enumerate() {
                let item = Item::new(view.title(), move |app| app.show_container(view, true)).icon(view.icon());
                out.push(if index == 0 { item.heading(name) } else { item });
            }
        }
        inside.extend([Container::Outline, Container::Timeline].into_iter().filter(|v| self.parts.part_of(*v).is_none()));
        for (index, view) in inside.into_iter().enumerate() {
            let item = Item::new(view.title(), move |app| app.show_container(view, true));
            out.push(if index == 0 { item.heading("explorer") } else { item });
        }
        out
    }

    pub fn show_items(&mut self, items: Vec<Item>) {
        if let Some(quick) = &mut self.quick {
            quick.show(items);
        }
        self.quick_focus_changed();
    }

    /// Opens a file from the box at the top, by the rules of VS Code: `ctrl` keeps it open, `alt`
    /// opens it beside this one. Where files from there stay open anyway, `ctrl` does the latter.
    fn open_picked(&mut self, path: &Path, at: Option<(usize, usize)>, beside: bool) {
        let stays = !self.config.bool("workbench.editor.enablePreviewFromQuickOpen") || !self.config.bool("workbench.editor.enablePreview");
        let held = self.held;
        let beside = beside || held.alt || (stays && held.ctrl);
        self.open(path, Show { at, preview: !(stays || held.ctrl || held.behind), keep_focus: held.behind, beside, ..Show::default() });
    }

    fn file_items(&self, query: &str, place: Option<(usize, usize)>) -> Vec<Item> {
        let mut out = Vec::new();
        let (icon, aside) = if self.config.str("workbench.editor.openSideBySideDirection") == "down" { ("split-vertical", "Open to the Bottom") } else { ("split-horizontal", "Open to the Side") };
        let item = |path: PathBuf, relative: &str, recent: bool| -> Item {
            let (folder, name) = relative.rsplit_once('/').unwrap_or(("", relative));
            let file_icon = self.icons.file(&path, &self.languages.detect(&path, ""));
            let (target, beside) = (path.clone(), path.clone());
            let item = Item::new(name, move |app| app.open_picked(&target, place, false)).describe(folder).button(icon, aside, move |app| app.open_picked(&beside, place, true));
            let item = if !recent {
                item
            } else {
                item.button("close", "Remove from Recently Opened", move |app| {
                    app.recent_files.retain(|p| *p != path);
                    let text = app.last_quick.clone().unwrap_or_default();
                    app.quick_open(&text);
                })
            };
            Item { file_icon, ..item }
        };
        let query = query.trim();
        let mut seen = std::collections::HashSet::new();
        let mut scored: Vec<(i32, Item)> = Vec::new();
        let searched = query.is_empty() || self.config.bool("search.quickOpen.includeHistory");
        for path in self.recent_files.iter().filter(|_| searched) {
            let relative = self.relative(path);
            if query.is_empty() {
                seen.insert(path.clone());
                out.push(item(path.clone(), &relative, true));
            } else {
                // Only the name counts, unless a folder is asked for.
                let (folder, name) = relative.rsplit_once('/').unwrap_or(("", &relative));
                if let Some((score, in_name, in_folder)) = fuzzy::score_file(query, name, if query.contains('/') { folder } else { "" }) {
                    seen.insert(path.clone());
                    scored.push((score, Item { in_label: in_name, in_description: in_folder, ..item(path.clone(), &relative, true) }));
                }
            }
            if out.len() >= 200 {
                break;
            }
        }
        if self.config.str("search.quickOpen.history.filterSortOrder") != "recency" {
            scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        }
        out.extend(scored.into_iter().map(|(_, item)| item));
        let recent = out.len();
        if let Some(first) = out.first_mut() {
            first.heading = Some("recently opened".into());
        }
        if query.is_empty() {
            return out;
        }
        let Some(files) = &self.index.files else { return out };
        let mut found: Vec<(i32, usize, usize, &String, fuzzy::Matches, fuzzy::Matches)> = Vec::new();
        for (root, relative) in files.iter() {
            let (folder, name) = relative.rsplit_once('/').unwrap_or(("", relative));
            if let Some((score, in_name, in_folder)) = fuzzy::score_file(query, name, folder) {
                found.push((score, relative.len(), *root, relative, in_name, in_folder));
            }
        }
        found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then_with(|| a.3.cmp(b.3)));
        for (_, _, root, relative, in_name, in_folder) in found.into_iter().take(200) {
            let Some(folder) = self.folders.get(root) else { continue };
            let path = folder.join(relative);
            if seen.contains(&path) {
                continue;
            }
            out.push(Item { in_label: in_name, in_description: in_folder, ..item(path, relative, false) });
        }
        if let Some(first) = out.get_mut(recent) {
            first.heading = Some("file results".into());
        }
        if out.is_empty() && !self.index.reading {
            out.push(Item::note("No matching results"));
        }
        out
    }

    /// What `:12:3` stands for, or `::40` for the fortieth character. Numbers below zero count from
    /// the end.
    fn line_items(&self, text: &str) -> Vec<Item> {
        let Some((_, document)) = self.active() else { return vec![Item::note("Open a text editor first to go to a line or an offset.")] };
        let (buffer, tab) = (&document.buffer, document.indent.tab);
        let number = |text: &str| -> Option<i64> {
            let text = text.trim();
            let digits = text.char_indices().take_while(|(i, c)| c.is_ascii_digit() || (*i == 0 && *c == '-')).count();
            text[..digits].parse().ok()
        };
        let to = |at: usize, label: String| vec![Item::new(label, move |app| app.go_to_offset(at)).at(at..at, at)];
        let column_of = |line: usize, column: usize| {
            let line: String = buffer.line(line).chars().take(column).collect();
            crate::text::visual_column(&line, usize::MAX, tab) + 1
        };
        if let Some(rest) = text.strip_prefix(':') {
            let most = buffer.len() as i64;
            let Some(asked) = number(rest) else { return vec![Item::note(format!("Type a character position to go to (from 1 to {most})."))] };
            let at = (asked - asked.signum() + if asked < 0 { most } else { 0 }).clamp(0, most) as usize;
            let place = buffer.position(at);
            return to(at, format!("Press 'Enter' to go to line {} at column {}.", place.line + 1, column_of(place.line, place.column)));
        }
        let count = buffer.line_count() as i64;
        let parts: Vec<&str> = text.split([':', ',', '#']).collect();
        let Some(line) = number(parts[0]) else { return vec![Item::note(format!("Type a line number to go to (from 1 to {count})."))] };
        let line = (if line >= 0 { line } else { count + 1 + line }).clamp(1, count) as usize;
        let content = buffer.line(line - 1).into_owned();
        let most = column_of(line - 1, usize::MAX) as i64;
        let start = buffer.line_start(line - 1);
        match parts.get(1).map(|p| number(p)) {
            None => to(start, format!("Press 'Enter' to go to line {line} or enter colon : to add a column number.")),
            Some(None) => to(start, format!("Press 'Enter' to go to line {line} or enter a column number (from 1 to {most}).")),
            Some(Some(column)) => {
                let column = (if column >= 0 { column } else { most + column }).clamp(1, most) as usize;
                to(start + crate::text::column_at_visual(&content, column - 1, tab), format!("Press 'Enter' to go to line {line} at column {column}."))
            }
        }
    }

    pub fn go_to_line(&mut self, line: usize, column: usize) {
        self.visited();
        if let Some((view, document)) = self.active_mut() {
            let at = document.buffer.offset(crate::text::Position::new(line, column));
            view.select(crate::text::Selections::single(crate::text::Selection::caret(at)));
            view.folded.reveal(line);
            view.reveal = Some(crate::editor::view::Reveal::Center);
        }
        self.focus_editor();
        self.visited();
    }

    /// Offers the files beside one, for a click on a breadcrumb.
    pub fn pick_beside(&mut self, path: &Path) {
        let Some(folder) = path.parent().map(Path::to_path_buf) else { return };
        let mut entries = self.files.list(&folder).unwrap_or_default();
        entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| super::explorer::compare_names(&a.name, &b.name)));
        let items = entries
            .into_iter()
            .map(|entry| {
                let path = folder.join(&entry.name);
                let icon = self.icons.file(&path, &self.languages.detect(&path, ""));
                let target = path.clone();
                if entry.is_dir {
                    Item::new(format!("{}/", entry.name), move |app| app.pick_beside(&target.join("."))).icon("folder")
                } else {
                    Item { file_icon: icon, ..Item::new(entry.name, move |app| app.open(&target, Show::default())) }
                }
            })
            .collect();
        let place = self.relative(&folder);
        self.pick(&format!("Files in {}", if place.is_empty() { file_name(&folder) } else { place }), items);
    }

    /// Opens a folder in this window in place of the ones that are open.
    pub fn open_folder(&mut self, folder: PathBuf) {
        let tabs = self.groups.iter().flat_map(|g| &g.tabs).map(|t| t.id).collect();
        self.close_tabs(tabs);
        self.folders = vec![folder];
        self.folders_changed();
    }

    pub fn add_folder(&mut self, folder: PathBuf) {
        if !self.folders.contains(&folder) {
            if let [only] = self.folders.as_slice() {
                // The first folder gets a row of its own now, and stays open.
                self.explorer.expanded.insert(only.clone());
            }
            self.explorer.expanded.insert(folder.clone());
            self.folders.push(folder);
            self.folders_changed();
        }
    }

    pub fn folders_changed(&mut self) {
        self.explorer.forget(None);
        self.index = Index::default();
        self.reload_settings();
        self.watch_files();
    }
}

/// `main.rs:12:3` as a name and a zero based place.
fn split_place(text: &str) -> (&str, Option<(usize, usize)>) {
    let mut parts = text.rsplitn(3, ':');
    let last = parts.next().and_then(|n| n.parse::<usize>().ok());
    let middle = parts.next();
    let first = parts.next();
    match (last, middle, first) {
        (Some(column), Some(line), Some(name)) if line.parse::<usize>().is_ok() => (name, Some((line.parse::<usize>().unwrap_or(1).max(1) - 1, column.max(1) - 1))),
        (Some(line), Some(_), _) => (&text[..text.rfind(':').unwrap_or(text.len())], Some((line.max(1) - 1, 0))),
        (None, Some(_), None) if text.ends_with(':') => (&text[..text.len() - 1], None),
        _ => (text, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_can_follow_the_name() {
        assert_eq!(split_place("main.rs"), ("main.rs", None));
        assert_eq!(split_place("main.rs:"), ("main.rs", None));
        assert_eq!(split_place("main.rs:12"), ("main.rs", Some((11, 0))));
        assert_eq!(split_place("main.rs:12:3"), ("main.rs", Some((11, 2))));
    }

    #[test]
    fn files_are_listed_without_what_is_ignored() {
        let root = std::env::temp_dir().join(format!("ttycode-index-{}", std::process::id()));
        for file in ["a.rs", "src/b.rs", "target/c.o", "node_modules/d.js", ".hidden"] {
            Files::Local.write(&root.join(file), b"").unwrap();
        }
        Files::Local.write(&root.join(".gitignore"), b"target\n").unwrap();
        let exclude = Globs::new([&serde_json::json!({"**/node_modules": true, "**/*.rs": false})]);
        let found: Vec<String> = list_files(&Files::Local, &[root.clone()], &exclude, true).into_iter().map(|(_, p)| p).collect();
        assert_eq!(found, [".gitignore", ".hidden", "a.rs", "src/b.rs"]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
