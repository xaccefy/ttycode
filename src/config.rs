//! Settings: VS Code's defaults, what `ttycode` changes about them, the user's `settings.json`, the
//! folder's `.vscode/settings.json`, and what each says about single languages.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::OnceLock;

use serde_json::{Map, Value, json};

use crate::theme::generate::THEME_NAME;

/// A setting as it is described to people.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct Setting {
    pub key: String,
    pub default: Value,
    pub description: String,
    /// Values to choose from, each with what it does.
    #[serde(default)]
    pub choices: Vec<(String, String)>,
    /// What the choices are called where that is not their value.
    #[serde(default)]
    pub labels: Vec<String>,
    /// Which values are fine, as a JSON schema.
    #[serde(default)]
    pub rules: Value,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Where it may be given, as VS Code numbers it: 1 to 3 only by the user, 6 for languages, too.
    #[serde(default)]
    pub scope: u8,
}

impl Setting {
    pub fn new(key: &str, default: Value, description: &str) -> Setting {
        Setting { key: key.into(), default, description: description.into(), choices: Vec::new(), labels: Vec::new(), rules: Value::Null, tags: Vec::new(), scope: 0 }
    }

    /// Whether languages may each have a value of their own.
    pub fn for_languages(&self) -> bool {
        self.scope == 6
    }

    /// Whether the settings of a folder may have it.
    pub fn for_folders(&self) -> bool {
        !(1..=3).contains(&self.scope)
    }

    /// A choice as the value it stands for, which need not be a text.
    pub fn choice(&self, choice: &str) -> Value {
        match crate::jsonc::parse(choice) {
            Some(Value::Null) if self.may_be("null") => Value::Null,
            Some(value @ Value::Bool(_)) if self.may_be("boolean") => value,
            Some(value @ Value::Number(_)) if self.may_be("number") || self.may_be("integer") => value,
            _ => json!(choice),
        }
    }

    /// Whether values may be of a kind, such as `string`.
    pub fn may_be(&self, kind: &str) -> bool {
        match &self.rules["type"] {
            Value::String(one) => one == kind,
            Value::Array(all) => all.iter().any(|k| k == kind),
            _ => false,
        }
    }
}

/// Which file settings are read from or written to, and the language they are for if for one only.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scope {
    pub workspace: bool,
    pub language: Option<String>,
}

/// The settings extensions declare, by name, for whoever needs to know what there is.
static DECLARED: std::sync::RwLock<(u64, BTreeMap<String, Value>)> = std::sync::RwLock::new((0, BTreeMap::new()));

/// What extensions declare, and a number that changes whenever that does.
pub fn declared() -> (u64, BTreeMap<String, Value>) {
    DECLARED.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The number alone.
pub fn declared_version() -> u64 {
    DECLARED.read().unwrap_or_else(|e| e.into_inner()).0
}

pub const TRANSPARENT: &str = "ttycode.transparent";
pub const LANGUAGE_SERVERS: &str = "ttycode.languageServers";

/// Every setting there is, in the order the settings editor lists them.
pub fn settings() -> &'static [Setting] {
    static ALL: OnceLock<Vec<Setting>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut all: Vec<Setting> = serde_json::from_str(include_str!("../assets/settings.json")).unwrap_or_default();
        let own = Setting::new;
        all.push(own("window.zoomLevel", json!(0), "Adjust the zoom level of the window. Each increment above or below 0 represents zooming 20% larger or smaller."));
        all.push(own(TRANSPARENT, json!(false), "Make the editor transparent, so that the terminal's background shows through."));
        all.push(own(
            LANGUAGE_SERVERS,
            json!({}),
            "Language servers besides those that are found by themselves, by name: `{\"rust-analyzer\": {\"command\": [\"/path/to/rust-analyzer\"]}, \"mine\": {\"command\": [\"my-server\", \"--stdio\"], \"languages\": [\"plaintext\"]}}`. `false` in the place of a server turns it off, and `false` alone turns all of them off.",
        ));
        // What the original sets up differently from VS Code.
        for (key, value) in ttycode_defaults() {
            if let Some(setting) = all.iter_mut().find(|s| s.key == key) {
                setting.default = value;
            }
        }
        all
    })
}

pub const FONT_STACK: &str = "\"JetBrains Mono\", Menlo, \"DejaVu Sans Mono\", \"Liberation Mono\", monospace";

