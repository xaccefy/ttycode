//! What JSON files have to look like: the schemas of ttycode's own files, those the original fetches
//! for well-known ones, and holding a text against one of them.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use super::Text;
use super::json::{Kind, Problem, Tree};

/// A schema with what is needed to follow its references.
pub struct Schema {
    root: Value,
}

/// The parts of a schema that are about a node, and whether it must not match them.
pub type Matches<'s> = Vec<(usize, &'s Value, bool)>;

static NOTHING: Value = Value::Null;

impl Schema {
    pub fn new(root: Value) -> Schema {
        Schema { root }
    }

    pub fn root(&self) -> &Value {
        &self.root
    }

    /// Follows references within the schema; what is in other files is taken for anything.
    pub fn resolve<'s>(&'s self, mut schema: &'s Value) -> &'s Value {
        for _ in 0..16 {
            let Some(target) = schema["$ref"].as_str() else { return schema };
            let inside = target.strip_prefix('#').or_else(|| target.strip_prefix(self.root["$id"].as_str()?)?.strip_prefix('#'));
            schema = match inside {
                Some("" | "/") => &self.root,
                Some(path) if path.starts_with('/') => self.root.pointer(&crate::web::unescape(path)).unwrap_or(&NOTHING),
                _ => &NOTHING,
            };
        }
        schema
    }

    /// What an item of a list has to be.
    pub fn items<'s>(&'s self, schema: &'s Value, index: usize) -> Option<&'s Value> {
        let first = schema.get("prefixItems").or(schema.get("items").filter(|i| i.is_array()));
        match first.and_then(|f| f.as_array()) {
            Some(all) if index < all.len() => all.get(index),
            Some(_) => schema.get("additionalItems").or(schema.get("items").filter(|i| i.is_object())),
            None => schema.get("items"),
        }
        .filter(|i| i.is_object())
    }

    /// What the value of a property has to be.
    pub fn property<'s>(&'s self, schema: &'s Value, name: &str) -> Option<&'s Value> {
        let named = schema["properties"].get(name).filter(|p| !p.is_boolean());
        let pattern = || schema["patternProperties"].as_object()?.iter().find(|(pattern, _)| fits(pattern, name)).map(|(_, p)| p);
        named.or_else(pattern).or_else(|| schema.get("additionalProperties").filter(|p| p.is_object()))
    }
}

thread_local! {
    static PATTERNS: std::cell::RefCell<HashMap<String, Option<regex::Regex>>> = std::cell::RefCell::default();
}

/// Whether a text matches an expression; one that cannot be read matches everything.
fn fits(pattern: &str, text: &str) -> bool {
    PATTERNS.with_borrow_mut(|all| all.entry(pattern.to_string()).or_insert_with(|| regex::Regex::new(pattern).ok()).as_ref().is_none_or(|p| p.is_match(text)))
}

/// What came of holding a text against a schema.
#[derive(Default)]
pub struct Outcome<'s> {
    pub problems: Vec<Problem>,
    pub matches: Matches<'s>,
    /// How well it fits, for telling which of several alternatives was meant.
    names: usize,
    values: usize,
    primary: usize,
    /// A value is one of those that are listed, and these are the lists it is not in.
    listed: bool,
    lists: Vec<&'s Value>,
    /// Properties some part of the schema was about.
    seen: HashSet<String>,
}

impl<'s> Outcome<'s> {
    fn compare(&self, other: &Outcome<'_>) -> std::cmp::Ordering {
        let key = |o: &Outcome<'_>| (o.problems.is_empty(), o.listed, o.primary, o.values, o.names);
        key(self).cmp(&key(other))
    }

    /// Takes over what another part of the schema said.
    fn join(&mut self, other: Outcome<'s>) {
        self.problems.extend(other.problems);
        self.matches.extend(other.matches);
        self.names += other.names;
        self.values += other.values;
        self.primary += other.primary;
        self.listed |= other.listed;
        self.lists.extend(other.lists);
        self.seen.extend(other.seen);
    }
}

pub fn check<'s>(tree: &Tree, schema: &'s Schema) -> Outcome<'s> {
    let mut out = Outcome::default();
    if let Some(root) = tree.root {
        Checker { tree, schema }.node(root, &schema.root, &mut out, false, 0);
    }
    out
}

struct Checker<'s, 't> {
    tree: &'t Tree,
    schema: &'s Schema,
}

fn kind_name(kind: &Kind) -> &'static str {
    match kind {
        Kind::Object(_) => "object",
        Kind::Array(_) => "array",
        Kind::Property { .. } => "property",
        Kind::String(_) => "string",
        Kind::Number(_) => "number",
        Kind::Boolean(_) => "boolean",
        Kind::Null => "null",
    }
}

/// Numbers in a message are written without a fraction that is not there.
fn number(value: &Value) -> String {
    value.to_string()
}

