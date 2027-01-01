//! What servers can do about the code at the cursor: the light bulb, the list behind it, and
//! carrying out what was chosen from it.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use serde_json::{Value, json};

use super::popups::{Entry, Menu};
use super::{App, Focus, Hit, code};
use crate::editor::{Document, DocumentId, View};
use crate::gfx::{Painter, Pointer, Rect, icons::codicon};
use crate::lsp;
use crate::text::{Position, visual_column};

/// A change a server offers for a place.
#[derive(Debug, Clone)]
pub struct Fix {
    client: u32,
    value: Value,
}

impl Fix {
    fn kind(&self) -> &str {
        self.value["kind"].as_str().unwrap_or_default()
    }

    fn title(&self) -> &str {
        self.value["title"].as_str().unwrap_or_default()
    }

    /// Why it cannot be done, for one that is only shown.
    fn disabled(&self) -> Option<&str> {
        self.value["disabled"]["reason"].as_str()
    }

    fn preferred(&self) -> bool {
        self.value["isPreferred"] == true
    }

    fn fixes(&self) -> bool {
        holds("quickfix", self.kind()) && !self.kind().is_empty()
    }
}

/// Which changes are asked for.
#[derive(Debug, Clone, Default)]
pub struct Wanted {
    /// A kind, with those below it; empty for all but what is about whole files.
    kind: String,
    /// Only what a server recommends.
    preferred: bool,
}

impl Wanted {
    pub fn kind(kind: &str) -> Wanted {
        Wanted { kind: kind.into(), preferred: false }
    }

    fn takes(&self, fix: &Fix) -> bool {
        let source = holds("source", fix.kind()) && !fix.kind().is_empty();
        let kind = if self.kind.is_empty() { !source } else { !fix.kind().is_empty() && holds(&self.kind, fix.kind()) };
        kind && (!self.preferred || fix.preferred())
    }
}

/// When a change is made without letting anyone choose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Apply {
    Never,
    /// The only one there is.
    Single,
    First,
}

/// The bulb that says something can be done about the line of the cursor.
pub struct Bulb {
    document: DocumentId,
    line: usize,
    /// One of the changes fixes a problem, and is recommended.
    fixes: bool,
    offers: Vec<Fix>,
}

/// Whether a kind is another one or below it, as `refactor.extract` is below `refactor`.
fn holds(outer: &str, inner: &str) -> bool {
    outer.is_empty() || inner.strip_prefix(outer).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// Where the bulb stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spot {
    /// Before the text of a line, at the first or the second character.
    Text(usize, usize),
    /// In the margin beside a line.
    Margin(usize),
}

/// Finds room for the bulb: before the text of its line, on a line beside it that begins with
/// nothing, or else in the margin.
fn spot(document: &Document, view: &View, head: Position, cell: f32) -> Option<Spot> {
    const ROOM: f32 = 22.0;
    let buffer = &document.buffer;
    let (line, count) = (head.line, buffer.line_count());
    let text = buffer.line(line);
    let space = crate::text::leading_whitespace(&text);
    if space.len() < text.len() && visual_column(space, usize::MAX, document.indent.tab) as f32 * cell > ROOM {
        return Some(Spot::Text(line, 0));
    }
    let open = |line: usize| {
        let text = buffer.line(line);
        text.chars().count() <= 1 || text.starts_with(char::is_whitespace)
    };
    let hidden = |line: usize| view.folded.is_hidden(line);
    let last = line + 1 == count;
    let at = if line > 0 && !hidden(line - 1) {
        let (above, below) = (open(line - 1), !last && open(line + 1));
        if !above && !below {
            return Some(Spot::Margin(line));
        }
        if above || last { line - 1 } else { line + 1 }
    } else if line == 0 && (last || !open(1) && !open(0)) {
        return Some(Spot::Margin(0));
    } else if !last && !hidden(line + 1) {
        line + 1
    } else if (head.column + 1) as f32 * cell < ROOM {
        // It would stand over the cursor.
        return None;
    } else {
        line
    };
    // A bracket alone on its line stays readable.
    let text = buffer.line(at);
    let alone = text.trim_end().chars().count() == 1 && !text.starts_with(char::is_whitespace);
    Some(Spot::Text(at, usize::from(alone)))
}