fn ttycode_defaults() -> Vec<(&'static str, Value)> {
    vec![
        ("workbench.colorTheme", json!(THEME_NAME)),
        ("editor.fontFamily", json!(FONT_STACK)),
        ("terminal.integrated.fontFamily", json!(FONT_STACK)),
        ("workbench.startupEditor", json!("none")),
        ("window.title", json!("${dirty}${activeEditorShort}")),
        ("workbench.activityBar.location", json!("top")),
        ("editor.fontSize", json!(13)),
        ("workbench.tree.indent", json!(12)),
        ("editor.cursorBlinking", json!("solid")),
        ("editor.minimap.enabled", json!(false)),
        ("scm.defaultViewMode", json!("tree")),
    ]
}

type Layer = Map<String, Value>;

pub struct Config {
    defaults: HashMap<String, Value>,
    /// What extensions say languages start with.
    languages: BTreeMap<String, Layer>,
    user: Layer,
    workspace: Layer,
    /// Whether extensions added anything to the defaults.
    extended: bool,
    /// Goes up whenever anything changes.
    pub version: u64,
    /// Typing replaces what is there. Not a setting, but like one it is for every text there is.
    pub overtype: bool,
    /// Zen mode has no line numbers, whatever the setting says.
    pub numberless: bool,
}

impl Default for Config {
    fn default() -> Config {
        let mut config = Config {
            defaults: settings().iter().map(|s| (s.key.clone(), s.default.clone())).collect(),
            languages: BTreeMap::new(),
            user: Layer::new(),
            workspace: Layer::new(),
            extended: false,
            version: 1,
            overtype: false,
            numberless: false,
        };
        for (_, manifest) in crate::assets::manifests().iter() {
            config.add_language_defaults(&manifest["contributes"]["configurationDefaults"]);
        }
        config
    }
}

/// `[rust]` and `[javascript][typescript]` name the languages a block is for.
fn block_languages(key: &str) -> impl Iterator<Item = &str> {
    key.split(']').filter_map(|part| part.trim().strip_prefix('['))
}

impl Config {
    pub fn add_language_defaults(&mut self, value: &Value) {
        for (key, block) in value.as_object().into_iter().flatten() {
            let Some(block) = block.as_object() else { continue };
            for language in block_languages(key) {
                self.languages.entry(language.to_string()).or_default().extend(block.clone());
            }
        }
    }

    pub fn set_user(&mut self, value: Value) {
        self.user = flatten(value);
        self.version += 1;
    }

    pub fn set_workspace(&mut self, value: Value) {
        self.workspace = flatten(value);
        self.version += 1;
    }

    /// The value of a setting; `null` when nothing knows it.
    pub fn get(&self, key: &str) -> &Value {
        self.workspace.get(key).or_else(|| self.user.get(key)).or_else(|| self.defaults.get(key)).unwrap_or(&Value::Null)
    }

