//! Brings settings, shortcuts, snippets and extensions over from other editors of VS Code's
//! family. Nothing of theirs is changed.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::{Value, json};

use crate::paths;

/// An editor found on this machine.
#[derive(Debug, Clone, PartialEq)]
pub struct Editor {
    pub name: String,
    pub user_dir: PathBuf,
    pub extensions_dir: Option<PathBuf>,
    last_used: SystemTime,
}

/// What an editor has to bring over.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Contents {
    pub settings: bool,
    pub keybindings: bool,
    pub snippets: usize,
    pub tasks: bool,
    pub extensions: usize,
}

impl Contents {
    pub fn is_empty(&self) -> bool {
        *self == Contents::default()
    }

    pub fn describe(&self) -> String {
        let count = |n: usize, what: &str| (n > 0).then(|| format!("{n} {what}"));
        let has = |on: bool, what: &str| on.then(|| what.to_string());
        let parts: Vec<String> = [
            count(self.extensions, "extensions"),
            has(self.settings, "settings"),
            has(self.keybindings, "keybindings"),
            count(self.snippets, "snippet files"),
            has(self.tasks, "tasks"),
        ]
        .into_iter()
        .flatten()
        .collect();
        if parts.is_empty() { "nothing to import".into() } else { parts.join(", ") }
    }
}

/// What was brought over, line by line: whether it went well, what, and how much.
pub type Report = Vec<(bool, String, String)>;

fn slug(name: &str) -> String {
    name.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase()
}

fn extensions_of(name: &str, home: &Path) -> Option<PathBuf> {
    let known = match name {
        "Code" => ".vscode",
        "Code - Insiders" => ".vscode-insiders",
        "VSCodium" | "code-oss-dev" | "Code - OSS" => ".vscode-oss",
        _ => "",
    };
    let first = name.split_whitespace().next().unwrap_or(name);
    let candidates = [known.to_string(), format!(".{}", slug(name)), format!(".{}", slug(first))];
    candidates.iter().filter(|c| c.len() > 1).map(|c| home.join(c).join("extensions")).find(|d| d.join("extensions.json").is_file())
}

/// Every editor of the family, the one used last first.
pub fn editors() -> Vec<Editor> {
    let home = paths::home();
    let support = if cfg!(target_os = "macos") { home.join("Library/Application Support") } else { paths::config_home() };
    let mut out = editors_in(&support, &home);
    out.extend(original_in(&paths::data_home()));
    out.sort_by_key(|e| std::cmp::Reverse(e.last_used));
    out
}

/// The name of the program this one is a rewrite of.
const ORIGINAL: &str = "tode";

/// The original, which keeps its things in a folder of its own.
fn original_in(data: &Path) -> Option<Editor> {
    let root = data.join(ORIGINAL).join("vscode");
    let user_dir = root.join("user-data/User");
    let last_used = std::fs::metadata(&user_dir).ok()?.modified().ok()?;
    let extensions_dir = Some(root.join("extensions")).filter(|d| d.join("extensions.json").is_file());
    Some(Editor { name: ORIGINAL.into(), user_dir, extensions_dir, last_used })
}

/// What the original calls `tode.something` has this program's name in front here.
fn renamed(editor: &Editor, text: &str) -> String {
    if editor.name == ORIGINAL { text.replace("tode.", "ttycode.") } else { text.into() }
}

fn editors_in(support: &Path, home: &Path) -> Vec<Editor> {
    let mut out: Vec<Editor> = std::fs::read_dir(support)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let user_dir = entry.path().join("User");
            let last_used = std::fs::metadata(user_dir.join("globalStorage/state.vscdb")).ok()?.modified().ok()?;
            Some(Editor { extensions_dir: extensions_of(&name, home), name, user_dir, last_used })
        })
        .collect();
    out.sort_by_key(|e| std::cmp::Reverse(e.last_used));
    out
}

fn snippet_files(editor: &Editor) -> Vec<PathBuf> {
    let files = std::fs::read_dir(editor.user_dir.join("snippets")).into_iter().flatten().flatten().map(|e| e.path());
    files.filter(|p| p.extension().is_some_and(|e| e == "json" || e == "code-snippets")).collect()
}

