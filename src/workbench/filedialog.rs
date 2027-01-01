//! Choosing a file or a folder in the box at the top: the path is typed, and completed from what
//! is in the folder.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::json;

use super::editors::file_name;
use super::quick::{Item, Kind, Quick, Remark};
use super::{App, Focus};

pub struct FileDialog {
    /// Files may be chosen, or folders.
    files: bool,
    folders: bool,
    /// A name for a new file is wanted.
    save: bool,
    /// The folder that is listed.
    folder: PathBuf,
    /// The text up to what was completed.
    typed: String,
    then: Rc<dyn Fn(&mut App, PathBuf)>,
}

/// What a dialog asks for.
pub struct Wanted<'a> {
    pub title: &'a str,
    /// What the button says that takes the choice.
    pub ok: &'a str,
    pub files: bool,
    pub folders: bool,
    pub save: bool,
    pub start: PathBuf,
}

fn slashed(path: &Path) -> String {
    let text = path.display().to_string();
    if text.ends_with('/') { text } else { text + "/" }
}

/// The folder a typed path is in, and the name after it.
fn split(text: &str) -> (&str, &str) {
    text.split_at(text.rfind('/').map_or(0, |n| n + 1))
}

/// Which name a text is the beginning of.
fn completes(names: &[String], text: &str) -> Option<usize> {
    let text = text.to_lowercase();
    (!text.is_empty()).then(|| names.iter().position(|n| n != ".." && n.to_lowercase().starts_with(&text))).flatten()
}

impl App {
    pub fn home(&self) -> PathBuf {
        self.files.home()
    }

    pub fn ask_folder(&mut self, title: &str, ok: &str, start: Option<PathBuf>, then: impl Fn(&mut App, PathBuf) + 'static) {
        let start = start.unwrap_or_else(|| self.folders.first().and_then(|f| f.parent()).map_or_else(|| self.home(), Path::to_path_buf));
        self.ask_file(Wanted { title, ok, files: false, folders: true, save: false, start }, then);
    }

    pub fn ask_file(&mut self, wanted: Wanted, then: impl Fn(&mut App, PathBuf) + 'static) {
        let (folder, name) = if self.files.is_dir(&wanted.start) {
            (wanted.start.clone(), String::new())
        } else {
            (wanted.start.parent().map(Path::to_path_buf).unwrap_or_default(), file_name(&wanted.start))
        };
        let mut quick = Quick::new(Kind::Files, "Folder path");
        quick.title = Some(wanted.title.to_string());
        quick.ok = Some(wanted.ok.to_string());
        quick.files = Some(Box::new(FileDialog { files: wanted.files, folders: wanted.folders, save: wanted.save, folder: folder.clone(), typed: String::new(), then: Rc::new(then) }));
        let text = slashed(&folder) + &name;
        quick.field.set(&text);
        let stem = name.rfind('.').filter(|n| *n > 0).unwrap_or(name.len());
        quick.field.select(text.len() - name.len()..text.len() - name.len() + stem);
        self.open_quick(quick);
        self.list_dialog(folder);
    }

