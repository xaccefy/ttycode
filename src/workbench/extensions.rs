//! The view of extensions: finding, installing and removing them, and putting what they declare to
//! use. The page about one of them is in `extensionpage`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::documents::Show;
use super::field::{Letters, Look};
use super::groups::Content;
use super::list::List;
use super::markdown::ICON_IMAGE;
use super::offers::Offers;
use super::popups::{Entry, Menu, wrap};
use super::quick::{Action, Item, Quick};
use super::{App, Area, Focus, Hit, Viewlet};
use crate::extensions::{self as store, Extension, Noted};
use crate::gfx::{Ink, Painter, Pointer, Rect, icons::codicon};

const ROW: f32 = 72.0;
const HEAD: f32 = 22.0;

/// What VS Code sorts extensions into.
const CATEGORIES: [&str; 20] = [
    "AI", "Azure", "Chat", "Data Science", "Debuggers", "Extension Packs", "Education", "Formatters", "Keymaps", "Language Packs", "Linters", "Machine Learning", "Notebooks", "Programming Languages", "SCM Providers",
    "Snippets", "Testing", "Themes", "Visualization", "Other",
];

/// The orders a list can have: the word for it in a search and in the menu.
const ORDERS: [(&str, &str); 5] = [("installs", "Install Count"), ("rating", "Rating"), ("name", "Name"), ("publishedDate", "Published Date"), ("updateDate", "Updated Date")];

/// What the search box offers after `@`, before orders and categories.
const FILTERS: [&str; 15] =
    ["builtin", "deprecated", "disabled", "enabled", "installed", "outdated", "popular", "recentlyPublished", "recentlyUpdated", "recommended", "updates", "workspaceUnsupported", "ext:", "id:", "tag:"];

/// What is being done with an extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Work {
    Installing,
    Updating,
}

/// What the gallery answered to a search, page by page as they are looked at.
#[derive(Default)]
struct Fetched {
    rows: Vec<Option<Rc<Extension>>>,
    asked: HashSet<usize>,
    done: bool,
    error: Option<String>,
}

/// A list of the view. It has a heading where there are several.
#[derive(Default)]
struct Section {
    title: &'static str,
    rows: Vec<Option<Rc<Extension>>>,
    /// Its part of the height among those that are open.
    share: f32,
    /// It is no higher than its heading, or closed, while there is nothing in it.
    shrinks: bool,
    closes: bool,
    /// Whether the heading tells how many there are.
    counts: bool,
    /// What is still to be asked, and what is said in the place of rows.
    key: Option<String>,
    note: Option<(&'static str, String)>,
}

impl Section {
    fn of(title: &'static str, rows: Vec<Rc<Extension>>) -> Section {
        Section { title, rows: rows.into_iter().map(Some).collect(), share: 1.0, counts: true, ..Section::default() }
    }
}

#[derive(Default)]
pub struct Extensions {
    pub installed: Vec<Rc<Extension>>,
    /// Ids that are turned off everywhere, those that are turned off here, and those that are on
    /// here all the same.
    off: HashSet<String>,
    off_here: HashSet<String>,
    on_here: HashSet<String>,
    pub field: super::field::Field,
    offers: Offers,
    lists: [List; 3],
    /// The section the keyboard is in.
    at: usize,
    /// Headings that are closed, or open although there is nothing below them.
    turned: HashSet<&'static str>,
    /// The search that shows, which follows the text after a moment.
    search: String,
    fetched: HashMap<String, Fetched>,
    pub due: Option<Instant>,
    busy: HashMap<String, Work>,
    /// What was done with extensions lately, which their rows tell.
    said: HashMap<String, &'static str>,
    /// Those there is a newer version of.
    newer: HashMap<String, Rc<Extension>>,
    /// What the gallery knows of those that are installed.
    listed: HashMap<String, Rc<Extension>>,
    /// Those that come with the program, read when somebody asks for them.
    builtin: Vec<Rc<Extension>>,
    /// What the folder recommends.
    recommended: Vec<String>,
}

impl Extensions {
    /// Those whose declarations count here.
    pub fn active(&self) -> impl Iterator<Item = &Extension> {
        self.installed.iter().map(|e| &**e).filter(|e| self.is_on(&e.id))
    }

    pub fn is_on(&self, id: &str) -> bool {
        let id = id.to_lowercase();
        self.on_here.contains(&id) || !self.off.contains(&id) && !self.off_here.contains(&id)
    }

    pub fn get(&self, id: &str) -> Option<&Rc<Extension>> {
        self.installed.iter().find(|e| e.is(id))
    }

    pub fn work(&self, id: &str) -> Option<Work> {
        self.busy.get(&id.to_lowercase()).copied()
    }

    /// The newer version there is of an installed extension.
    pub fn newer(&self, id: &str) -> Option<&Rc<Extension>> {
        self.newer.get(&id.to_lowercase())
    }

    /// How many could be updated, for the number on the icon of the view.
    pub fn outdated(&self) -> usize {
        self.newer.keys().filter(|id| self.is_on(id) && !self.busy.contains_key(*id)).count()
    }

    /// The list of a section.
    pub fn list(&self, section: u8) -> &List {
        &self.lists[usize::from(section).min(2)]
    }

    pub fn list_mut(&mut self, section: u8) -> &mut List {
        &mut self.lists[usize::from(section).min(2)]
    }

    pub fn add_keybindings(&self, keymap: &mut crate::keys::Keymap) {
        let platform = if cfg!(target_os = "macos") { "mac" } else { "linux" };
        for extension in self.active() {
            let owner = Rc::new((extension.id.clone(), extension.name.clone()));
            let bindings = &extension.contributes()["keybindings"];
            for binding in bindings.as_array().into_iter().flatten().chain(bindings.is_object().then_some(bindings)) {
                let Some(command) = binding["command"].as_str() else { continue };
                // Only commands that exist here can be bound; the rest would swallow the key.
                if !super::commands::all().any(|c| c.id == command) && command.contains('.') && !command.starts_with("editor.") && !command.starts_with("workbench.") {
                    continue;
                }
                if let Some(key) = binding[platform].as_str().or(binding["key"].as_str()) {
                    keymap.add(key, command, binding["when"].as_str().unwrap_or_default(), binding["args"].clone(), crate::keys::Source::Extension);
                    if let Some(added) = keymap.bindings.last_mut() {
                        added.owner = Some(owner.clone());
                    }
                }
            }
        }
    }

    /// Commands of extensions; there are none, as their code does not run.
    pub fn commands(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// Folders with programs that extensions brought along.
    pub fn program_folders(&self) -> Vec<PathBuf> {
        self.active().flat_map(Extension::program_folders).collect()
    }

    pub fn context(&self, key: &str) -> Option<Value> {
        Some(json!(match key {
            "hasInstalledExtensions" => !self.installed.is_empty(),
            "hasOutdatedExtensions" => !self.newer.is_empty(),
            _ => return None,
        }))
    }
}

/// `62.7M`, `188K` or `12`: cut off, never rounded up.
pub fn count_label(count: u64) -> String {
    match count {
        0..=1000 => count.to_string(),
        1001..=1_000_000 => format!("{}K", count / 1000),
        _ => format!("{}M", (count / 100_000) as f64 / 10.0),
    }
}

/// The nearest half star.
pub fn stars(rating: f64) -> f64 {
    (rating * 2.0).round() / 2.0
}

/// A search without the order it asks for, and that order.
fn split_order(text: &str) -> (String, String) {
    let mut order = String::new();
    let rest = store::words(text).into_iter().filter(|word| match word.strip_prefix("@sort:") {
        Some(how) => {
            order = how.split('-').next().unwrap_or(how).to_string();
            false
        }
        None => true,
    });
    (rest.collect::<Vec<_>>().join(" "), order)
}

/// Whether an installed extension is one a search asks for: by its words, and the categories it is in.
struct Wanted {
    words: String,
    within: Vec<String>,
    without: Vec<String>,
}

impl Wanted {
    fn read(text: &str) -> Wanted {
        let mut out = Wanted { words: String::new(), within: Vec::new(), without: Vec::new() };
        let mut words = Vec::new();
        for word in store::words(text) {
            match word.trim_start_matches('@').strip_prefix("category:") {
                Some(name) => {
                    let name = name.trim_matches('"').to_lowercase();
                    match name.strip_prefix('-') {
                        Some(name) => out.without.push(name.to_string()),
                        None => out.within.push(name),
                    }
                }
                None if word.starts_with('@') => {}
                None => words.push(word),
            }
        }
        out.words = words.join(" ").to_lowercase();
        out
    }

    fn fits(&self, e: &Extension, descriptions: bool) -> bool {
        let named = e.name.to_lowercase().contains(&self.words) || e.id.split('.').next_back().unwrap_or_default().to_lowercase().contains(&self.words) || descriptions && e.description.to_lowercase().contains(&self.words);
        let within = |list: &[String]| e.categories.iter().any(|c| list.contains(&c.to_lowercase()));
        named && (self.within.is_empty() && self.without.is_empty() || !within(&self.without) && (self.within.is_empty() || within(&self.within) || e.categories.is_empty() && self.within.iter().any(|c| c == "other")))
    }
}

impl App {
    /// Reads what is installed and takes over what it declares.
    pub fn load_extensions(&mut self) {
        self.extensions.installed = store::installed(&crate::paths::extensions_dir()).into_iter().map(Rc::new).collect();
        let ids = |value: &Value| -> HashSet<String> { value.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect() };
        let here = self.place_key("extensions");
        self.extensions.off = ids(self.store.get("extensions.disabled"));
        self.extensions.off_here = ids(&self.store.get(&here)["off"]);
        self.extensions.on_here = ids(&self.store.get(&here)["on"]);
        self.read_recommendations();
        self.languages = crate::lang::Languages::builtin();
        self.themes = crate::theme::builtin_themes();
        self.config.forget_extensions();
        let active: Vec<Rc<Extension>> = self.extensions.installed.iter().filter(|e| self.extensions.is_on(&e.id)).cloned().collect();
        for extension in &active {
            let Some(folder) = &extension.folder else { continue };
            let contributes = extension.contributes();
            self.languages.add_installed(contributes, folder);
            self.themes.extend(crate::theme::installed_themes(contributes, folder, &extension.id));
            for (key, setting) in extension.configuration().flat_map(|g| g["properties"].as_object().into_iter().flatten()) {
                self.config.declare(key, setting);
            }
            self.config.add_extension_defaults(&contributes["configurationDefaults"]);
        }
        self.suggest = super::suggest::Suggesting::default();
        self.services.forget_programs();
    }

