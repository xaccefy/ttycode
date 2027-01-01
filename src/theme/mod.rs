//! Color themes: VS Code's workbench colors with their defaults, and the styles of code.

pub mod color;
pub mod generate;
pub mod plist;
mod registry;
mod scopes;

use std::path::{Path, PathBuf};

pub use cpui_render::Color;
use serde_json::Value;

pub use registry::Registry;
pub use scopes::{FontStyle, ScopeRules, Style};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Dark,
    Light,
    HighContrastDark,
    HighContrastLight,
}

impl Kind {
    pub fn is_dark(self) -> bool {
        matches!(self, Kind::Dark | Kind::HighContrastDark)
    }

    pub fn is_contrast(self) -> bool {
        matches!(self, Kind::HighContrastDark | Kind::HighContrastLight)
    }

    /// From the `uiTheme` of an extension's theme.
    pub fn from_ui_theme(name: &str) -> Kind {
        match name {
            "vs" => Kind::Light,
            "hc-black" => Kind::HighContrastDark,
            "hc-light" => Kind::HighContrastLight,
            _ => Kind::Dark,
        }
    }
}

/// Where the files a theme includes are read from.
pub trait Source {
    fn read(&self, path: &str) -> Option<String>;
}

/// Files built into the program.
pub struct Builtin;

impl Source for Builtin {
    fn read(&self, path: &str) -> Option<String> {
        String::from_utf8(crate::assets::read(path)?).ok()
    }
}

/// Files on disk.
pub struct Disk;

impl Source for Disk {
    fn read(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }
}

pub struct Theme {
    pub name: String,
    pub kind: Kind,
    pub colors: Registry,
    pub scopes: ScopeRules,
    pub semantic_highlighting: bool,
    /// Rules of `semanticTokenColors`: selector and style.
    semantic: Vec<(SemanticSelector, Style)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SemanticSelector {
    kind: String,
    modifiers: Vec<String>,
    language: Option<String>,
}

impl SemanticSelector {
    fn parse(text: &str) -> SemanticSelector {
        let (rest, language) = match text.split_once(':') {
            Some((rest, language)) => (rest, Some(language.trim().to_string())),
            None => (text, None),
        };
        let mut parts = rest.trim().split('.').map(str::to_string);
        SemanticSelector { kind: parts.next().unwrap_or_default(), modifiers: parts.collect(), language }
    }

    /// How closely this selects a token; `None` when it does not.
    fn score(&self, kind: &str, supertype: Option<&str>, modifiers: &[&str], language: &str) -> Option<u32> {
        let mut score = 0;
        if let Some(wanted) = &self.language {
            if wanted != language {
                return None;
            }
            score += 10;
        }
        if self.kind != "*" {
            if self.kind == kind {
                score += 100;
            } else if Some(self.kind.as_str()) == supertype {
                score += 99;
            } else {
                return None;
            }
        }
        if !self.modifiers.iter().all(|m| modifiers.contains(&m.as_str())) {
            return None;
        }
        Some(score + self.modifiers.len() as u32 * 100)
    }
}

/// A theme document with everything it includes merged in.
#[derive(Default)]
pub struct Document {
    pub name: Option<String>,
    pub kind: Option<Kind>,
    pub colors: Vec<(String, String)>,
    pub token_colors: Vec<Value>,
    pub semantic_highlighting: Option<bool>,
    pub semantic_colors: Vec<(String, Value)>,
}

impl Document {
    /// The theme as one file without includes.
    pub fn to_value(&self) -> Value {
        let map = |list: &[(String, String)]| list.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect::<serde_json::Map<_, _>>();
        serde_json::json!({
            "name": self.name,
            "type": self.kind.map(|k| if k.is_dark() { "dark" } else { "light" }),
            "colors": map(&self.colors),
            "tokenColors": self.token_colors,
            "semanticHighlighting": self.semantic_highlighting,
            "semanticTokenColors": self.semantic_colors.iter().cloned().collect::<serde_json::Map<_, _>>(),
        })
    }

