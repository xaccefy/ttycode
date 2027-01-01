//! The page about one extension: what it is, what it declares, and what can be done with it.

use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use serde_json::Value;

use super::extensions::{Work, stars};
use super::groups::{Content, GroupId};
use super::list::Bar;
use super::markdown::{ICON_IMAGE, PAGE_IMAGE, Rich, Setting};
use super::popups::{Entry, Menu, wrap};
use super::{App, Area, Hit};
use crate::extensions::{self as store, Extension};
use crate::gfx::{Color, Ink, Painter, Pointer, Rect, icons::codicon, system_mono};

// The numbers of what can be pressed on the page.
const INSTALL: usize = 0;
const VERSIONS: usize = 1;
const THEME: usize = 2;
const SWITCH: usize = 3;
const SWITCH_MENU: usize = 4;
const UNINSTALL: usize = 5;
const AUTO: usize = 6;
const GEAR: usize = 7;
const PUBLISHER: usize = 8;
const TOP: usize = 9;
const TABS: usize = 10;
const CATEGORIES: usize = 100;
const FEATURES: usize = 200;
/// Other extensions the page lists, four numbers for each.
const OTHERS: usize = 1000;

const TEXT: f32 = 18.2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Details,
    Features,
    Changelog,
    Dependencies,
    Pack,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Tab::Details => "Details",
            Tab::Features => "Features",
            Tab::Changelog => "Changelog",
            Tab::Dependencies => "Dependencies",
            Tab::Pack => "Extension Pack",
        }
    }
}

pub struct Details {
    pub entry: Rc<Extension>,
    /// What it declares, once that is known.
    declared: Option<Rc<Extension>>,
    tab: Tab,
    text: Option<Rich>,
    /// What is on its way, or came to nothing.
    asked: HashSet<&'static str>,
    feature: usize,
    scroll: f32,
    height: f32,
    shown: f32,
}

impl Details {
    pub fn new(entry: Rc<Extension>) -> Details {
        let declared = entry.manifest.is_object().then(|| entry.clone());
        Details { entry, declared, tab: Tab::Details, text: None, asked: HashSet::new(), feature: 0, scroll: 0.0, height: 0.0, shown: 0.0 }
    }

    pub fn scroll_by(&mut self, by: f32) {
        self.scroll = (self.scroll + by).clamp(0.0, (self.height - self.shown).max(0.0));
    }

    pub fn bar(&self) -> Bar {
        Bar { content: self.height, scroll: self.scroll, width: 14.0 }
    }

    /// The tabs there are.
    fn tabs(&self) -> Vec<Tab> {
        let mut out = vec![Tab::Details];
        if let Some(declared) = &self.declared {
            out.push(Tab::Features);
            if self.entry.changelog.is_some() {
                out.push(Tab::Changelog);
            }
            if !declared.needs().is_empty() {
                out.push(Tab::Dependencies);
            }
            if !declared.pack().is_empty() {
                out.push(Tab::Pack);
            }
        }
        out
    }

    fn show(&mut self, tab: Tab) {
        if self.tab != tab {
            (self.tab, self.text, self.scroll) = (tab, None, 0.0);
            self.asked.retain(|a| matches!(*a, "manifest" | "numbers"));
        }
    }
}

// What an extension declares.

/// A piece of text, or of code.
#[derive(Debug, Clone, PartialEq)]
enum Bit {
    Text(String),
    Code(String),
    Keys(String),
}

type Cell = Vec<Bit>;