    /// What of the folder that is open things are filed under.
    fn place_key(&self, what: &str) -> String {
        format!("{what}:{}", self.folders.first().map(|f| f.display().to_string()).unwrap_or_default())
    }

    /// What `.vscode/extensions.json` recommends.
    pub fn read_recommendations(&mut self) {
        let mut wanted: Vec<String> = Vec::new();
        let mut unwanted: Vec<String> = Vec::new();
        for folder in &self.folders {
            let value = self.files.read(&folder.join(".vscode/extensions.json")).ok().and_then(|b| crate::jsonc::parse(&String::from_utf8_lossy(&b))).unwrap_or_default();
            let ids = |key: &str| value[key].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_lowercase)).collect::<Vec<_>>();
            wanted.extend(ids("recommendations"));
            unwanted.extend(ids("unwantedRecommendations"));
        }
        let mut seen = HashSet::new();
        wanted.retain(|id| id.contains('.') && !unwanted.contains(id) && seen.insert(id.clone()));
        self.extensions.recommended = wanted;
    }

    /// Something was installed, removed, or turned on or off.
    fn extensions_reloaded(&mut self) {
        self.load_extensions();
        self.apply_settings();
        for document in self.documents.values_mut() {
            let language = document.path().map(|p| self.languages.detect(p, &document.buffer.line(0))).unwrap_or_else(|| document.language.clone());
            document.set_language(&language, &self.languages, &self.config, &self.theme);
        }
        self.restart_servers();
        if let Some(view) = self.settings_view() {
            view.forget();
        }
        self.pages_reloaded();
    }

    // Finding.

    /// The text of the field changed: look for it soon.
    pub fn extensions_changed(&mut self) {
        let wait = if self.extensions.field.is_empty() { 0 } else { 500 };
        self.extensions.due = Some(Instant::now() + Duration::from_millis(wait));
        let from = self.offered_from();
        let field = &self.extensions.field;
        let word = field.text().get(from..field.head).unwrap_or_default().to_string();
        let text = field.text().to_string();
        if word.starts_with('@') {
            let sorted = text.contains("@sort:");
            let one = |name: &str| if name.ends_with(':') { format!("@{name}") } else { format!("@{name} ") };
            let mut all: Vec<String> = FILTERS.iter().map(|f| one(f)).collect();
            all.extend(ORDERS.iter().filter(|_| !sorted).map(|(name, _)| format!("@sort:{name} ")));
            all.extend(CATEGORIES.iter().filter(|_| !text.contains("@category:") || word.starts_with("@category:")).map(|c| format!("@category:\"{}\" ", c.to_lowercase())));
            self.extensions.offers.offer(&word, all.into_iter());
        } else {
            self.extensions.offers.clear();
        }
    }

    /// Where the word at the cursor of the field begins.
    fn offered_from(&self) -> usize {
        let field = &self.extensions.field;
        field.text()[..field.head].rfind(' ').map_or(0, |at| at + 1)
    }

    /// Keys for the names below the field, before the field gets them.
    pub fn extensions_key(&mut self, event: &crate::term::input::KeyEvent) -> bool {
        let from = self.offered_from();
        let taken = self.extensions.offers.key(event, &mut self.extensions.field, from);
        if taken == super::offers::Taken::Written {
            self.extensions_changed();
        }
        taken != super::offers::Taken::No
    }

    pub fn take_offered_filter(&mut self, index: usize) {
        let from = self.offered_from();
        self.extensions.offers.take(index, &mut self.extensions.field, from);
        self.focus = Focus::ExtensionsField;
        self.extensions_changed();
    }

    /// Shows the view with a search in it.
    pub fn open_extension_search(&mut self, text: &str) {
        self.show_viewlet(Viewlet::Extensions, true);
        self.extensions.field.set(text);
        self.extensions.offers.clear();
        self.start_extension_search();
    }

    /// The search that shows becomes that of the field.
    fn start_extension_search(&mut self) {
        self.extensions.due = None;
        let text = self.extensions.field.text().trim().to_string();
        self.read_recommendations();
        if text == self.extensions.search {
            return;
        }
        self.extensions.search = text;
        self.extensions.at = 0;
        self.extensions.turned.clear();
        self.extensions.lists = Default::default();
        // What an earlier search found is let go, but not what stands there without one.
        self.extensions.fetched.retain(|key, _| key.is_empty() || key.starts_with("ids:"));
    }

    /// Asks the gallery for a page of a search unless that was done.
    pub fn ask_gallery(&mut self, key: &str, page: usize) {
        let known = self.extensions.fetched.entry(key.to_string()).or_default();
        if known.error.is_some() || !known.asked.insert(page) {
            return;
        }
        let ids: Option<Vec<String>> = key.strip_prefix("ids:").map(|ids| ids.split(',').filter(|i| !i.is_empty()).map(str::to_string).collect());
        // The languages files with a certain ending are in, which `ext:` asks for as well.
        let endings = store::words(key).into_iter().filter_map(|w| w.trim_start_matches('@').strip_prefix("ext:").map(str::to_string));
        let languages: HashMap<String, String> = endings.map(|e| (e.clone(), self.languages.name(&self.languages.detect(std::path::Path::new(&format!("x.{e}")), "")))).filter(|(_, name)| name != "Plain Text").collect();
        let (text, key) = (key.to_string(), key.to_string());
        self.spawn(
            move || match ids {
                Some(ids) if ids.is_empty() => Ok(store::Found::default()),
                Some(ids) => store::find_all(&ids).map(|list| store::Found { total: list.len(), list }),
                None => store::search(&text, page, &|ending| languages.get(ending).cloned()),
            },
            move |app, found| {
                let Some(known) = app.extensions.fetched.get_mut(&key) else { return };
                known.done = true;
                match found {
                    Ok(found) => {
                        for one in found.list.iter().filter(|f| app.extensions.installed.iter().any(|e| e.is(&f.id))) {
                            app.extensions.listed.insert(one.id.to_lowercase(), Rc::new(one.clone()));
                        }
                        known.rows.resize(found.total.max(known.rows.len()), None);
                        for (at, one) in found.list.into_iter().enumerate() {
                            if let Some(row) = known.rows.get_mut(page * store::PAGE + at) {
                                *row = Some(Rc::new(one));
                            }
                        }
                    }
                    Err(error) => known.error = Some(error),
                }
                app.pages_reloaded();
            },
        );
    }

    /// What was fetched for a search, or that it is on its way, or why it is not there.
    fn fetched_section(&self, title: &'static str, key: String) -> Section {
        let known = self.extensions.fetched.get(&key);
        let note = known.and_then(|k| k.error.as_deref()).map(|error| {
            if error.contains("is there a connection") {
                ("warning", "Unable to search the Marketplace when offline, please check your network connection.".to_string())
            } else {
                ("error", format!("Error while fetching extensions. {error}"))
            }
        });
        let waiting = known.is_none_or(|k| !k.done);
        Section { note: note.or(waiting.then(|| ("", String::new()))), key: Some(key), rows: known.map(|k| k.rows.clone()).unwrap_or_default(), ..Section::of(title, Vec::new()) }
    }

    fn is_builtin_theme(e: &Extension) -> bool {
        e.contributes()["themes"].is_array() || e.contributes()["iconThemes"].is_array()
    }

    /// Orders installed extensions as a search asks.
    fn ordered(&self, mut list: Vec<Rc<Extension>>, order: &str) -> Vec<Rc<Extension>> {
        match order {
            "installs" => list.sort_by_key(|e| std::cmp::Reverse(e.installs.unwrap_or(0))),
            "rating" => list.sort_by(|a, b| b.rating.unwrap_or(0.0).total_cmp(&a.rating.unwrap_or(0.0))),
            "updateDate" => list.sort_by_key(|e| std::cmp::Reverse(e.noted.at.unwrap_or(0))),
            _ => list.sort_by_key(|e| e.name.to_lowercase()),
        }
        list
    }

