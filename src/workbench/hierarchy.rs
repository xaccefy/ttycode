//! Who calls a function and what it calls, and what a type comes from and what comes from it: a
//! tree beside the preview of the peek view, filled as it is opened.

use std::path::Path;

use serde_json::{Value, json};

use super::language::Location;
use super::outline::{KINDS, kind_icon};
use super::tree::{Row, RowIcon};
use super::zone::What;
use super::{App, Area};
use crate::lsp;

/// An item of the tree.
pub struct Node {
    /// As the server gave it, to be handed back when asking what is below.
    item: Value,
    /// What is shown of it instead, where that differs.
    shown: Option<Value>,
    depth: usize,
    /// `None` as long as the server has not been asked.
    children: Option<Vec<usize>>,
    open: bool,
    /// Where the item itself is, where going to it leads.
    pub own: Location,
    /// What the preview shows for it, and what stands out there.
    pub shows: Location,
    pub marks: Vec<Location>,
}

pub struct Hierarchy {
    /// Of types, else of calls.
    pub types: bool,
    /// Towards the callers or the types above, else towards the calls or the types below.
    pub up: bool,
    pub nodes: Vec<Node>,
    /// Said in the place of the tree: that it is on the way, or that there is nothing.
    pub message: Option<String>,
    client: u32,
    /// Answers to an earlier question are dropped.
    round: u32,
}

impl Hierarchy {
    fn capability(types: bool) -> &'static str {
        if types { "typeHierarchyProvider" } else { "callHierarchyProvider" }
    }

    fn name(&self) -> &str {
        self.nodes.first().and_then(|n| n.item["name"].as_str()).unwrap_or_default()
    }

    /// What the title of the box says.
    pub fn title(&self) -> String {
        let name = self.name();
        match (self.message.as_deref(), self.types, self.up) {
            (Some(LOADING), ..) => LOADING.into(),
            (Some(_), ..) => String::new(),
            (None, false, true) => format!("Callers of '{name}'"),
            (None, false, false) => format!("Calls from '{name}'"),
            (None, true, true) => format!("Supertypes of '{name}'"),
            (None, true, false) => format!("Subtypes of '{name}'"),
        }
    }

    fn nothing(&self) -> String {
        let name = self.name();
        match (self.types, self.up) {
            (false, true) => format!("No callers of '{name}'"),
            (false, false) => format!("No calls from '{name}'"),
            (true, true) => format!("No supertypes of '{name}'"),
            (true, false) => format!("No subtypes of '{name}'"),
        }
    }

    /// The button that turns the tree around: its icon, its words and its command.
    pub fn turn(&self) -> (&'static str, &'static str, &'static str) {
        match (self.types, self.up) {
            (false, true) => ("call-outgoing", "Show Outgoing Calls", "editor.showOutgoingCalls"),
            (false, false) => ("call-incoming", "Show Incoming Calls", "editor.showIncomingCalls"),
            (true, true) => ("type-hierarchy-sub", "Show Subtypes", "editor.showSubtypes"),
            (true, false) => ("type-hierarchy-super", "Show Supertypes", "editor.showSupertypes"),
        }
    }

    /// The nodes that show, from the top.
    pub fn visible(&self) -> Vec<usize> {
        let mut out = Vec::new();
        let mut next: Vec<usize> = if self.message.is_none() && !self.nodes.is_empty() { vec![0] } else { Vec::new() };
        while let Some(at) = next.pop() {
            out.push(at);
            let node = &self.nodes[at];
            if node.open {
                next.extend(node.children.iter().flatten().rev());
            }
        }
        out
    }

    /// Puts what the server answered below a node, in the order of files and places.
    fn fill(&mut self, at: usize, found: &Value) {
        let (types, up) = (self.types, self.up);
        let parent = &self.nodes[at];
        let (parent_own, depth) = (parent.own.clone(), parent.depth + 1);
        let mut below: Vec<Node> = found
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let item = match (types, up) {
                    (true, _) => entry,
                    (false, true) => &entry["from"],
                    (false, false) => &entry["to"],
                };
                let own = place(item)?;
                // Calls are written in the caller: the item itself, or the one above it.
                let within = if types || up { &own.path } else { &parent_own.path };
                let mut marks: Vec<Location> = entry["fromRanges"].as_array().into_iter().flatten().map(|range| location(within, range)).collect();
                if types && (!up || own.path == parent_own.path) {
                    marks.push(own.clone());
                }
                // Looking down at calls and up at types, the preview stays in the one above.
                let above = if types { up } else { !up };
                let shows = marks.first().cloned().unwrap_or_else(|| if above { parent_own.clone() } else { own.clone() });
                Some(Node { item: item.clone(), shown: None, depth, children: None, open: false, own, shows, marks })
            })
            .collect();
        below.sort_by(|a, b| a.own.path.cmp(&b.own.path).then(a.own.start.cmp(&b.own.start)));
        let first = self.nodes.len();
        self.nodes.extend(below);
        self.nodes[at].children = Some((first..self.nodes.len()).collect());
    }

    pub fn row(&self, at: usize, theme: &crate::theme::Theme) -> Option<Row> {
        let node = self.nodes.get(at)?;
        let kind = KINDS.get(node.item["kind"].as_u64().unwrap_or(0) as usize).copied().unwrap_or_default();
        let (icon, color) = kind_icon(kind, theme);
        let item = node.shown.as_ref().unwrap_or(&node.item);
        Some(Row {
            open: node.children.as_ref().is_none_or(|c| !c.is_empty()).then_some(node.open),
            icon: RowIcon::Codicon(icon, Some(color)),
            description: item["detail"].as_str().unwrap_or_default().to_string(),
            ..Row::new(node.depth, item["name"].as_str().unwrap_or_default())
        })
    }
}

