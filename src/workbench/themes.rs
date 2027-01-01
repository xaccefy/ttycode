//! Choosing themes: of colors, of the icons of files, and of the program's own icons. Moving through
//! the list tries each of them out.

use std::rc::Rc;

use serde_json::{Value, json};

use super::App;
use super::quick::{Button, Item, Quick};
use crate::theme::{Choice, Kind, generate::THEME_NAME};

/// Themes the list has first, and what it says beside some of them.
const FIRST: [&str; 2] = ["Light 2026", "Dark 2026"];

fn beside(id: &str, label: &str) -> String {
    match id {
        "Light 2026" => "Default Light".into(),
        "Dark 2026" => "Default Dark".into(),
        _ if id == label => String::new(),
        _ => id.to_string(),
    }
}

/// What the list calls themes of a kind, in the order it has them.
fn group(kind: Kind) -> (u8, &'static str) {
    match kind {
        Kind::Light => (0, "light themes"),
        Kind::Dark => (1, "dark themes"),
        Kind::HighContrastDark | Kind::HighContrastLight => (2, "high contrast themes"),
    }
}

impl App {
    /// Writes a setting where it is set already: in the folder's file, or else in the user's. What
    /// is as it would be anyway is taken out.
    pub fn write_setting_there(&mut self, key: &str, value: Value) {
        if self.config.workspace_value(key).is_some() {
            return self.write_to(true, key, Some(&value));
        }
        if value == *self.config.default_value(key) { self.reset_setting(key) } else { self.write_setting(key, value) }
    }