    /// The value of a setting in a file of `language`.
    pub fn get_for(&self, key: &str, language: &str) -> &Value {
        let block = |layer: &'_ Layer| -> Option<*const Value> {
            layer
                .iter()
                .filter(|(name, _)| name.starts_with('[') && block_languages(name).any(|l| l == language))
                .find_map(|(_, block)| block.get(key).map(std::ptr::from_ref))
        };
        // Blocks for the language win over what is said for all languages, whichever file has them.
        let found = block(&self.workspace).or_else(|| block(&self.user));
        if let Some(value) = found {
            // SAFETY: the pointer was just taken from a map `self` owns, and `self` stays borrowed.
            return unsafe { &*value };
        }
        if let Some(value) = self.workspace.get(key).or_else(|| self.user.get(key)) {
            return value;
        }
        self.languages.get(language).and_then(|layer| layer.get(key)).unwrap_or_else(|| self.get(key))
    }

    pub fn line_numbers(&self) -> &str {
        if self.numberless { "off" } else { self.str("editor.lineNumbers") }
    }

    pub fn bool(&self, key: &str) -> bool {
        truthy(self.get(key))
    }

    pub fn bool_for(&self, key: &str, language: &str) -> bool {
        truthy(self.get_for(key, language))
    }

    pub fn str(&self, key: &str) -> &str {
        self.get(key).as_str().unwrap_or("")
    }

    pub fn str_for(&self, key: &str, language: &str) -> &str {
        self.get_for(key, language).as_str().unwrap_or("")
    }

    pub fn number(&self, key: &str) -> f64 {
        self.get(key).as_f64().unwrap_or(0.0)
    }

    pub fn number_for(&self, key: &str, language: &str) -> f64 {
        self.get_for(key, language).as_f64().unwrap_or(0.0)
    }

    /// Whether the user or the folder says anything about a setting.
    pub fn is_set(&self, key: &str) -> bool {
        self.user.contains_key(key) || self.workspace.contains_key(key)
    }

    pub fn user_value(&self, key: &str) -> Option<&Value> {
        self.user.get(key)
    }

    pub fn workspace_value(&self, key: &str) -> Option<&Value> {
        self.workspace.get(key)
    }

    pub fn default_value(&self, key: &str) -> &Value {
        self.defaults.get(key).unwrap_or(&Value::Null)
    }

    /// What one of the files itself says of a setting.
    pub fn said(&self, scope: &Scope, key: &str) -> Option<&Value> {
        let layer = if scope.workspace { &self.workspace } else { &self.user };
        match &scope.language {
            Some(language) => layer.iter().filter(|(name, _)| block_languages(name).any(|l| l == language)).find_map(|(_, block)| block.get(key)),
            None => layer.get(key),
        }
    }

    /// The value where no file says anything, for a language if one is given.
    pub fn default_in(&self, scope: &Scope, key: &str) -> &Value {
        scope.language.as_ref().and_then(|l| self.languages.get(l)?.get(key)).unwrap_or_else(|| self.default_value(key))
    }

    /// Every place a setting is given in.
    pub fn places_of(&self, key: &str) -> Vec<Scope> {
        let mut out = Vec::new();
        for (workspace, layer) in [(false, &self.user), (true, &self.workspace)] {
            if layer.contains_key(key) {
                out.push(Scope { workspace, language: None });
            }
            for (name, _) in layer.iter().filter(|(name, block)| name.starts_with('[') && block.get(key).is_some()) {
                out.extend(block_languages(name).map(|l| Scope { workspace, language: Some(l.to_string()) }));
            }
        }
        out
    }

    /// Adds a setting an extension declares, with the value it has where nobody gives one.
    pub fn declare(&mut self, key: &str, setting: &Value) {
        let missing = || match setting["type"].as_str().or(setting["type"][0].as_str()) {
            Some("boolean") => json!(false),
            Some("string") => json!(""),
            Some("number" | "integer") => json!(0),
            Some("array") => json!([]),
            Some("object") => json!({}),
            _ => Value::Null,
        };
        self.extended = true;
        let mut all = DECLARED.write().unwrap_or_else(|e| e.into_inner());
        if all.1.insert(key.to_string(), setting.clone()).as_ref() != Some(setting) {
            all.0 += 1;
        }
        drop(all);
        self.defaults.entry(key.to_string()).or_insert_with(|| if setting["default"].is_null() { missing() } else { setting["default"].clone() });
    }

    /// Takes over what an extension wants settings to be, for all languages or for some.
    pub fn add_extension_defaults(&mut self, value: &Value) {
        self.extended = true;
        self.add_language_defaults(value);
        for (key, value) in value.as_object().into_iter().flatten().filter(|(key, _)| !key.starts_with('[')) {
            self.defaults.insert(key.clone(), value.clone());
        }
        self.version += 1;
    }

    /// Goes back to the defaults there are without extensions.
    pub fn forget_extensions(&mut self) {
        if std::mem::take(&mut self.extended) {
            let fresh = Config::default();
            (self.defaults, self.languages) = (fresh.defaults, fresh.languages);
            let mut all = DECLARED.write().unwrap_or_else(|e| e.into_inner());
            *all = (all.0 + 1, BTreeMap::new());
            self.version += 1;
        }
    }

    /// Everything under `section`, nested, as language servers and extensions ask for it.
    pub fn section(&self, section: &str) -> Value {
        if section.is_empty() {
            return Value::Null;
        }
        let direct = self.get(section);
        let prefix = format!("{section}.");
        let mut out = if let Value::Object(map) = direct { Value::Object(map.clone()) } else { json!({}) };
        let mut found = out.as_object().is_some_and(|m| !m.is_empty());
        for (key, value) in self.defaults.iter().chain(&self.user).chain(&self.workspace) {
            let Some(rest) = key.strip_prefix(&prefix) else { continue };
            found = true;
            let mut at = &mut out;
            let parts: Vec<&str> = rest.split('.').collect();
            for part in &parts[..parts.len() - 1] {
                if !at[*part].is_object() {
                    at[*part] = json!({});
                }
                at = &mut at[*part];
            }
            at[parts[parts.len() - 1]] = value.clone();
        }
        if found { out } else { direct.clone() }
    }

    /// The families of a font setting, in order.
    pub fn families(&self, key: &str) -> Vec<String> {
        self.str(key).split(',').map(|f| f.trim().trim_matches(['"', '\'']).to_string()).filter(|f| !f.is_empty()).collect()
    }
}