    pub fn load(source: &dyn Source, path: &str) -> Result<Document, String> {
        let mut document = Document::default();
        document.include(source, path, 0)?;
        Ok(document)
    }

    pub fn from_value(value: &Value) -> Document {
        let mut document = Document::default();
        document.merge(value);
        document
    }

    fn include(&mut self, source: &dyn Source, path: &str, depth: usize) -> Result<(), String> {
        if depth > 8 {
            return Err(format!("{path} includes itself"));
        }
        let text = source.read(path).ok_or_else(|| format!("could not read {path}"))?;
        if text.trim_start().starts_with("<?xml") || path.ends_with(".tmTheme") {
            let value = plist::parse(&text).ok_or_else(|| format!("{path} is not a property list"))?;
            self.token_colors.extend(value["settings"].as_array().cloned().unwrap_or_default());
            return Ok(());
        }
        let value = crate::jsonc::parse_or(&text).map_err(|e| format!("{path}: {e}"))?;
        let beside = |name: &str| -> String {
            let parent = Path::new(path).parent().unwrap_or(Path::new(""));
            crate::paths::absolute(&parent.join(name), Path::new("")).to_string_lossy().into_owned()
        };
        if let Some(name) = value["include"].as_str() {
            self.include(source, &beside(name), depth + 1)?;
        }
        if let Some(name) = value["tokenColors"].as_str() {
            self.include(source, &beside(name), depth + 1)?;
        }
        self.merge(&value);
        Ok(())
    }

    fn merge(&mut self, value: &Value) {
        if let Some(name) = value["name"].as_str() {
            self.name = Some(name.to_string());
        }
        if let Some(kind) = value["type"].as_str() {
            self.kind = Some(match kind {
                "light" => Kind::Light,
                "hc" | "hcDark" | "hc-black" => Kind::HighContrastDark,
                "hcLight" | "hc-light" => Kind::HighContrastLight,
                _ => Kind::Dark,
            });
        }
        for (id, color) in value["colors"].as_object().into_iter().flatten() {
            if let Some(color) = color.as_str() {
                self.colors.push((id.clone(), color.to_string()));
            }
        }
        self.token_colors.extend(value["tokenColors"].as_array().cloned().unwrap_or_default());
        if let Some(on) = value["semanticHighlighting"].as_bool() {
            self.semantic_highlighting = Some(on);
        }
        for (selector, style) in value["semanticTokenColors"].as_object().into_iter().flatten() {
            self.semantic_colors.push((selector.clone(), style.clone()));
        }
    }
}

/// What a person changes about a theme in their settings.
#[derive(Default, Clone, PartialEq)]
pub struct Customizations {
    pub colors: Value,
    pub tokens: Value,
    pub semantic: Value,
}

impl Theme {
    pub fn build(name: &str, kind: Kind, document: &Document, custom: &Customizations) -> Theme {
        let mut colors = Registry::new(kind);
        for (id, value) in &document.colors {
            colors.set(id, value);
        }
        // Settings apply to every theme at the top level, and to one inside `[Its Name]`.
        let layers = |value: &Value| -> Vec<Value> {
            let own = value.as_object().into_iter().flatten().filter(|(key, _)| {
                key.starts_with('[') && key.split(']').any(|part| part.trim_start_matches('[') == name)
            });
            std::iter::once(value.clone()).chain(own.map(|(_, v)| v.clone())).collect()
        };
        for layer in layers(&custom.colors) {
            for (id, value) in layer.as_object().into_iter().flatten() {
                if let Some(value) = value.as_str() {
                    colors.set(id, value);
                }
            }
        }
        let foreground = colors.get("editor.foreground");
        let mut rules = document.token_colors.clone();
        for layer in layers(&custom.tokens) {
            for (group, scopes) in SIMPLE_GROUPS {
                match &layer[*group] {
                    Value::String(color) => rules.push(serde_json::json!({"scope": scopes, "settings": {"foreground": color}})),
                    settings @ Value::Object(_) => rules.push(serde_json::json!({"scope": scopes, "settings": settings})),
                    _ => {}
                }
            }
            rules.extend(layer["textMateRules"].as_array().cloned().unwrap_or_default());
        }
        let mut semantic: Vec<(SemanticSelector, Style)> = Vec::new();
        let mut add = |selector: &str, value: &Value| {
            let style = match value {
                Value::String(color) => Style { foreground: color::parse_hex(color), ..Style::default() },
                Value::Object(_) => Style::from_settings(value),
                _ => return,
            };
            semantic.push((SemanticSelector::parse(selector), style));
        };
        document.semantic_colors.iter().for_each(|(selector, value)| add(selector, value));
        let mut semantic_highlighting = document.semantic_highlighting.unwrap_or(false);
        for layer in layers(&custom.semantic) {
            if let Some(on) = layer["enabled"].as_bool() {
                semantic_highlighting = on;
            }
            layer["rules"].as_object().into_iter().flatten().for_each(|(selector, value)| add(selector, value));
        }
        Theme {
            name: name.to_string(),
            kind,
            scopes: ScopeRules::new(&rules, foreground),
            colors,
            semantic_highlighting,
            semantic,
        }
    }