const LOADING: &str = "Loading...";

fn location(path: &Path, range: &Value) -> Location {
    Location { path: path.to_path_buf(), start: lsp::line_column(&range["start"]), end: lsp::line_column(&range["end"]) }
}

/// Where the name of an item is.
fn place(item: &Value) -> Option<Location> {
    Some(location(&lsp::path_of(item["uri"].as_str()?)?, &item["selectionRange"]))
}

/// An item that stands for a whole file, as where a function is called outside all others, is
/// named by its whole path by some servers. VS Code shows the name of the file, and its folder.
fn as_file(item: &Value, relative: impl Fn(&Path) -> String) -> Option<Value> {
    let path = Path::new(item["name"].as_str()?);
    if !path.is_absolute() || lsp::path_of(item["uri"].as_str()?)? != path {
        return None;
    }
    let mut out = item.clone();
    out["name"] = json!(path.file_name()?.to_string_lossy());
    out["detail"] = json!(relative(path.parent()?));
    Some(out)
}

/// The node the tree begins with.
fn root(item: Value) -> Option<Node> {
    let own = place(&item)?;
    Some(Node { item, shown: None, depth: 0, children: None, open: true, shows: own.clone(), marks: vec![own.clone()], own })
}

impl App {
    /// Opens the tree for what is at the cursor.
    pub fn show_hierarchy(&mut self, types: bool) {
        let Some((view, document)) = self.active() else { return };
        let (id, position) = (document.id, lsp::position(&document.buffer, view.head()));
        let Some(client) = self.served(id, Hierarchy::capability(types)) else { return };
        let round = self.open_hierarchy(types, client);
        let method = if types { "textDocument/prepareTypeHierarchy" } else { "textDocument/prepareCallHierarchy" };
        self.ask_client(client, id, method, json!({"position": position}), move |app, found| {
            let Some(hierarchy) = app.hierarchy_of(round) else { return };
            match found.get(0).cloned().and_then(root) {
                Some(node) => {
                    hierarchy.nodes = vec![node];
                    app.ask_below(0);
                }
                None => {
                    hierarchy.message = Some("No results".into());
                    app.list_hierarchy(None);
                }
            }
        });
    }