/// `"a": {"b": 1}` says the same as `"a.b": 1` for settings known by their full name.
fn flatten(value: Value) -> Layer {
    let Value::Object(map) = value else { return Layer::new() };
    let mut out = Layer::new();
    for (key, value) in map {
        if let Value::Object(inner) = &value
            && !key.starts_with('[')
            && !settings().iter().any(|s| s.key == key)
        {
            for (name, value) in inner {
                let full = format!("{key}.{name}");
                if settings().iter().any(|s| s.key == full) {
                    out.insert(full, value.clone());
                }
            }
        }
        out.insert(key, value);
    }
    out
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Bool(on) => *on,
        Value::String(text) => !matches!(text.as_str(), "" | "off" | "never" | "false" | "none"),
        Value::Number(n) => n.as_f64() != Some(0.0),
        _ => false,
    }
}

/// Reads the user's settings from disk.
pub fn load_user() -> Result<Value, String> {
    load(&crate::paths::settings_file())
}

/// Reads a settings file; one that does not exist is empty.
pub fn load(path: &PathBuf) -> Result<Value, String> {
    match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Ok(json!({})),
        Ok(text) => crate::jsonc::parse_or(&text),
        Err(_) => Ok(json!({})),
    }
}

/// Writes one of the user's settings, keeping the rest of the file as it is. `None` takes the
/// setting out.
pub fn write_user(key: &str, value: Option<&Value>) -> std::io::Result<()> {
    let path = crate::paths::settings_file();
    let source = std::fs::read_to_string(&path).unwrap_or_default();
    let text = match value {
        Some(value) => crate::jsonc::set_key(&source, key, value),
        None => crate::jsonc::remove_key(&source, key),
    };
    crate::paths::write_if_changed(&path, &text).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearer_layer_wins() {
        let mut config = Config::default();
        assert_eq!(config.number("editor.fontSize"), 13.0, "the original starts smaller than VS Code");
        config.set_user(json!({"editor.fontSize": 15, "editor.tabSize": 3, "[rust]": {"editor.tabSize": 8}}));
        assert_eq!(config.number("editor.fontSize"), 15.0);
        config.set_workspace(json!({"editor.fontSize": 17}));
        assert_eq!(config.number("editor.fontSize"), 17.0);
        assert_eq!(config.number_for("editor.tabSize", "rust"), 8.0);
        assert_eq!(config.number_for("editor.tabSize", "go"), 3.0);
        assert!(config.get("no.such.setting").is_null());
    }

    #[test]
    fn languages_bring_their_own_defaults() {
        let mut config = Config::default();
        assert!(!config.bool_for("editor.insertSpaces", "makefile"));
        assert!(!config.bool_for("editor.insertSpaces", "go"));
        assert!(config.bool_for("editor.insertSpaces", "rust"));
        assert_eq!(config.number_for("editor.tabSize", "yaml"), 2.0);
        config.set_user(json!({"editor.insertSpaces": true}));
        assert!(config.bool_for("editor.insertSpaces", "go"), "what the user says goes for every language");
        config.set_user(json!({"[go][yaml]": {"editor.tabSize": 5}}));
        assert_eq!(config.number_for("editor.tabSize", "yaml"), 5.0);
    }

    #[test]
    fn extensions_change_defaults_until_they_go() {
        let mut config = Config::default();
        config.declare("mine.on", &json!({"type": "boolean"}));
        config.declare("editor.tabSize", &json!({"default": 99}));
        config.add_extension_defaults(&json!({"editor.wordWrap": "on", "[zig]": {"editor.tabSize": 7}}));
        assert_eq!((config.get("mine.on"), config.number("editor.tabSize")), (&json!(false), 4.0), "what is there already is not declared again");
        assert_eq!((config.str("editor.wordWrap"), config.number_for("editor.tabSize", "zig")), ("on", 7.0));
        config.set_user(json!({"editor.fontSize": 20}));
        config.forget_extensions();
        assert_eq!((config.str("editor.wordWrap"), config.number_for("editor.tabSize", "zig"), config.number("editor.fontSize")), ("off", 4.0, 20.0));
        assert!(config.get("mine.on").is_null());
    }

    #[test]
    fn sections_nest() {
        let mut config = Config::default();
        config.set_user(json!({"rust-analyzer.check.command": "clippy", "rust-analyzer.cargo": {"features": "all"}, "rust-analyzer.cargo.target": "x"}));
        let section = config.section("rust-analyzer");
        assert_eq!(section["check"]["command"], "clippy");
        assert_eq!(section["cargo"]["target"], "x");
        assert!(config.section("nothing").is_null());
        config.set_user(json!({"editor": {"fontSize": 20}}));
        assert_eq!(config.number("editor.fontSize"), 20.0);
    }

    /// Every setting that is offered does something: some part of the program asks for it.
    #[test]
    fn every_setting_is_honored() {
        // Offered before the parts they are for ask for them. A name may leave this list, but none
        // may join it.
        const OWED: &[&str] = &[
            "terminal.integrated.enablePersistentSessions", "terminal.integrated.hideOnStartup", "terminal.integrated.persistentSessionScrollback",
            "terminal.integrated.resizeDimensionsOverlay.enabled", "terminal.integrated.shellIntegration.quickFixEnabled", "terminal.integrated.tabs.defaultColor",
            "terminal.integrated.tabs.defaultIcon", "workbench.editor.centeredLayoutAutoResize", "workbench.editor.centeredLayoutFixedWidth",
            "workbench.editor.closeOnFileDelete", "workbench.editor.enablePreviewFromCodeNavigation", "workbench.editor.limit.enabled",
            "workbench.editor.limit.excludeDirty", "workbench.editor.limit.perEditorGroup", "workbench.editor.limit.value",
            "workbench.editor.mouseBackForwardToNavigate", "workbench.editor.navigationScope", "workbench.editor.restoreViewState",
            "workbench.editor.revealIfOpen", "workbench.editor.sharedViewState", "workbench.editor.splitInGroupLayout", "workbench.hover.delay",
            "workbench.sash.hoverDelay", "workbench.sash.size", "workbench.activityBar.autoHide", "workbench.activityBar.compact",
            "workbench.activityBar.iconClickBehavior", "workbench.layoutControl.enabled", "workbench.layoutControl.type", "workbench.panel.opensMaximized",
            "workbench.panel.showLabels", "workbench.secondarySideBar.showLabels", "workbench.view.alwaysShowHeaderActions",
            "workbench.quickOpen.closeOnFocusLost", "window.titleSeparator", "window.customMenuBarAltFocus", "window.enableMenuBarMnemonics",
            "window.confirmBeforeClose", "zenMode.centerLayout", "zenMode.fullScreen", "zenMode.hideActivityBar", "zenMode.hideLineNumbers",
            "zenMode.hideStatusBar", "zenMode.restore", "zenMode.silentNotifications", "diffEditor.renderMarginRevertIcon",
            "emmet.triggerExpansionOnTab", "emmet.showAbbreviationSuggestions",
        ];
        fn read(folder: &std::path::Path, out: &mut String) {
            for entry in std::fs::read_dir(folder).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    read(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    out.push_str(text.split("#[cfg(test)]").next().unwrap_or(""));
                }
            }
        }
        let mut sources = String::new();
        read(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut sources);
        // Some names are put together: `format!("terminal.integrated.env.{PLATFORM}")`.
        let named = |key: &str| {
            let whole = sources.contains(&format!("\"{key}\""));
            let (section, name) = key.rsplit_once('.').unwrap_or(("", key));
            whole || sources.contains(&format!("\"{section}.{{")) && (name == "linux" || sources.contains(&format!("\"{name}\"")))
        };
        let idle: Vec<&str> = settings().iter().map(|s| s.key.as_str()).filter(|k| !k.starts_with("json.") && !named(k) && !OWED.contains(k)).collect();
        assert!(idle.is_empty(), "nothing asks for {idle:?}");
    }

    #[test]
    fn values_for_languages_are_found_where_they_are_said() {
        let mut config = Config::default();
        config.set_user(json!({"editor.tabSize": 3, "[rust][go]": {"editor.tabSize": 8}}));
        let scope = |workspace, language: Option<&str>| Scope { workspace, language: language.map(str::to_string) };
        assert_eq!(config.said(&scope(false, Some("go")), "editor.tabSize"), Some(&json!(8)));
        assert_eq!((config.said(&scope(false, None), "editor.tabSize"), config.said(&scope(true, None), "editor.tabSize")), (Some(&json!(3)), None));
        assert_eq!(config.places_of("editor.tabSize"), [scope(false, None), scope(false, Some("rust")), scope(false, Some("go"))]);
        assert_eq!(config.default_in(&scope(false, Some("yaml")), "editor.tabSize"), &json!(2));
        let autofetch = settings().iter().find(|s| s.key == "git.autofetch").unwrap();
        assert_eq!((autofetch.choice("true"), autofetch.choice("all")), (json!(true), json!("all")));
    }

    #[test]
    fn every_setting_is_described() {
        assert!(settings().len() > 150);
        for setting in settings() {
            assert!(!setting.description.is_empty() || !setting.choices.is_empty(), "{}", setting.key);
        }
    }
}