    /// The theme as a file of its own, with these rules for code. Colors it does not set itself are
    /// there as comments.
    pub fn as_document(&self, rules: &[Value]) -> String {
        let mut out = format!("{{\n\t\"$schema\": \"vscode://schemas/color-theme\",\n\t\"type\": \"{}\",\n\t\"colors\": {{\n", if self.kind.is_dark() { "dark" } else { "light" });
        let ids: Vec<&str> = registry::names().filter(|id| self.colors.get(id).is_some()).collect();
        let sorted = [true, false].into_iter().flat_map(|own| ids.iter().filter(move |id| self.colors.defines(id) == own).map(move |id| (id, own)));
        for (at, (id, own)) in sorted.enumerate() {
            let color = self.color(id);
            let mut hex = color::hex(color::to_rgb(color));
            if color.a < 1.0 {
                hex.push_str(&format!("{:02x}", (color.a * 255.0 + 0.5) as u8));
            }
            let end = if at + 1 < ids.len() { "," } else { "" };
            out.push_str(&format!("\t\t{}\"{id}\": \"{hex}\"{end}\n", if own { "" } else { "//" }));
        }
        let rules = serde_json::to_string_pretty(rules).unwrap_or_default().replace("  ", "\t").replace('\n', "\n\t");
        out.push_str(&format!("\t}},\n\t\"tokenColors\": {rules}\n}}"));
        out
    }

    /// The color `id`, or nothing where neither the theme nor VS Code gives one.
    pub fn get(&self, id: &str) -> Option<Color> {
        self.colors.get(id)
    }

    /// The color `id`. Where there is none, text has the color of all text, as it does in the
    /// original, and anything else is fully transparent.
    pub fn color(&self, id: &str) -> Color {
        let text = || (id.ends_with("oreground")).then(|| self.colors.get("foreground")).flatten();
        self.colors.get(id).or_else(text).unwrap_or(Color::hex(0).alpha(0.0))
    }