impl App {
    // Asking.

    /// The problems of a range as a server wants to hear of them.
    fn problems_in(&self, id: DocumentId, range: &Range<usize>, client: u32) -> Vec<Value> {
        let name = self.services.clients.iter().find(|c| c.id == client).map(|c| c.server.name.clone()).unwrap_or_default();
        self.documents.get(&id).into_iter().flat_map(|d| &d.diagnostics).filter(|d| d.owner.trim_end() == name && d.range.start <= range.end && range.start <= d.range.end).map(|d| d.raw.clone()).collect()
    }

    /// Asks every server for what it can do for a range, and hands all of it on at once.
    pub fn ask_fixes(&mut self, id: DocumentId, range: Range<usize>, wanted: Wanted, automatic: bool, then: impl FnOnce(&mut App, Vec<Fix>) + 'static) {
        let Some(document) = self.documents.get(&id) else { return };
        let place = lsp::range(&document.buffer, &range);
        let clients: Vec<u32> = self.servers_of(id).into_iter().filter(|c| self.services.clients.iter().any(|client| client.id == *c && client.ready && client.can("codeActionProvider"))).collect();
        if clients.is_empty() {
            return then(self, Vec::new());
        }
        let gathered = Rc::new(RefCell::new((clients.len(), Vec::new(), Some(then))));
        for client in clients {
            let mut context = json!({"diagnostics": self.problems_in(id, &range, client), "triggerKind": if automatic { 2 } else { 1 }});
            if !wanted.kind.is_empty() {
                context["only"] = json!([wanted.kind]);
            }
            let (gathered, wanted) = (gathered.clone(), wanted.clone());
            self.ask_client(client, id, "textDocument/codeAction", json!({"range": place, "context": context}), move |app, found| {
                let done = {
                    let mut all = gathered.borrow_mut();
                    all.0 -= 1;
                    let fixes = found.as_array().into_iter().flatten().map(|value| Fix { client, value: value.clone() });
                    all.1.extend(fixes.filter(|f| wanted.takes(f)));
                    if all.0 == 0 { all.2.take().map(|then| (then, std::mem::take(&mut all.1))) } else { None }
                };
                if let Some((then, mut fixes)) = done {
                    // What is about a problem goes first, and then what is recommended.
                    fixes.sort_by_key(|f| (!f.value["diagnostics"].as_array().is_some_and(|d| !d.is_empty()), !f.preferred()));
                    then(app, fixes);
                }
            });
        }
    }

    /// The kinds of changes the servers of the active file know, for `when` clauses.
    pub fn supported_fixes(&self) -> String {
        let Some((_, document)) = self.active().filter(|(_, d)| !d.read_only) else { return String::new() };
        let mut out: Vec<&str> = Vec::new();
        for id in self.servers_of(document.id) {
            let Some(client) = self.services.clients.iter().find(|c| c.id == id && c.ready) else { continue };
            let registered = client.registered.get("codeActionProvider").into_iter().flatten().map(|(_, options)| options);
            for options in std::iter::once(&client.capabilities["codeActionProvider"]).chain(registered) {
                out.extend(options["codeActionKinds"].as_array().into_iter().flatten().filter_map(Value::as_str));
            }
        }
        out.join(" ")
    }

    // The bulb.