    /// The lists the search that shows asks for.
    fn sections(&self) -> Vec<Section> {
        let ext = &self.extensions;
        let (text, order) = split_order(&ext.search);
        let lower = text.to_lowercase();
        let asks = |name: &str| store::words(&lower).iter().any(|w| w == name || w.starts_with(&format!("{name}:")));
        let wanted = Wanted::read(&text);
        let local = |title, keep: &dyn Fn(&Extension) -> bool, descriptions: bool| {
            let list = ext.installed.iter().filter(|e| keep(e) && wanted.fits(e, descriptions)).cloned().collect();
            Section::of(title, self.ordered(list, &order))
        };
        let outdated = |e: &Extension| ext.newer.contains_key(&e.id.to_lowercase());
        let recently = |e: &Extension| !outdated(e) && e.noted.updated && e.noted.at.is_some_and(|at| super::now_ms().saturating_sub(at) < 7 * 86_400_000);
        let shown = |name: &str| !self.sidebar.hidden.iter().any(|h| h == name);
        let missing = |ids: &[String]| format!("ids:{}", ids.iter().filter(|id| ext.get(id).is_none()).cloned().collect::<Vec<_>>().join(","));
        if text.is_empty() {
            // Those that need something done come first.
            let mut installed = local("Installed", &|_| true, true);
            if order.is_empty() {
                installed.rows.sort_by_key(|e| !e.as_ref().is_some_and(|e| outdated(e) && ext.is_on(&e.id)));
            }
            let mut out = vec![Section { share: 100.0, shrinks: true, ..installed }];
            if ext.installed.is_empty() {
                out.push(Section { share: 60.0, counts: false, ..self.fetched_section("Popular", String::new()) });
            }
            if order != "updateDate" && shown("Recommended") && !self.config.bool("extensions.showRecommendationsOnlyOnDemand") {
                out.push(Section { share: 40.0, shrinks: true, ..self.fetched_section("Recommended", missing(&ext.recommended[..ext.recommended.len().min(8)])) });
            }
            return out;
        }
        let ids: Vec<String> = store::words(&text).iter().filter_map(|w| w.strip_prefix("@id:").map(str::to_string)).filter(|i| !i.is_empty()).collect();
        if !ids.is_empty() {
            let own = ext.installed.iter().filter(|e| ids.iter().any(|i| e.is(i))).cloned().map(Some);
            let mut found = self.fetched_section("Marketplace", missing(&ids));
            found.rows.splice(0..0, own);
            return vec![found];
        }
        if asks("@updates") {
            return vec![Section { closes: true, ..local("Available Updates", &outdated, false) }, local("Recently Updated", &recently, false)];
        }
        if lower == "@recommended" {
            let workspace = Section { closes: true, ..self.fetched_section("Workspace Recommendations", missing(&ext.recommended)) };
            return vec![workspace, Section::of("Other Recommendations", Vec::new())];
        }
        if asks("@recommended") {
            return vec![self.fetched_section("Marketplace", missing(&ext.recommended))];
        }
        if asks("@builtin") {
            let of = |keep: &dyn Fn(&Extension) -> bool| ext.builtin.iter().filter(|e| keep(e) && wanted.fits(e, false)).cloned().collect::<Vec<_>>();
            if lower != "@builtin" {
                return vec![Section::of("Builtin", of(&|_| !asks("@disabled")))];
            }
            let language = |e: &Extension| !App::is_builtin_theme(e) && e.contributes()["languages"].is_array();
            return vec![
                Section::of("Features", of(&|e| !App::is_builtin_theme(e) && !language(e))),
                Section::of("Themes", of(&App::is_builtin_theme)),
                Section::of("Programming Languages", of(&language)),
            ];
        }
        if asks("@installed") {
            return vec![local("Installed", &|_| true, true)];
        }
        if asks("@contribute") {
            let id = store::words(&text).iter().find_map(|w| w.strip_prefix("@contribute:").map(str::to_string)).unwrap_or_default();
            return vec![Section::of("Installed", ext.installed.iter().chain(&ext.builtin).filter(|e| super::extensionpage::features(e).iter().any(|f| f.id == id)).cloned().collect())];
        }
        for (name, title, keep) in [
            ("@outdated", "Available Updates", &outdated as &dyn Fn(&Extension) -> bool),
            ("@recentlyupdated", "Recently Updated", &recently),
            ("@enabled", "Enabled", &|e| ext.is_on(&e.id)),
            ("@disabled", "Disabled", &|e| !ext.is_on(&e.id)),
            // Nothing here asks for trust or for a restart, and nobody tells what is deprecated.
            ("@workspaceunsupported", "Workspace Unsupported", &|_| false),
            ("@deprecated", "Deprecated", &|_| false),
            ("@restartrequired", "Restart Required", &|_| false),
        ] {
            if asks(name) {
                return vec![local(title, keep, false)];
            }
        }
        let mut found = self.fetched_section("Marketplace", ext.search.clone());
        // What is installed and has the words comes first.
        if order.is_empty() && !store::words(&lower).iter().any(|w| w.contains(':') || w.starts_with('@')) {
            let own: Vec<Rc<Extension>> = ext.installed.iter().filter(|e| wanted.fits(e, true)).cloned().collect();
            if found.note.as_ref().is_some_and(|(_, text)| !text.is_empty()) && !own.is_empty() {
                found.note = found.note.map(|(severity, text)| (severity, format!("{text} Showing local extensions.")));
            }
            found.rows.retain(|r| r.as_ref().is_none_or(|r| !own.iter().any(|o| o.is(&r.id))));
            found.rows.splice(0..0, own.into_iter().map(Some));
        }
        vec![found]
    }

    /// What the heading of the view says beside its name, when one list fills it.
    pub fn extensions_title(&self) -> String {
        let sections = self.sections();
        match sections.as_slice() {
            [one] => format!("Extensions: {}", one.title),
            _ => "Extensions".into(),
        }
    }

    fn row_extension(&self, section: usize, index: usize) -> Option<Rc<Extension>> {
        self.sections().get(section)?.rows.get(index)?.clone()
    }

    /// The one the keyboard is on.
    fn focused_extension(&self) -> Option<Rc<Extension>> {
        self.row_extension(self.extensions.at, self.extensions.lists[self.extensions.at.min(2)].focus?)
    }

    // Turning on and off.

    /// Turns extensions on or off, everywhere or in this folder only.
    pub fn enable_extensions(&mut self, ids: &[String], on: bool, here: bool) {
        let ext = &mut self.extensions;
        for id in ids.iter().map(|i| i.to_lowercase()) {
            ext.off_here.remove(&id);
            ext.on_here.remove(&id);
            match (on, here) {
                (true, true) => drop(ext.on_here.insert(id.clone())),
                (false, true) => drop(ext.off_here.insert(id.clone())),
                (true, false) => drop(ext.off.remove(&id)),
                (false, false) => drop(ext.off.insert(id.clone())),
            }
            ext.said.insert(id, if on { "Enabled" } else { "Disabled" });
        }
        let list = |set: &HashSet<String>| {
            let mut list: Vec<&String> = set.iter().collect();
            list.sort();
            json!(list)
        };
        let (everywhere, local) = (list(&ext.off), json!({"off": list(&ext.off_here), "on": list(&ext.on_here)}));
        let key = self.place_key("extensions");
        self.remember("extensions.disabled", everywhere);
        self.remember(&key, if local == json!({"off": [], "on": []}) { Value::Null } else { local });
        self.extensions_reloaded();
    }

    /// Turns one off, after asking about those that need it.
    pub fn disable_extension(&mut self, id: &str, here: bool) {
        let ids = self.with_pack(id);
        let others: Vec<Rc<Extension>> = self.dependents(&ids).into_iter().filter(|e| self.extensions.is_on(&e.id)).collect();
        if others.is_empty() {
            return self.enable_extensions(&ids, false, here);
        }
        let message = self.dependents_message("disable", "disable all these extensions", id, &others);
        let all: Vec<String> = ids.into_iter().chain(others.iter().map(|e| e.id.clone())).collect();
        self.ask("warning", &message, "", vec![("Disable All", Rc::new(move |app: &mut App| app.enable_extensions(&all, false, here))), ("Cancel", Rc::new(|_: &mut App| {}))]);
    }

    /// An extension and, if it is a pack, those in it that are installed.
    fn with_pack(&self, id: &str) -> Vec<String> {
        let mut out = vec![id.to_string()];
        let mut at = 0;
        while at < out.len() {
            let more = self.extensions.get(&out[at]).map(|e| e.pack()).unwrap_or_default();
            let new: Vec<String> = more.into_iter().filter(|m| self.extensions.get(m).is_some() && !out.iter().any(|o| o.eq_ignore_ascii_case(m))).collect();
            out.extend(new);
            at += 1;
        }
        out
    }

    /// Installed extensions that need one of these, and are none of them.
    fn dependents(&self, ids: &[String]) -> Vec<Rc<Extension>> {
        let among = |id: &str| ids.iter().any(|i| i.eq_ignore_ascii_case(id));
        self.extensions.installed.iter().filter(|e| !among(&e.id) && e.needs().iter().any(|n| among(n))).cloned().collect()
    }

    fn dependents_message(&self, act: &str, question: &str, id: &str, others: &[Rc<Extension>]) -> String {
        let name = self.extensions.get(id).map_or(id, |e| &e.name);
        let who = match others {
            [one] => format!("'{}' extension depends", one.name),
            [one, two] => format!("'{}' and '{}' extensions depend", one.name, two.name),
            [one, two, ..] => format!("'{}', '{}' and other extensions depend", one.name, two.name),
            [] => String::new(),
        };
        format!("Cannot {act} '{name}' extension alone. {who} on this. Do you want to {question}?")
    }

    // Installing.

    /// Installs an extension: `id`, `id@version` or `id@prerelease`.
    pub fn install_extension(&mut self, id: &str) {
        let plain = id.split('@').next().unwrap_or(id).to_string();
        let work = if self.extensions.get(&plain).is_some() { Work::Updating } else { Work::Installing };
        if self.extensions.busy.contains_key(&plain.to_lowercase()) {
            return;
        }
        self.extensions.busy.insert(plain.to_lowercase(), work);
        let id = id.to_string();
        self.spawn(move || store::install(&id, &crate::paths::extensions_dir(), &|_| {}), move |app, result| app.extension_installed(&plain, work, result, true));
    }

    /// Updates several without a word unless something goes wrong.
    fn update_extensions(&mut self, ids: Vec<String>) {
        for id in ids {
            let key = id.to_lowercase();
            if self.extensions.busy.insert(key, Work::Updating).is_none() {
                let own = id.clone();
                self.spawn(move || store::install(&own, &crate::paths::extensions_dir(), &|_| {}), move |app, result| app.extension_installed(&id, Work::Updating, result, false));
            }
        }
    }

    fn extension_installed(&mut self, id: &str, work: Work, result: Result<Extension, String>, asked: bool) {
        let key = id.to_lowercase();
        self.extensions.busy.remove(&key);
        match result {
            Ok(extension) => {
                self.extensions.newer.remove(&key);
                self.extensions.said.insert(key, if work == Work::Installing { "Installed" } else { "Updated" });
                self.extensions_reloaded();
                if asked && work == Work::Installing {
                    self.offer_themes(&extension);
                }
            }
            Err(error) => {
                let name = self.known_extension(id).map_or_else(|| id.to_string(), |e| e.name.clone());
                let doing = if work == Work::Installing { "installing" } else { "updating" };
                let id = id.to_string();
                let again: Action = Rc::new(move |app: &mut App| app.install_extension(&id));
                self.notify("error", &format!("Error while {doing} '{name}' extension. {error}"), vec![("Try Again", again)]);
            }
        }
    }

    /// A theme is installed to be used: those of an extension are offered at once.
    fn offer_themes(&mut self, extension: &Extension) {
        let has = |kind: &str| extension.contributes()[kind].as_array().is_some_and(|a| !a.is_empty());
        if has("themes") {
            self.pick_theme_of(Some(&extension.id));
        } else if has("iconThemes") {
            self.pick_icon_theme("iconThemes", Some(&extension.id));
        } else if has("productIconThemes") {
            self.pick_icon_theme("productIconThemes", Some(&extension.id));
        }
    }