#[derive(Debug, PartialEq)]
enum Body {
    Table(Vec<&'static str>, Vec<Vec<Cell>>),
    /// Lists below headings.
    Lists(Vec<(&'static str, Vec<Cell>)>),
}

/// Something extensions can declare, as the page shows it.
#[derive(Debug, PartialEq)]
pub struct Feature {
    pub id: &'static str,
    label: &'static str,
    body: Body,
}

fn text(value: &Value) -> Cell {
    value.as_str().filter(|t| !t.is_empty()).map(|t| vec![Bit::Text(t.to_string())]).unwrap_or_default()
}

fn code(value: &Value) -> Cell {
    match value {
        Value::Null => Vec::new(),
        Value::String(text) => vec![Bit::Code(text.clone())],
        other => vec![Bit::Code(other.to_string())],
    }
}

fn codes(values: &Value) -> Cell {
    values.as_array().into_iter().flatten().flat_map(code).collect()
}

/// The little Markdown of descriptions: code stays code, the rest becomes plain.
fn described(source: &str) -> Cell {
    let mut out = Vec::new();
    for (at, part) in source.split('`').enumerate() {
        if part.is_empty() {
            continue;
        }
        if at % 2 == 1 {
            out.push(Bit::Code(part.trim_matches('#').to_string()));
            continue;
        }
        // Of `[text](address)` only the text shows.
        let mut plain = String::new();
        let mut rest = part;
        while let Some((before, after)) = rest.split_once('[') {
            plain.push_str(before);
            match after.split_once("](").and_then(|(label, tail)| Some((label, tail.split_once(')')?.1))) {
                Some((label, tail)) if !label.contains('[') => {
                    plain.push_str(label);
                    rest = tail;
                }
                _ => {
                    plain.push('[');
                    rest = after;
                }
            }
        }
        plain.push_str(rest);
        out.push(Bit::Text(plain.replace("**", "").replace('\n', " ")));
    }
    out
}

/// Everything an extension declares that the original lists, by name.
pub fn features(extension: &Extension) -> Vec<Feature> {
    let from = extension.contributes();
    let list = |key: &str| -> Vec<Value> { from[key].as_array().cloned().unwrap_or_default() };
    let mark = |on: bool| vec![Bit::Text(if on { "\u{2714}".into() } else { "\u{2014}".into() })];
    let mut out: Vec<Feature> = Vec::new();
    let mut table = |id, label, heads: &[&'static str], rows: Vec<Vec<Cell>>| {
        if !rows.is_empty() {
            out.push(Feature { id, label, body: Body::Table(heads.to_vec(), rows) });
        }
    };
    let keys = |command: &str| -> Cell {
        let all = from["keybindings"].as_array().into_iter().flatten().filter(|b| b["command"] == command);
        all.filter_map(|b| crate::keys::parse_chord(b[if cfg!(target_os = "macos") { "mac" } else { "linux" }].as_str().or(b["key"].as_str())?)).map(|c| Bit::Keys(crate::keys::chord_label(&c))).collect()
    };
    let menus = |command: &str| -> Cell {
        let all = from["menus"].as_object().into_iter().flatten().filter(|(_, items)| items.as_array().is_some_and(|i| i.iter().any(|m| m["command"] == command)));
        let mut all: Vec<Bit> = all.map(|(name, _)| Bit::Code(name.clone())).collect();
        // What is in no menu is still in the palette, unless it says otherwise.
        if !all.contains(&Bit::Code("commandPalette".into())) {
            all.insert(0, Bit::Code("commandPalette".into()));
        }
        all
    };
    let mut commands: Vec<&Value> = from["commands"].as_array().into_iter().flatten().chain(from["commands"].is_object().then_some(&from["commands"])).collect();
    commands.sort_by_key(|c| c["command"].as_str().unwrap_or_default().to_string());
    table(
        "commands",
        "Commands",
        &["ID", "Title", "Keyboard Shortcuts", "Menu Contexts"],
        commands.iter().map(|c| { let id = c["command"].as_str().unwrap_or_default(); vec![code(&c["command"]), text(if c["title"].is_object() { &c["title"]["value"] } else { &c["title"] }), keys(id), menus(id)] }).collect(),
    );
    let mut settings: Vec<(&String, &Value)> = extension.configuration().flat_map(|g| g["properties"].as_object().into_iter().flatten()).collect();
    settings.sort_by_key(|(key, _)| key.to_string());
    let about = |s: &Value| described(s["markdownDescription"].as_str().or(s["description"].as_str()).unwrap_or_default());
    table("configuration", "Settings", &["ID", "Description", "Default"], settings.into_iter().map(|(key, s)| vec![vec![Bit::Code(key.clone())], about(s), code(&match &s["default"] { Value::Null => Value::Null, d => Value::String(d.to_string()) })]).collect());
    let mut overrides = Vec::new();
    for (key, value) in from["configurationDefaults"].as_object().into_iter().flatten() {
        match value.as_object().filter(|_| key.starts_with('[')) {
            Some(block) => overrides.extend(block.iter().map(|(name, v)| vec![vec![Bit::Code(key.trim_matches(['[', ']']).to_string())], vec![Bit::Code(name.clone())], vec![Bit::Code(v.to_string())]])),
            None => overrides.push(vec![Vec::new(), vec![Bit::Code(key.clone())], vec![Bit::Code(value.to_string())]]),
        }
    }
    table("configurationDefaults", "Settings Default Overrides", &["Languages", "Setting", "Override Value"], overrides);
    let (grammars, snippets) = (list("grammars"), list("snippets"));
    let about_language = |all: &[Value], id: &Value| all.iter().any(|g| g["language"] == *id);
    let mut languages = list("languages");
    // A language another extension declares may get its colors or snippets here.
    for one in grammars.iter().chain(&snippets).filter(|g| g["language"].is_string()) {
        if !languages.iter().any(|l| l["id"] == one["language"]) {
            languages.push(serde_json::json!({"id": one["language"]}));
        }
    }
    table(
        "languages",
        "Programming Languages",
        &["ID", "Name", "File Extensions", "Grammar", "Snippets"],
        languages.iter().map(|l| vec![text(&l["id"]), text(if l["aliases"][0].is_string() { &l["aliases"][0] } else { &l["id"] }), codes(&l["extensions"]), mark(about_language(&grammars, &l["id"])), mark(about_language(&snippets, &l["id"]))]).collect(),
    );
    table("colors", "Colors", &["ID", "Description", "Dark Default", "Light Default", "High Contrast Default"], list("colors").iter().map(|c| vec![code(&c["id"]), described(c["description"].as_str().unwrap_or_default()), code(&c["defaults"]["dark"]), code(&c["defaults"]["light"]), code(&c["defaults"]["highContrast"])]).collect());
    table("jsonValidation", "JSON Validation", &["File Match", "Schema"], list("jsonValidation").iter().map(|j| vec![if j["fileMatch"].is_array() { codes(&j["fileMatch"]) } else { code(&j["fileMatch"]) }, text(&j["url"])]).collect());
    table("customEditors", "Custom Editors", &["View Type", "Priority", "Filename Pattern"], list("customEditors").iter().map(|e| vec![text(&e["viewType"]), text(&e["priority"]), e["selector"].as_array().into_iter().flatten().flat_map(|s| code(&s["filenamePattern"])).collect()]).collect());
    table("debuggers", "Debuggers", &["Name", "Type"], list("debuggers").iter().map(|d| vec![text(if d["label"].is_string() { &d["label"] } else { &d["type"] }), text(&d["type"])]).collect());
    table("localizations", "Language Packs", &["Language ID", "Language Name", "Language Name (Localized)"], list("localizations").iter().map(|l| vec![text(&l["languageId"]), text(&l["languageName"]), text(&l["localizedLanguageName"])]).collect());
    let placed = |key: &str, name: &str| -> Vec<Vec<Cell>> {
        let groups = from[key].as_object().into_iter().flatten();
        groups.flat_map(|(place, all)| all.as_array().into_iter().flatten().map(move |v| vec![text(&v["id"]), text(&v[name]), vec![Bit::Text(place.clone())]])).collect()
    };
    table("viewsContainers", "View Containers", &["ID", "Title", "Where"], placed("viewsContainers", "title"));
    table("views", "Views", &["ID", "Name", "Where"], placed("views", "name"));
    let names = |key: &str| -> Vec<Cell> { list(key).iter().map(|t| text(if t["label"].is_string() { &t["label"] } else { &t["id"] })).filter(|c| !c.is_empty()).collect() };
    let themes: Vec<(&str, Vec<Cell>)> = [("Color Themes", names("themes")), ("File Icon Themes", names("iconThemes")), ("Product Icon Themes", names("productIconThemes"))].into_iter().filter(|(_, l)| !l.is_empty()).collect();
    if !themes.is_empty() {
        out.push(Feature { id: "themes", label: "Themes", body: Body::Lists(themes) });
    }
    let events = codes(&extension.manifest["activationEvents"]);
    if !events.is_empty() {
        out.push(Feature { id: "activationEvents", label: "Activation Events", body: Body::Lists(vec![("", events.into_iter().map(|e| vec![e]).collect())]) });
    }
    out.sort_by_key(|f| f.label);
    out
}

/// Shares a width out among columns as a browser does: each gets what its longest word needs, and
/// the rest goes to those that have more to say. Where even that is too much, the widest give way.
pub fn share_out(least: &[f32], most: &[f32], whole: f32) -> Vec<f32> {
    let (min, max): (f32, f32) = (least.iter().sum(), most.iter().sum());
    if max <= whole {
        return most.iter().map(|m| m * whole / max.max(1.0)).collect();
    }
    if min >= whole {
        let mut widths = least.to_vec();
        widths.sort_by(|a, b| a.total_cmp(b));
        // How wide a column may be at most, so that together they fit.
        let mut left = whole;
        let mut cap = whole;
        for (at, width) in widths.iter().enumerate() {
            cap = left / (widths.len() - at) as f32;
            if *width > cap {
                break;
            }
            left -= width;
        }
        return least.iter().map(|m| m.min(cap)).collect();
    }
    least.iter().zip(most).map(|(l, m)| l + (m - l) * (whole - min) / (max - min)).collect()
}

/// `21,017,107`.
fn grouped(count: u64) -> String {
    let digits = count.to_string();
    let mut out = String::new();
    for (at, c) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn size_label(bytes: u64) -> String {
    let size = bytes as f64;
    match bytes {
        0..=1023 => format!("{bytes}B"),
        1024..=1_048_575 => format!("{:.2}KB", size / 1024.0),
        1_048_576..=1_073_741_823 => format!("{:.2}MB", size / 1_048_576.0),
        _ => format!("{:.2}GB", size / 1_073_741_824.0),
    }
}

/// How much the files in a folder take.
fn folder_size(folder: &std::path::Path) -> u64 {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries.map(|e| match e.metadata() {
        Ok(m) if m.is_dir() => folder_size(&e.path()),
        Ok(m) => m.len(),
        Err(_) => 0,
    }).sum()
}

/// Bits set in lines: where each begins, and what it is.
struct Laid {
    bits: Vec<(f32, f32, Bit)>,
    lines: usize,
}

impl App {
    /// Pages take note that extensions were installed, removed or changed.
    pub fn pages_reloaded(&mut self) {
        let mut groups = std::mem::take(&mut self.groups);
        for details in groups.iter_mut().flat_map(|g| &mut g.tabs).filter_map(|t| if let Content::Extension(d) = &mut t.content { Some(d) } else { None }) {
            let was = details.entry.folder.is_some();
            let gone = was && self.extensions.get(&details.entry.id).is_none();
            let entry = if gone { self.known_extension(&details.entry.id).unwrap_or_else(|| Rc::new(Extension { folder: None, ..(*details.entry).clone() })) } else { self.best_known(details.entry.clone()) };
            // What was read of it stays while it is the same.
            if entry.folder.is_some() != was || entry.version != details.entry.version {
                (details.text, details.scroll) = (None, 0.0);
                details.asked.clear();
            }
            if entry.manifest.is_object() {
                details.declared = Some(entry.clone());
            }
            details.entry = entry;
        }
        self.groups = groups;
    }

    // Painting.

    pub fn paint_extension(&mut self, p: &mut Painter<Hit>, id: GroupId, body: Rect, details: &mut Details) {
        let theme = self.theme.clone();
        self.system_mono = true;
        p.fill(body, theme.color("editor.background"));
        p.region(body, Hit::Page(id, usize::MAX), Pointer::Default);
        let extension = details.entry.clone();
        self.want_images(&extension.icon.clone().into_iter().collect::<Vec<_>>(), Some("/"), ICON_IMAGE);
        let page = Rect::new(body.x + body.w * 0.025, body.y, body.w * 0.95, body.h);
        let bottom = self.paint_extension_head(p, id, page, details);
        // The tabs.
        let bar = Rect::new(page.x, body.y + 160.0f32.max(bottom - body.y + 12.0), page.w, 37.0);
        let mut x = bar.x + 20.0;
        p.hline(bar.x, bar.bottom() - 1.0, bar.w, theme.color("editorGroup.border"));
        let tabs = details.tabs();
        if !tabs.contains(&details.tab) {
            details.show(Tab::Details);
        }
        for (index, tab) in tabs.iter().enumerate() {
            let on = details.tab == *tab;
            let ink = Ink::new(11.0, theme.color(if on { "panelTitle.activeForeground" } else { "panelTitle.inactiveForeground" }));
            let label = tab.label().to_uppercase();
            let place = Rect::new(x, bar.y, p.measure(&label, ink.font) + 20.0, 36.0);
            let ink = if self.hovered(place) { ink.color(theme.color("panelTitle.activeForeground")) } else { ink };
            p.text_center(place, &label, ink);
            if on {
                p.fill(Rect::new(place.x, place.bottom(), place.w, 1.0), theme.color("panelTitle.activeBorder"));
            }
            p.region(place, Hit::Page(id, TABS + index), Pointer::Hand);
            x += place.w;
        }
        let rest = Rect::new(page.x, bar.bottom(), page.w, (body.bottom() - bar.bottom()).max(0.0));
        // Narrow pages have no room for what stands at the side.
        let side = if body.w < 500.0 { 0.0 } else { (rest.w * 0.25).max(175.0) };
        if side > 0.0 {
            let place = Rect::new(rest.right() - side, rest.y, side, rest.h);
            p.clipped(place, |p| self.paint_extension_facts(p, id, place.inset(12.0, 12.0), &extension, details));
        }
        let main = Rect::new(rest.x, rest.y, rest.w - side, rest.h);
        self.load_details(details);
        match details.tab {
            Tab::Features => self.paint_features(p, id, main, details),
            Tab::Dependencies | Tab::Pack => self.paint_others(p, id, main, details),
            Tab::Details | Tab::Changelog => self.paint_extension_text(p, id, main, details),
        }
    }

    /// Name, publisher, numbers and buttons; returns where they end.
    fn paint_extension_head(&self, p: &mut Painter<Hit>, id: GroupId, page: Rect, details: &Details) -> f32 {
        let theme = &self.theme;
        let extension = &details.entry;
        let ink = Ink::new(14.0, theme.color("editor.foreground"));
        self.paint_extension_icon(p, Rect::new(page.x + 20.0, page.y + 20.0, 128.0, 128.0), extension, 1.0);
        let left = page.x + 176.0;
        let width = (page.right() - left).max(80.0);
        let title = Rect::new(left, page.y + 20.0, width, 30.0);
        let named = p.text_fit(title, &extension.name, Ink::new(26.0, ink.color).weight(600));
        p.region(Rect { w: named, ..title }, Hit::Link(store::page(&extension.id).into()), Pointer::Hand);
        let mut x = left + named + 10.0;
        let mut labels = Vec::new();
        if extension.prerelease && extension.folder.is_some() {
            labels.push("Pre-Release");
        }
        if extension.builtin {
            labels.push("Built-in");
        }
        for label in labels {
            let small = Ink::new(10.4, theme.color("extensionBadge.remoteForeground"));
            let place = Rect::new(x, title.y + 7.0, p.measure(label, small.font) + 10.0, 17.0);
            p.rounded(place, 4.0, theme.color("extensionBadge.remoteBackground"));
            p.text_center(place, label, small);
            x = place.right() + 6.0;
        }
        // Who made it and how many use and like it, kept apart by lines.
        let row = Rect::new(left, page.y + 56.0, width, 20.0);
        let line = theme.color("foreground").alpha(0.5);
        let mut x = left;
        let publisher = Rect { x, w: p.measure(&extension.publisher, ink.font), ..row };
        x += p.text_fit(Rect { w: width, ..publisher }, &extension.publisher, ink);
        p.region_with(publisher, Hit::Page(id, PUBLISHER), Pointer::Hand, Some(format!("See all extensions of {}", extension.publisher)));
        if let Some(domain) = &extension.domain {
            let verified = theme.color("extensionIcon.verifiedForeground");
            p.icon(Rect::new(x + 5.0, row.y, 16.0, row.h), codicon("verified-filled"), 16.0, verified);
            x += 22.0;
            let place = Rect { x, w: p.measure(domain, ink.font), ..row };
            p.text(place, domain, ink.color(theme.color("textLink.foreground")));
            p.region(place, Hit::Link(format!("https://{domain}").into()), Pointer::Hand);
            x += place.w;
        }
        if let Some(count) = extension.installs.filter(|c| *c > 0) {
            p.fill(Rect::new(x + 14.0, row.y, 1.0, row.h), line);
            x += 29.0;
            p.icon(Rect::new(x, row.y, 16.0, row.h), codicon("cloud-download"), 16.0, theme.color("icon.foreground"));
            x += 22.0 + p.text(Rect { x: x + 22.0, ..row }, &grouped(count), ink);
        }
        if let Some(rating) = extension.rating {
            p.fill(Rect::new(x + 14.0, row.y, 1.0, row.h), line);
            x += 29.0;
            let start = x;
            for star in 1..=5 {
                let name = if stars(rating) >= f64::from(star) { "star-full" } else if stars(rating) >= f64::from(star) - 0.5 { "star-half" } else { "star-empty" };
                p.icon(Rect::new(x, row.y, 16.0, row.h), codicon(name), 16.0, theme.color("extensionIcon.starForeground"));
                x += 16.0;
            }
            if extension.ratings > 0 {
                x += 1.0 + p.text(Rect { x: x + 1.0, ..row }, &format!("({})", extension.ratings), ink);
            }
            p.region_with(Rect { x: start, w: x - start, ..row }, Hit::Link(store::page(&extension.id).into()), Pointer::Hand, Some(format!("Average rating: {rating:.1} out of 5")));
        }
        let mut y = row.bottom() + 10.0;
        if !extension.description.is_empty() {
            p.text_fit(Rect::new(left, y, width, TEXT), &extension.description, ink);
            y += TEXT + 10.0;
        } else {
            y += 10.0;
        }
        self.paint_extension_buttons(p, id, Rect::new(left, y, width, 28.0), extension);
        y += 28.0;
        // What is to be known about how it does here.
        if extension.folder.is_some() && extension.has_code() {
            let small = Ink::new(12.6, ink.color);
            p.icon(Rect::new(left, y + 5.0, 16.0, 18.0), codicon("info"), 16.0, theme.color("editorInfo.foreground"));
            for line in wrap(p, "Only what this extension declares works here (themes, languages, snippets, settings, programs); its code does not run.", small, width - 24.0) {
                p.text(Rect::new(left + 20.0, y + 5.0, width, 18.0), &line, small);
                y += 18.0;
            }
            y += 5.0;
        }
        y
    }

    fn paint_extension_buttons(&self, p: &mut Painter<Hit>, id: GroupId, row: Rect, extension: &Extension) {
        let theme = &self.theme;
        let own = self.extensions.get(&extension.id);
        let on = self.extensions.is_on(&extension.id);
        let font = Ink::new(11.0, theme.color("foreground")).font;
        let mut x = row.x + 2.0;
        // Each button with its menu, if it has one.
        let mut button = |p: &mut Painter<Hit>, label: &str, can: bool, prominent: bool, what: usize, menu: Option<usize>| {
            let place = Rect::new(x, row.y + 2.0, p.measure(label, font) + 12.0, 24.0);
            let corners = if menu.is_some() { [4.0, 0.0, 0.0, 4.0] } else { [4.0; 4] };
            self.paint_extension_button(p, place, label, can, prominent, corners, Hit::Page(id, what));
            x = place.right();
            if let Some(menu) = menu {
                let more = Rect::new(x, place.y, 22.0, 24.0);
                self.paint_extension_button(p, more, "", can, prominent, [0.0, 4.0, 4.0, 0.0], Hit::Page(id, menu));
                p.fill(Rect::new(more.x, more.y + 4.0, 1.0, 16.0), theme.color("extensionButton.separator"));
                let color = theme.color(if prominent { "extensionButton.prominentForeground" } else { "extensionButton.foreground" });
                p.icon(Rect { x: more.x + 1.0, ..more }, codicon("chevron-down"), 16.0, color);
                x = more.right();
            }
            x += 8.0;
        };
        match self.extensions.work(&extension.id) {
            Some(Work::Installing) => button(p, "Installing", false, true, INSTALL, None),
            Some(Work::Updating) => button(p, "Updating", false, true, INSTALL, None),
            None if own.is_none() && !extension.builtin => button(p, "Install", true, true, INSTALL, extension.prerelease.then_some(VERSIONS)),
            None => {}
        }
        if let Some(own) = own {
            if let Some(newer) = self.extensions.newer(&own.id).filter(|_| self.extensions.work(&own.id).is_none()) {
                button(p, &format!("Update to v{}", newer.version), true, true, INSTALL, None);
            }
            let has = |kind: &str| own.contributes()[kind].as_array().is_some_and(|a| !a.is_empty());
            let theme_label = if has("themes") { "Set Color Theme" } else if has("iconThemes") { "Set File Icon Theme" } else if has("productIconThemes") { "Set Product Icon Theme" } else { "" };
            if on && !theme_label.is_empty() {
                button(p, theme_label, true, false, THEME, None);
            }
            let here = (!self.folders.is_empty()).then_some(SWITCH_MENU);
            button(p, if on { "Disable" } else { "Enable" }, true, false, SWITCH, here);
            button(p, "Uninstall", true, false, UNINSTALL, None);
        }
        if !extension.builtin && (own.is_some() || self.config.str("extensions.autoUpdate") == "on") {
            let box_ = Rect::new(x, row.y + 5.0, 18.0, 18.0);
            let ink = Ink::new(12.0, theme.color("editor.foreground"));
            p.rounded(box_, 3.0, theme.color("checkbox.background"));
            p.border(box_, 3.0, p.hairline(), theme.color("checkbox.border"));
            if self.updates_itself(&extension.id) {
                p.icon(box_, codicon("check"), 16.0, theme.color("checkbox.foreground"));
            }
            let wide = p.text(Rect::new(x + 22.0, row.y + 5.0, 200.0, TEXT), "Auto Update", ink);
            p.region(Rect::new(x, row.y + 3.0, wide + 24.0, 22.0), Hit::Page(id, AUTO), Pointer::Hand);
            x += wide + 32.0;
        }
        self.paint_action(p, Rect::new(x - 1.0, row.y + 3.0, 22.0, 22.0), "gear", theme.color("icon.foreground"), "Manage", Hit::Page(id, GEAR));
    }

    /// What stands at the side: identifier, dates, categories and addresses.
    fn paint_extension_facts(&self, p: &mut Painter<Hit>, id: GroupId, place: Rect, extension: &Extension, details: &Details) {
        let theme = &self.theme;
        let ink = Ink::new(13.0, theme.color("editor.foreground"));
        let small = Ink::new(11.7, ink.color);
        let line = Color { r: 0.5, g: 0.5, b: 0.5, a: 0.22 };
        let mut y = place.y;
        let title = |p: &mut Painter<Hit>, y: &mut f32, text: &str| {
            p.text_fit(Rect::new(place.x, *y, place.w, TEXT), text, Ink::new(15.6, ink.color));
            *y += 30.2;
        };
        let now = (super::now_ms() / 1000) as i64;
        let ago = |at: Option<u64>| at.map(|at| crate::git::ago((at / 1000) as i64, now));
        let facts = |p: &mut Painter<Hit>, y: &mut f32, heading: &str, rows: Vec<(&str, Option<String>, bool)>| {
            title(p, y, heading);
            for (number, (name, value, mono)) in rows.into_iter().filter_map(|(n, v, m)| Some((n, v?, m))).enumerate() {
                let look = if mono { Ink { font: system_mono(10.53), ..small } } else { small };
                let from = place.x + 4.0 + ((place.w - 8.0) * 0.425).round();
                let lines = broken(p, &value, look, place.right() - 4.0 - from);
                let height = lines.len() as f32 * TEXT + 4.0;
                if number % 2 == 0 {
                    p.fill(Rect::new(place.x, *y, place.w, height), Color { r: 0.51, g: 0.51, b: 0.51, a: 0.04 });
                }
                p.text_fit(Rect::new(place.x + 4.0, *y + 2.0, from - place.x - 8.0, TEXT), name, small);
                for (at, text) in lines.iter().enumerate() {
                    p.text(Rect::new(from, *y + 2.0 + at as f32 * TEXT, place.w, TEXT), text, look);
                }
                *y += height;
            }
            *y += 16.0;
        };
        if let Some(folder) = &extension.folder {
            let size = self.folder_sizes.get(folder).copied().flatten();
            facts(
                p,
                &mut y,
                "Installation",
                vec![
                    ("Identifier", Some(extension.id.to_lowercase()), true),
                    ("Version", Some(extension.version.clone()), true),
                    ("Last Updated", ago(extension.noted.at), false),
                    ("Source", extension.noted.from_file.then(|| "VSIX".to_string()), false),
                    ("Size", size.map(size_label), false),
                ],
            );
            p.hline(place.x, y, place.w, line);
            y += 16.0;
        }
        if extension.published.is_some() || extension.folder.is_none() && !extension.builtin {
            let version = self.extensions.newer(&extension.id).map_or(&extension.version, |n| &n.version).clone();
            let own = extension.folder.is_some();
            facts(
                p,
                &mut y,
                "Marketplace",
                vec![
                    ("Identifier", (!own).then(|| extension.id.to_lowercase()), true),
                    ("Version", (!own).then_some(version), true),
                    ("Published", ago(extension.published), false),
                    ("Last Released", ago(extension.released), false),
                ],
            );
            p.hline(place.x, y, place.w, line);
            y += 16.0;
        }
        if !extension.categories.is_empty() {
            title(p, &mut y, "Categories");
            let mut x = place.x;
            for (at, category) in extension.categories.iter().enumerate() {
                let wide = p.measure(category, small.font) + 10.0;
                if x > place.x && x + wide > place.right() {
                    x = place.x;
                    y += 27.2;
                }
                let spot = Rect::new(x, y, wide, 24.2);
                p.border(spot, 0.0, p.hairline(), Color { r: 0.53, g: 0.53, b: 0.53, a: 0.45 });
                if self.hovered(spot) {
                    p.fill(spot, theme.color("button.background"));
                }
                p.text(Rect { x: x + 5.0, ..spot }, category, if self.hovered(spot) { small.color(theme.color("button.foreground")) } else { small });
                p.region(spot, Hit::Page(id, CATEGORIES + at), Pointer::Hand);
                x += wide + 6.0;
            }
            y += 43.2;
            p.hline(place.x, y, place.w, line);
            y += 16.0;
        }
        let known = details.declared.as_deref().unwrap_or(extension);
        let resources = [
            ("Repository", "repo", extension.repository.clone().or_else(|| known.repository.clone())),
            ("Issues", "issues", known.issues().or_else(|| extension.issues())),
            ("License", "link-external", extension.license.clone()),
            ("Marketplace", "link-external", (!extension.builtin).then(|| store::page(&extension.id))),
        ];
        if resources.iter().any(|(.., url)| url.is_some()) {
            title(p, &mut y, "Resources");
            for (label, icon, url) in resources.into_iter().filter_map(|(l, i, u)| Some((l, i, u?))) {
                let row = Rect::new(place.x, y, place.w, 22.2);
                p.icon(Rect::new(place.x + 4.0, y + 3.0, 16.0, 16.0), codicon(icon), 16.0, theme.color("icon.foreground"));
                p.text_fit(Rect::new(place.x + 24.0, y + 2.0, place.w - 24.0, TEXT), label, if self.hovered(row) { ink.color(theme.color("textLink.activeForeground")) } else { ink });
                p.region_with(row, Hit::Link(url.as_str().into()), Pointer::Hand, Some(url));
                y += row.h;
            }
        }
    }

    fn paint_page_bar(&self, p: &mut Painter<Hit>, id: GroupId, view: Rect, details: &Details) {
        let state = self.bar_state(view, &Area::Page(id));
        super::list::scrollbar(p, view, &self.theme, details.bar(), state, Hit::Scrollbar(Area::Page(id)));
    }

    /// The readme or the changelog.
    fn paint_extension_text(&mut self, p: &mut Painter<Hit>, id: GroupId, view: Rect, details: &mut Details) {
        let theme = self.theme.clone();
        let ink = Ink::new(13.0, theme.color("editor.foreground"));
        let missing = if details.tab == Tab::Details { (details.entry.readme.is_none(), "No README available.") } else { (details.entry.changelog.is_none(), "No Changelog available.") };
        if missing.0 {
            p.text(Rect::new(view.x, view.y + 13.0, view.w, TEXT), missing.1, ink);
            return;
        }
        let Some(text) = &mut details.text else {
            let since = self.started;
            super::frame::paint_progress(p, Rect::new(view.x, view.y, view.w, 2.0), since, theme.color("progressBar.background"));
            return self.wake_in(Duration::from_millis(33));
        };
        let wide = view.w.min(882.0);
        let left = view.x + ((view.w - wide) / 2.0).floor() + 20.0;
        text.layout(p, Setting { theme: &theme, languages: &self.languages, size: 13.0, page: super::markdown::Page::Extension, images: &self.images }, (wide - 40.0).max(80.0));
        let extension = &details.entry;
        let base = extension.repository.as_ref().filter(|r| r.contains("github.com")).map(|r| format!("{r}/raw/HEAD")).or_else(|| extension.folder.as_ref().map(|f| f.display().to_string()));
        let wanted = text.wanted.clone();
        (details.height, details.shown) = (text.height + 10.0 + 75.0, view.h);
        details.scroll_by(0.0);
        let scroll = details.scroll;
        if let Some(text) = &details.text {
            p.clipped(view, |p| text.paint(p, (left, view.y + 10.0 - scroll), |url| Hit::Link(url.into())));
        }
        self.want_images(&wanted, base.as_deref(), PAGE_IMAGE);
        self.paint_page_bar(p, id, view, details);
        // The way back up.
        if details.height > details.shown {
            let place = Rect::new(view.right() - 57.0, view.bottom() - 57.0, 32.0, 32.0);
            p.shadow(place, 16.0, 1.0, 1.0, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.25 });
            p.rounded(place, 16.0, theme.color(if self.hovered(place) { "button.secondaryHoverBackground" } else { "button.secondaryBackground" }));
            p.icon(place, codicon("chevron-up"), 16.0, theme.color("button.secondaryForeground"));
            p.region(place, Hit::Page(id, TOP), Pointer::Hand);
        }
    }

    /// The extensions it needs, or is a pack of.
    fn paint_others(&mut self, p: &mut Painter<Hit>, id: GroupId, view: Rect, details: &mut Details) {
        let ids = details.declared.as_ref().map(|d| if details.tab == Tab::Pack { d.pack() } else { d.needs() }).unwrap_or_default();
        let known = self.others(&ids);
        let icons: Vec<String> = known.iter().filter_map(|e| e.icon.clone()).collect();
        self.want_images(&icons, Some("/"), ICON_IMAGE);
        (details.height, details.shown) = (known.len() as f32 * 72.0 + 20.0, view.h);
        details.scroll_by(0.0);
        let top = view.y + 14.0 - details.scroll;
        p.clipped(view, |p| {
            for (at, extension) in known.iter().enumerate() {
                let line = Rect::new(view.x + 4.0, top + at as f32 * 72.0, (view.w - 24.0).min(420.0), 72.0);
                self.paint_extension_row(p, line, extension, false, false, &|part| Hit::Page(id, OTHERS + at * 4 + part.map_or(0, |p| usize::from(p) + 1)));
            }
        });
        self.paint_page_bar(p, id, view, details);
    }

    /// What is known of extensions by their ids; the gallery is asked for the rest.
    fn others(&mut self, ids: &[String]) -> Vec<Rc<Extension>> {
        let missing: Vec<&str> = ids.iter().filter(|id| self.known_extension(id).is_none()).map(String::as_str).collect();
        if !missing.is_empty() && self.asked_others != ids {
            self.ask_gallery(&format!("ids:{}", missing.join(",")), 0);
            self.asked_others = ids.to_vec();
        }
        ids.iter().filter_map(|id| self.known_extension(id)).collect()
    }

    /// What it declares: a list of kinds, and all there is of the chosen one.
    fn paint_features(&mut self, p: &mut Painter<Hit>, id: GroupId, view: Rect, details: &mut Details) {
        let theme = self.theme.clone();
        let ink = Ink::new(13.0, theme.color("editor.foreground"));
        let all = details.declared.as_ref().map(|d| features(d)).unwrap_or_default();
        let area = Rect::new(view.x, view.y + 14.0, view.w, (view.h - 14.0).max(0.0));
        if all.is_empty() {
            p.text(Rect::new(area.x + 24.0, area.y, area.w, TEXT), "No features contributed.", ink);
            return;
        }
        details.feature = details.feature.min(all.len() - 1);
        // The list takes 200 pixels as long as 500 are left beside it.
        let side = if area.w >= 700.0 { 200.0 } else { (area.w * 0.3).max(100.0) };
        for (at, feature) in all.iter().enumerate() {
            let row = Rect::new(area.x + 24.0, area.y + at as f32 * 22.0, side - 24.0, 22.0);
            if at == details.feature {
                p.fill(row, theme.color("list.inactiveSelectionBackground"));
            } else if self.hovered(row) {
                p.fill(row, theme.color("list.hoverBackground"));
            }
            p.clipped(row, |p| p.text(row.inset(10.0, 0.0), feature.label, ink));
            p.region(row, Hit::Page(id, FEATURES + at), Pointer::Hand);
        }
        p.vline(area.x + side, area.y, area.h, theme.get("panelSection.border").unwrap_or(theme.color("editorGroup.border")));
        let chosen = &all[details.feature];
        let place = Rect::new(area.x + side + 24.0, area.y, (area.w - side - 24.0).max(60.0), area.h);
        p.text_fit(Rect::new(place.x, place.y + 10.0, place.w, 20.0), chosen.label, Ink::new(26.0, ink.color).weight(600));
        let body = Rect::new(place.x, place.y + 50.0, place.w, (place.h - 50.0).max(0.0));
        let scroll = details.scroll;
        let height = p.clipped(body, |p| match &chosen.body {
            Body::Table(heads, rows) => self.paint_feature_table(p, body, scroll, heads, rows),
            Body::Lists(lists) => {
                let mut y = body.y - scroll;
                for (heading, items) in lists {
                    if !heading.is_empty() {
                        p.text(Rect::new(body.x, y + 15.2, body.w, 21.3), heading, Ink::new(15.2, ink.color).weight(600));
                        y += 38.7;
                    }
                    y += 13.0;
                    for item in items {
                        let laid = lay(p, item, ink, body.w - 40.0);
                        p.rounded(Rect::new(body.x + 23.0, y + 7.0, 5.0, 5.0), 2.5, ink.color);
                        self.paint_bits(p, (body.x + 40.0, y), &laid, ink);
                        y += laid.lines as f32 * 19.2;
                    }
                }
                y + scroll - body.y
            }
        });
        (details.height, details.shown) = (height + 20.0, body.h);
        details.scroll_by(0.0);
        self.paint_page_bar(p, id, body, details);
    }

    /// Paints a table as wide as `body` and returns how high it is.
    fn paint_feature_table(&self, p: &mut Painter<Hit>, body: Rect, scroll: f32, heads: &[&str], rows: &[Vec<Cell>]) -> f32 {
        let ink = Ink::new(13.0, self.color("editor.foreground"));
        let bold = ink.weight(700);
        let columns = heads.len();
        let pad = |at: usize| if at + 1 == columns { 8.0 } else { 20.0 };
        let (mut least, mut most) = (vec![0.0f32; columns], vec![0.0f32; columns]);
        for (at, head) in heads.iter().enumerate() {
            let word = head.split(' ').map(|w| p.measure(w, bold.font)).fold(0.0, f32::max);
            (least[at], most[at]) = (word + pad(at), p.measure(head, bold.font) + pad(at));
        }
        // Long names of code are broken only where there is no room at all.
        for row in rows {
            for (at, cell) in row.iter().enumerate() {
                let (mut widest, mut whole) = (0.0f32, 0.0f32);
                for bit in cell {
                    let wide = bit_width(p, bit, ink);
                    whole += wide;
                    widest = widest.max(match bit {
                        Bit::Text(text) => text.split(' ').map(|w| p.measure(w, ink.font)).fold(0.0, f32::max).min(160.0),
                        _ => wide.min(body.w * 0.45),
                    });
                }
                (least[at], most[at]) = (least[at].max(widest + pad(at)), most[at].max(whole + pad(at)));
            }
        }
        let widths = share_out(&least, &most, body.w);
        let mut y = body.y - scroll;
        let head_lines: Vec<Vec<String>> = heads.iter().enumerate().map(|(at, h)| wrap(p, h, bold, widths[at] - pad(at) + 1.0)).collect();
        let height = head_lines.iter().map(Vec::len).max().unwrap_or(1) as f32 * TEXT + 4.0;
        let stripe = Color { r: 0.51, g: 0.51, b: 0.51, a: 0.04 };
        p.fill(Rect::new(body.x, y, body.w, height), stripe);
        let mut x = body.x;
        for (at, lines) in head_lines.iter().enumerate() {
            let top = y + (height - lines.len() as f32 * TEXT) / 2.0;
            for (number, line) in lines.iter().enumerate() {
                p.text(Rect::new(x + 4.0, top + number as f32 * TEXT, widths[at], TEXT), line, bold);
            }
            x += widths[at];
        }
        y += height;
        let clip = p.clip();
        for (number, row) in rows.iter().enumerate() {
            // Rows that do not show are only measured by how many lines they have.
            let cells: Vec<Laid> = row.iter().enumerate().map(|(at, cell)| lay(p, cell, ink, widths[at] - pad(at) + 1.0)).collect();
            let height = cells.iter().map(|c| c.lines).max().unwrap_or(1) as f32 * 19.2 + 30.0;
            if y + height > clip.y && y < clip.bottom() {
                if number % 2 == 1 {
                    p.fill(Rect::new(body.x, y, body.w, height), stripe);
                }
                let mut x = body.x;
                for (at, cell) in cells.iter().enumerate() {
                    self.paint_bits(p, (x + 4.0, y + 15.0), cell, ink);
                    x += widths[at];
                }
            }
            y += height;
        }
        y + scroll - body.y
    }

    fn paint_bits(&self, p: &mut Painter<Hit>, (x, y): (f32, f32), laid: &Laid, ink: Ink) {
        for (left, top, bit) in &laid.bits {
            let place = Rect::new(x + left, y + top, 2000.0, TEXT);
            match bit {
                Bit::Text(text) => drop(p.text(place, text, ink)),
                Bit::Code(text) => {
                    let font = system_mono(11.7);
                    let wide = p.measure(text, font);
                    p.rounded(Rect::new(place.x, place.y + 1.0, wide + 8.0, 16.0), 4.0, self.color("textPreformat.background"));
                    p.text(Rect { x: place.x + 4.0, ..place }, text, Ink { font, ..ink });
                }
                Bit::Keys(keys) => self.paint_keys_at(p, place.x, place, keys, &super::quick::KeysLook::default()),
            }
        }
    }

    // Reading what the page needs.

    fn load_details(&mut self, details: &mut Details) {
        let extension = details.entry.clone();
        if let Some(folder) = extension.folder.clone().filter(|f| !self.folder_sizes.contains_key(f)) {
            self.folder_sizes.insert(folder.clone(), None);
            let of = folder.clone();
            self.spawn(move || folder_size(&folder), move |app, size| {
                app.folder_sizes.insert(of, Some(size));
            });
        }
        // Installed ones are known from the disk; the gallery tells how many use and like them.
        if extension.folder.is_some() && extension.published.is_none() && details.asked.insert("numbers") {
            self.ask_gallery(&format!("ids:{}", extension.id), 0);
        }
        if details.declared.is_none() && let Some(address) = extension.manifest_at.clone().filter(|_| details.asked.insert("manifest")) {
            self.read_for_page(&extension.id, address, 4 << 20, |details, text| {
                let manifest = crate::jsonc::parse(&text).unwrap_or_default();
                details.declared = Some(Rc::new(Extension { manifest, ..(*details.entry).clone() }));
            });
        }
        let (what, address) = match details.tab {
            Tab::Details => ("readme", extension.readme.clone()),
            Tab::Changelog => ("changelog", extension.changelog.clone()),
            _ => return,
        };
        if let Some(address) = address.filter(|_| details.text.is_none() && details.asked.insert(what)) {
            let tab = details.tab;
            self.read_for_page(&extension.id, address, 4 << 20, move |details, text| {
                if details.tab == tab {
                    details.text = Some(Rich::new(&text));
                }
            });
        }
    }

    /// Reads a file or an address and hands the text to the page of an extension, if it is still open.
    fn read_for_page(&self, id: &str, address: String, most: u64, take: impl Fn(&mut Details, String) + Send + 'static) {
        let id = id.to_string();
        self.spawn(
            move || {
                let bytes = if address.starts_with("http") { crate::web::get(&address, Duration::from_secs(20), most) } else { std::fs::read(&address).map_err(|e| e.to_string()) };
                bytes.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_else(|error| format!("It could not be loaded: {error}"))
            },
            move |app, text| {
                for tab in app.groups.iter_mut().flat_map(|g| &mut g.tabs) {
                    if let Content::Extension(details) = &mut tab.content
                        && details.entry.is(&id)
                    {
                        take(details, text.clone());
                    }
                }
            },
        );
    }

    // Input.

    /// A press on the page of an extension.
    pub fn press_details(&mut self, group: GroupId, index: usize) {
        let Some(Content::Extension(details)) = self.group_by_id(group).and_then(|g| g.tab_mut()).map(|t| &mut t.content) else { return };
        let extension = details.entry.clone();
        let id = extension.id.clone();
        match index {
            INSTALL => self.install_extension(&id),
            VERSIONS => self.install_menu(&id),
            THEME => {
                let has = |kind: &str| extension.contributes()[kind].as_array().is_some_and(|a| !a.is_empty());
                if has("themes") { self.pick_theme_of(Some(&id)) } else { self.pick_icon_theme(if has("iconThemes") { "iconThemes" } else { "productIconThemes" }, Some(&id)) }
            }
            SWITCH => if self.extensions.is_on(&id) { self.disable_extension(&id, false) } else { self.enable_extensions(&[id], true, false) },
            SWITCH_MENU => {
                let on = self.extensions.is_on(&id);
                let act = |label: &str, here: bool| {
                    let id = id.clone();
                    Entry::action(label, move |app: &mut App| if on { app.disable_extension(&id, here) } else { app.enable_extensions(&[id.clone()], true, here) })
                };
                let entries = if on { vec![act("Disable", false), act("Disable (Workspace)", true)] } else { vec![act("Enable", false), act("Enable (Workspace)", true)] };
                let at = self.mouse;
                self.open_menu(Menu::new(at, entries));
            }
            UNINSTALL => self.uninstall_extension(&id),
            AUTO => self.toggle_auto_update(&id),
            GEAR => {
                let entries = self.manage_entries(&extension);
                let at = self.mouse;
                self.open_menu(Menu::new(at, entries));
            }
            PUBLISHER => self.open_extension_search(&format!("publisher:\"{}\"", extension.publisher)),
            TOP => details.scroll = 0.0,
            TABS..CATEGORIES => {
                if let Some(tab) = details.tabs().get(index - TABS) {
                    details.show(*tab);
                }
            }
            CATEGORIES..FEATURES => {
                if let Some(category) = extension.categories.get(index - CATEGORIES) {
                    self.open_extension_search(&format!("@category:\"{category}\""));
                }
            }
            FEATURES..OTHERS => (details.feature, details.scroll) = (index - FEATURES, 0.0),
            _ if index < usize::MAX => {
                let ids = details.declared.as_ref().map(|d| if details.tab == Tab::Pack { d.pack() } else { d.needs() }).unwrap_or_default();
                let (at, part) = ((index - OTHERS) / 4, (index - OTHERS) % 4);
                let Some(other) = self.others(&ids).get(at).cloned() else { return };
                match part {
                    1 => self.install_extension(&other.id),
                    2 => self.install_menu(&other.id),
                    3 => {
                        let entries = self.manage_entries(&other);
                        let at = self.mouse;
                        self.open_menu(Menu::new(at, entries));
                    }
                    _ => {
                        self.show_extension(other, false);
                        self.focus_editor();
                    }
                }
            }
            _ => self.focus_editor(),
        }
    }
}

/// Breaks a text at spaces, dashes and dots, as an identifier needs it.
fn broken(p: &Painter<Hit>, text: &str, ink: Ink, width: f32) -> Vec<String> {
    let mut out = vec![String::new()];
    for part in text.split_inclusive([' ', '-']) {
        let line = out.last_mut().expect("there is a line");
        if !line.is_empty() && p.measure(&format!("{line}{}", part.trim_end()), ink.font) > width {
            out.push(part.to_string());
        } else {
            line.push_str(part);
        }
    }
    out
}

fn bit_width(p: &Painter<Hit>, bit: &Bit, ink: Ink) -> f32 {
    match bit {
        Bit::Text(text) => p.measure(text, ink.font),
        Bit::Code(text) => p.measure(text, system_mono(11.7)) + 12.0,
        Bit::Keys(keys) => super::quick::keys_width(p, keys) + 8.0,
    }
}

/// Sets bits in lines no wider than `width`.
fn lay(p: &Painter<Hit>, cell: &[Bit], ink: Ink, width: f32) -> Laid {
    let mut out = Laid { bits: Vec::new(), lines: 1 };
    let mut x = 0.0f32;
    let mut place = |out: &mut Laid, wide: f32, bit: Bit| {
        if x > 0.0 && x + wide > width {
            out.lines += 1;
            x = 0.0;
        }
        out.bits.push((x, (out.lines - 1) as f32 * 19.2, bit));
        x += wide;
    };
    for bit in cell {
        match bit {
            Bit::Text(text) => {
                for word in text.split_inclusive(' ') {
                    place(&mut out, p.measure(word, ink.font), Bit::Text(word.to_string()));
                }
            }
            Bit::Code(text) => {
                // What is wider than the whole line is cut into pieces.
                let mut rest = text.as_str();
                loop {
                    let font = system_mono(11.7);
                    let end = rest.char_indices().map(|(i, c)| i + c.len_utf8()).take_while(|end| p.measure(&rest[..*end], font) + 12.0 <= width).last().unwrap_or(rest.len().min(1));
                    let end = if rest.is_char_boundary(end) { end } else { rest.len() };
                    let (now, later) = rest.split_at(end);
                    place(&mut out, p.measure(now, font) + 12.0, Bit::Code(now.to_string()));
                    if later.is_empty() || now.is_empty() {
                        break;
                    }
                    rest = later;
                }
            }
            Bit::Keys(_) => place(&mut out, bit_width(p, bit, ink), bit.clone()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn of(contributes: Value) -> Vec<Feature> {
        features(&Extension { manifest: json!({"contributes": contributes, "activationEvents": ["onLanguage:x"]}), ..Extension::default() })
    }

    #[test]
    fn what_is_declared_is_listed() {
        let all = of(json!({
            "themes": [{"label": "Night", "uiTheme": "vs-dark"}],
            "configuration": [{"properties": {"a.b": {"markdownDescription": "Uses `#c.d#`, see [this](https://x). **Now**", "default": "x"}}}],
            "commands": [{"command": "x.y", "title": "Do"}], "keybindings": [{"command": "x.y", "key": "ctrl+k ctrl+y"}],
            "languages": [{"id": "zig", "aliases": ["Zig"], "extensions": [".zig"]}], "grammars": [{"language": "zig"}], "snippets": [{"language": "c"}],
            "configurationDefaults": {"[zig]": {"editor.tabSize": 4}},
        }));
        assert_eq!(all.iter().map(|f| f.label).collect::<Vec<_>>(), ["Activation Events", "Commands", "Programming Languages", "Settings", "Settings Default Overrides", "Themes"]);
        let rows = |label: &str| match &all.iter().find(|f| f.label == label).unwrap().body { Body::Table(_, rows) => rows.clone(), _ => Vec::new() };
        let plain = |t: &str| Bit::Text(t.into());
        let code = |t: &str| Bit::Code(t.into());
        assert_eq!(rows("Settings")[0], [vec![code("a.b")], vec![plain("Uses "), code("c.d"), plain(", see this. Now")], vec![code("\"x\"")]]);
        assert_eq!(rows("Commands")[0], [vec![code("x.y")], vec![plain("Do")], vec![Bit::Keys("Ctrl+K Ctrl+Y".into())], vec![code("commandPalette")]]);
        assert_eq!(rows("Programming Languages").len(), 2);
        assert_eq!(rows("Programming Languages")[0][3], [plain("\u{2714}")]);
        assert_eq!(rows("Settings Default Overrides")[0], [vec![code("zig")], vec![code("editor.tabSize")], vec![code("4")]]);
        assert!(features(&Extension::default()).is_empty());
    }

    #[test]
    fn widths_are_shared_as_browsers_do() {
        assert_eq!(share_out(&[10.0, 10.0], &[30.0, 70.0], 200.0), [60.0, 140.0]);
        assert_eq!(share_out(&[20.0, 40.0], &[20.0, 140.0], 100.0), [20.0, 80.0]);
        assert_eq!(share_out(&[100.0, 100.0], &[200.0, 200.0], 100.0), [50.0, 50.0]);
        assert_eq!(share_out(&[20.0, 90.0, 30.0], &[20.0, 200.0, 60.0], 100.0), [20.0, 50.0, 30.0], "narrow ones stay as they are");
    }

    #[test]
    fn numbers_are_written_out() {
        assert_eq!([grouped(7), grouped(1_234), grouped(21_017_107)], ["7", "1,234", "21,017,107"]);
        assert_eq!([size_label(12), size_label(2048), size_label(6_396_313)], ["12B", "2.00KB", "6.10MB"]);
    }
}