impl<'s> Checker<'s, '_> {
    fn node(&self, node: usize, schema: &'s Value, out: &mut Outcome<'s>, inverted: bool, depth: usize) {
        let schema = self.schema.resolve(schema);
        if depth > 60 || !schema.is_object() {
            return;
        }
        out.matches.push((node, schema, inverted));
        let part = &self.tree.nodes[node];
        let mut say = |out: &mut Outcome<'s>, range: Range<usize>, message: String, code: u32| {
            let own = if code == 0x201 { None } else { schema["errorMessage"].as_str() };
            out.problems.push(Problem { range, message: own.map_or(message, str::to_string), code, warning: true });
        };
        let kind = kind_name(&part.kind);
        let is = |name: &str| name == kind || name == "integer" && matches!(part.kind, Kind::Number(n) if n.fract() == 0.0);
        match &schema["type"] {
            Value::String(name) if !is(name) => say(out, part.range.clone(), format!("Incorrect type. Expected \"{name}\"."), 0),
            Value::Array(all) if !all.iter().filter_map(Value::as_str).any(is) => {
                let names: Vec<&str> = all.iter().filter_map(Value::as_str).collect();
                say(out, part.range.clone(), format!("Incorrect type. Expected one of {}.", names.join(", ")), 0);
            }
            _ => {}
        }
        for one in schema["allOf"].as_array().into_iter().flatten() {
            self.node(node, one, out, inverted, depth + 1);
        }
        if let Some(not) = schema.get("not") {
            let mut other = Outcome::default();
            self.node(node, not, &mut other, !inverted, depth + 1);
            if other.problems.is_empty() {
                say(out, part.range.clone(), "Matches a schema that is not allowed.".into(), 0);
            }
            out.matches.extend(other.matches.into_iter().map(|(n, s, _)| (n, s, true)));
        }
        for (key, only_one) in [("anyOf", false), ("oneOf", true)] {
            self.alternatives(node, schema[key].as_array(), only_one, out, inverted, depth);
        }
        if let Some(condition) = schema.get("if") {
            let mut found = Outcome::default();
            self.node(node, condition, &mut found, inverted, depth + 1);
            let next = if found.problems.is_empty() { "then" } else { "else" };
            if let Some(next) = schema.get(next) {
                self.node(node, next, out, inverted, depth + 1);
            }
        }
        if let Some(all) = schema["enum"].as_array() {
            let own = self.tree.read(node);
            if all.contains(&own) {
                out.listed = true;
                out.primary += 1;
            } else {
                out.lists.push(&schema["enum"]);
                say(out, part.range.clone(), format!("Value is not accepted. Valid values: {}.", all.iter().map(Value::to_string).collect::<Vec<_>>().join(", ")), 1);
            }
        }
        if let Some(only) = schema.get("const") {
            if self.tree.read(node) == *only {
                out.listed = true;
                out.primary += 1;
            } else {
                say(out, part.range.clone(), format!("Value must be {only}."), 1);
            }
        }
        if let Some(text) = schema["deprecationMessage"].as_str() {
            let place = part.parent.filter(|p| matches!(self.tree.nodes[*p].kind, Kind::Property { .. })).unwrap_or(node);
            out.problems.push(Problem { range: self.tree.nodes[place].range.clone(), message: text.into(), code: 2, warning: true });
        }
        match &part.kind {
            Kind::Number(own) => {
                let limits: [(&str, fn(f64, f64) -> bool, &str); 4] = [
                    ("exclusiveMinimum", |n, limit| n <= limit, "Value is below the exclusive minimum of"),
                    ("exclusiveMaximum", |n, limit| n >= limit, "Value is above the exclusive maximum of"),
                    ("minimum", |n, limit| n < limit, "Value is below the minimum of"),
                    ("maximum", |n, limit| n > limit, "Value is above the maximum of"),
                ];
                for (key, beyond, message) in limits {
                    if schema[key].as_f64().is_some_and(|limit| beyond(*own, limit)) {
                        say(out, part.range.clone(), format!("{message} {}.", number(&schema[key])), 0);
                    }
                }
                if schema["multipleOf"].as_f64().is_some_and(|by| by != 0.0 && (own / by).fract().abs() > 1e-9) {
                    say(out, part.range.clone(), format!("Value is not divisible by {}.", number(&schema["multipleOf"])), 0);
                }
            }
            Kind::String(own) => {
                let length = own.encode_utf16().count() as u64;
                if schema["minLength"].as_u64().is_some_and(|least| length < least) {
                    say(out, part.range.clone(), format!("String is shorter than the minimum length of {}.", schema["minLength"]), 0);
                }
                if schema["maxLength"].as_u64().is_some_and(|most| length > most) {
                    say(out, part.range.clone(), format!("String is longer than the maximum length of {}.", schema["maxLength"]), 0);
                }
                if let Some(pattern) = schema["pattern"].as_str().filter(|p| !fits(p, own)) {
                    let message = schema["patternErrorMessage"].as_str().map_or_else(|| format!("String does not match the pattern of \"{pattern}\"."), str::to_string);
                    say(out, part.range.clone(), message, 0);
                }
            }
            Kind::Array(items) => self.array(items, schema, out, part.range.clone(), &mut say, depth),
            Kind::Object(properties) => self.object(properties, schema, out, part.range.clone(), &mut say, depth),
            _ => {}
        }
    }

    /// Finds the alternative that fits best, and goes by that one.
    fn alternatives(&self, node: usize, all: Option<&'s Vec<Value>>, only_one: bool, out: &mut Outcome<'s>, inverted: bool, depth: usize) {
        let mut best: Option<Outcome<'s>> = None;
        let mut fitting = 0;
        for one in all.into_iter().flatten() {
            let mut own = Outcome::default();
            self.node(node, one, &mut own, inverted, depth + 1);
            fitting += usize::from(own.problems.is_empty());
            best = Some(match best.take() {
                None => own,
                Some(mut so_far) => {
                    let both = !only_one && own.problems.is_empty() && so_far.problems.is_empty();
                    match own.compare(&so_far) {
                        _ if both => {
                            so_far.join(own);
                            so_far
                        }
                        std::cmp::Ordering::Greater => own,
                        std::cmp::Ordering::Equal => {
                            // Values of all the lists would do.
                            so_far.matches.extend(own.matches);
                            so_far.lists.extend(own.lists);
                            if let [problem] = so_far.problems.as_mut_slice()
                                && problem.code == 1
                                && so_far.lists.len() > 1
                            {
                                let values: Vec<String> = so_far.lists.iter().flat_map(|l| l.as_array()).flatten().map(Value::to_string).collect();
                                problem.message = format!("Value is not accepted. Valid values: {}.", values.join(", "));
                            }
                            so_far
                        }
                        std::cmp::Ordering::Less => so_far,
                    }
                }
            });
        }
        if only_one && fitting > 1 {
            let start = self.tree.nodes[node].range.start;
            out.problems.push(Problem { range: start..start + 1, message: "Matches multiple schemas when only one must validate.".into(), code: 0, warning: true });
        }
        if let Some(best) = best {
            out.join(best);
        }
    }

    #[allow(clippy::type_complexity)]
    fn array(&self, items: &[usize], schema: &'s Value, out: &mut Outcome<'s>, range: Range<usize>, say: &mut dyn FnMut(&mut Outcome<'s>, Range<usize>, String, u32), depth: usize) {
        for (index, item) in items.iter().enumerate() {
            if let Some(own) = self.schema.items(schema, index) {
                let mut inside = Outcome::default();
                self.node(*item, own, &mut inside, false, depth + 1);
                out.names += 1;
                out.values += usize::from(inside.problems.is_empty());
                out.problems.extend(inside.problems);
                out.matches.extend(inside.matches);
            }
        }
        if schema["additionalItems"] == false
            && let Some(most) = schema["items"].as_array().map(Vec::len).filter(|most| items.len() > *most)
        {
            say(out, range.clone(), format!("Array has too many items according to schema. Expected {most} or fewer."), 0);
        }
        if schema["minItems"].as_u64().is_some_and(|least| (items.len() as u64) < least) {
            say(out, range.clone(), format!("Array has too few items. Expected {} or more.", schema["minItems"]), 0);
        }
        if schema["maxItems"].as_u64().is_some_and(|most| items.len() as u64 > most) {
            say(out, range.clone(), format!("Array has too many items. Expected {} or fewer.", schema["maxItems"]), 0);
        }
        if schema["uniqueItems"] == true {
            let mut seen = HashSet::new();
            if !items.iter().all(|i| seen.insert(self.tree.read(*i).to_string())) {
                say(out, range, "Array has duplicate items.".into(), 0);
            }
        }
    }

    #[allow(clippy::type_complexity)]
    fn object(&self, properties: &[usize], schema: &'s Value, out: &mut Outcome<'s>, range: Range<usize>, say: &mut dyn FnMut(&mut Outcome<'s>, Range<usize>, String, u32), depth: usize) {
        let has = |name: &str| properties.iter().any(|p| self.tree.key(*p) == name);
        for name in schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|n| !has(n)) {
            // It is missing in the value of a property: there the name of that is marked.
            let parent = properties.first().and_then(|p| self.tree.nodes[*p].parent).or_else(|| self.tree.nodes.iter().position(|n| n.range == range));
            let owner = parent.and_then(|p| self.tree.nodes[p].parent).and_then(|p| if let Kind::Property { key, .. } = self.tree.nodes[p].kind { Some(self.tree.nodes[key].range.clone()) } else { None });
            say(out, owner.unwrap_or(range.start..range.start + 1), format!("Missing property \"{name}\"."), 0);
        }
        let mut rest: Vec<usize> = Vec::new();
        for property in properties {
            let name = self.tree.key(*property);
            let Kind::Property { key, value, .. } = self.tree.nodes[*property].kind else { continue };
            let place = self.tree.nodes[key].range.clone();
            let mut known = false;
            let named = schema["properties"].get(name);
            let patterns = schema["patternProperties"].as_object().into_iter().flatten().filter(|(pattern, _)| fits(pattern, name)).map(|(_, s)| s);
            for own in named.into_iter().chain(patterns) {
                known = true;
                match own {
                    Value::Bool(false) => say(out, place.clone(), format!("Property {name} is not allowed."), 0),
                    Value::Bool(true) => {
                        out.names += 1;
                        out.values += 1;
                    }
                    own => self.inside(value, own, out, depth),
                }
            }
            if known { out.seen.insert(name.to_string()); } else { rest.push(*property); }
        }
        let others = schema.get("additionalProperties").or_else(|| schema.get("unevaluatedProperties"));
        for property in rest {
            let name = self.tree.key(property);
            if schema.get("additionalProperties").is_none() && out.seen.contains(name) {
                continue;
            }
            let Kind::Property { key, value, .. } = self.tree.nodes[property].kind else { continue };
            match others {
                Some(Value::Bool(false)) => say(out, self.tree.nodes[key].range.clone(), format!("Property {name} is not allowed."), 0),
                Some(own) if own.is_object() => self.inside(value, own, out, depth),
                _ => {}
            }
        }
        if let Some(names) = schema.get("propertyNames").filter(|n| n.is_object()) {
            for property in properties {
                if let Kind::Property { key, .. } = self.tree.nodes[*property].kind {
                    self.node(key, names, out, false, depth + 1);
                }
            }
        }
        if schema["maxProperties"].as_u64().is_some_and(|most| properties.len() as u64 > most) {
            say(out, range.clone(), format!("Object has more properties than limit of {}.", schema["maxProperties"]), 0);
        }
        if schema["minProperties"].as_u64().is_some_and(|least| (properties.len() as u64) < least) {
            say(out, range, format!("Object has fewer properties than the required number of {}", schema["minProperties"]), 0);
        }
    }

    /// The value of a property.
    fn inside(&self, value: Option<usize>, schema: &'s Value, out: &mut Outcome<'s>, depth: usize) {
        let Some(value) = value else { return };
        let mut own = Outcome::default();
        self.node(value, schema, &mut own, false, depth + 1);
        out.names += 1;
        out.values += usize::from(own.problems.is_empty());
        out.primary += usize::from(own.listed);
        out.problems.extend(own.problems);
        out.matches.extend(own.matches);
    }
}