    /// Removes an extension, after asking about those that need it.
    pub fn uninstall_extension(&mut self, id: &str) {
        let ids = self.with_pack(id);
        let others = self.dependents(&ids);
        if others.is_empty() {
            return self.uninstall_all(&ids);
        }
        let message = self.dependents_message("uninstall", "uninstall all these extensions", id, &others);
        let all: Vec<String> = ids.into_iter().chain(others.iter().map(|e| e.id.clone())).collect();
        self.ask("warning", &message, "", vec![("Uninstall All", Rc::new(move |app: &mut App| app.uninstall_all(&all))), ("Cancel", Rc::new(|_: &mut App| {}))]);
    }

    fn uninstall_all(&mut self, ids: &[String]) {
        for id in ids {
            match store::uninstall(id, &crate::paths::extensions_dir()) {
                Ok(gone) => {
                    let key = gone.id.to_lowercase();
                    self.extensions.newer.remove(&key);
                    self.extensions.said.insert(key, "Uninstalled");
                }
                Err(error) => self.error(&error),
            }
        }
        self.extensions_reloaded();
    }

    pub fn install_from_file(&mut self) {
        let start = crate::paths::home().join("");
        let wanted = super::filedialog::Wanted { title: "Install from VSIX", ok: "Install", files: true, folders: false, save: false, start };
        self.ask_file(wanted, |app, path| app.install_vsix(path));
    }

    pub fn install_vsix(&mut self, file: PathBuf) {
        let name = super::editors::file_name(&file);
        self.spawn(move || store::install_file(&file, &crate::paths::extensions_dir()), move |app, result| match result {
            Ok(extension) => {
                app.extensions.said.insert(extension.id.to_lowercase(), "Installed");
                app.extensions_reloaded();
                app.inform("Completed installing extension.");
                app.offer_themes(&extension);
            }
            Err(error) => app.error(&format!("Error while installing '{name}' extension. {error}")),
        });
    }

    /// What is known of an extension: installed, or found.
    pub fn known_extension(&self, id: &str) -> Option<Rc<Extension>> {
        let found = || self.extensions.fetched.values().flat_map(|f| f.rows.iter().flatten()).find(|e| e.is(id));
        self.extensions.get(id).or_else(found).cloned()
    }

    // Updates.

    /// Asks the gallery for newer versions of what is installed. `asked` is whether a person wants
    /// to hear how it went.
    pub fn check_extensions(&mut self, asked: bool) {
        let ids: Vec<String> = self.extensions.installed.iter().map(|e| e.id.clone()).collect();
        if ids.is_empty() {
            if asked {
                self.inform("All extensions are up to date.");
            }
            return;
        }
        let have: Vec<(String, String, Noted)> = self.extensions.installed.iter().map(|e| (e.id.clone(), e.version.clone(), e.noted.clone())).collect();
        self.spawn(
            move || {
                let listed = store::find_all(&ids)?;
                let newer = listed.clone().into_iter().filter_map(|found| {
                    let (_, version, noted) = have.iter().find(|(id, ..)| found.is(id))?;
                    let is_newer = |v: &str| store::compare_versions(v, version).is_gt();
                    if !is_newer(&found.version) {
                        return None;
                    }
                    // Somebody who has releases is not offered a pre-release.
                    let found = if found.prerelease && !noted.prerelease { store::newest(&found.id, false).ok().filter(|f| !f.prerelease)? } else { found };
                    is_newer(&found.version).then_some(found)
                });
                let newer: Vec<Extension> = newer.collect();
                Ok::<_, String>((listed, newer))
            },
            move |app, found| match found {
                Ok((listed, newer)) => {
                    app.extensions.listed.extend(listed.into_iter().map(|e| (e.id.to_lowercase(), Rc::new(e))));
                    app.extensions.newer = newer.into_iter().filter(|f| app.extensions.get(&f.id).is_some()).map(|f| (f.id.to_lowercase(), Rc::new(f))).collect();
                    app.pages_reloaded();
                    app.extensions_checked(asked);
                }
                Err(error) if asked => app.error(&format!("Error while fetching extensions. {error}")),
                Err(_) => {}
            },
        );
    }

    /// Updates what may be updated by itself, and tells who asked about the rest.
    fn extensions_checked(&mut self, asked: bool) {
        let now = super::now_ms();
        let delay = (self.config.number("extensions.autoUpdateDelay").max(0.0) * 3_600_000.0) as u64;
        let auto = self.config.str("extensions.autoUpdate") == "on";
        let ext = &self.extensions;
        let ready: Vec<String> = ext
            .newer
            .values()
            .filter(|n| auto && ext.is_on(&n.id) && ext.get(&n.id).is_some_and(|e| !e.noted.pinned) && n.released.is_none_or(|at| now.saturating_sub(at) >= delay))
            .map(|n| n.id.clone())
            .collect();
        let left = ext.newer.len() - ready.len();
        self.update_extensions(ready);
        if !asked {
            return;
        }
        match self.extensions.newer.len() {
            0 => drop(self.notify("info", "All extensions are up to date.", vec![])),
            _ if left == 0 => {}
            _ => self.open_extension_search("@updates"),
        }
    }

    /// Whether a certain extension updates by itself.
    pub fn updates_itself(&self, id: &str) -> bool {
        self.config.str("extensions.autoUpdate") == "on" && self.extensions.get(id).is_none_or(|e| !e.noted.pinned)
    }

    pub fn toggle_auto_update(&mut self, id: &str) {
        let Some(extension) = self.extensions.get(id).cloned() else { return };
        let note = Noted { pinned: !extension.noted.pinned, ..extension.noted.clone() };
        store::note_down(&extension.id, &crate::paths::extensions_dir(), &note);
        self.extensions_reloaded();
        if !note.pinned {
            self.extensions_checked(false);
        }
    }

    /// The program runs for a while: see to updates, and to what the folder recommends.
    pub fn look_after_extensions(&mut self) {
        if self.config.bool("extensions.autoCheckUpdates") && !self.extensions.installed.is_empty() {
            self.check_extensions(false);
        }
        self.recommend_extensions();
    }

    /// Offers what the folder recommends and is not installed, unless that is not wanted.
    fn recommend_extensions(&mut self) {
        let missing: Vec<String> = self.extensions.recommended.iter().filter(|id| self.extensions.get(id).is_none()).cloned().collect();
        let never = self.place_key("extensions.quiet");
        if missing.is_empty() || self.config.bool("extensions.ignoreRecommendations") || !self.store.get(&never).is_null() {
            return;
        }
        self.spawn(
            move || store::find_all(&missing).unwrap_or_default(),
            move |app, found| {
                if found.is_empty() {
                    return;
                }
                let mut publishers: Vec<&str> = Vec::new();
                found.iter().for_each(|e| if !publishers.contains(&e.publisher.as_str()) { publishers.push(&e.publisher) });
                let what = match (found.as_slice(), publishers.as_slice()) {
                    ([one], _) => format!("'{}' extension from {}", one.name, one.publisher),
                    (_, [one]) => format!("extensions from {one}"),
                    (_, [one, two]) => format!("extensions from {one} and {two}"),
                    (_, [one, two, ..]) => format!("extensions from {one}, {two} and others"),
                    _ => return,
                };
                let ids: Vec<String> = found.iter().map(|e| e.id.clone()).collect();
                let install: Action = Rc::new(move |app: &mut App| ids.iter().for_each(|id| app.install_extension(id)));
                let show: Action = Rc::new(|app: &mut App| app.open_extension_search("@recommended"));
                let quiet: Action = Rc::new(move |app: &mut App| app.remember(&never, json!(true)));
                let id = app.notify("info", &format!("Do you want to install the recommended {what} for this repository?"), vec![("Install", install), ("Show Recommendations", show)]);
                app.offer_also(id, "Don't Show Again for this Repository", quiet);
            },
        );
    }

    pub fn close_extension_pages(&mut self) {
        let pages = self.groups.iter().flat_map(|g| &g.tabs).filter(|t| matches!(t.content, Content::Extension(_))).map(|t| t.id).collect();
        self.close_tabs(pages);
    }

