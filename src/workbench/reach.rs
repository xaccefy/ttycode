//! Getting to things with the keyboard that are mostly for the mouse: boxes about the code, lines
//! that stick to the top, the status bar. And commands too small to have a place of their own.

use std::path::PathBuf;

use serde_json::json;

use super::documents::Show;
use super::groups::Content;
use super::quick::{Item, Quick};
use super::tree::Opened;
use super::zone::What;
use super::{App, Area, FieldId, Focus, Hit, code};
use crate::text::{Position, Selection, Selections};

impl App {
    // The box about the code.

    /// Shows the box about what is at the cursor. Asked for again, the keyboard goes to it.
    fn reach_hover(&mut self) {
        let Some((id, head, _)) = self.at_cursor() else { return };
        if self.hover.now.as_ref().is_some_and(|h| h.range.start <= head && head <= h.range.end) {
            return self.enter_hover();
        }
        self.ask_hover(id, head, true);
    }

    fn hover_keys(&mut self, id: &str) -> bool {
        const LINE: f32 = 20.0;
        let page = self.hover.now.as_ref().map_or(200.0, |h| h.place.h - 30.0);
        match id {
            "editor.action.scrollUpHover" => self.scroll_hover(-LINE),
            "editor.action.scrollDownHover" => self.scroll_hover(LINE),
            "editor.action.pageUpHover" => self.scroll_hover(-page),
            "editor.action.pageDownHover" => self.scroll_hover(page),
            "editor.action.goToTopHover" => self.scroll_hover(-1e6),
            "editor.action.goToBottomHover" => self.scroll_hover(1e6),
            "editor.action.scrollLeftHover" | "editor.action.scrollRightHover" => {}
            "editor.action.hideHover" => self.close_hover(),
            _ => return false,
        }
        true
    }

    /// Shows what the mouse would show on the row that has the keyboard.
    fn hover_row(&mut self) {
        let row = match self.focus {
            Focus::Explorer => self.explorer.list.focus.map(Hit::ExplorerRow),
            Focus::List(area) => self.list(area).and_then(|l| l.focus).map(|at| Hit::Row(area, at)),
            _ => None,
        };
        let found = row.and_then(|hit| self.regions.iter().rev().find(|r| r.hit == hit)).and_then(|r| Some((r.tooltip.clone()?, r.rect)));
        if let Some((text, place)) = found {
            let from = place.x + self.label_start();
            self.show_tooltip(text, place, Some(from));
        }
    }

    // Lines that stick to the top.

    /// The lines at the top of the active editor that what shows is inside of.
    fn stuck_lines(&mut self) -> Vec<usize> {
        let group = self.active_group;
        let Some(tab) = self.groups.iter_mut().find(|g| g.id == group).and_then(|g| g.tab_mut()) else { return Vec::new() };
        let Some(view) = tab.view_mut() else { return Vec::new() };
        self.documents.get_mut(&view.document).map(|document| code::sticky_lines(view, document, &self.config).0).unwrap_or_default()
    }

    fn sticky_keys(&mut self, id: &str) -> bool {
        let lines = self.stuck_lines();
        let now = self.active_mut().and_then(|(view, _)| view.stuck);
        match id {
            "editor.action.focusStickyScroll" => {
                if let Some(last) = lines.len().checked_sub(1)
                    && let Some((view, _)) = self.active_mut()
                {
                    view.stuck = Some(last);
                }
            }
            "editor.action.selectNextStickyScrollLine" | "editor.action.selectPreviousStickyScrollLine" => {
                let last = lines.len().saturating_sub(1);
                if let (Some(at), Some((view, _))) = (now, self.active_mut()) {
                    view.stuck = Some(if id.contains("Next") { (at + 1).min(last) } else { at.saturating_sub(1) });
                }
            }
            "editor.action.goToFocusedStickyScrollLine" => {
                if let (Some(line), Some((view, document))) = (now.and_then(|at| lines.get(at).copied()), self.active_mut()) {
                    let text = document.buffer.line(line);
                    let column = text.chars().take_while(|c| c.is_whitespace()).count();
                    view.stuck = None;
                    view.select(Selections::single(Selection::caret(document.buffer.offset(Position::new(line, column)))));
                    view.reveal = Some(crate::editor::view::Reveal::Center);
                }
            }
            "editor.action.selectEditor" => {
                if let Some((view, _)) = self.active_mut() {
                    view.stuck = None;
                }
            }
            _ => return false,
        }
        true
    }

    // The status bar.