// Which file follows which schema.

/// Files that are known by their names, with where the original gets their schemas.
const KNOWN: &[(&str, &str)] = &[
    ("package.json", "https://www.schemastore.org/package"),
    ("bower.json", "https://www.schemastore.org/bower"),
    ("composer.json", "https://getcomposer.org/schema.json"),
    ("tsconfig.json", "https://www.schemastore.org/tsconfig"),
    ("jsconfig.json", "https://www.schemastore.org/jsconfig"),
    ("typings.json", "https://www.schemastore.org/typings"),
    (".bowerrc", "https://www.schemastore.org/bowerrc"),
    (".babelrc", "https://www.schemastore.org/babelrc"),
    (".babelrc.json", "https://www.schemastore.org/babelrc"),
    ("babel.config.json", "https://www.schemastore.org/babelrc"),
    (".swcrc", "https://swc.rs/schema.json"),
    ("typedoc.json", "https://typedoc.org/schema.json"),
    ("devcontainer.json", "https://raw.githubusercontent.com/devcontainers/spec/main/schemas/devContainer.schema.json"),
    (".devcontainer.json", "https://raw.githubusercontent.com/devcontainers/spec/main/schemas/devContainer.schema.json"),
];

#[derive(Default)]
pub struct Schemas {
    /// By where they are from; `None` for one that is not to be had.
    known: BTreeMap<String, Option<Schema>>,
    /// What is being fetched, and what came of it.
    asked: HashSet<String>,
    arrived: Arc<Mutex<Vec<(String, Option<Value>)>>>,
    /// Whether schemas may be fetched, and what the user says of files.
    pub fetching: bool,
    /// Which settings of extensions are in the schema for settings.
    declared: u64,
    pub own: Value,
}