    /// The style a language server's token gets.
    pub fn semantic_style(&self, kind: &str, modifiers: &[&str], language: &str) -> Option<Style> {
        let supertype = SUPERTYPES.iter().find(|(name, _)| *name == kind).map(|(_, parent)| *parent);
        let mut style = Style::default();
        let mut best = [None::<u32>; 2];
        for (selector, rule) in &self.semantic {
            let Some(score) = selector.score(kind, supertype, modifiers, language) else { continue };
            if rule.foreground.is_some() && best[0].is_none_or(|b| score >= b) {
                best[0] = Some(score);
                style.foreground = rule.foreground;
            }
            if rule.font.is_some() && best[1].is_none_or(|b| score >= b) {
                best[1] = Some(score);
                style.font = rule.font;
            }
        }
        // What no rule names is styled like the scopes a grammar would have given it.
        if style.foreground.is_none() || style.font.is_none() {
            let scopes = SEMANTIC_SCOPES
                .iter()
                .filter(|(selector, _)| {
                    let selector = SemanticSelector::parse(selector);
                    selector.kind == kind && selector.modifiers.iter().all(|m| modifiers.contains(&m.as_str()))
                })
                .max_by_key(|(selector, _)| selector.matches('.').count())
                .or_else(|| SEMANTIC_SCOPES.iter().find(|(selector, _)| Some(*selector) == supertype));
            if let Some((_, scopes)) = scopes {
                for scope in *scopes {
                    if let Some(found) = self.scopes.match_path(scope) {
                        style.foreground = style.foreground.or(found.foreground);
                        style.font = style.font.or(found.font);
                        break;
                    }
                }
            }
        }
        (style != Style::default()).then_some(style)
    }
}

/// Shorthands of `editor.tokenColorCustomizations`.
const SIMPLE_GROUPS: &[(&str, &[&str])] = &[
    ("comments", &["comment", "punctuation.definition.comment"]),
    ("strings", &["string", "meta.embedded.assembly"]),
    ("keywords", &["keyword - keyword.operator", "keyword.control", "storage", "storage.type"]),
    ("numbers", &["constant.numeric"]),
    ("types", &["entity.name.type", "entity.name.class", "support.type", "support.class"]),
    ("functions", &["entity.name.function", "support.function"]),
    ("variables", &["variable", "entity.name.variable"]),
];

const SUPERTYPES: &[(&str, &str)] =
    &[("class", "type"), ("struct", "type"), ("enum", "type"), ("interface", "type"), ("typeParameter", "type"), ("method", "function"), ("macro", "function")];

/// The scopes standing in for semantic tokens in themes without rules for them.
const SEMANTIC_SCOPES: &[(&str, &[&str])] = &[
    ("comment", &["comment"]),
    ("string", &["string"]),
    ("keyword", &["keyword.control"]),
    ("number", &["constant.numeric"]),
    ("regexp", &["constant.regexp"]),
    ("operator", &["keyword.operator"]),
    ("namespace", &["entity.name.namespace"]),
    ("type", &["entity.name.type", "support.type"]),
    ("struct", &["entity.name.type.struct"]),
    ("class", &["entity.name.type.class", "support.class"]),
    ("interface", &["entity.name.type.interface"]),
    ("enum", &["entity.name.type.enum"]),
    ("typeParameter", &["entity.name.type.parameter"]),
    ("function", &["entity.name.function", "support.function"]),
    ("member", &["entity.name.function.member", "support.function"]),
    ("method", &["entity.name.function.member", "support.function"]),
    ("macro", &["entity.name.function.preprocessor"]),
    ("variable", &["variable.other.readwrite", "entity.name.variable"]),
    ("parameter", &["variable.parameter"]),
    ("property", &["variable.other.property"]),
    ("enumMember", &["variable.other.enummember"]),
    ("event", &["variable.other.event"]),
    ("decorator", &["entity.name.decorator", "entity.name.function"]),
    ("label", &["entity.name.label"]),
    ("variable.readonly", &["variable.other.constant"]),
    ("property.readonly", &["variable.other.constant.property"]),
    ("type.defaultLibrary", &["support.type"]),
    ("class.defaultLibrary", &["support.class"]),
    ("interface.defaultLibrary", &["support.class"]),
    ("variable.defaultLibrary", &["support.variable", "support.other.variable"]),
    ("variable.defaultLibrary.readonly", &["support.constant"]),
    ("property.defaultLibrary", &["support.variable.property"]),
    ("property.defaultLibrary.readonly", &["support.constant.property"]),
    ("function.defaultLibrary", &["support.function"]),
    ("member.defaultLibrary", &["support.function"]),
];

/// What a theme is called now; settings may still have the name it had before.
pub fn current_name(name: &str) -> &str {
    match name {
        "Default Dark Modern" => "Dark Modern",
        "Default Light Modern" => "Light Modern",
        "Default Dark+" => "Dark+",
        "Default Light+" => "Light+",
        "Experimental Dark" | "VS Code Dark" => "Dark 2026",
        "Experimental Light" | "VS Code Light" => "Light 2026",
        _ => name,
    }
}

/// A theme that can be chosen, before it is loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// What settings call it.
    pub id: String,
    pub label: String,
    pub kind: Kind,
    /// A file on disk, or a path in the built-in pack.
    pub path: PathBuf,
    pub builtin: bool,
    /// The extension it came with, unless it is built in.
    pub extension: Option<String>,
}

