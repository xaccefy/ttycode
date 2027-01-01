//! What is remembered from one run to the next: files and folders opened lately, commands, and
//! how each folder was left.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::App;

/// One JSON file for all windows. Only what this window changed is written, over what others
/// wrote meanwhile.
#[derive(Default)]
pub struct Store {
    values: Map<String, Value>,
    changed: Vec<String>,
}

impl Store {
    fn file() -> PathBuf {
        crate::paths::data_dir().join("state.json")
    }

    fn read() -> Map<String, Value> {
        std::fs::read_to_string(Self::file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn load() -> Store {
        Store { values: Self::read(), changed: Vec::new() }
    }

    pub fn get(&self, key: &str) -> &Value {
        self.values.get(key).unwrap_or(&Value::Null)
    }

    pub fn set(&mut self, key: &str, value: Value) {
        if self.get(key) == &value {
            return;
        }
        if value.is_null() {
            self.values.remove(key);
        } else {
            self.values.insert(key.to_string(), value);
        }
        if !self.changed.iter().any(|k| k == key) {
            self.changed.push(key.to_string());
        }
    }

    pub fn save(&mut self) {
        if self.changed.is_empty() {
            return;
        }
        let mut all = Self::read();
        for key in self.changed.drain(..) {
            match self.values.get(&key) {
                Some(value) => all.insert(key, value.clone()),
                None => all.remove(&key),
            };
        }
        let _ = crate::paths::write_atomic(&Self::file(), Value::Object(all).to_string().as_bytes());
    }
}

/// The parts of the side bar that can be open or closed.
const SECTIONS: [&str; 9] = ["openEditors", "folders", "outline", "timeline", "repositories", "changes", "graph", "installed", "popular"];

fn paths(value: &Value) -> Vec<PathBuf> {
    value.as_array().into_iter().flatten().filter_map(|p| p.as_str().map(PathBuf::from)).collect()
}

fn texts(list: &[PathBuf], most: usize) -> Value {
    json!(list.iter().take(most).map(|p| p.display().to_string()).collect::<Vec<_>>())
}

impl App {
    pub fn remember(&mut self, key: &str, value: Value) {
        self.store.set(key, value);
        self.store.save();
    }

    /// What things of another machine are filed under, so that they do not mix with ours.
    fn place(&self) -> String {
        match &self.files {
            crate::files::Files::Local => String::new(),
            crate::files::Files::Remote(host) => format!("ssh:{} ", host.destination),
        }
    }

    pub fn recent_folders(&self) -> Vec<PathBuf> {
        paths(self.store.get(&format!("{}folders", self.place())))
    }

    /// Takes a folder off the list of those open lately, or all of them.
    pub fn forget_recent(&mut self, folder: Option<&Path>) {
        let key = format!("{}folders", self.place());
        let left: Vec<PathBuf> = match folder {
            Some(folder) => self.recent_folders().into_iter().filter(|f| f != folder).collect(),
            None => Vec::new(),
        };
        self.remember(&key, texts(&left, 50));
    }

    /// Takes over what the last window with the same folder left behind.
    pub fn recall(&mut self) {
        let place = self.place();
        self.recent_files = paths(self.store.get(&format!("{place}files")));
        self.notifications.quiet = self.store.get("notifications.doNotDisturbMode") == true;
        self.notifications.muted = self.store.get("notifications.muted").as_array().into_iter().flatten().filter_map(|m| m.as_str().map(str::to_string)).collect();
        self.recent_commands = self.store.get("commands").as_array().into_iter().flatten().filter_map(|c| c.as_str().map(str::to_string)).collect();
        let Some(folder) = self.folders.first().cloned() else { return };
        let mut folders = self.recent_folders();
        folders.retain(|f| *f != folder);
        folders.insert(0, folder.clone());
        self.store.set(&format!("{place}folders"), texts(&folders, 50));
        let left = self.store.get(&format!("{place}left:{}", folder.display())).clone();
        let number = |key: &str| left[key].as_f64().map(|n| n as f32);
        if let Some(width) = number("sidebar") {
            self.sidebar.width = width;
        }
        if let Some(height) = number("panel") {
            self.panel.height = height;
        }
        if let Some(width) = number("panelWidth") {
            self.panel.width = width;
        }
        let names = |key: &str| -> Vec<String> { left[key].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_string)).collect() };
        (self.sidebar.hidden, self.hidden_status) = (names("hidden"), names("hiddenStatus"));
        self.parts = super::parts::Parts::from_json(&left["parts"]);
        // Unlike the others this one is not there unless it was asked for.
        self.sidebar.hidden.retain(|h| h != super::openeditors::NAME);
        if left["openEditors"] != true {
            self.sidebar.hidden.push(super::openeditors::NAME.into());
        }
        self.search.bring_back(&left["search"]);
        let section = |name: &str| SECTIONS.iter().copied().find(|s| *s == name);
        if let Some(open) = left["sections"].as_array() {
            self.sidebar.open = open.iter().filter_map(|n| section(n.as_str()?)).collect();
        }
        let heights: Vec<(&'static str, f32)> = left["heights"].as_object().into_iter().flatten().filter_map(|(name, size)| Some((section(name)?, size.as_f64()? as f32))).collect();
        self.sidebar.panes.restore(heights.into_iter());
        self.explorer.expanded.extend(paths(&left["expanded"]));
    }

    /// Notes how things are, for `recall`.
    pub fn note(&mut self) {
        let place = self.place();
        self.store.set(&format!("{place}files"), texts(&self.recent_files, 100));
        self.store.set("commands", json!(self.recent_commands));
        if let Some(folder) = self.folders.first() {
            let expanded: Vec<PathBuf> = self.explorer.expanded.iter().filter(|p| p.starts_with(folder)).cloned().collect();
            let left = json!({
                "sidebar": self.sidebar.width,
                "panel": self.panel.height,
                "panelWidth": self.panel.width,
                "hidden": self.sidebar.hidden,
                "sections": self.sidebar.open,
                "openEditors": !self.sidebar.hidden.iter().any(|h| h == super::openeditors::NAME),
                "search": self.search.kept(),
                "heights": self.sidebar.panes.kept().into_iter().map(|(name, size)| (name.to_string(), json!(size))).collect::<Map<_, _>>(),
                "hiddenStatus": self.hidden_status,
                "parts": self.parts.to_json(),
                "expanded": texts(&expanded, 300),
                "tabs": self.open_tabs(folder),
            });
            let key = format!("{place}left:{}", folder.display());
            self.store.set(&key, left);
        }
        self.store.save();
    }

    fn open_tabs(&self, folder: &Path) -> Value {
        let tabs = self.group().tabs.iter().filter_map(|tab| {
            let path = self.tab_path(tab).filter(|_| matches!(tab.content, super::groups::Content::Code(_) | super::groups::Content::Image(_)))?;
            let at = tab.view().and_then(|v| Some(self.documents.get(&v.document)?.buffer.position(v.head())));
            let name = path.strip_prefix(folder).unwrap_or(&path).display().to_string();
            Some(json!({"path": name, "line": at.map(|p| p.line), "column": at.map(|p| p.column), "preview": tab.preview, "pinned": tab.pinned}))
        });
        json!({"open": tabs.collect::<Vec<_>>(), "active": self.group().active})
    }

    /// Opens the tabs the folder was left with.
    pub fn reopen_tabs(&mut self) {
        let Some(folder) = self.folders.first().cloned() else { return };
        let left = self.store.get(&format!("{}left:{}", self.place(), folder.display()))["tabs"].clone();
        for tab in left["open"].as_array().into_iter().flatten() {
            let Some(path) = tab["path"].as_str().map(|p| folder.join(p)) else { continue };
            if !self.files.exists(&path) {
                continue;
            }
            let at = tab["line"].as_u64().map(|line| (line as usize, tab["column"].as_u64().unwrap_or(0) as usize));
            self.open(&path, super::documents::Show { at, preview: tab["preview"] == true, ..Default::default() });
            if tab["pinned"] == true && let Some(tab) = self.group_mut().tab_mut() {
                tab.pinned = true;
            }
        }
        let active = left["active"].as_u64().unwrap_or(0) as usize;
        if active < self.group().tabs.len() {
            self.group_mut().activate(active);
            self.tab_shown();
        }
    }
}