    /// What is in the status bar, from left to right.
    fn status_order(&self) -> Vec<&'static str> {
        let mut places = self.status_places.clone();
        places.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
        places.into_iter().map(|(_, name)| name).collect()
    }

    fn status_keys(&mut self, id: &str) -> bool {
        let order = self.status_order();
        let at = self.status_at.and_then(|name| order.iter().position(|n| *n == name));
        // Past the end it goes on at the other.
        let next = match id {
            "workbench.action.focusStatusBar" => {
                self.focus = Focus::StatusBar;
                self.status_at = self.status_last.filter(|name| order.contains(name));
                return true;
            }
            "workbench.statusBar.clearFocus" => {
                if self.status_at.take().is_none() {
                    self.focus_editor();
                }
                return true;
            }
            "workbench.statusBar.focusNext" => at.map(|at| at + 1).filter(|at| *at < order.len()).unwrap_or(0),
            "workbench.statusBar.focusPrevious" => at.and_then(|at| at.checked_sub(1)).unwrap_or(order.len().saturating_sub(1)),
            "workbench.statusBar.focusFirst" => 0,
            "workbench.statusBar.focusLast" => order.len().saturating_sub(1),
            _ => return false,
        };
        self.status_at = order.get(next).copied();
        self.status_last = self.status_at;
        true
    }

    pub fn status_focus(&self) -> Option<&'static str> {
        self.status_at.filter(|_| self.focus == Focus::StatusBar)
    }

    /// Does what a click on the item in focus does.
    pub fn press_status(&mut self) {
        let Some(name) = self.status_focus() else { return };
        let Some(place) = self.status_places.iter().find(|(_, n)| *n == name).map(|(place, _)| *place) else { return };
        let hit = self.hit_at(place.x + place.w / 2.0, place.y + place.h / 2.0);
        self.focus_editor();
        match hit {
            Some(Hit::Command(id, args)) => {
                self.run_with(&id, &args);
            }
            Some(Hit::Status("notifications")) => self.toggle_notifications(),
            Some(Hit::Status("remote")) => self.run("workbench.action.remote.showMenu"),
            _ => {}
        }
    }

    // Looks at other places.

    fn peek_keys(&mut self, id: &str) -> bool {
        match id {
            "togglePeekWidgetFocus" => {
                if !matches!(self.zone.as_ref().map(|z| &z.what), Some(What::Peek { .. })) {
                    return false;
                }
                self.focus = if self.focus == Focus::List(Area::References) { Focus::Editor } else { Focus::List(Area::References) };
            }
            "closeQuickDiff" | "toggleQuickDiffWidgetFocus" => {
                if !matches!(self.zone.as_ref().map(|z| &z.what), Some(What::Change { .. })) {
                    return false;
                }
                if id == "closeQuickDiff" {
                    self.close_zone();
                }
            }
            "revealReference" | "openReferenceToSide" => {
                if let Some(at) = self.list(Area::References).and_then(|l| l.focus) {
                    self.open_reference(at, if id == "revealReference" { Opened::Fully } else { Opened::Beside });
                }
            }
            _ => return false,
        }
        true
    }

    // The rest.

    /// Offers to make a file: a plain one, or with the name that is typed.
    fn pick_new_file(&mut self) {
        let mut typed = Item::new("Create New File", |app: &mut App| {
            let name = app.typed_quick.trim().to_string();
            let start = app.root().join(name);
            app.ask_file(super::filedialog::Wanted { title: "Create File", ok: "OK", files: true, folders: true, save: true, start }, |app, path| {
                if let Err(error) = app.files.write(&path, b"") {
                    return app.error(&format!("Unable to create '{}': {error}", app.relative(&path)));
                }
                app.refresh_explorer();
                app.open(&path, Show::default());
            });
        });
        typed.echo = true;
        let text = Item::new("Text File", |app: &mut App| app.run("workbench.action.files.newUntitledFile")).describe("Built-In").heading("File");
        let mut quick = Quick::pick("Select File Type or Enter File Name...", vec![typed, text]);
        quick.title = Some("New File...".into());
        self.open_quick(quick);
    }

    /// Opens another window beside this one, where the terminal can do that.
    fn open_beside(&mut self, files: Vec<PathBuf>, folder: Option<PathBuf>) {
        let Ok(own) = std::env::current_exe() else { return };
        let mut command = vec![own.display().to_string(), "--new-window".into()];
        command.extend(files.iter().chain(&folder).map(|p| p.display().to_string()));
        if let Err(error) = crate::split::open("right", None, &command) {
            self.warn(&error);
        }
    }

    pub fn reach_command(&mut self, id: &str) -> bool {
        if self.hover.now.is_some() && id.ends_with("Hover") && self.hover_keys(id) {
            return true;
        }
        if let "editor.action.increaseHoverVerbosityLevel" | "editor.action.decreaseHoverVerbosityLevel" = id {
            self.grow_focused(id.contains("increase"));
            return true;
        }
        if id.contains("ticky") && self.sticky_keys(id) || id == "editor.action.selectEditor" && self.sticky_keys(id) {
            return true;
        }
        if id.to_lowercase().contains("statusbar") && self.status_keys(id) || self.zone.is_some() && self.peek_keys(id) {
            return true;
        }
        match id {
            "editor.action.showHover" => self.reach_hover(),
            "workbench.action.showHover" | "list.showHover" => {
                if self.focus == Focus::Editor {
                    self.reach_hover();
                } else {
                    self.hover_row();
                }
            }
            "scm.clearInput" => {
                let Focus::Field(FieldId::Message(at)) = self.focus else { return false };
                if let Some(repository) = self.scm.repositories.get_mut(at) {
                    repository.message.set("");
                }
            }
            "welcome.showNewFileEntries" => self.pick_new_file(),
            "workbench.action.newWindow" => {
                let folder = self.folders.first().cloned();
                self.open_beside(Vec::new(), folder);
            }
            "workbench.action.copyEditorToNewWindow" | "workbench.action.files.showOpenedFileInNewWindow" | "workbench.action.moveEditorToNewWindow" => {
                let Some(path) = self.active_path() else { return true };
                self.open_beside(vec![path], None);
                if id == "workbench.action.moveEditorToNewWindow" {
                    self.run("workbench.action.closeActiveEditor");
                }
            }
            "editor.action.formatDocument.none" => {
                let name = self.active().map(|(_, d)| self.languages.name(&d.language)).unwrap_or_default();
                self.status(format!("There is no formatter for '{name}' files installed."));
            }
            "editor.detectLanguage" => {
                let Some((id, text, path)) = self.active().map(|(_, d)| (d.id, d.buffer.line(0), d.path().map(PathBuf::from))) else { return true };
                let found = self.languages.detect(path.as_deref().unwrap_or(std::path::Path::new("")), &text);
                if found == "plaintext" {
                    self.status("Unable to detect editor language");
                } else {
                    let name = self.languages.name(&found);
                    self.speak(id, &found);
                    self.status(format!("Language Detected: {name}"));
                }
            }
            "quickInput.toggleHover" => {
                let row = self.quick.as_ref().and_then(|q| q.list.focus).map(Hit::QuickItem);
                let found = row.and_then(|hit| self.regions.iter().rev().find(|r| r.hit == hit)).and_then(|r| Some((r.tooltip.clone()?, r.rect)));
                if let Some((text, place)) = found {
                    self.show_tooltip(text, place, None);
                }
            }
            "markdown.togglePreview" | "markdown.reopenAsPreview" | "markdown.reopenAsSource" | "markdown.showSource" => self.toggle_preview(),
            "references-view.next" => self.run("goToNextReference"),
            "references-view.prev" => self.run("goToPreviousReference"),
            "workbench.explorer.openEditorsView.focus" | "workbench.files.action.focusOpenEditorsView" => self.focus_section(super::openeditors::NAME),
            "firstCompressedFolder" | "lastCompressedFolder" | "previousCompressedFolder" | "nextCompressedFolder" => {
                let parts = self.explorer.focused().map_or(1, |n| n.label.split('/').count());
                let at = self.explorer.part().min(parts - 1);
                let Some(row) = self.explorer.list.focus else { return true };
                self.explorer.part = (row, match id {
                    "firstCompressedFolder" => parts - 1,
                    "lastCompressedFolder" => 0,
                    "previousCompressedFolder" => (at + 1).min(parts - 1),
                    _ => at.saturating_sub(1),
                });
            }
            "git.blame.toggleStatusBarItem" => {
                let on = !self.config.bool("git.blame.statusBarItem.enabled");
                self.write_setting("git.blame.statusBarItem.enabled", json!(on));
            }
            _ => return false,
        }
        true
    }

    /// Goes from a document to its preview in the same place, and back.
    fn toggle_preview(&mut self) {
        let shown = match self.group().tab().map(|t| &t.content) {
            Some(Content::Markdown(preview)) => Some(preview.document),
            _ => None,
        };
        match shown {
            Some(document) => self.open_document(document, &Show::default()),
            None if self.active().is_some_and(|(_, d)| d.language == "markdown") => self.show_preview(false),
            None => {}
        }
    }
}