    /// The setting that names the theme in use.
    pub fn theme_setting(&self) -> &'static str {
        match (self.config.bool("window.autoDetectColorScheme"), self.system_dark()) {
            (false, _) => "workbench.colorTheme",
            (true, true) => "workbench.preferredDarkColorTheme",
            (true, false) => "workbench.preferredLightColorTheme",
        }
    }

    pub fn pick_theme(&mut self) {
        self.pick_theme_of(None);
    }

    /// Lets themes be tried out by moving through the list: all of them, or those of an extension.
    pub fn pick_theme_of(&mut self, extension: Option<&str>) {
        let setting = self.theme_setting();
        let now = crate::theme::current_name(self.config.str(setting)).to_string();
        let own = Choice { id: THEME_NAME.into(), label: THEME_NAME.into(), kind: if self.system_dark() { Kind::Dark } else { Kind::Light }, path: Default::default(), builtin: true, extension: None };
        let mut all: Vec<Choice> = std::iter::once(own).chain(self.themes.iter().cloned()).collect();
        let current = all.iter().find(|c| c.id == now || c.label == now).cloned();
        let set = |id: &str| {
            let id = id.to_string();
            move |app: &mut App| {
                app.load_theme();
                app.write_setting_there(setting, json!(id));
            }
        };
        let mut items: Vec<Item> = Vec::new();
        let ids: Vec<Option<String>>;
        let mut quick;
        if let Some(extension) = extension {
            all.retain(|c| c.extension.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(extension)) && Some(&c.id) != current.as_ref().map(|c| &c.id));
            items.extend(all.iter().map(|c| Item::new(c.label.clone(), set(&c.id))));
            items.extend(current.iter().map(|c| Item::new(c.label.clone(), set(&c.id)).heading("current")));
            ids = all.iter().chain(&current).map(|c| Some(c.id.clone())).collect();
            quick = Quick::pick("Select Color Theme", items);
        } else {
            // Those for how the system looks come first where that decides.
            let dark_first = setting == "workbench.preferredDarkColorTheme";
            let order = |c: &Choice| (if dark_first { [1, 0, 2][usize::from(group(c.kind).0)] } else { group(c.kind).0 }, !FIRST.contains(&c.id.as_str()), c.label.to_lowercase());
            all.sort_by_key(order);
            let mut last = "";
            for choice in &all {
                let heading = group(choice.kind).1;
                let from = choice.extension.clone();
                let item = Item::new(choice.label.clone(), set(&choice.id)).describe(beside(&choice.id, &choice.label));
                let item = item.button("gear", "Manage Extension", move |app| app.open_extension_search(&from.as_ref().map_or_else(|| "@builtin category:themes".to_string(), |id| format!("@id:{id}"))));
                items.push(if std::mem::replace(&mut last, heading) == heading { item } else { item.heading(heading) });
            }
            let more = |app: &mut App| {
                let words = app.typed_quick.clone();
                app.load_theme();
                app.open_extension_search(format!("category:themes {words}").trim());
            };
            items.push(Item { always: true, ..Item::new("Install Additional Color Themes...", more).heading("") });
            ids = all.iter().map(|c| Some(c.id.clone())).chain([None]).collect();
            let what = match (setting, self.system_dark()) {
                ("workbench.colorTheme", _) => "Select Color Theme (detect system color mode disabled)",
                (_, true) => "Select Color Theme for System Dark Mode",
                (_, false) => "Select Color Theme for System Light Mode",
            };
            quick = Quick::pick(what, items);
            let detects = if setting == "workbench.colorTheme" { "disabled" } else { "enabled" };
            quick.tools.push(Button::new("color-mode", format!("Detect system color mode {detects}. Click to configure."), |app: &mut App| {
                app.close_quick(true);
                app.open_settings("window.autoDetectColorScheme");
            }));
        }
        quick.list.focus = if extension.is_some() { Some(0) } else { current.and_then(|c| ids.iter().position(|i| i.as_deref() == Some(&c.id))) };
        quick.list.reveal = true;
        quick.on_focus = Some(Rc::new(move |app, index| {
            if let Some(theme) = ids.get(index).and_then(|id| app.theme_named(id.as_deref()?)) {
                app.set_theme(theme);
            }
        }));
        quick.on_cancel = Some(Rc::new(|app| app.load_theme()));
        self.open_quick(quick);
        // The first of an extension's themes shows at once.
        self.quick_focus_changed();
    }

    /// The same for the icons of files (`iconThemes`) or of the program (`productIconThemes`).
    pub fn pick_icon_theme(&mut self, kind: &'static str, extension: Option<&str>) {
        let files = kind == "iconThemes";
        let setting = if files { "workbench.iconTheme" } else { "workbench.productIconTheme" };
        let none = if files { Value::Null } else { json!("Default") };
        let now = self.config.get(setting).clone();
        let mut all = self.icon_themes(kind);
        all.sort_by_key(|t| t.label.to_lowercase());
        if let Some(extension) = extension {
            all.retain(|t| t.extension.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(extension)));
        }
        let mut choices: Vec<(Value, String, String, Option<String>)> = all.into_iter().map(|t| (json!(t.id), t.label.clone(), beside(&t.id, &t.label), t.extension)).collect();
        if extension.is_none() {
            let first = if files { ("None", "Disable File Icons") } else { ("Default", "") };
            choices.insert(0, (none, first.0.into(), first.1.into(), None));
        }
        let mut items: Vec<Item> = Vec::new();
        for (at, (id, label, about, from)) in choices.iter().enumerate() {
            let value = id.clone();
            let item = Item::new(label.clone(), move |app: &mut App| app.write_setting_there(setting, value.clone())).describe(about.clone());
            let item = match (from.clone(), at) {
                // What is no theme belongs to no extension.
                (None, 0) if extension.is_none() => item,
                (from, _) => item.button("gear", "Manage Extension", move |app| app.open_extension_search(&from.as_ref().map_or_else(|| "@builtin category:themes".to_string(), |id| format!("@id:{id}")))),
            };
            items.push(if at == 0 && extension.is_none() { item.heading(if files { "file icon themes" } else { "product icon themes" }) } else { item });
        }
        let what = if files { "File Icon Theme" } else { "Product Icon Theme" };
        if extension.is_none() {
            let tag = if files { "tag:icon-theme" } else { "tag:product-icon-theme" };
            let more = move |app: &mut App| {
                let words = app.typed_quick.clone();
                app.apply_settings();
                app.open_extension_search(format!("{tag} {words}").trim());
            };
            items.push(Item { always: true, ..Item::new(format!("Install Additional {what}s..."), more).heading("") });
        }
        let mut quick = Quick::pick(&if extension.is_some() { format!("Select {what}") } else { format!("Select {what} (Up/Down Keys to Preview)") }, items);
        quick.list.focus = choices.iter().position(|(id, ..)| *id == now).or(Some(0));
        quick.list.reveal = true;
        let ids: Vec<Value> = choices.into_iter().map(|(id, ..)| id).collect();
        quick.on_focus = Some(Rc::new(move |app, index| {
            let Some(id) = ids.get(index) else { return };
            if files {
                app.icons = id.as_str().and_then(|id| app.file_icons_named(id)).unwrap_or_default();
            } else {
                app.load_product_icons(id.as_str().unwrap_or_default());
            }
        }));
        quick.on_cancel = Some(Rc::new(|app| app.load_icons()));
        self.open_quick(quick);
        self.quick_focus_changed();
    }

    /// Commands about themes. False when `id` is none of them.
    pub fn theme_command(&mut self, id: &str) -> bool {
        match id {
            "workbench.action.selectTheme" => self.pick_theme(),
            "workbench.action.selectIconTheme" => self.pick_icon_theme("iconThemes", None),
            "workbench.action.selectProductIconTheme" => self.pick_icon_theme("productIconThemes", None),
            "workbench.action.browseColorThemesInMarketplace" => self.open_extension_search("category:themes"),
            "workbench.action.toggleLightDarkThemes" => {
                if self.config.bool("window.autoDetectColorScheme") {
                    let open = Rc::new(|app: &mut App| app.open_settings("window.autoDetectColorScheme"));
                    self.notify("info", "Cannot toggle between light and dark themes when `window.autoDetectColorScheme` is enabled in settings.", vec![("Open Settings", open)]);
                    return true;
                }
                let other = if self.theme.kind.is_dark() { "workbench.preferredLightColorTheme" } else { "workbench.preferredDarkColorTheme" };
                let name = self.config.str(other).to_string();
                self.write_setting_there("workbench.colorTheme", json!(name));
            }
            "workbench.action.generateColorTheme" => {
                let rules = self.theme_document(&self.theme.name).map(|d| d.token_colors).unwrap_or_default();
                let text = self.theme.as_document(&rules);
                self.new_untitled(&text, Some("jsonc".into()));
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn themes_are_listed_as_the_original_has_them() {
        let mut app = crate::workbench::tests::app();
        app.pick_theme();
        let quick = app.quick.as_ref().unwrap();
        let list: Vec<(&str, &str, Option<&str>)> = quick.items.iter().map(|i| (i.label.as_str(), i.description.as_str(), i.heading.as_deref())).collect();
        assert_eq!(list[..2], [("Light 2026", "Default Light", Some("light themes")), ("Light (Visual Studio)", "Visual Studio Light", None)]);
        let dark = list.iter().position(|(.., h)| *h == Some("dark themes")).unwrap();
        assert_eq!(list[dark].0, "Dark 2026");
        assert!(list[dark..].iter().any(|(l, ..)| *l == THEME_NAME));
        assert_eq!(list.last().unwrap(), &("Install Additional Color Themes...", "", Some("")));
        assert_eq!(quick.items[quick.list.focus.unwrap()].label, THEME_NAME, "the one in use is in focus");
        // Moving on tries the next one, and leaving brings back the one there was.
        let before = app.theme.name.clone();
        app.run("quickInput.first");
        assert_ne!(app.theme.name, before);
        app.close_quick(true);
        assert_eq!(app.theme.name, before);
    }

    #[test]
    fn icons_can_be_turned_off_in_their_list() {
        let mut app = crate::workbench::tests::app();
        app.pick_icon_theme("iconThemes", None);
        let labels: Vec<String> = app.quick.as_ref().unwrap().items.iter().map(|i| format!("{} {}", i.label, i.description)).collect();
        assert_eq!(labels, ["None Disable File Icons", "Minimal (Visual Studio Code) vs-minimal", "Seti (Visual Studio Code) vs-seti", "Install Additional File Icon Themes... "]);
        app.run("quickInput.first");
        assert!(app.icons.file(std::path::Path::new("a.rs"), "rust").is_none());
        app.close_quick(true);
        assert!(app.icons.file(std::path::Path::new("a.rs"), "rust").is_some());
    }
}