    pub fn ask_bulb(&mut self, id: DocumentId, version: u64) {
        let Some((view, document)) = self.active().filter(|(_, d)| d.id == id && !d.read_only) else { return };
        let primary = view.selections.primary();
        let place = document.buffer.position(primary.start());
        // Between spaces there is no code to do anything about.
        let blank = {
            let line = document.buffer.line(place.line);
            let space = |at: Option<usize>| at.and_then(|at| line.chars().nth(at)).is_none_or(char::is_whitespace);
            line.is_empty() || space(place.column.checked_sub(1)) && space(Some(place.column))
        };
        let quiet = match self.config.str("editor.lightbulb.enabled") {
            "off" => true,
            "on" => false,
            _ => primary.is_empty() && blank,
        };
        if quiet || self.served(id, "codeActionProvider").is_none() {
            self.services.bulb = None;
            return;
        }
        self.ask_fixes(id, primary.range(), Wanted::default(), true, move |app, mut offers| {
            let fresh = app.active().is_some_and(|(v, d)| d.id == id && d.buffer.version == version && d.buffer.line_of(v.selections.primary().start()) == place.line);
            if !fresh {
                return;
            }
            offers.retain(|f| f.disabled().is_none());
            let fixes = offers.iter().any(|f| f.fixes() && f.preferred());
            app.services.bulb = (!offers.is_empty()).then_some(Bulb { document: id, line: place.line, fixes, offers });
        });
    }

    fn bulb_place(&self, view: &View, document: &Document, geometry: &code::Geometry) -> Option<Rect> {
        let bulb = self.services.bulb.as_ref()?;
        let head = document.buffer.position(view.selections.primary().start().min(document.buffer.len()));
        if bulb.document != document.id || bulb.line != head.line || self.focus != Focus::Editor {
            return None;
        }
        let row = |line: usize| geometry.row_y(view, view.map.row_of(Position::new(line, 0)));
        let place = match spot(document, view, head, geometry.cell)? {
            Spot::Text(line, column) => Rect::new((geometry.text_x + column as f32 * geometry.cell - view.scroll_x).round(), row(line), 16.0, 16.0),
            Spot::Margin(line) => Rect::new(geometry.rect.x, row(line), geometry.line_height, geometry.line_height),
        };
        (place.y >= geometry.rect.y && place.bottom() <= geometry.rect.bottom()).then_some(place)
    }

    pub fn paint_bulb(&self, p: &mut Painter<Hit>, view: &View, document: &Document, geometry: &code::Geometry) {
        let (Some(bulb), Some(place)) = (&self.services.bulb, self.bulb_place(view, document, geometry)) else { return };
        let (icon, color) = if bulb.fixes { ("lightbulb-autofix", "editorLightBulbAutoFix.foreground") } else { ("lightbulb", "editorLightBulb.foreground") };
        p.icon(place, codicon(icon), 16.0, self.color(color));
        let keys = |command: &str| self.keymap.label(command);
        let tooltip = match (bulb.fixes, keys("editor.action.autoFix"), keys("editor.action.quickFix")) {
            (true, Some(keys), _) => format!("Show Code Actions. Preferred Quick Fix Available ({keys})"),
            (false, _, Some(keys)) => format!("Show Code Actions ({keys})"),
            _ => "Show Code Actions".into(),
        };
        p.region_with(place, Hit::command("ttycode.lightBulb"), Pointer::Hand, Some(tooltip));
    }

    /// Opens the list the bulb stands for, below it.
    fn press_bulb(&mut self) {
        self.focus_editor();
        let Some(bulb) = &self.services.bulb else { return };
        let (offers, line) = (bulb.offers.clone(), bulb.line);
        let Some(geometry) = self.geometries.get(&self.active_group).copied() else { return };
        let Some(place) = self.active().and_then(|(view, document)| self.bulb_place(view, document, &geometry)) else { return };
        let above = self.active().is_some_and(|(view, _)| place.y < geometry.row_y(view, view.map.row_of(Position::new(line, 0))));
        let pad = (geometry.line_height / 3.0).floor() + if above { geometry.line_height } else { 0.0 };
        self.show_fixes(offers, Some((self.mouse.0, place.bottom() + pad)), false);
    }