impl Choice {
    pub fn load(&self, custom: &Customizations) -> Result<Theme, String> {
        Ok(Theme::build(&self.id, self.kind, &self.document()?, custom))
    }

    pub fn document(&self) -> Result<Document, String> {
        let source: &dyn Source = if self.builtin { &Builtin } else { &Disk };
        Document::load(source, &self.path.to_string_lossy())
    }
}

fn read_choice(theme: &Value, path: PathBuf, extension: Option<&str>) -> Choice {
    let label = theme["label"].as_str().unwrap_or_default().to_string();
    Choice { id: theme["id"].as_str().map_or_else(|| label.clone(), str::to_string), label, kind: Kind::from_ui_theme(theme["uiTheme"].as_str().unwrap_or_default()), path, builtin: extension.is_none(), extension: extension.map(str::to_string) }
}

/// The themes VS Code ships.
pub fn builtin_themes() -> Vec<Choice> {
    let mut found = Vec::new();
    for (extension, manifest) in crate::assets::manifests().iter() {
        for theme in manifest["contributes"]["themes"].as_array().into_iter().flatten() {
            let path = theme["path"].as_str().unwrap_or_default().trim_start_matches("./");
            found.push(read_choice(theme, PathBuf::from(format!("{extension}/{path}")), None));
        }
    }
    found
}