    /// Takes an extension into what the folder recommends, or out of it.
    fn recommend(&mut self, id: &str, on: bool) {
        let Some(path) = self.folders.first().map(|f| f.join(".vscode/extensions.json")) else { return };
        let source = self.files.read(&path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_else(|_| "{}".into());
        let mut list: Vec<String> = crate::jsonc::parse(&source).map(|v| v["recommendations"].as_array().into_iter().flatten().filter_map(|i| i.as_str().map(str::to_string)).collect()).unwrap_or_default();
        list.retain(|i| !i.eq_ignore_ascii_case(id));
        if on {
            list.push(id.to_string());
        }
        if let Err(error) = self.files.write(&path, crate::jsonc::set_key(&source, "recommendations", &json!(list)).as_bytes()) {
            self.error(&format!("Unable to write '{}': {error}", self.relative(&path)));
        }
        self.read_recommendations();
        self.look_at(&path);
        self.refresh_explorer();
    }

    /// Opens the file with what the folder recommends, making it if there is none.
    fn configure_recommendations(&mut self) {
        let Some(path) = self.folders.first().map(|f| f.join(".vscode/extensions.json")) else { return self.inform("Open a folder first.") };
        if !self.files.exists(&path) {
            const START: &str = "{\n\t// See https://go.microsoft.com/fwlink/?LinkId=827846 to learn about workspace recommendations.\n\t// Extension identifier format: ${publisher}.${name}. Example: vscode.csharp\n\n\t// List of extensions which should be recommended for users of this workspace.\n\t\"recommendations\": [\n\t\t\n\t],\n\t// List of extensions recommended by VS Code that should not be recommended for users of this workspace.\n\t\"unwantedRecommendations\": [\n\t\t\n\t]\n}";
            if let Err(error) = self.files.write(&path, START.as_bytes()) {
                return self.error(&format!("Unable to create 'extensions.json' file inside the '.vscode' folder ({error})."));
            }
            self.refresh_explorer();
        }
        self.open(&path, Show::default());
    }

    // Commands.

    /// Commands about extensions that work from anywhere. False when `id` is none of them.
    pub fn extension_command(&mut self, id: &str) -> bool {
        let Some(id) = id.strip_prefix("workbench.extensions.") else { return false };
        let every = |app: &App| app.extensions.installed.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        match id.strip_prefix("action.").unwrap_or(id) {
            "focusExtensionsView" => self.show_viewlet(Viewlet::Extensions, true),
            "installExtensions" => self.pick_extension(),
            "showInstalledExtensions" | "installedExtensions" => self.open_extension_search("@installed "),
            "showPopularExtensions" => self.open_extension_search("@popular "),
            "recentlyPublishedExtensions" => self.open_extension_search("@recentlyPublished "),
            "showRecommendedExtensions" => self.open_extension_search("@recommended "),
            "listBuiltInExtensions" => self.open_extension_search("@builtin "),
            "extensionUpdates" => self.open_extension_search("@updates"),
            "showEnabledExtensions" => self.open_extension_search("@enabled "),
            "showDisabledExtensions" => self.open_extension_search("@disabled "),
            "listWorkspaceUnsupportedExtensions" => self.open_extension_search("@workspaceUnsupported"),
            "showRecommendedKeymapExtensions" => self.open_extension_search("@category:\"keymaps\" "),
            "showLanguageExtensions" => self.open_extension_search("@category:\"programming languages\" @sort:installs "),
            "clearExtensionsSearchResults" => {
                self.show_viewlet(Viewlet::Extensions, true);
                self.extensions.field.set("");
                self.extensions.offers.clear();
                self.start_extension_search();
            }
            "refreshExtension" => {
                self.extensions.fetched.clear();
                self.extensions.said.clear();
                self.extensions_reloaded();
                if self.config.bool("extensions.autoCheckUpdates") {
                    self.check_extensions(false);
                }
            }
            "checkForUpdates" => self.check_extensions(true),
            "updateAllExtensions" => {
                let ids = self.extensions.newer.values().map(|n| n.id.clone()).collect();
                self.update_extensions(ids);
            }
            "enableAutoUpdate" => self.ask_auto_update(true),
            "disableAutoUpdate" => self.ask_auto_update(false),
            "enableAll" => self.enable_extensions(&every(self), true, false),
            "enableAllWorkspace" => self.enable_extensions(&every(self), true, true),
            "disableAll" => self.enable_extensions(&every(self), false, false),
            "disableAllWorkspace" => self.enable_extensions(&every(self), false, true),
            "installVSIX" => self.install_from_file(),
            "installWorkspaceRecommendedExtensions" => {
                let missing: Vec<String> = self.extensions.recommended.iter().filter(|i| self.extensions.get(i).is_none()).cloned().collect();
                missing.iter().for_each(|id| self.install_extension(id));
            }
            "configureWorkspaceFolderRecommendedExtensions" | "configureWorkspaceRecommendedExtensions" => self.configure_recommendations(),
            "install.specificVersion" => self.pick_version_of(),
            _ => return false,
        }
        true
    }

    fn ask_auto_update(&mut self, on: bool) {
        let set = move |app: &mut App| {
            for extension in app.extensions.installed.clone() {
                if extension.noted.pinned {
                    store::note_down(&extension.id, &crate::paths::extensions_dir(), &Noted { pinned: false, ..extension.noted.clone() });
                }
            }
            app.write_setting("extensions.autoUpdate", json!(if on { "on" } else { "off" }));
            app.extensions_reloaded();
            app.extensions_checked(false);
        };
        let message = format!("Do you want to {} auto update for extensions?", if on { "enable" } else { "disable" });
        self.ask("info", &message, "This will reset any auto update settings you have set for individual extensions.", vec![("Yes", Rc::new(set)), ("Cancel", Rc::new(|_: &mut App| {}))]);
    }

    /// Asks which extension to install, by its name.
    fn pick_extension(&mut self) {
        self.prompt("Type an extension name to install or search.", "", |_, _| None, |app, text| {
            if !text.trim().is_empty() {
                app.open_extension_search(text.trim());
            }
        });
    }

    /// Asks which of the installed extensions is to be had in another version.
    fn pick_version_of(&mut self) {
        let items = self.extensions.installed.iter().map(|e| {
            let id = e.id.clone();
            Item::new(e.name.clone(), move |app: &mut App| app.pick_version(&id)).describe(e.id.clone()).detail(e.description.clone())
        });
        let items: Vec<Item> = items.collect();
        self.pick("Select extension", items);
    }

    /// Lists the versions of an extension there are, to install one of them.
    pub fn pick_version(&mut self, id: &str) {
        let id = id.to_string();
        let have = self.extensions.get(&id).map(|e| e.version.clone());
        let mut quick = Quick::pick("Select Version to Install", Vec::new());
        quick.busy = true;
        self.open_quick(quick);
        let asked = id.clone();
        self.spawn(move || store::versions(&asked), move |app, found| {
            let waiting = app.quick.as_ref().is_some_and(|q| q.busy && q.placeholder == "Select Version to Install");
            if !waiting {
                return;
            }
            let found = match found {
                Ok(found) if !found.is_empty() => found,
                Ok(_) => {
                    app.close_quick(true);
                    return app.inform("This extension has no other versions.");
                }
                Err(error) => {
                    app.close_quick(true);
                    return app.error(&format!("Error while fetching extensions. {error}"));
                }
            };
            let now = super::now_ms() / 1000;
            let items = found.into_iter().map(|v| {
                let mut about = v.released.map(|at| crate::git::ago((at / 1000) as i64, now as i64)).unwrap_or_default();
                if v.prerelease {
                    about.push_str(" (pre-release)");
                }
                if have.as_deref() == Some(&v.version) {
                    about.push_str(" (current)");
                }
                let wanted = format!("{id}@{}", v.version);
                Item::new(v.version, move |app: &mut App| app.install_extension(&wanted)).describe(about)
            });
            let items = items.collect();
            if let Some(quick) = &mut app.quick {
                quick.busy = false;
                quick.all = items;
                quick.filter();
            }
        });
    }

    // Menus.

    fn entries(&self, groups: Vec<Vec<Entry>>) -> Vec<Entry> {
        let mut out: Vec<Entry> = Vec::new();
        for group in groups.into_iter().filter(|g| !g.is_empty()) {
            if !out.is_empty() {
                out.push(Entry::Separator);
            }
            out.extend(group);
        }
        out
    }

    /// Everything that can be done with an extension.
    pub fn manage_entries(&self, extension: &Rc<Extension>) -> Vec<Entry> {
        let of = |label: &str, act: fn(&mut App, &str)| {
            let id = extension.id.clone();
            Entry::action(label, move |app: &mut App| act(app, &id))
        };
        let id = extension.id.as_str();
        let own = self.extensions.get(id);
        let low = id.to_lowercase();
        let ext = &self.extensions;
        let on = ext.is_on(id);
        let has = |key: &str| own.is_some_and(|e| e.contributes()[key].as_array().is_some_and(|a| !a.is_empty()));
        let recommended = ext.recommended.contains(&low);
        let copy_all = extension.clone();
        let mut themes = Vec::new();
        if on && has("themes") {
            themes.push(of("Set Color Theme", |app, id| app.pick_theme_of(Some(id))));
        }
        if on && has("iconThemes") {
            themes.push(of("Set File Icon Theme", |app, id| app.pick_icon_theme("iconThemes", Some(id))));
        }
        if on && has("productIconThemes") {
            themes.push(of("Set Product Icon Theme", |app, id| app.pick_icon_theme("productIconThemes", Some(id))));
        }
        let copy = vec![
            Entry::action("Copy", move |app: &mut App| {
                let e = &copy_all;
                app.clipboard.write_text(&format!("Name: {}\nId: {}\nDescription: {}\nVersion: {}\nPublisher: {}\nVS Marketplace Link: {}", e.name, e.id, e.description, e.version, e.publisher, store::page(&e.id)));
            }),
            of("Copy Extension ID", |app, id| app.clipboard.write_text(id)),
            of("Copy Link", |app, id| app.clipboard.write_text(&store::page(id))),
        ];
        let recommend = if self.folders.is_empty() || extension.builtin {
            Vec::new()
        } else if recommended {
            vec![of("Remove from Workspace Recommendations", |app, id| app.recommend(id, false))]
        } else {
            vec![of("Add to Workspace Recommendations", |app, id| app.recommend(id, true))]
        };
        if extension.builtin {
            return self.entries(vec![copy]);
        }
        if own.is_none() {
            return self.entries(vec![vec![of("Install Specific Version...", App::pick_version)], copy, recommend]);
        }
        let here = !self.folders.is_empty();
        let off_everywhere = ext.off.contains(&low);
        let mut configure = Vec::new();
        if own.is_some_and(|e| e.configuration().any(|g| g["properties"].as_object().is_some_and(|p| !p.is_empty()))) {
            configure.push(of("Settings", |app, id| app.open_settings(&format!("@ext:{id}"))));
        }
        if has("keybindings") {
            configure.push(of("Keyboard Shortcuts", |app, id| app.open_keybindings(&format!("@ext:{id}"))));
        }
        let wants_early = own.is_some_and(|e| e.noted.prerelease);
        let mut versions = vec![of("Install Specific Version...", App::pick_version)];
        if wants_early {
            versions.insert(0, of("Switch to Release Version", |app, id| app.install_extension(&format!("{id}@release"))));
        }
        versions.push(of("Uninstall", App::uninstall_extension));
        self.entries(vec![
            themes,
            vec![
                of("Enable", |app, id| app.enable_extensions(&[id.to_string()], true, false)).enabled(!on || off_everywhere),
                of("Enable (Workspace)", |app, id| app.enable_extensions(&[id.to_string()], true, true)).enabled(!on && here),
            ],
            vec![of("Disable", |app, id| app.disable_extension(id, false)).enabled(on), of("Disable (Workspace)", |app, id| app.disable_extension(id, true)).enabled(on && here)],
            vec![of("Auto Update", App::toggle_auto_update).checked(self.updates_itself(id)).enabled(self.config.str("extensions.autoUpdate") == "on")],
            versions,
            copy,
            configure,
            recommend,
        ])
    }

    /// The menu of a row under the mouse.
    pub fn extension_menu(&mut self, section: usize, index: usize) {
        let Some(extension) = self.row_extension(section, index) else { return };
        let entries = self.manage_entries(&extension);
        let at = self.mouse;
        self.open_menu(Menu::new(at, entries));
    }

    /// The choice between a release and a pre-release.
    pub fn install_menu(&mut self, id: &str) {
        let one = |label: &str, what: &str| {
            let id = format!("{id}{what}");
            Entry::action(label, move |app: &mut App| app.install_extension(&id))
        };
        let own = id.to_string();
        let entries = vec![one("Install Release Version", "@release"), one("Install Pre-Release Version", "@prerelease"), Entry::action("Install Specific Version...", move |app: &mut App| app.pick_version(&own))];
        let at = self.mouse;
        self.open_menu(Menu::new(at, entries));
    }

    /// The menu behind the funnel in the search box.
    fn filter_menu(&mut self) {
        let search = |label: &str, text: String| Entry::action(label, move |app: &mut App| app.open_extension_search(&text));
        let command = |label: &str, id: &'static str| Entry::command(self, label, id);
        let (text, order) = split_order(self.extensions.field.text());
        let builtin = text.trim() == "@builtin";
        let local = text.is_empty() || ["@installed", "@enabled", "@disabled", "@outdated", "@recentlyUpdated"].iter().any(|f| text.contains(f));
        let orders = ORDERS.iter().map(|(name, label)| {
            let text = format!("{text}{}@sort:{name}", if text.is_empty() { "" } else { " " });
            search(label, text).checked(order == *name).enabled(!builtin && (*name != "updateDate" || local))
        });
        let entries = self.entries(vec![
            vec![command("Most Popular", "workbench.extensions.action.showPopularExtensions"), command("Recently Published", "workbench.extensions.action.recentlyPublishedExtensions"), command("Recommended", "workbench.extensions.action.showRecommendedExtensions")],
            vec![Entry::submenu("Category", CATEGORIES.iter().map(|c| search(c, format!("@category:\"{}\"", c.to_lowercase()))).collect())],
            vec![
                command("Installed", "workbench.extensions.action.installedExtensions"),
                command("Updates", "workbench.extensions.action.extensionUpdates"),
                command("Built-in", "workbench.extensions.action.listBuiltInExtensions"),
                command("Enabled", "workbench.extensions.action.showEnabledExtensions"),
                command("Disabled", "workbench.extensions.action.showDisabledExtensions"),
                command("Workspace Unsupported", "workbench.extensions.action.listWorkspaceUnsupportedExtensions"),
            ],
            vec![Entry::submenu("Sort By", orders.collect())],
        ]);
        let at = self.regions.iter().rev().find(|r| r.hit == Hit::ExtensionFilter).map_or(self.mouse, |r| (r.rect.x, r.rect.bottom()));
        self.open_menu(Menu::new(at, entries));
    }

    /// The menu behind the `...` of the view.
    pub fn extensions_more(&mut self) {
        let command = |label: &str, id: &'static str| Entry::command(self, label, &format!("workbench.extensions.action.{id}"));
        let auto = self.config.str("extensions.autoUpdate") == "on";
        let shown = !self.sidebar.hidden.iter().any(|h| h == "Recommended");
        let toggle = |app: &mut App| match app.sidebar.hidden.iter().position(|h| h == "Recommended") {
            Some(at) => drop(app.sidebar.hidden.remove(at)),
            None => app.sidebar.hidden.push("Recommended".into()),
        };
        let some = !self.extensions.installed.is_empty();
        let entries = self.entries(vec![
            vec![
                Entry::submenu("Views", vec![Entry::action("Installed", |_| {}).checked(true).enabled(false), Entry::action("Recommended", toggle).checked(shown)]),
                command("Check for Extension Updates", "checkForUpdates"),
                command("Update All Extensions", "updateAllExtensions").enabled(!self.extensions.newer.is_empty()),
                if auto { command("Disable Auto Update for Extensions", "disableAutoUpdate") } else { command("Enable Auto Update for Extensions", "enableAutoUpdate") },
            ],
            vec![command("Enable All Extensions", "enableAll").enabled(some), command("Disable All Installed Extensions", "disableAll").enabled(some)],
            vec![command("Install from VSIX...", "installVSIX")],
        ]);
        let (x, y) = self.mouse;
        self.open_menu(Menu::new((x, y + 2.0), entries));
    }

    // Input.

    pub fn extensions_command(&mut self, id: &str) -> bool {
        let count = |app: &App, section: usize| app.sections().get(section).map_or(0, |s| s.rows.len());
        if self.focus == Focus::ExtensionsField {
            if !matches!(id, "list.focusDown" | "cursorDown" | "widgetNavigation.focusNext") || !self.extensions.offers.is_empty() {
                return false;
            }
            if let Some(section) = (0..3).find(|s| count(self, *s) > 0) {
                self.extensions.at = section;
                let list = &mut self.extensions.lists[section];
                list.focus_on(list.focus.unwrap_or(0));
                self.focus = Focus::Extensions;
            }
            return true;
        }
        if self.focus != Focus::Extensions {
            return false;
        }
        let at = self.extensions.at.min(2);
        match id {
            "widgetNavigation.focusPrevious" => self.focus = Focus::ExtensionsField,
            "list.select" | "list.selectAndPreserveFocus" | "list.toggleExpand" => {
                if let Some(extension) = self.focused_extension() {
                    self.show_extension(extension, id != "list.select");
                    if id == "list.select" {
                        self.focus_editor();
                    }
                }
            }
            "list.showContextMenu" | "editor.action.showContextMenu" => {
                if let Some(index) = self.extensions.lists[at].focus {
                    self.extension_menu(at, index);
                }
            }
            _ => return self.extensions.lists[at].command(id),
        }
        true
    }

    pub fn press_extension(&mut self, section: usize, index: usize, count: u32) {
        self.focus = Focus::Extensions;
        self.extensions.at = section;
        self.extensions.offers.clear();
        for (at, list) in self.extensions.lists.iter_mut().enumerate() {
            list.focus = (at == section).then_some(index);
        }
        if let Some(extension) = self.row_extension(section, index) {
            self.show_extension(extension, count < 2);
        }
    }

    /// Opens or closes the list below a heading.
    pub fn press_extension_head(&mut self, title: &'static str) {
        if !self.extensions.turned.remove(title) {
            self.extensions.turned.insert(title);
        }
    }

    /// The buttons of a row: 0 installs or updates, 1 offers versions, 2 is the gear.
    pub fn extension_button(&mut self, section: usize, index: usize, part: u8) {
        let Some(extension) = self.row_extension(section, index) else { return };
        match part {
            0 => {
                let new = self.extensions.get(&extension.id).is_none();
                self.install_extension(&extension.id);
                if new {
                    self.show_extension(extension, true);
                }
            }
            1 => self.install_menu(&extension.id),
            _ => self.extension_menu(section, index),
        }
    }

    /// Shows the page of an extension that is installed.
    pub fn show_installed(&mut self, id: &str) {
        if let Some(extension) = self.extensions.get(id).cloned() {
            self.show_extension(extension, false);
        }
    }

    pub fn show_extension(&mut self, extension: Rc<Extension>, preview: bool) {
        let open = self.groups.iter().find_map(|g| g.tabs.iter().position(|t| matches!(&t.content, Content::Extension(d) if d.entry.is(&extension.id))).map(|at| (g.id, at)));
        if let Some((group, at)) = open {
            self.active_group = group;
            self.group_mut().activate(at);
            if let Some(tab) = self.group_mut().tab_mut().filter(|_| !preview) {
                tab.preview = false;
            }
            return;
        }
        let details = super::extensionpage::Details::new(self.best_known(extension));
        self.open_content(Content::Extension(Box::new(details)), &Show { preview, keep_focus: true, ..Show::default() });
    }

    /// What is installed is known better from the disk, but has no numbers.
    pub fn best_known(&self, extension: Rc<Extension>) -> Rc<Extension> {
        match self.extensions.get(&extension.id) {
            Some(own) => Rc::new((**own).clone().with_numbers_of(self.extensions.listed.get(&own.id.to_lowercase()).unwrap_or(&extension))),
            None => extension,
        }
    }

    // Painting.

    pub fn paint_extensions(&mut self, p: &mut Painter<Hit>, rect: Rect) {
        match self.extensions.due {
            Some(at) if at <= Instant::now() => self.start_extension_search(),
            Some(at) => self.wake_in(at.saturating_duration_since(Instant::now())),
            None => {}
        }
        if self.extensions.search.contains("@builtin") && self.extensions.builtin.is_empty() {
            self.extensions.builtin = Extension::builtin().into_iter().map(Rc::new).collect();
        }
        let theme = self.theme.clone();
        let place = Rect::new(rect.x + 20.0, rect.y + 5.0, rect.w - 32.0, 26.0);
        let look = Look { placeholder: "Search Extensions in Marketplace", focused: self.focus == Focus::ExtensionsField, size: 13.0, invalid: false, right: 48.0, letters: Letters::Typed };
        self.extensions.field.paint(p, place, &theme, look, Hit::ExtensionsField);
        let icon = theme.color("icon.foreground");
        self.paint_action(p, Rect::new(place.right() - 45.0, place.y + 2.0, 22.0, 22.0), "clear-all", icon, "Clear Extensions Search Results", Hit::command("workbench.extensions.action.clearExtensionsSearchResults"));
        self.paint_action(p, Rect::new(place.right() - 23.0, place.y + 2.0, 22.0, 22.0), "filter", icon, "Filter Extensions...", Hit::ExtensionFilter);
        let body = Rect::new(rect.x, place.bottom() + 10.0, rect.w, (rect.bottom() - place.bottom() - 10.0).max(0.0));
        let sections = self.sections();
        let waits = |s: &Section| matches!(&s.note, Some(("", _)));
        if sections.iter().any(waits) || !self.extensions.busy.is_empty() {
            super::frame::paint_progress(p, Rect::new(rect.x, rect.y - 1.0, rect.w, 2.0), self.started, theme.color("progressBar.background"));
            self.wake_in(Duration::from_millis(33));
        }
        let mut icons = Vec::new();
        let single = sections.len() == 1;
        let turned = self.extensions.turned.clone();
        let is_open = |s: &Section| (s.closes && s.rows.is_empty()) == turned.contains(s.title);
        let has_body = |s: &Section| is_open(s) && !(s.shrinks && s.rows.is_empty() && s.note.as_ref().is_none_or(|(_, text)| text.is_empty()));
        let shares: f32 = sections.iter().filter(|s| has_body(s)).map(|s| s.share).sum();
        let room = (body.h - if single { 0.0 } else { HEAD * sections.len() as f32 }).max(0.0);
        // Where nothing takes the room, the later headings lie at the bottom as if the first did.
        let spare = if shares == 0.0 { room } else { 0.0 };
        let mut y = body.y;
        for (at, section) in sections.iter().enumerate().take(3) {
            if !single {
                let line = Rect::new(body.x, y, body.w, HEAD);
                self.paint_extension_heading(p, line, section, is_open(section), at == 0);
                y += HEAD;
            }
            let height = if has_body(section) { (room * section.share / shares.max(1.0)).round() } else if at == 0 && is_open(section) { spare } else { 0.0 };
            let place = Rect::new(body.x, y, body.w, height.min((body.bottom() - y).max(0.0)));
            y += height;
            if height > 0.0 {
                self.paint_extension_list(p, at, place, section, &mut icons);
            }
            if let Some(key) = &section.key {
                self.ask_gallery(key, 0);
            }
        }
        self.want_images(&icons, Some("/"), ICON_IMAGE);
        if self.focus == Focus::ExtensionsField {
            let from = self.offered_from();
            let before = &self.extensions.field.text()[..from.min(self.extensions.field.text().len())];
            let x = place.x + 7.0 + p.measure(before, crate::gfx::reading_font(13.0));
            // They may stick out of the side bar, so they are painted with what lies over it.
            self.offers_at = Some((x, place.bottom() + 1.0));
        }
    }

    /// The names offered below the search box, over whatever is beside the side bar.
    pub fn paint_extension_offers(&mut self, p: &mut Painter<Hit>) {
        if let Some(at) = self.offers_at.take().filter(|_| self.focus == Focus::ExtensionsField && self.shows(Viewlet::Extensions)) {
            let theme = self.theme.clone();
            self.extensions.offers.paint(p, at, 430.0, &theme, Hit::ExtensionOffer);
        }
    }

    fn paint_extension_heading(&self, p: &mut Painter<Hit>, line: Rect, section: &Section, open: bool, first: bool) {
        let theme = &self.theme;
        p.fill(line, theme.color("sideBarSectionHeader.background"));
        if !first && let Some(border) = theme.get("sideBarSectionHeader.border") {
            p.hline(line.x, line.y, line.w, border);
        }
        p.icon(Rect::new(line.x + 2.0, line.y, 16.0, line.h), codicon(if open { "chevron-down" } else { "chevron-right" }), 16.0, theme.color("icon.foreground"));
        let ink = Ink::new(11.0, theme.get("sideBarSectionHeader.foreground").unwrap_or(theme.color("sideBar.foreground")));
        p.region(line, Hit::ExtensionHead(section.title), Pointer::Hand);
        let mut right = line.right() - 12.0;
        if section.counts {
            right -= self.paint_count(p, right, line, section.rows.len()) + 6.0;
        }
        let tools: &[(&str, &str, &'static str)] = match section.title {
            "Available Updates" if !section.rows.is_empty() => &[("cloud-download", "Update All Extensions", "workbench.extensions.action.updateAllExtensions")],
            "Workspace Recommendations" => &[
                ("pencil", "Configure Recommended Extensions (Workspace Folder)", "workbench.extensions.action.configureWorkspaceFolderRecommendedExtensions"),
                ("cloud-download", "Install Workspace Recommended Extensions", "workbench.extensions.action.installWorkspaceRecommendedExtensions"),
            ],
            _ => &[],
        };
        for (icon, tooltip, command) in tools {
            self.paint_action(p, Rect::new(right - 22.0, line.y, 22.0, 22.0), icon, theme.color("icon.foreground"), tooltip, Hit::command(command));
            right -= 24.0;
        }
        p.text_fit(Rect::new(line.x + 20.0, line.y, right - line.x - 24.0, line.h), &section.title.to_uppercase(), ink);
    }

    fn paint_extension_list(&mut self, p: &mut Painter<Hit>, at: usize, place: Rect, section: &Section, icons: &mut Vec<String>) {
        let theme = self.theme.clone();
        let area = Area::Extensions(at as u8);
        p.region(place, Hit::Scroll(area), Pointer::Default);
        let mut list = place;
        let said = match &section.note {
            Some((severity, text)) if !text.is_empty() => Some((*severity, text.as_str())),
            None if section.rows.is_empty() => Some(("", "No extensions found.")),
            _ => None,
        };
        if let Some((severity, text)) = said {
            let mut left = place.x + 25.0;
            if !severity.is_empty() {
                let color = theme.color(if severity == "error" { "editorError.foreground" } else { "editorWarning.foreground" });
                p.icon(Rect::new(place.x + 20.0, place.y + 5.0, 16.0, 18.0), codicon(severity), 16.0, color);
                left += 16.0;
            }
            let ink = Ink::new(13.0, theme.color("sideBar.foreground"));
            let mut y = place.y + 5.0;
            for line in wrap(p, text, ink, place.right() - 9.0 - left) {
                p.text(Rect::new(left, y, place.w, 18.2), &line, ink);
                y += 18.2;
            }
            list = Rect::new(place.x, y + 5.0, place.w, (place.bottom() - y - 5.0).max(0.0));
        }
        self.extensions.lists[at].row = Some(ROW);
        self.extensions.lists[at].layout(section.rows.len(), list.h);
        let mut missing = HashSet::new();
        p.clipped(list, |p| {
            for index in self.extensions.lists[at].visible() {
                let line = self.extensions.lists[at].rect(list, index);
                match &section.rows[index] {
                    Some(extension) => {
                        icons.extend(extension.icon.clone());
                        let on = self.extensions.at == at && self.extensions.lists[at].focus == Some(index);
                        let hit = |part: Option<u8>| part.map_or(Hit::Extension(at, index), |part| Hit::ExtensionButton(at, index, part));
                        self.paint_extension_row(p, line, extension, on, on && self.focus == Focus::Extensions, &hit);
                    }
                    None => drop(missing.insert(index / store::PAGE)),
                }
            }
        });
        if let Some(key) = &section.key {
            for page in missing {
                self.ask_gallery(key, page);
            }
        }
        let state = self.bar_state(list, &area);
        self.extensions.lists[at].paint_scrollbar(p, list, &theme, state, Hit::Scrollbar(area));
    }

    /// The picture of an extension, or the one that stands for those without.
    pub fn paint_extension_icon(&self, p: &mut Painter<Hit>, place: Rect, extension: &Extension, fade: f32) {
        match extension.icon.as_ref().and_then(|i| self.images.get(i)).and_then(|i| i.clone()) {
            Some(image) => p.image_faded(place, &image, fade),
            None => p.icon(place, codicon("extensions-large"), place.w, self.color("icon.foreground").alpha(self.color("icon.foreground").a * fade)),
        }
    }

    /// One extension. `hit` is what the row stands for, or one of its buttons: 0 installs or
    /// updates, 1 offers versions, 2 is the gear.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_extension_row(&self, p: &mut Painter<Hit>, line: Rect, extension: &Rc<Extension>, on: bool, focused: bool, hit: &dyn Fn(Option<u8>) -> Hit) {
        let theme = &self.theme;
        let id = extension.id.as_str();
        let own = self.extensions.get(id).cloned();
        let off = own.is_some() && !self.extensions.is_on(id);
        if on {
            p.fill(line, theme.color(if focused { "list.activeSelectionBackground" } else { "list.inactiveSelectionBackground" }));
        } else if self.hovered(line) {
            p.fill(line, theme.color("list.hoverBackground"));
        }
        let mut tooltip = format!("{} v{}{}", extension.name, extension.version, if extension.prerelease { " (pre-release)" } else { "" });
        if !extension.description.is_empty() {
            tooltip.push_str(&format!("\n{}", extension.description));
        }
        if let Some(newer) = self.extensions.newer(id) {
            tooltip.push_str(&format!("\nLatest version: v{}", newer.version));
        }
        if off {
            tooltip.push_str("\nThis extension is disabled by the user.");
        } else if self.extensions.recommended.contains(&id.to_lowercase()) && own.is_none() {
            tooltip.push_str("\nThis extension is recommended by users of the current workspace.");
        }
        p.region_with(line, hit(None), Pointer::Hand, Some(tooltip));
        // What is selected has one color, and what is off a faint one.
        let bright = theme.get(if focused { "list.activeSelectionForeground" } else { "list.inactiveSelectionForeground" }).filter(|_| on);
        let faint = theme.color("disabledForeground");
        let plain = if off && !on { faint } else { bright.unwrap_or(theme.color("sideBar.foreground")) };
        let second = if off && !on { faint } else { bright.filter(|_| focused).unwrap_or(theme.color("descriptionForeground")) };
        let icon_ink = if focused { plain } else { theme.color("icon.foreground") };
        // Without a description what is left stands in the middle.
        let described = !extension.description.is_empty();
        let top = line.y + if described { 4.5 } else { 13.0 };
        let (narrow, mini) = (line.w <= 250.0, line.w <= 200.0);
        let mut left = line.x + 16.0;
        if !mini {
            let size = if narrow { 24.0 } else { 36.0 };
            let y = line.y + if narrow { 10.0 } else { 18.0 };
            self.paint_extension_icon(p, Rect::new(left, y, size, size), extension, if off && !on { 0.5 } else { 1.0 });
            let pack = extension.pack().len();
            if pack > 0 && !narrow {
                let ink = Ink::new(10.0, theme.color("extensionBadge.remoteForeground"));
                let spot = Rect::new(left + 22.0, y + 22.0, 22.0, 22.0);
                p.rounded(spot, 11.0, theme.color("extensionBadge.remoteBackground"));
                p.text_center(spot, &pack.to_string(), ink);
            }
            left += size + if narrow { 8.0 } else { 16.0 };
        }
        if extension.prerelease && !mini {
            let mark = Rect::new(line.x, line.y, 16.0, 16.0);
            p.fill(mark, theme.color("extensionIcon.preReleaseForeground"));
            p.icon(mark, codicon("versions"), 12.0, crate::gfx::Color::hex(0xffffff));
        }
        // The name, and how many like it.
        let head = Rect::new(left, top, line.right() - 10.0 - left, 20.0);
        let mut right = head.right();
        if own.is_none() {
            if let Some(rating) = extension.rating.map(stars).filter(|_| !mini) {
                let ink = Ink::new(10.4, plain);
                let text = rating.to_string();
                right -= p.measure(&text, ink.font);
                p.text(Rect::new(right, head.y, 60.0, head.h), &text, ink);
                right -= 18.0;
                let star = if focused { plain } else { theme.color("extensionIcon.starForeground") };
                p.icon(Rect::new(right, head.y, 16.0, head.h), codicon("star-full"), 16.0, star);
                right -= 6.0;
            }
            if let Some(count) = extension.installs.filter(|c| *c > 0) {
                let ink = Ink::new(11.0, plain);
                let text = count_label(count);
                right -= p.measure(&text, ink.font);
                p.text(Rect::new(right, head.y, 60.0, head.h), &text, ink);
                right -= 18.0;
                p.icon(Rect::new(right, head.y, 16.0, head.h), codicon("cloud-download"), 16.0, icon_ink);
                right -= 6.0;
            }
        }
        p.text_fit(Rect { w: (right - left).max(0.0), ..head }, &extension.name, Ink::new(13.0, plain).weight(600));
        let mut y = head.bottom();
        if described {
            p.text_fit(Rect::new(left, y, line.right() - 8.0 - left, 17.0), &extension.description, Ink::new(13.0, second));
            y += 17.0;
        }
        // Who made it, and what can be done.
        let foot = Rect::new(left, y + 2.0, line.right() - 6.0 - left, 24.0);
        let end = self.paint_extension_actions(p, foot, extension, own.as_deref(), icon_ink, hit);
        let mut x = left;
        if extension.domain.is_some() {
            let color = if focused { plain } else { theme.color("extensionIcon.verifiedForeground") };
            p.icon(Rect::new(x, foot.y, 16.0, foot.h), codicon("verified-filled"), 16.0, color);
            x += 17.0;
        }
        p.text_fit(Rect::new(x, foot.y, (end - x - 6.0).max(0.0), foot.h), &extension.publisher, Ink::new(11.0, second).weight(600));
        if focused {
            p.border(line, 0.0, p.hairline(), theme.get("list.focusAndSelectionOutline").unwrap_or(theme.color("list.focusOutline")));
        }
    }

    /// The buttons of a row from the right on; returns where they begin.
    fn paint_extension_actions(&self, p: &mut Painter<Hit>, foot: Rect, extension: &Extension, own: Option<&Extension>, icon_ink: crate::gfx::Color, hit: &dyn Fn(Option<u8>) -> Hit) -> f32 {
        let theme = &self.theme;
        let (mut right, y) = (foot.right(), foot.y + 4.0);
        if own.is_some() || extension.builtin {
            self.paint_action(p, Rect::new(right - 22.0, foot.y + 1.0, 22.0, 22.0), "gear", icon_ink, "Manage", hit(Some(2)));
            right -= 26.0;
        }
        let work = self.extensions.work(&extension.id);
        let label = match work {
            Some(Work::Installing) => Some(("Installing", false)),
            Some(Work::Updating) => Some(("Updating", false)),
            None if own.is_none() && !extension.builtin => Some(("Install", true)),
            None if self.extensions.newer(&extension.id).is_some() => Some(("Update", true)),
            None => None,
        };
        if let Some((label, can)) = label {
            let choice = can && own.is_none() && extension.prerelease;
            if !choice {
                right -= if own.is_some() { 0.0 } else { 4.0 };
            }
            let width = p.measure(label, Ink::new(11.0, icon_ink).font) + 12.0;
            let chevron = if choice { 18.0 } else { 0.0 };
            let button = Rect::new(right - width - chevron, y, width, 18.0);
            self.paint_extension_button(p, button, label, can, true, if choice { [4.0, 0.0, 0.0, 4.0] } else { [4.0; 4] }, hit(Some(0)));
            if choice {
                let more = Rect::new(button.right(), y, chevron, 18.0);
                self.paint_extension_button(p, more, "", true, true, [0.0, 4.0, 4.0, 0.0], hit(Some(1)));
                p.fill(Rect::new(more.x, y + 4.0, 1.0, 10.0), theme.color("extensionButton.separator"));
                p.icon(more, codicon("chevron-down"), 14.0, theme.color("extensionButton.prominentForeground"));
            }
            right = button.x - 6.0;
        }
        if let Some(said) = self.extensions.said.get(&extension.id.to_lowercase()).filter(|_| work.is_none()) {
            let ink = Ink::new(11.0, theme.color("sideBar.foreground")).italic().fade(0.9);
            let text = format!("\u{2713} {said}");
            let width = p.measure(&text, ink.font);
            p.text(Rect::new(right - width, foot.y, width + 1.0, foot.h), &text, ink);
            right -= width + 6.0;
        }
        right
    }

    /// A button of an extension. One that cannot be pressed is faint.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_extension_button(&self, p: &mut Painter<Hit>, place: Rect, label: &str, can: bool, prominent: bool, corners: [f32; 4], hit: Hit) {
        let theme = &self.theme;
        let name = |part: &str| if prominent { format!("extensionButton.prominent{part}") } else { format!("extensionButton.{}{}", part[..1].to_lowercase(), &part[1..]) };
        let fade = if can { 1.0 } else { 0.4 };
        let back = theme.color(&name(if can && self.hovered(place) { "HoverBackground" } else { "Background" }));
        p.rounded_corners(place, corners, back.alpha(back.a * fade));
        if let Some(border) = theme.get("extensionButton.border").filter(|_| corners == [4.0; 4]) {
            p.border(place, 4.0, p.hairline(), border.alpha(border.a * fade));
        }
        p.text_center(place, label, Ink::new(11.0, theme.color(&name("Foreground"))).fade(fade));
        if can {
            p.region(place, hit, Pointer::Hand);
        }
    }