    // The list.

    /// Asks for changes at the cursor and offers them. `none` is said when there are none.
    fn offer(&mut self, wanted: Wanted, apply: Apply, none: String, nearby: bool) {
        let Some((view, document)) = self.active() else { return };
        let (id, primary) = (document.id, view.selections.primary());
        let line = document.buffer.line_of(primary.head);
        // Problems on the same line, whose fixes are offered when there are none right here.
        let around: Vec<usize> = document
            .diagnostics
            .iter()
            .filter(|_| nearby && self.config.bool("editor.codeActionWidget.includeNearbyQuickFixes"))
            .filter(|d| document.buffer.line_of(d.range.end) == line || document.buffer.line_of(d.range.start) == line)
            .map(|d| d.range.end)
            .collect();
        self.ask_fixes(id, primary.range(), wanted.clone(), false, move |app, fixes| {
            if fixes.iter().any(|f| f.fixes() && f.disabled().is_none()) {
                return app.offered(fixes, &wanted, apply, &none);
            }
            let kind = if wanted.kind.is_empty() { Wanted::kind("quickfix") } else { wanted.clone() };
            app.look_around(id, primary.head, around, (fixes, kind, usize::MAX), move |app, fixes| app.offered(fixes, &wanted, apply, &none));
        });
    }

    /// Asks for the fixes of problems one by one, those of the nearest going first.
    fn look_around(&mut self, id: DocumentId, head: usize, mut around: Vec<usize>, so_far: (Vec<Fix>, Wanted, usize), then: impl FnOnce(&mut App, Vec<Fix>) + 'static) {
        let (mut fixes, kind, distance) = so_far;
        if around.is_empty() {
            fixes.sort_by_key(|f| !f.preferred());
            return then(self, fixes);
        }
        let at = around.remove(0);
        self.ask_fixes(id, at..at, kind.clone(), false, move |app, found| {
            let own = head.abs_diff(at);
            let new: Vec<Fix> = found.into_iter().filter(|f| !fixes.iter().any(|known| known.title() == f.title())).collect();
            if own < distance {
                fixes.splice(0..0, new);
            } else {
                fixes.extend(new);
            }
            app.look_around(id, head, around, (fixes, kind, own), then);
        });
    }

    fn offered(&mut self, fixes: Vec<Fix>, wanted: &Wanted, apply: Apply, none: &str) {
        let special = !wanted.kind.is_empty();
        let valid = fixes.iter().filter(|f| f.disabled().is_none()).count();
        if special {
            if apply == Apply::First && valid > 0 || apply == Apply::Single && valid == 1 {
                if let Some(fix) = fixes.into_iter().find(|f| f.disabled().is_none()) {
                    self.apply_fix(fix);
                }
                return;
            }
            let why = if apply == Apply::First && valid == 0 || apply == Apply::Single && fixes.len() == 1 { fixes.iter().find_map(|f| f.disabled()) } else { None };
            if let Some(why) = why {
                return self.say(why.to_string());
            }
        }
        if fixes.is_empty() || !special && valid == 0 {
            return self.say(none.to_string());
        }
        self.show_fixes(fixes, None, special);
    }