fn listed_extensions(editor: &Editor) -> Vec<Value> {
    let Some(folder) = &editor.extensions_dir else { return Vec::new() };
    std::fs::read_to_string(folder.join("extensions.json")).ok().and_then(|t| serde_json::from_str::<Vec<Value>>(&t).ok()).unwrap_or_default()
}

pub fn contents(editor: &Editor) -> Contents {
    let has = |name: &str| editor.user_dir.join(name).is_file();
    Contents { settings: has("settings.json"), keybindings: has("keybindings.json"), snippets: snippet_files(editor).len(), tasks: has("tasks.json"), extensions: listed_extensions(editor).len() }
}

fn copy_folder(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)?.flatten() {
        let (from, to) = (entry.path(), to.join(entry.file_name()));
        let kind = std::fs::symlink_metadata(&from)?;
        if kind.is_symlink() {
            let _ = std::fs::remove_file(&to);
            std::os::unix::fs::symlink(std::fs::read_link(&from)?, &to)?;
        } else if kind.is_dir() {
            copy_folder(&from, &to)?;
        } else {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// The settings that make the program look the way it does; those of others do not replace them. The
/// original sets them again with every start.
const KEPT: &[&str] = &[
    "workbench.colorTheme",
    "editor.fontFamily",
    "terminal.integrated.fontFamily",
    "chat.editor.fontFamily",
    "debug.console.fontFamily",
    "markdown.preview.fontFamily",
    "terminal.integrated.enableImages",
    "workbench.startupEditor",
    "workbench.secondarySideBar.defaultVisibility",
    "chat.commandCenter.enabled",
    "workbench.tips.enabled",
    "workbench.welcomePage.walkthroughs.openOnInstall",
    "window.commandCenter",
    "window.title",
    "editor.smoothScrolling",
    "workbench.list.smoothScrolling",
    "terminal.integrated.smoothScrolling",
    "update.mode",
    "telemetry.telemetryLevel",
    "workbench.enableExperiments",
];

/// The picture of an editor, which the desktop knows by the name it is started by.
pub fn icon(name: &str) -> Option<PathBuf> {
    let applications = [paths::home().join(".local/share/applications"), "/usr/share/applications".into(), "/var/lib/flatpak/exports/share/applications".into()];
    icon_in(name, &applications, Path::new("/usr/share"))
}

fn icon_in(name: &str, applications: &[PathBuf], share: &Path) -> Option<PathBuf> {
    let entries = applications.iter().flat_map(|folder| std::fs::read_dir(folder).into_iter().flatten().flatten()).map(|e| e.path());
    entries.filter(|p| p.extension().is_some_and(|e| e == "desktop")).find_map(|path| {
        let text = std::fs::read_to_string(path).ok()?;
        let value = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)).map(str::trim).filter(|v| !v.is_empty());
        if slug(value("Name=")?) != slug(name) {
            return None;
        }
        let icon = value("Icon=")?;
        if icon.starts_with('/') {
            return Some(PathBuf::from(icon)).filter(|p| p.is_file());
        }
        let sizes = ["64x64", "48x48", "128x128", "32x32"].map(|size| share.join(format!("icons/hicolor/{size}/apps/{icon}.png")));
        sizes.into_iter().chain([share.join(format!("pixmaps/{icon}.png"))]).find(|p| p.is_file())
    })
}