    /// Lists a folder in the dialog.
    fn list_dialog(&mut self, folder: PathBuf) {
        let dots = self.store.get("fileDialog.showDotFiles") != false;
        let mut entries: Vec<(String, bool)> = self.files.list(&folder).unwrap_or_default().into_iter().map(|e| (e.name, e.is_dir)).collect();
        let Some(dialog) = self.quick.as_mut().and_then(|q| q.files.as_mut()) else { return };
        entries.retain(|(name, is_dir)| (dots || !name.starts_with('.')) && (*is_dir || dialog.files));
        entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())).then_with(|| a.0.cmp(&b.0)));
        if folder.parent().is_some() {
            entries.insert(0, ("..".into(), true));
        }
        dialog.folder = folder.clone();
        let items: Vec<Item> = entries
            .into_iter()
            .map(|(name, is_dir)| {
                let path = folder.join(&name);
                let icon = if is_dir { None } else { self.icons.file(&path, &self.languages.detect(&path, "")) };
                Item { label: name, file_icon: icon, folder: is_dir, ..Item::default() }
            })
            .collect();
        let toggle = move |app: &mut App| {
            app.remember("fileDialog.showDotFiles", json!(!dots));
            if let Some(folder) = app.quick.as_ref().and_then(|q| q.files.as_ref()).map(|d| d.folder.clone()) {
                app.list_dialog(folder);
            }
        };
        if let Some(quick) = &mut self.quick {
            quick.show(items);
            quick.list.focus = None;
            quick.tools = vec![super::quick::Button::new(if dots { "eye" } else { "eye-closed" }, if dots { "Hide dot files" } else { "Show dot files" }, toggle)];
        }
    }

    fn dialog_text(&mut self, text: &str) {
        if let Some(quick) = &mut self.quick {
            quick.field.set(text);
            quick.field.select(text.len()..text.len());
            quick.remark = None;
        }
    }

    /// The text was changed: list another folder, or find the name in this one.
    pub fn file_dialog_changed(&mut self) {
        let Some(quick) = &self.quick else { return };
        let Some(dialog) = &quick.files else { return };
        let (text, current, save) = (quick.field.text().to_string(), dialog.folder.clone(), dialog.save);
        if let Some(rest) = text.strip_prefix('~') {
            let home = self.home();
            let to = slashed(&home) + rest.trim_start_matches('/');
            self.dialog_text(&to);
            return self.file_dialog_changed();
        }
        let (folder, name) = split(&text);
        let folder = PathBuf::from(if folder.is_empty() { "/" } else { folder });
        if folder != current {
            let there = self.files.is_dir(&folder);
            if there {
                self.list_dialog(folder.clone());
            }
            if let Some(quick) = &mut self.quick {
                quick.remark = (!there && text.ends_with('/')).then(|| Remark::Wrong("The path does not exist. Use ~ to go to your home directory.".into()));
                if !there {
                    quick.list.focus = None;
                    return;
                }
            }
        } else if let Some(quick) = &mut self.quick {
            quick.remark = None;
        }
        if let Some(quick) = &mut self.quick {
            let names: Vec<String> = quick.items.iter().map(|i| i.label.clone()).collect();
            // A new file is not one of those that are there.
            quick.list.focus = completes(&names, name).filter(|at| !save || quick.items[*at].folder);
            quick.list.reveal = quick.list.focus.is_some();
            if let Some(dialog) = &mut quick.files {
                dialog.typed = text;
            }
        }
    }

    /// Another entry has the focus: its name completes the path.
    pub fn file_dialog_moved(&mut self) {
        let Some(quick) = &mut self.quick else { return };
        let (Some(dialog), Some(item)) = (&quick.files, quick.list.focus.and_then(|f| quick.items.get(f))) else { return };
        let start = slashed(&dialog.folder);
        let text = if item.label == ".." { start.clone() } else { format!("{start}{}", item.label) };
        quick.remark = None;
        quick.field.set(&text);
        quick.field.select(start.len()..text.len());
    }

    /// Takes what is chosen: goes into a folder, or is done.
    pub fn file_dialog_accept(&mut self, index: Option<usize>) {
        let Some(quick) = &self.quick else { return };
        let Some(dialog) = &quick.files else { return };
        let (folder, save) = (dialog.folder.clone(), dialog.save);
        let text = quick.field.text().trim_end().to_string();
        let item = index.or(quick.list.focus).and_then(|i| quick.items.get(i)).map(|i| (i.label.clone(), i.folder));
        let chosen = match item {
            Some((name, true)) => {
                let next = if name == ".." { folder.parent().map(Path::to_path_buf).unwrap_or(folder) } else { folder.join(&name) };
                // The name of a new file goes along.
                let kept = if save { split(&text).1.to_string() } else { String::new() };
                let kept = if kept == name { String::new() } else { kept };
                self.dialog_text(&(slashed(&next) + &kept));
                self.list_dialog(next);
                self.focus = Focus::Quick;
                return;
            }
            Some((name, false)) => folder.join(name),
            None => PathBuf::from(text.trim_end_matches('/')),
        };
        let chosen = if chosen.as_os_str().is_empty() { PathBuf::from("/") } else { chosen };
        self.check_chosen(chosen);
    }

    fn check_chosen(&mut self, path: PathBuf) {
        let Some(dialog) = self.quick.as_ref().and_then(|q| q.files.as_ref()) else { return };
        let (files, folders, save) = (dialog.files, dialog.folders, dialog.save);
        let is_dir = self.files.meta(&path).ok().map(|m| m.is_dir);
        let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let parent_is_dir = self.files.meta(&parent).ok().map(|m| m.is_dir);
        let name = file_name(&path);
        let wrong = match (save, is_dir) {
            (true, Some(true)) => Some("The folder already exists. Please use a new file name."),
            (true, Some(false)) => return self.confirm_chosen(path, format!("{name} already exists. Are you sure you want to overwrite it?"), None),
            (true, None) if name.is_empty() || name == "." || name == ".." => Some("Please enter a valid file name."),
            (true, None) if parent_is_dir.is_none() => {
                let message = format!("The folder {} does not exist. Would you like to create it?", file_name(&parent));
                return self.confirm_chosen(path, message, Some(parent));
            }
            (true, None) if parent_is_dir == Some(false) => Some("Please enter a path that exists."),
            (true, None) => None,
            (false, None) if folders && !files && parent_is_dir == Some(true) => {
                let message = format!("The folder {name} does not exist. Would you like to create it?");
                return self.confirm_chosen(path.clone(), message, Some(path));
            }
            (false, None) => Some("Please enter a path that exists."),
            (false, Some(true)) if !folders => Some("Please select a file."),
            (false, Some(false)) if !files => Some("Please select a folder."),
            (false, _) => None,
        };
        if let Some(wrong) = wrong {
            if let Some(quick) = &mut self.quick {
                quick.remark = Some(Remark::Wrong(wrong.into()));
            }
            return;
        }
        self.finish_dialog(path);
    }

    fn finish_dialog(&mut self, path: PathBuf) {
        let then = self.quick.as_ref().and_then(|q| q.files.as_ref()).map(|d| d.then.clone());
        self.close_quick(false);
        if let Some(then) = then {
            then(self, path);
        }
    }

    /// Asks once more, in a box that takes the place of the dialog until it is answered.
    fn confirm_chosen(&mut self, path: PathBuf, message: String, make: Option<PathBuf>) {
        let Some(dialog) = self.quick.take() else { return };
        let mut quick = Quick::new(Kind::Prompt { accept: Rc::new(|_, _| {}), check: Rc::new(|_, _| None) }, "");
        quick.title = Some(message);
        quick.ok = Some("OK".into());
        quick.no = Some("Cancel".into());
        quick.field.set(&path.display().to_string());
        quick.behind = Some((Box::new(dialog), Rc::new(move |app: &mut App| {
            if let Some(folder) = &make
                && let Err(error) = app.files.create_dir(folder)
            {
                if let Some(quick) = &mut app.quick {
                    quick.remark = Some(Remark::Wrong(format!("Could not create folder: {error}")));
                }
                return;
            }
            app.finish_dialog(path.clone());
        })));
        self.quick = Some(quick);
        self.focus = Focus::Quick;
    }

    /// Goes back to the dialog that asked, with or without a yes.
    pub fn answer_chosen(&mut self, yes: bool) -> bool {
        let Some((dialog, then)) = self.quick.as_mut().and_then(|q| q.behind.take()) else { return false };
        self.quick = Some(*dialog);
        self.focus = Focus::Quick;
        if yes {
            then(self);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_taken_apart_and_completed() {
        assert_eq!(split("/a/b/na"), ("/a/b/", "na"));
        assert_eq!(split("/a/b/"), ("/a/b/", ""));
        assert_eq!(split("na"), ("", "na"));
        assert_eq!(slashed(Path::new("/")), "/");
        assert_eq!(slashed(Path::new("/a")), "/a/");
        let names = ["..", ".git", "Sample", "shots"].map(String::from);
        assert_eq!(completes(&names, "s"), Some(2));
        assert_eq!(completes(&names, "SH"), Some(3));
        assert_eq!(completes(&names, "."), Some(1));
        assert_eq!(completes(&names, ""), None);
        assert_eq!(completes(&names, "x"), None);
    }
}