    /// Shows a list to choose from at a place, or else at the cursor. `special` ones were asked
    /// for by their kind: then it can also tell of those that cannot be done.
    pub fn show_fixes(&mut self, fixes: Vec<Fix>, at: Option<(f32, f32)>, special: bool) {
        const GROUPS: [(&str, &str, &str, &str); 8] = [
            ("quickfix", "Quick Fix", "light-bulb", "editorLightBulb.foreground"),
            ("refactor.extract", "Extract", "wrench", ""),
            ("refactor.inline", "Inline", "wrench", ""),
            ("refactor.rewrite", "Rewrite", "wrench", ""),
            ("refactor.move", "Move", "wrench", ""),
            ("refactor.surround", "Surround With", "surround-with", ""),
            ("source", "Source Action", "symbol-file", ""),
            ("", "More Actions...", "", ""),
        ];
        let valid = fixes.iter().filter(|f| f.disabled().is_none()).count();
        let all = special && (self.services.all_fixes || valid == 0);
        let headings = self.config.bool("editor.codeActionWidget.showHeaders");
        let mut entries = Vec::new();
        let group_of = |fix: &Fix| GROUPS.iter().position(|(kind, ..)| holds(kind, fix.kind()) && (kind.is_empty() || !fix.kind().is_empty())).unwrap_or(GROUPS.len() - 1);
        for (at, (_, heading, icon, color)) in GROUPS.iter().enumerate() {
            let members: Vec<&Fix> = fixes.iter().filter(|f| if headings { group_of(f) == at } else { at == 0 }).filter(|f| all || f.disabled().is_none()).collect();
            if members.is_empty() {
                continue;
            }
            if headings {
                entries.push(Entry::Heading((*heading).into()));
            }
            for fix in members.into_iter().take(100) {
                let title = fix.title().lines().next().unwrap_or_default().to_string();
                let chosen = fix.clone();
                let entry = Entry::action(&title, move |app: &mut App| app.apply_fix(chosen.clone())).enabled(fix.disabled().is_none());
                entries.push(if icon.is_empty() || !headings { entry } else { entry.icon(icon, color) });
            }
        }
        let Some(geometry) = self.geometries.get(&self.active_group).copied() else { return };
        let Some((view, document)) = self.active() else { return };
        let (row, cell) = view.cell_of(&document.buffer, document.buffer.position(view.head()), document.indent.tab);
        let at = at.unwrap_or((geometry.text_x + cell as f32 * geometry.cell - view.scroll_x, geometry.row_y(view, row) + geometry.line_height));
        let mut menu = Menu::new(at, entries).of_actions(geometry.line_height);
        if special && valid > 0 && valid < fixes.len() {
            let label = if self.services.all_fixes { "Hide Disabled" } else { "Show Disabled" };
            menu = menu.footer(label, move |app: &mut App| {
                app.services.all_fixes ^= true;
                app.show_fixes(fixes.clone(), Some(at), true);
            });
        }
        self.open_menu(menu);
    }

    fn apply_fix(&mut self, fix: Fix) {
        // Old servers give plain commands.
        if fix.value["command"].is_string() {
            return self.run_server_command(fix.client, &fix.value);
        }
        let resolves = self.services.clients.iter().find(|c| c.id == fix.client).is_some_and(|c| {
            let later = c.registered.get("codeActionProvider").into_iter().flatten().any(|(_, o)| o["resolveProvider"] == true);
            later || c.capabilities["codeActionProvider"]["resolveProvider"] == true
        });
        if fix.value["edit"].is_null() && resolves {
            let client = fix.client;
            if let Some(found) = self.services.clients.iter_mut().find(|c| c.id == client) {
                found.request("codeAction/resolve", fix.value, move |app, answer| match answer {
                    Ok(value) => app.finish_fix(client, &value),
                    Err(error) => app.error(&error),
                });
            }
            return;
        }
        self.finish_fix(fix.client, &fix.value);
    }

    fn finish_fix(&mut self, client: u32, value: &Value) {
        if value["edit"].is_object() {
            self.apply_workspace_edit(&value["edit"]);
        }
        if value["command"].is_object() {
            self.run_server_command(client, &value["command"]);
        }
        self.services.look_for_bulb();
    }

    // Commands.