/// The themes an installed extension contributes.
pub fn installed_themes(contributes: &Value, folder: &Path, extension: &str) -> Vec<Choice> {
    let themes = contributes["themes"].as_array().into_iter().flatten();
    themes.map(|theme| read_choice(theme, folder.join(theme["path"].as_str().unwrap_or_default().trim_start_matches("./")), Some(extension))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use color::to_rgb;

    fn hex(color: Option<Color>) -> String {
        color.map_or("none".into(), |c| color::hex(to_rgb(c)))
    }

    #[test]
    fn former_names_lead_to_themes_there_are() {
        let themes = builtin_themes();
        for name in ["Default Dark Modern", "Default Light Modern", "Default Dark+", "Default Light+", "Experimental Dark", "VS Code Light"] {
            assert!(themes.iter().any(|t| t.id == current_name(name)), "{name}");
        }
    }

    /// A color nobody gives paints nothing: text would be there and not be seen.
    #[test]
    fn no_text_is_invisible_in_a_builtin_theme() {
        fn sources(folder: &Path, out: &mut String) {
            for entry in std::fs::read_dir(folder).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    sources(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push_str(&std::fs::read_to_string(path).unwrap());
                }
            }
        }
        let mut code = String::new();
        sources(Path::new("src/workbench"), &mut code);
        let asked = regex::Regex::new(r#"\bcolor\("([a-zA-Z.]+[fF]oreground)"\)"#).unwrap();
        let ids: std::collections::BTreeSet<&str> = asked.captures_iter(&code).map(|c| c.get(1).unwrap().as_str()).collect();
        assert!(ids.len() > 50, "{} colors", ids.len());
        let mut unseen = Vec::new();
        for choice in builtin_themes() {
            let theme = choice.load(&Customizations::default()).unwrap();
            unseen.extend(ids.iter().filter(|id| theme.color(id).a < 0.05).map(|id| format!("{}: {id}", choice.id)));
        }
        assert!(unseen.is_empty(), "{unseen:#?}");
    }

    #[test]
    fn every_builtin_theme_loads() {
        let themes = builtin_themes();
        assert!(themes.len() >= 19, "{} themes", themes.len());
        for choice in themes {
            let theme = choice.load(&Customizations::default()).unwrap_or_else(|e| panic!("{}: {e}", choice.id));
            assert!(theme.get("editor.background").is_some(), "{}", choice.id);
        }
    }

    #[test]
    fn dark_plus_colors_code_as_vscode_does() {
        let choice = builtin_themes().into_iter().find(|t| t.path.ends_with("dark_plus.json")).unwrap();
        let theme = choice.load(&Customizations::default()).unwrap();
        let ink = |scopes: &str| hex(theme.scopes.match_path(scopes).and_then(|s| s.foreground));
        assert_eq!(ink("source.rust comment.line"), "#6a9955");
        assert_eq!(ink("source.ts keyword.control.flow.ts"), "#c586c0");
        assert_eq!(ink("source.ts storage.type.ts"), "#569cd6");
        assert_eq!(ink("source.ts string.quoted.double.ts"), "#ce9178");
        assert_eq!(ink("source.ts entity.name.function.ts"), "#dcdcaa");
        assert_eq!(hex(theme.get("editor.background")), "#1e1e1e");
        assert_eq!(hex(theme.get("list.hoverBackground")), "#2a2d2e");
    }

    #[test]
    fn settings_change_colors_for_all_themes_or_for_one() {
        let document = Document::from_value(&serde_json::json!({"colors": {"editor.background": "#111111"}}));
        let custom = Customizations {
            colors: serde_json::json!({"editor.foreground": "#222222", "[Mine]": {"editor.background": "#333333"}, "[Other]": {"editor.foreground": "#444444"}}),
            tokens: serde_json::json!({"comments": "#555555", "[Mine]": {"textMateRules": [{"scope": "string", "settings": {"fontStyle": "bold"}}]}}),
            semantic: Value::Null,
        };
        let theme = Theme::build("Mine", Kind::Dark, &document, &custom);
        assert_eq!(hex(theme.get("editor.background")), "#333333");
        assert_eq!(hex(theme.get("editor.foreground")), "#222222");
        assert_eq!(hex(theme.scopes.match_path("source.x comment.block").and_then(|s| s.foreground)), "#555555");
        assert_eq!(theme.scopes.match_path("source.x string").and_then(|s| s.font), Some(FontStyle::BOLD));
    }

    #[test]
    fn semantic_tokens_fall_back_to_the_scopes_they_stand_for() {
        let document = Document::from_value(&serde_json::json!({
            "semanticHighlighting": true,
            "tokenColors": [{"scope": "entity.name.type", "settings": {"foreground": "#aa0000"}}],
            "semanticTokenColors": {"variable.readonly": "#00bb00", "*.deprecated": {"strikethrough": true}, "variable:rust": "#0000cc"},
        }));
        let theme = Theme::build("t", Kind::Dark, &document, &Customizations::default());
        let ink = |kind: &str, modifiers: &[&str], language: &str| hex(theme.semantic_style(kind, modifiers, language).and_then(|s| s.foreground));
        assert_eq!(ink("struct", &[], "rust"), "#aa0000");
        assert_eq!(ink("variable", &["readonly"], "rust"), "#00bb00");
        assert_eq!(ink("variable", &[], "rust"), "#0000cc");
        assert_eq!(ink("nothing", &[], "rust"), "none");
        let gone = theme.semantic_style("function", &["deprecated"], "ts").and_then(|s| s.font);
        assert_eq!(gone, Some(FontStyle::STRIKETHROUGH));
    }
}