/// The address a text names as its schema itself.
fn named(text: &Text) -> Option<String> {
    let head = &text.text[..text.text.char_indices().map(|(at, _)| at).take_while(|at| *at <= 2000).last().unwrap_or(0)];
    let rest = head[head.find("\"$schema\"")? + 9..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    Some(rest[..rest.find('"')?].to_string()).filter(|a| !a.is_empty())
}

impl Schemas {
    /// Whether something is still on its way.
    pub fn waiting(&self) -> bool {
        !self.asked.is_empty()
    }

    /// Takes in what was fetched meanwhile. True when there is something new.
    pub fn take(&mut self) -> bool {
        let arrived = std::mem::take(&mut *self.arrived.lock().unwrap_or_else(|e| e.into_inner()));
        let any = !arrived.is_empty();
        for (from, schema) in arrived {
            self.asked.remove(&from);
            self.known.insert(from, schema.map(Schema::new));
        }
        any
    }

    /// The schema a file has to follow, if it is known by now.
    pub fn of(&mut self, text: &Text) -> Option<&Schema> {
        let path = text.path.clone().unwrap_or_default();
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let from = if let Some(address) = named(text) {
            address
        } else if let Some(own) = own_name(&path) {
            // Extensions that come and go bring other settings with them.
            if own == "settings" && std::mem::replace(&mut self.declared, crate::config::declared_version()) != crate::config::declared_version() {
                self.known.remove(own);
            }
            if !self.known.contains_key(own) {
                self.known.insert(own.into(), Some(Schema::new(own_schema(own))));
            }
            own.to_string()
        } else {
            let of_user = self.own.as_array().into_iter().flatten().find(|s| s["fileMatch"].as_array().into_iter().flatten().filter_map(Value::as_str).any(|p| matches_file(p, &path)));
            match of_user {
                Some(entry) if entry["schema"].is_object() => {
                    let key = format!("settings:{}", entry["fileMatch"]);
                    let schema = entry["schema"].clone();
                    self.known.entry(key.clone()).or_insert_with(|| Some(Schema::new(schema)));
                    key
                }
                Some(entry) => entry["url"].as_str()?.to_string(),
                None => {
                    let plain = name.strip_prefix("tsconfig").and_then(|rest| rest.strip_suffix(".json")).filter(|rest| rest.starts_with(['.', '-'])).map_or(name.as_str(), |_| "tsconfig.json");
                    KNOWN.iter().find(|(file, _)| *file == plain)?.1.to_string()
                }
            }
        };
        if !self.known.contains_key(&from) {
            self.fetch(&from, &path);
        }
        self.known.get(&from)?.as_ref()
    }

    /// Gets a schema from a file, or from the net without anyone waiting for it.
    fn fetch(&mut self, from: &str, beside: &Path) {
        if !from.starts_with("http://") && !from.starts_with("https://") {
            let file = from.strip_prefix("file://").map(PathBuf::from).unwrap_or_else(|| beside.parent().unwrap_or(Path::new("/")).join(from));
            let read = std::fs::read_to_string(file).ok().and_then(|t| crate::jsonc::parse(&t));
            self.known.insert(from.into(), read.map(Schema::new));
            return;
        }
        if !self.fetching || !self.asked.insert(from.to_string()) {
            return;
        }
        let (from, arrived) = (from.to_string(), self.arrived.clone());
        let work = move || {
            let schema = load(&from);
            arrived.lock().unwrap_or_else(|e| e.into_inner()).push((from, schema));
        };
        let _ = std::thread::Builder::new().name("schema".into()).stack_size(1 << 20).spawn(work);
    }
}

/// Reads a schema from the net, or as it was kept from the last time that was done.
fn load(from: &str) -> Option<Value> {
    const FRESH: Duration = Duration::from_secs(7 * 24 * 3600);
    let name: String = from.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let kept = crate::paths::cache_dir().join("schemas").join(name + ".json");
    let read = || std::fs::read(&kept).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let fresh = std::fs::metadata(&kept).ok().and_then(|m| m.modified().ok()).and_then(|at| at.elapsed().ok()).is_some_and(|age| age < FRESH);
    if fresh && let Some(schema) = read() {
        return Some(schema);
    }
    match crate::web::get(from, Duration::from_secs(20), 8 << 20).ok().and_then(|bytes| Some((serde_json::from_slice::<Value>(&bytes).ok().filter(Value::is_object)?, bytes))) {
        Some((schema, bytes)) => {
            let _ = crate::paths::write_atomic(&kept, &bytes);
            Some(schema)
        }
        None => read(),
    }
}

/// Whether a file is meant by a pattern of `json.schemas`: by its name, or by the end of its path.
fn matches_file(pattern: &str, path: &Path) -> bool {
    let pattern = pattern.trim_start_matches('/');
    let whole = if pattern.contains('/') { format!("**/{pattern}") } else { pattern.to_string() };
    let Ok(glob) = globset::GlobBuilder::new(&whole).literal_separator(true).build() else { return false };
    let glob = glob.compile_matcher();
    glob.is_match(path) || !pattern.contains('/') && path.file_name().is_some_and(|n| glob.is_match(n))
}

// The schemas of ttycode's own files.

fn own_name(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_string_lossy();
    let in_folder = path.parent().is_some_and(|p| p.ends_with(".vscode"));
    if path == crate::paths::settings_file() || in_folder && name == "settings.json" {
        Some("settings")
    } else if path == crate::paths::keybindings_file() {
        Some("keybindings")
    } else if in_folder && name == "tasks.json" || path == crate::paths::user_dir().join("tasks.json") {
        Some("tasks")
    } else if in_folder && name == "extensions.json" {
        Some("extensions")
    } else if name.ends_with(".code-snippets") || path.starts_with(crate::paths::snippets_dir()) {
        Some("snippets")
    } else {
        None
    }
}

fn own_schema(name: &str) -> Value {
    let mut schema = match name {
        "settings" => settings(),
        "keybindings" => keybindings(),
        "tasks" => tasks(),
        "extensions" => json!({"type": "object", "properties": {
            "recommendations": {"type": "array", "description": "List of extensions which should be recommended for users of this workspace. The identifier of an extension is always '${publisher}.${name}'. For example: 'vscode.csharp'.", "items": {"type": "string"}},
            "unwantedRecommendations": {"type": "array", "description": "List of extensions recommended by VS Code that should not be recommended for users of this workspace. The identifier of an extension is always '${publisher}.${name}'. For example: 'vscode.csharp'.", "items": {"type": "string"}}
        }, "defaultSnippets": [{"label": "Example", "body": {"recommendations": ["vscode.csharp"], "unwantedRecommendations": []}}]}),
        _ => json!({
            "type": "object", "description": "User snippet configuration",
            "defaultSnippets": [{"label": "Empty snippet", "body": {"${1:snippetName}": {"scope": "${2:scope}", "prefix": "${3:prefix}", "body": "${4:snippet}", "description": "${5:description}"}}}],
            "additionalProperties": {"type": "object", "required": ["body"], "additionalProperties": false, "properties": {
                "prefix": {"description": "The prefix to use when selecting the snippet in intellisense", "type": ["string", "array"]},
                "isFileTemplate": {"description": "The snippet is meant to populate or replace a whole file", "type": "boolean"},
                "body": {"markdownDescription": "The snippet content. Use `$1`, `${1:defaultText}` to define cursor positions, use `$0` for the final cursor position. Insert variable values with `${varName}` and `${varName:defaultText}`, e.g. `This is file: $TM_FILENAME`.", "type": ["string", "array"], "items": {"type": "string"}},
                "description": {"description": "The snippet description.", "type": ["string", "array"]},
                "scope": {"description": "A list of language names to which this snippet applies, e.g. 'typescript,javascript'.", "type": "string"}
            }}
        }),
    };
    schema["allowComments"] = json!(true);
    schema["allowTrailingCommas"] = json!(true);
    schema
}

fn settings() -> Value {
    // Other settings are named between number signs, which is for the settings editor.
    let text = |text: &str| text.replace("`#", "`").replace("#`", "`");
    let mut properties = serde_json::Map::new();
    for setting in crate::config::settings() {
        let mut one = if setting.rules.is_object() { setting.rules.clone() } else { json!({}) };
        one["default"] = setting.default.clone();
        one["markdownDescription"] = json!(text(&setting.description));
        if !setting.choices.is_empty() {
            one["enum"] = setting.choices.iter().map(|(name, _)| setting.choice(name)).collect();
            one["markdownEnumDescriptions"] = setting.choices.iter().map(|(_, what)| json!(text(what))).collect();
        }
        properties.insert(setting.key.clone(), one);
    }
    for (key, declared) in crate::config::declared().1 {
        properties.entry(key).or_insert(declared);
    }
    let for_languages: serde_json::Map<String, Value> = properties.iter().filter(|(key, _)| scope_of(key).is_some_and(|s| s == 6)).map(|(k, v)| (k.clone(), v.clone())).collect();
    json!({"type": "object", "properties": properties, "patternProperties": {"^(\\[([^\\]]+)\\])+$": {"type": "object", "description": "Configure editor settings to be overridden for a language.", "properties": for_languages}}})
}

/// Where a setting may be given, by the numbers of [`crate::config::Setting::scope`]; `None` for one
/// that does not exist.
fn scope_of(key: &str) -> Option<u8> {
    if let Some(own) = crate::config::settings().iter().find(|s| s.key == key) {
        return Some(own.scope);
    }
    let all = crate::config::declared().1;
    let declared = all.get(key)?;
    Some(match declared["scope"].as_str() {
        Some("application") => 1,
        Some("machine") => 2,
        Some("resource") => 5,
        Some("language-overridable") => 6,
        _ => 4,
    })
}

/// What takes no effect in a file with settings, and why.
pub fn without_effect(tree: &Tree, path: &Path) -> Vec<(Range<usize>, &'static str)> {
    const UNKNOWN: &str = "Unknown Configuration Setting";
    let (Some(root), Some("settings")) = (tree.root, own_name(path)) else { return Vec::new() };
    let own = path == crate::paths::settings_file();
    let mut out = Vec::new();
    let look = |node: usize, in_language: bool, out: &mut Vec<(Range<usize>, &'static str)>| {
        let key = tree.key(node);
        // A group of settings written as an object counts by what is in it.
        let group = || crate::config::settings().iter().any(|s| s.key.strip_prefix(key).is_some_and(|rest| rest.starts_with('.')));
        let why = match scope_of(key) {
            Some(scope) if in_language && scope != 6 => "This setting cannot be applied because it is not registered as language override setting.",
            Some(1 | 3) if !own => "This setting has an application scope and can only be set in the settings file from the Default profile.",
            Some(2) if !own => "This setting can only be applied in user settings in local window or in remote settings in remote window.",
            Some(_) => return,
            None if !in_language && group() => return,
            None => UNKNOWN,
        };
        out.push((tree.nodes[node].range.clone(), why));
    };
    for node in tree.properties(root) {
        match tree.key(*node).starts_with('[') {
            true => tree.value_of(*node).into_iter().flat_map(|v| tree.properties(v)).for_each(|inner| look(*inner, true, &mut out)),
            false => look(*node, false, &mut out),
        }
    }
    out
}

fn keybindings() -> Value {
    let titles: HashMap<&str, &str> = crate::assets::COMMAND_TITLES.lines().filter_map(|l| l.split_once('\t')).collect();
    let own = crate::workbench::commands::COMMANDS.iter().map(|c| (c.id, c.title));
    let mut all: BTreeMap<&str, &str> = crate::assets::KEYMAP.lines().filter_map(|l| l.split('\t').nth(1)).map(|id| (id, titles.get(id).copied().unwrap_or(""))).collect();
    all.extend(own);
    let names: Vec<&str> = all.keys().copied().collect();
    let what: Vec<&str> = all.values().copied().collect();
    let removed: Vec<String> = names.iter().map(|n| format!("-{n}")).collect();
    json!({
        "type": "array", "title": "Keybindings configuration",
        "items": {
            "type": "object", "required": ["key"],
            "defaultSnippets": [{"body": {"key": "$1", "command": "$2", "when": "$3"}}],
            "properties": {
                "key": {"type": "string", "description": "Key or key sequence (separated by space)"},
                "command": {"anyOf": [
                    {"type": "string", "enum": names, "enumDescriptions": what, "description": "Name of the command to execute"},
                    {"type": "string", "enum": removed, "description": "Name of the command to remove keyboard shortcut for"},
                    {"type": "string"}
                ]},
                "when": {"type": "string", "description": "Condition when the key is active."},
                "args": {"description": "Arguments to pass to the command to execute."}
            }
        }
    })
}

fn tasks() -> Value {
    json!({
        "type": "object", "required": ["version"],
        "properties": {
            "version": {"type": "string", "enum": ["2.0.0"], "description": "The config's version number."},
            "tasks": {"type": "array", "description": "The task configurations. Usually these are enrichments of task already defined in the external task runner.", "items": {"$ref": "#/definitions/task"}},
            "inputs": {"type": "array", "description": "User inputs. Used for defining user input prompts, such as free string input or a choice from several options.", "items": {
                "type": "object", "required": ["id", "type"], "properties": {
                    "id": {"type": "string", "description": "The input's id is used to associate an input with a variable of the form ${input:id}."},
                    "type": {"type": "string", "enum": ["promptString", "pickString", "command"], "description": "The type of user input prompt to use."},
                    "description": {"type": "string", "description": "The description is shown when the user is prompted for input."},
                    "default": {"type": "string", "description": "The default value for the input."},
                    "password": {"type": "boolean", "description": "Controls if a password input is shown. Password input hides the typed text."},
                    "options": {"type": "array", "description": "An array of strings that defines the options for a quick pick."},
                    "command": {"type": "string", "description": "The command to execute for this input variable."},
                    "args": {"description": "Optional arguments passed to the command."}
                }
            }}
        },
        "definitions": {
            "task": {"type": "object", "defaultSnippets": [{"label": "Empty task", "body": {"label": "${1:name}", "type": "shell", "command": "$2"}}], "properties": {
                "label": {"type": "string", "description": "The task's user interface label"},
                "type": {"type": "string", "enum": ["shell", "process", "npm"], "description": "Defines whether the task is run as a process or as a command inside a shell."},
                "command": {"description": "The command to be executed. Can be an external program or a shell command."},
                "args": {"type": "array", "description": "Arguments passed to the command when this task is invoked."},
                "script": {"type": "string", "description": "The npm script to customize."},
                "detail": {"type": "string", "description": "An optional description of a task that shows in the Run Task quick pick as a detail."},
                "group": {"description": "Defines to which execution group this task belongs to. It supports \"build\" to add it to the build group and \"test\" to add it to the test group.", "anyOf": [
                    {"type": "string", "enum": ["build", "test", "none"]},
                    {"type": "object", "properties": {"kind": {"type": "string", "enum": ["build", "test"], "default": "none", "description": "The task's execution group."}, "isDefault": {"type": "boolean", "default": false, "description": "Defines if this task is the default task in the group, or a glob to match the file which should trigger this task."}}}
                ]},
                "problemMatcher": {"description": "The problem matcher(s) to use. Can either be a string or a problem matcher definition or an array of strings and problem matchers."},
                "isBackground": {"type": "boolean", "default": true, "description": "Whether the executed task is kept alive and is running in the background."},
                "dependsOn": {"description": "Either a string representing another task or an array of other tasks that this task depends on."},
                "dependsOrder": {"type": "string", "enum": ["parallel", "sequence"], "enumDescriptions": ["Run all dependsOn tasks in parallel.", "Run all dependsOn tasks in sequence."], "description": "Determines the order of the dependsOn tasks for this task. Note that this property is not recursive."},
                "options": {"type": "object", "description": "Additional command options", "properties": {
                    "cwd": {"type": "string", "description": "The current working directory of the executed program or script. If omitted Code's current workspace root is used."},
                    "env": {"type": "object", "description": "The environment of the executed program or shell. If omitted the parent process' environment is used."},
                    "shell": {"type": "object", "description": "Configures the shell to be used.", "properties": {"executable": {"type": "string", "description": "The shell to be used."}, "args": {"type": "array", "description": "The shell arguments."}}}
                }},
                "presentation": {"type": "object", "description": "Configures the panel that is used to present the task's output and reads its input.", "properties": {
                    "echo": {"type": "boolean", "default": true, "description": "Controls whether the executed command is echoed to the panel. Default is true."},
                    "focus": {"type": "boolean", "default": false, "description": "Controls whether the panel takes focus. Default is false. If set to true the panel is revealed as well."},
                    "reveal": {"type": "string", "enum": ["always", "silent", "never"], "enumDescriptions": ["Always reveals the terminal when this task is executed.", "Only reveals the terminal if the task exits with an error or the problem matcher finds an error.", "Never reveals the terminal when this task is executed."], "default": "always", "description": "Controls whether the terminal running the task is revealed or not. May be overridden by option \"revealProblems\". Default is \"always\"."},
                    "panel": {"type": "string", "enum": ["shared", "dedicated", "new"], "default": "shared", "description": "Controls if the panel is shared between tasks, dedicated to this task or a new one is created on every run."},
                    "showReuseMessage": {"type": "boolean", "default": true, "description": "Controls whether to show the `Terminal will be reused by tasks, press any key to close it` message."},
                    "clear": {"type": "boolean", "default": false, "description": "Controls whether the terminal is cleared before executing the task."},
                    "close": {"type": "boolean", "description": "Controls whether the terminal the task runs in is closed when the task exits."}
                }},
                "runOptions": {"type": "object", "description": "The task's run related options", "properties": {
                    "reevaluateOnRerun": {"type": "boolean", "default": true, "description": "Whether to reevaluate task variables on rerun."},
                    "runOn": {"type": "string", "enum": ["default", "folderOpen"], "description": "Configures when the task should be run. If set to folderOpen, then the task will be run automatically when the folder is opened."}
                }}
            }}
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::json::parse;
    use super::*;

    fn wrong(schema: Value, source: &str) -> Vec<String> {
        check(&parse(source), &Schema::new(schema)).problems.into_iter().map(|p| format!("{}:{} {}", p.range.start, p.range.end, p.message)).collect()
    }

    #[test]
    fn a_text_is_held_against_its_schema() {
        let schema = json!({"type": "object", "required": ["a"], "additionalProperties": false, "properties": {
            "a": {"type": "integer", "minimum": 1}, "b": {"enum": ["x", "y"]}, "c": {"$ref": "#/definitions/list"}, "d": {"anyOf": [{"type": "string"}, {"type": "null"}]}},
            "definitions": {"list": {"type": "array", "items": {"type": "string"}, "maxItems": 2}}});
        assert_eq!(wrong(schema.clone(), r#"{"a": 1, "b": "x", "c": ["p"], "d": null}"#), Vec::<String>::new());
        assert_eq!(wrong(schema.clone(), "{}"), ["0:1 Missing property \"a\"."]);
        assert_eq!(wrong(schema.clone(), r#"{"a": 0}"#), ["6:7 Value is below the minimum of 1."]);
        assert_eq!(wrong(schema.clone(), r#"{"a": 1.5}"#), ["6:9 Incorrect type. Expected \"integer\"."]);
        assert_eq!(wrong(schema.clone(), r#"{"a": 1, "b": "z", "e": 1}"#), ["14:17 Value is not accepted. Valid values: \"x\", \"y\".", "19:22 Property e is not allowed."]);
        assert_eq!(wrong(schema.clone(), r#"{"a": 1, "c": ["p", 2, "q"]}"#), ["20:21 Incorrect type. Expected \"string\".", "14:27 Array has too many items. Expected 2 or fewer."]);
        assert_eq!(wrong(schema, r#"{"a": 1, "d": 3}"#).len(), 1);
    }

    #[test]
    fn of_several_alternatives_the_one_that_was_meant_counts() {
        let schema = json!({"oneOf": [
            {"properties": {"kind": {"const": "circle"}, "radius": {"type": "number"}}, "required": ["kind", "radius"]},
            {"properties": {"kind": {"const": "box"}, "side": {"type": "number"}}, "required": ["kind", "side"]}]});
        assert_eq!(wrong(schema.clone(), r#"{"kind": "box", "side": "x"}"#), ["24:27 Incorrect type. Expected \"number\"."]);
        assert_eq!(wrong(schema, r#"{"kind": "circle"}"#), ["0:1 Missing property \"radius\"."]);
        assert_eq!(wrong(json!({"anyOf": [{"enum": ["a"]}, {"enum": ["b"]}]}), r#""c""#), ["0:3 Value is not accepted. Valid values: \"a\", \"b\"."]);
    }

    #[test]
    fn settings_without_effect_are_told() {
        let tree = super::super::json::parse(r#"{"editor.tabSize": 2, "no.such": 1, "editor": {"fontSize": 3}, "[rust]": {"editor.tabSize": 2, "files.exclude": {}}}"#);
        let said: Vec<&str> = without_effect(&tree, &crate::paths::settings_file()).into_iter().map(|(_, why)| why).collect();
        assert_eq!(said, ["Unknown Configuration Setting", "This setting cannot be applied because it is not registered as language override setting."]);
        assert!(without_effect(&tree, Path::new("/x/other.json")).is_empty());
    }

    #[test]
    fn own_files_have_schemas_of_their_own() {
        for name in ["settings", "keybindings", "tasks", "extensions", "snippets"] {
            let schema = own_schema(name);
            assert!(schema["allowComments"] == true && schema["type"].is_string(), "{name}");
        }
        assert_eq!(own_name(Path::new("/x/.vscode/settings.json")), Some("settings"));
        assert_eq!(own_name(Path::new("/x/settings.json")), None);
        assert_eq!(wrong(own_schema("settings"), r#"{"editor.fontSize": "x", "unknown.one": 1}"#), ["20:23 Incorrect type. Expected \"number\"."]);
        assert!(wrong(own_schema("keybindings"), r#"[{"key": "ctrl+x", "command": "my.own"}]"#).is_empty());
    }

    #[test]
    fn files_are_told_by_their_names() {
        assert!(matches_file("*.thing.json", Path::new("/a/b/x.thing.json")));
        assert!(matches_file("/conf/*.json", Path::new("/a/conf/x.json")));
        assert!(!matches_file("x.json", Path::new("/a/yx.json")));
        let text = Text::new("json", None, "{\n  \"$schema\": \"./a.json\"}".into());
        assert_eq!(named(&text).as_deref(), Some("./a.json"));
    }
}