    /// Commands about changes that servers offer. Shortcuts can name a kind of them.
    pub fn fix_command(&mut self, id: &str, args: &Value) -> bool {
        let none = |what: &str, wanted: &Wanted, given: bool| {
            let preferred = if wanted.preferred { "preferred " } else { "" };
            if given { format!("No {preferred}{what} for '{}' available", wanted.kind) } else { format!("No {preferred}{what} available") }
        };
        let given = args["kind"].is_string();
        let read = |kind: &str| Wanted { kind: args["kind"].as_str().unwrap_or(kind).into(), preferred: args["preferred"] == true };
        let when = |default: Apply| match args["apply"].as_str() {
            Some("first") => Apply::First,
            Some("ifSingle") => Apply::Single,
            Some("never") => Apply::Never,
            _ => default,
        };
        match id {
            "ttycode.lightBulb" => self.press_bulb(),
            "editor.action.quickFix" => self.offer(Wanted::default(), Apply::Never, "No code actions available".into(), true),
            "editor.action.autoFix" => self.offer(Wanted { kind: "quickfix".into(), preferred: true }, Apply::Single, "No auto fixes available".into(), true),
            "editor.action.codeAction" => {
                let wanted = read("");
                let text = none("code actions", &wanted, given);
                self.offer(wanted, when(Apply::Single), text, false);
            }
            "editor.action.refactor" => {
                let wanted = read("refactor");
                let text = none("refactorings", &wanted, given);
                self.offer(wanted, when(Apply::Never), text, false);
            }
            "editor.action.sourceAction" => {
                let wanted = read("source");
                let text = none("source actions", &wanted, given);
                self.offer(wanted, when(Apply::Never), text, false);
            }
            "editor.action.organizeImports" => self.offer(Wanted::kind("source.organizeImports"), Apply::Single, "No organize imports action available".into(), false),
            "editor.action.fixAll" => self.offer(Wanted::kind("source.fixAll"), Apply::Single, "No fix all action available".into(), false),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::document::sample;

    #[test]
    fn kinds_are_told_apart_by_their_parts() {
        assert!(holds("refactor", "refactor.extract.function") && holds("refactor", "refactor") && holds("", "x"));
        assert!(!holds("refactor", "refactoring") && !holds("refactor.extract", "refactor"));
        let fix = |kind: &str, preferred: bool| Fix { client: 1, value: json!({"title": "t", "kind": kind, "isPreferred": preferred}) };
        assert!(Wanted::default().takes(&fix("quickfix", false)) && Wanted::default().takes(&fix("", false)));
        assert!(!Wanted::default().takes(&fix("source.fixAll", false)) && Wanted::kind("source").takes(&fix("source.fixAll", false)));
        assert!(!Wanted::kind("quickfix").takes(&fix("", false)));
        let preferred = Wanted { kind: "quickfix".into(), preferred: true };
        assert!(preferred.takes(&fix("quickfix", true)) && !preferred.takes(&fix("quickfix", false)));
    }

    #[test]
    fn the_bulb_keeps_out_of_the_way() {
        let place = |text: &str, line: usize, column: usize| {
            let document = sample(text, "plaintext");
            let view = View::new(document.id);
            spot(&document, &view, Position::new(line, column), 7.8)
        };
        // Before the text where that is indented far enough.
        assert_eq!(place("a\n    b\nc\n", 1, 5), Some(Spot::Text(1, 0)));
        // On an empty line beside it, the one above first.
        assert_eq!(place("ab\n\ncd\n\nef\n", 2, 1), Some(Spot::Text(1, 0)));
        assert_eq!(place("ab\ncd\n\nef\n", 1, 1), Some(Spot::Text(2, 0)));
        assert_eq!(place("ab\n\n", 0, 0), Some(Spot::Text(1, 0)));
        // A closing bracket stays readable.
        assert_eq!(place("ab {\n  cd\n}\n", 1, 3), Some(Spot::Text(2, 1)));
        // Between two lines with text only the margin is left.
        assert_eq!(place("ab\ncd\nef\n", 1, 1), Some(Spot::Margin(1)));
        assert_eq!(place("abc", 0, 1), Some(Spot::Margin(0)));
    }
}