    /// An empty box that says it is loading. Returns what answers have to name.
    fn open_hierarchy(&mut self, types: bool, client: u32) -> u32 {
        // Which way it was left is where it begins: at first the callers, and the types below.
        let up = match self.store.get(direction_key(types)).as_bool() {
            Some(up) => up,
            None => !types,
        };
        let round = self.next_id();
        self.list_references("", Vec::new());
        self.open_peek();
        // A line less than the list of references has.
        if let Some(zone) = &mut self.zone {
            zone.rows = 17;
        }
        self.references.hierarchy = Some(Box::new(Hierarchy { types, up, nodes: Vec::new(), message: Some(LOADING.into()), client, round }));
        round
    }

    /// The tree that still waits for the answer of `round`.
    fn hierarchy_of(&mut self, round: u32) -> Option<&mut Hierarchy> {
        let shown = matches!(&self.zone, Some(z) if matches!(z.what, What::Peek { .. }));
        self.references.hierarchy.as_deref_mut().filter(|h| shown && h.round == round)
    }

    fn ask_below(&mut self, at: usize) {
        let Some(hierarchy) = self.references.hierarchy.as_deref() else { return };
        let Some(node) = hierarchy.nodes.get(at) else { return };
        let method = match (hierarchy.types, hierarchy.up) {
            (false, true) => "callHierarchy/incomingCalls",
            (false, false) => "callHierarchy/outgoingCalls",
            (true, true) => "typeHierarchy/supertypes",
            (true, false) => "typeHierarchy/subtypes",
        };
        let (client, round, params) = (hierarchy.client, hierarchy.round, json!({"item": node.item}));
        let Some(client) = self.services.clients.iter_mut().find(|c| c.id == client) else { return };
        client.request(method, params, move |app: &mut App, answer| {
            let Some(hierarchy) = app.hierarchy_of(round) else { return };
            hierarchy.fill(at, &answer.unwrap_or(Value::Null));
            app.name_files(at);
            let Some(hierarchy) = app.hierarchy_of(round) else { return };
            let mut focus = None;
            if at == 0 {
                let empty = hierarchy.nodes.len() == 1;
                hierarchy.message = empty.then(|| hierarchy.nothing());
                focus = Some(1);
            }
            app.list_hierarchy(focus);
        });
    }

    /// What is shown of the items below a node; the server is still handed what it gave.
    fn name_files(&mut self, at: usize) {
        let Some(hierarchy) = self.references.hierarchy.as_deref() else { return };
        let below = hierarchy.nodes.get(at).and_then(|n| n.children.clone()).unwrap_or_default();
        let named: Vec<(usize, Value)> = below.into_iter().filter_map(|n| Some((n, as_file(&hierarchy.nodes[n].item, |folder| self.relative(folder))?))).collect();
        if let Some(hierarchy) = self.references.hierarchy.as_deref_mut() {
            for (node, shown) in named {
                hierarchy.nodes[node].shown = Some(shown);
            }
        }
    }

    /// Makes the rows anew; `focus` is where the keyboard goes then.
    fn list_hierarchy(&mut self, focus: Option<usize>) {
        self.references.list_rows();
        let count = self.references.rows.len();
        let list = self.list_mut(Area::References);
        list.count = count;
        if let Some(focus) = focus {
            list.focus = (count > 0).then(|| focus.min(count - 1));
            list.reveal = true;
            // The preview is of another item now, though it may stand in the same row.
            if let Some(super::zone::Zone { what: What::Peek { shown, .. }, .. }) = &mut self.zone {
                *shown = None;
            }
        }
    }

    pub fn toggle_hierarchy(&mut self, at: usize) {
        let Some(node) = self.references.hierarchy.as_deref_mut().and_then(|h| h.nodes.get_mut(at)) else { return };
        node.open = !node.open;
        let ask = node.open && node.children.is_none();
        self.list_hierarchy(None);
        if ask {
            self.ask_below(at);
        }
    }