    /// What a press on the funnel does.
    pub fn press_extension_filter(&mut self) {
        self.extensions.offers.clear();
        self.filter_menu();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extension(id: &str, category: &str) -> Extension {
        let name = id.split('.').next_back().unwrap().to_string();
        let manifest = json!({"extensionPack": [], "extensionDependencies": []});
        Extension { id: id.into(), name, version: "1.0.0".into(), description: "Something nice".into(), categories: vec![category.into()], folder: Some("/x".into()), manifest, ..Extension::default() }
    }

    fn titles(app: &App) -> Vec<String> {
        app.sections().iter().map(|s| format!("{} {}", s.title, s.rows.iter().flatten().map(|e| e.name.as_str()).collect::<Vec<_>>().join(","))).collect()
    }

    fn search(app: &mut App, text: &str) -> Vec<String> {
        app.extensions.field.set(text);
        app.start_extension_search();
        titles(app)
    }

    #[test]
    fn counts_are_cut_off() {
        assert_eq!([count_label(12), count_label(12_945), count_label(2_389_678), count_label(7_066_324)], ["12", "12K", "2.3M", "7M"]);
        assert_eq!([stars(4.52), stars(4.8)], [4.5, 5.0]);
    }

    #[test]
    fn filters_ask_for_what_is_installed() {
        let mut app = crate::workbench::tests::app();
        app.extensions.installed = [extension("a.night", "Themes"), extension("b.vim", "Keymaps"), extension("c.day", "Themes")].map(Rc::new).to_vec();
        app.extensions.off.insert("b.vim".into());
        app.extensions.newer.insert("c.day".into(), Rc::new(Extension { version: "2.0.0".into(), ..extension("c.day", "Themes") }));
        assert_eq!(titles(&app), ["Installed day,night,vim", "Recommended "], "what can be updated comes first");
        assert_eq!(app.extensions_title(), "Extensions");
        assert_eq!(search(&mut app, "@installed"), ["Installed day,night,vim"]);
        assert_eq!(app.extensions_title(), "Extensions: Installed");
        assert_eq!(search(&mut app, "@installed nig"), ["Installed night"]);
        assert_eq!(search(&mut app, "@installed @category:themes"), ["Installed day,night"]);
        assert_eq!(search(&mut app, "@installed category:\"-themes\""), ["Installed vim"]);
        assert_eq!(search(&mut app, "@enabled"), ["Enabled day,night"]);
        assert_eq!(search(&mut app, "@disabled"), ["Disabled vim"]);
        assert_eq!(search(&mut app, "@updates"), ["Available Updates day", "Recently Updated "]);
        assert_eq!(search(&mut app, "@outdated"), ["Available Updates day"]);
        assert_eq!(search(&mut app, "@deprecated"), ["Deprecated "]);
        assert_eq!(search(&mut app, "vim"), ["Marketplace vim"], "what is installed comes before what is found");
        assert_eq!(search(&mut app, "@id:b.vim @id:x.y"), ["Marketplace vim"]);
        assert_eq!(app.extensions.outdated(), 1);
        app.extensions.builtin = Extension::builtin().into_iter().map(Rc::new).collect();
        let builtin = search(&mut app, "@builtin");
        assert!(builtin[1].contains("Themes") && builtin[1].contains("Monokai") && builtin[2].contains("Rust"), "{builtin:?}");
    }

    #[test]
    fn what_one_needs_and_what_is_in_a_pack_goes_along() {
        let mut app = crate::workbench::tests::app();
        let with = |id: &str, key: &str, others: &[&str]| Extension { manifest: json!({key: others}), ..extension(id, "Other") };
        app.extensions.installed = [with("a.pack", "extensionPack", &["b.one", "c.two", "z.missing"]), extension("b.one", "Other"), extension("c.two", "Other"), with("d.user", "extensionDependencies", &["c.two"])].map(Rc::new).to_vec();
        assert_eq!(app.with_pack("a.pack"), ["a.pack", "b.one", "c.two"]);
        let others = app.dependents(&app.with_pack("a.pack"));
        assert_eq!(others.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["d.user"]);
        assert_eq!(app.dependents_message("uninstall", "uninstall all these extensions", "c.two", &others), "Cannot uninstall 'two' extension alone. 'user' extension depends on this. Do you want to uninstall all these extensions?");
        assert!(app.dependents(&["b.one".into()]).is_empty());
    }

    #[test]
    fn an_order_is_taken_out_of_a_search() {
        assert_eq!(split_order("theme @sort:installs"), ("theme".into(), "installs".into()));
        assert_eq!(split_order("@category:\"a b\" x"), ("@category:\"a b\" x".into(), String::new()));
    }
}