/// Brings everything over; `progress` hears of each extension.
pub fn run(editor: &Editor, progress: &dyn Fn(usize, usize, &str)) -> Report {
    let mut report = Report::new();
    let target = paths::extensions_dir();
    let listed = listed_extensions(editor);
    let mut copied = 0;
    for (index, entry) in listed.iter().enumerate() {
        let id = entry["identifier"]["id"].as_str().unwrap_or_default().to_string();
        progress(index + 1, listed.len(), &id);
        let folder = entry["relativeLocation"].as_str().map(str::to_string).or_else(|| Path::new(entry["location"]["path"].as_str()?).file_name().map(|n| n.to_string_lossy().into_owned()));
        let from = folder.as_ref().filter(|f| !f.contains('/')).zip(editor.extensions_dir.as_ref()).map(|(f, d)| d.join(f)).filter(|f| f.is_dir());
        let (Some(folder), Some(from)) = (folder, from) else {
            report.push((false, "skipped".into(), format!("{id} — its folder is missing")));
            continue;
        };
        match copy_folder(&from, &target.join(folder)) {
            Ok(()) => copied += 1,
            Err(error) => report.push((false, "skipped".into(), format!("{id} — could not be copied: {error}"))),
        }
    }
    if copied > 0 {
        report.insert(0, (true, "extensions".into(), format!("{copied} copied")));
        crate::extensions::write_list(&target);
    }

    let user = paths::user_dir();
    let read = |name: &str| std::fs::read_to_string(editor.user_dir.join(name)).ok();
    if let Some(Value::Object(theirs)) = read("settings.json").and_then(|t| crate::jsonc::parse(&t)) {
        let mut text = std::fs::read_to_string(paths::settings_file()).unwrap_or_default();
        for (key, value) in theirs.iter().filter(|(k, _)| !KEPT.contains(&k.as_str())) {
            text = crate::jsonc::set_key(&text, &renamed(editor, key), value);
        }
        match paths::write_atomic(&paths::settings_file(), text.as_bytes()) {
            Ok(()) => report.push((true, "settings".into(), format!("{} entries", theirs.len()))),
            Err(error) => report.push((false, "settings".into(), error.to_string())),
        }
    }
    if let Some(Value::Array(theirs)) = read("keybindings.json").and_then(|t| crate::jsonc::parse(&renamed(editor, &t))).filter(|v| v.as_array().is_some_and(|a| !a.is_empty())) {
        let own = std::fs::read_to_string(paths::keybindings_file()).ok().and_then(|t| crate::jsonc::parse(&t)).and_then(|v| v.as_array().cloned()).unwrap_or_default();
        // Ones that are there already are not added twice.
        let new: Vec<Value> = theirs.into_iter().filter(|b| !own.contains(b)).collect();
        let count = new.len();
        let all: Vec<Value> = own.into_iter().chain(new).collect();
        let text = format!("// Place your key bindings in this file to override the defaults\n{}\n", serde_json::to_string_pretty(&json!(all)).unwrap_or_default());
        if count > 0 && paths::write_atomic(&paths::keybindings_file(), text.as_bytes()).is_ok() {
            report.push((true, "keybindings".into(), format!("{count} entries")));
        }
    }
    let mut names = Vec::new();
    for file in snippet_files(editor) {
        let Some(name) = file.file_name() else { continue };
        let _ = std::fs::create_dir_all(paths::snippets_dir());
        if std::fs::copy(&file, paths::snippets_dir().join(name)).is_ok() {
            names.push(name.to_string_lossy().into_owned());
        }
    }
    if !names.is_empty() {
        names.sort();
        report.push((true, "snippets".into(), names.join(", ")));
    }
    if let Some(tasks) = read("tasks.json")
        && paths::write_atomic(&user.join("tasks.json"), tasks.as_bytes()).is_ok()
    {
        report.push((true, "tasks".into(), "tasks.json".into()));
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editors_are_found_by_their_folders() {
        let root = std::env::temp_dir().join(format!("ttycode-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("config/Code/User/globalStorage/state.vscdb", "");
        write("config/Code/User/settings.json", "{}");
        write("config/Code/User/snippets/rust.json", "{}");
        write("config/Other/User/settings.json", "{}");
        write("home/.vscode/extensions/extensions.json", r#"[{"identifier": {"id": "a.b"}}]"#);
        let found = editors_in(&root.join("config"), &root.join("home"));
        assert_eq!(found.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Code"], "only what was used counts");
        let contents = contents(&found[0]);
        assert_eq!(contents.describe(), "1 extensions, settings, 1 snippet files");
        write("applications/code.desktop", "[Desktop Entry]\nName=Code\nExec=code\nIcon=com.example.code\n");
        write("share/icons/hicolor/48x48/apps/com.example.code.png", "");
        let icon = icon_in("Code", &[root.join("applications")], &root.join("share"));
        assert!(icon.is_some_and(|i| i.ends_with("48x48/apps/com.example.code.png")));
        assert_eq!(icon_in("Cursor", &[root.join("applications")], &root.join("share")), None);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