    /// Shows the other direction.
    pub fn turn_hierarchy(&mut self, up: bool) {
        let round = self.next_id();
        let Some(hierarchy) = self.references.hierarchy.as_deref_mut().filter(|h| h.up != up) else { return };
        (hierarchy.up, hierarchy.round) = (up, round);
        hierarchy.nodes.truncate(1);
        let Some(first) = hierarchy.nodes.first_mut() else { return };
        (first.children, first.open) = (None, true);
        hierarchy.message = Some(LOADING.into());
        let key = direction_key(hierarchy.types);
        self.store.set(key, json!(up));
        self.list_hierarchy(Some(0));
        self.ask_below(0);
    }

    /// Goes to the item in focus and shows the tree of that one.
    pub fn refocus_hierarchy(&mut self) {
        let focus = self.list(Area::References).and_then(|l| l.focus);
        let Some((hierarchy, at)) = self.references.hierarchy.as_deref().zip(focus.and_then(|f| self.references.node(f))) else { return };
        let Some(node) = hierarchy.nodes.get(at) else { return };
        let (types, client, item, own) = (hierarchy.types, hierarchy.client, node.item.clone(), node.own.clone());
        self.close_zone();
        self.visited();
        self.open(&own.path, own.show());
        self.open_hierarchy(types, client);
        if let (Some(hierarchy), Some(node)) = (self.references.hierarchy.as_deref_mut(), root(item)) {
            hierarchy.nodes = vec![node];
            self.ask_below(0);
        }
    }

    /// Whether the tree of calls, or that of types, is open: which direction it shows.
    pub fn hierarchy_shown(&self, types: bool) -> Option<bool> {
        let shown = matches!(&self.zone, Some(z) if matches!(z.what, What::Peek { .. }));
        self.references.hierarchy.as_deref().filter(|h| shown && h.types == types).map(|h| h.up)
    }
}

fn direction_key(types: bool) -> &'static str {
    if types { "typeHierarchy.up" } else { "callHierarchy.up" }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, file: &str, line: usize) -> Value {
        json!({"name": name, "kind": 12, "uri": format!("file:///p/{file}"), "selectionRange": {"start": {"line": line, "character": 0}, "end": {"line": line, "character": 3}}})
    }

    #[test]
    fn a_whole_file_is_named_without_its_path() {
        let file = json!({"name": "/p/src/math.ts", "uri": "file:///p/src/math.ts"});
        let shown = as_file(&file, |f| f.display().to_string()).unwrap();
        assert_eq!((shown["name"].as_str(), shown["detail"].as_str()), (Some("math.ts"), Some("/p/src")));
        assert_eq!(as_file(&item("main", "a", 1), |_| String::new()), None);
    }

    #[test]
    fn calls_are_shown_where_they_are_written() {
        let range = json!({"start": {"line": 7, "character": 2}, "end": {"line": 7, "character": 5}});
        let mut tree = Hierarchy { types: false, up: false, nodes: vec![root(item("main", "a", 1)).unwrap()], message: None, client: 0, round: 0 };
        tree.fill(0, &json!([{"to": item("zed", "c", 0), "fromRanges": [range]}, {"to": item("abc", "b", 3), "fromRanges": [range]}]));
        assert_eq!(tree.visible(), [0, 1, 2]);
        assert_eq!((tree.nodes[1].item["name"].as_str(), tree.nodes[1].shows.path.as_path()), (Some("abc"), Path::new("/p/a")));
        assert_eq!(tree.title(), "Calls from 'main'");
        tree.nodes.truncate(1);
        tree.up = true;
        tree.fill(0, &json!([{"from": item("abc", "b", 3), "fromRanges": [range]}]));
        assert_eq!((tree.nodes[1].shows.path.as_path(), tree.nodes[1].shows.start), (Path::new("/p/b"), (7, 2)));
        assert_eq!(tree.title(), "Callers of 'main'");
    }
}
