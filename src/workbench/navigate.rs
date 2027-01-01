//! Going from names to where they are defined and used, renaming them, formatting code, and
//! finding symbols by name.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::documents::Show;
use super::field::{Field, Look};
use super::language::{Location, text_edits};
use super::outline::kind_icon;
use super::quick::Item;
use super::{App, FieldId, Focus, Hit, fuzzy};
use crate::editor::DocumentId;
use crate::editor::document::{Diagnostic, Severity};
use crate::gfx::{Painter, Pointer, Rect, icons::codicon};
use crate::lsp;
use crate::text::words::{SEPARATORS, word_at};
use crate::text::{Selection, Selections};

/// The box a new name is typed in, at the name itself.
pub struct Rename {
    document: DocumentId,
    range: std::ops::Range<usize>,
    pub field: Field,
}

impl App {
    pub fn at_cursor(&self) -> Option<(DocumentId, usize, Value)> {
        let (view, document) = self.active()?;
        Some((document.id, view.head(), lsp::position(&document.buffer, view.head())))
    }

    fn word_here(&self) -> String {
        self.active().and_then(|(v, d)| word_at(&d.buffer, v.head(), SEPARATORS).map(|w| d.buffer.slice(w))).unwrap_or_default()
    }

    /// Goes to what a server names for the cursor, or lets one choose if there are several.
    fn go_to(&mut self, what: &'static str, capability: &str, method: &str, peek: bool, beside: bool) {
        let Some((id, head, position)) = self.at_cursor() else { return };
        let word = self.word_here();
        let asked = self.ask_server(id, capability, method, json!({"position": position}), move |app, found| {
            let list: Vec<Value> = match found {
                Value::Array(all) => all,
                Value::Null => Vec::new(),
                one => vec![one],
            };
            let locations: Vec<Location> = list.iter().filter_map(Location::read).collect();
            match locations.as_slice() {
                [] => app.say(if word.is_empty() { format!("No {what} found") } else { format!("No {what} found for '{word}'") }),
                [one] if !peek => {
                    // On the definition itself, where it is used is more interesting.
                    let here = app.active_path().as_ref() == Some(&one.path)
                        && app.documents.get(&id).is_some_and(|d| {
                            let start = d.buffer.offset_utf16(one.start.0, one.start.1);
                            let end = d.buffer.offset_utf16(one.end.0, one.end.1);
                            start <= head && head <= end
                        });
                    if here && what == "definition" {
                        return app.run("editor.action.goToReferences");
                    }
                    app.visited();
                    let show = Show { beside, ..one.show() };
                    app.open(&one.path.clone(), show);
                    app.visited();
                }
                _ => app.show_locations(&super::panel::capitalize(&format!("{what}s")), locations),
            }
        });
        if !asked {
            self.say(format!("No {what} found"));
        }
    }

    pub fn show_locations(&mut self, title: &str, locations: Vec<Location>) {
        if locations.is_empty() {
            return self.say(format!("No {} found", title.to_lowercase()));
        }
        self.list_references(title, locations);
        self.open_peek();
    }

    fn find_references(&mut self, peek: bool) {
        let Some((id, _, position)) = self.at_cursor() else { return };
        let word = self.word_here();
        let params = json!({"position": position, "context": {"includeDeclaration": true}});
        let asked = self.ask_server(id, "referencesProvider", "textDocument/references", params, move |app, found| {
            let locations: Vec<Location> = found.as_array().into_iter().flatten().filter_map(Location::read).collect();
            match locations.len() {
                0 => app.say(format!("No references found for '{word}'")),
                1 if !peek => {
                    app.visited();
                    app.open(&locations[0].path.clone(), locations[0].show());
                    app.visited();
                }
                _ => app.show_locations("References", locations),
            }
        });
        if !asked {
            self.say("No references found");
        }
    }

    // Renaming.

    fn begin_rename_symbol(&mut self) {
        let Some((id, head, position)) = self.at_cursor() else { return };
        let Some(client) = self.served(id, "renameProvider") else { return self.say("The element can't be renamed.") };
        let prepares = self.services.clients.iter().find(|c| c.id == client).is_some_and(|c| c.capabilities["renameProvider"]["prepareProvider"] == true);
        let open = move |app: &mut App, range: Option<std::ops::Range<usize>>, text: Option<String>| {
            let Some(document) = app.documents.get(&id) else { return };
            let Some(range) = range.or_else(|| word_at(&document.buffer, head, SEPARATORS)) else { return };
            let text = text.unwrap_or_else(|| document.buffer.slice(range.clone()));
            let mut field = Field::new(&text);
            field.select_all();
            app.rename = Some(Rename { document: id, range, field });
            app.focus = Focus::Field(FieldId::Rename);
        };
        if !prepares {
            return open(self, None, None);
        }
        self.ask_client(client, id, "textDocument/prepareRename", json!({"position": position}), move |app, found| {
            if found.is_null() {
                return app.say("You cannot rename this element.");
            }
            let Some(document) = app.documents.get(&id) else { return };
            let range = if found["range"].is_object() { Some(&found["range"]) } else { found["start"].is_object().then_some(&found) };
            let range = range.map(|r| lsp::offsets(&document.buffer, r));
            open(app, range, found["placeholder"].as_str().map(str::to_string));
        });
    }

    pub fn finish_rename(&mut self, accept: bool) {
        let Some(rename) = self.rename.take() else { return };
        self.focus_editor();
        let name = rename.field.text().trim().to_string();
        let Some(document) = self.documents.get(&rename.document) else { return };
        if !accept || name.is_empty() || document.buffer.slice(rename.range.clone()) == name {
            return;
        }
        let position = lsp::position(&document.buffer, rename.range.start);
        let id = rename.document;
        let Some(client) = self.served(id, "renameProvider") else { return };
        let uri = self.documents.get(&id).and_then(|d| d.path()).map(lsp::uri).unwrap_or_default();
        let Some(client) = self.services.clients.iter_mut().find(|c| c.id == client) else { return };
        client.request("textDocument/rename", json!({"textDocument": {"uri": uri}, "position": position, "newName": name}), |app, answer| match answer {
            Ok(edit) if edit.is_object() => {
                app.apply_workspace_edit(&edit);
            }
            Ok(_) => app.status("No result."),
            Err(error) => app.warn(&error),
        });
    }

    pub fn paint_rename(&mut self, p: &mut Painter<Hit>) {
        let Some(mut rename) = self.rename.take() else { return };
        let Some(geometry) = self.geometries.get(&self.active_group).copied() else { return };
        let Some((view, document)) = self.active().filter(|(_, d)| d.id == rename.document) else { return };
        let position = document.buffer.position(rename.range.start.min(document.buffer.len()));
        let (row, cell) = view.cell_of(&document.buffer, position, document.indent.tab);
        let theme = self.theme.clone();
        let ink = crate::gfx::Ink::new(10.4, theme.color("editorWidget.foreground")).fade(0.8);
        let note = "Enter to Rename";
        let width = (p.measure(rename.field.text(), crate::gfx::ui(13.0)) + 40.0).max(p.measure(note, ink.font)).clamp(150.0, 420.0) + 10.0;
        let y = geometry.row_y(view, row) + geometry.line_height;
        let place = Rect::new((geometry.text_x + cell as f32 * geometry.cell - view.scroll_x).clamp(0.0, (p.size.0 - width).max(0.0)).ceil(), y.round(), width.round(), 54.0);
        p.shadow(place.inset(-2.0, -2.0), 10.0, 8.0, 0.0, theme.color("widget.shadow"));
        p.rounded(place, 8.0, theme.color("editorWidget.background"));
        p.border(place, 8.0, p.hairline(), theme.get("editorWidget.border").unwrap_or(theme.color("widget.border")));
        p.region(place, Hit::Nothing, Pointer::Default);
        let look = Look { placeholder: "", focused: self.focus == Focus::Field(FieldId::Rename), size: 13.0, invalid: false, right: 0.0, letters: super::field::Letters::Own };
        rename.field.paint_in(p, Rect::new(place.x + 5.0, place.y + 5.0, place.w - 10.0, 30.0), 4.0, &theme, look, Hit::Field(FieldId::Rename));
        p.text_fit(Rect::new(place.x + 5.0, place.y + 35.0, place.w - 10.0, 18.2), note, ink);
        self.rename = Some(rename);
    }

    // Messages.

    /// Says something at the cursor, for a while or until that moves.
    pub fn say(&mut self, text: impl Into<String>) {
        let text = text.into();
        match self.active().map(|(view, document)| (document.id, view.head())) {
            Some((id, at)) if self.focus == Focus::Editor => self.said = Some((text, id, at, std::time::Instant::now())),
            _ => self.status(text),
        }
    }

    /// Whether something is said at the cursor, which `escape` puts away.
    pub fn saying(&self) -> bool {
        self.said.is_some()
    }

    pub fn paint_said(&mut self, p: &mut Painter<Hit>) {
        const LONG: std::time::Duration = std::time::Duration::from_secs(3);
        let Some((text, id, at, since)) = self.said.take() else { return };
        let Some(geometry) = self.geometries.get(&self.active_group).copied() else { return };
        let Some((view, document)) = self.active().filter(|(v, d)| d.id == id && v.head() == at && self.focus == Focus::Editor && since.elapsed() < LONG) else { return };
        let (row, cell) = view.cell_of(&document.buffer, document.buffer.position(at), document.indent.tab);
        let top = geometry.row_y(view, row);
        let ink = crate::gfx::Ink::new(13.0, self.color("editorHoverWidget.foreground"));
        let width = p.measure(&text, ink.font) + 10.0;
        let x = (geometry.text_x + cell as f32 * geometry.cell - view.scroll_x - 6.0).clamp(0.0, (p.size.0 - width).max(0.0)).round();
        let border = self.color("inputValidation.infoBorder");
        let place = Rect::new(x, top - 32.0, width.round(), 24.0);
        p.polygon(&[(x + 2.0, place.bottom()), (x + 10.0, place.bottom() + 8.0), (x + 18.0, place.bottom())], None, border);
        p.rounded(place, 3.0, self.color("editorHoverWidget.background"));
        p.border(place, 3.0, p.hairline(), border);
        p.text(Rect::new(x + 5.0, place.y + 3.0, width, 18.0), &text, ink);
        self.wake_in(LONG.saturating_sub(since.elapsed()));
        self.said = Some((text, id, at, since));
    }

    // Formatting.

    fn format_options(&self, id: DocumentId) -> Value {
        let Some(document) = self.documents.get(&id) else { return Value::Null };
        json!({
            "tabSize": if document.indent.spaces { document.indent.size } else { document.indent.tab },
            "insertSpaces": document.indent.spaces,
            "trimTrailingWhitespace": self.config.bool("files.trimTrailingWhitespace"),
            "insertFinalNewline": self.config.bool("files.insertFinalNewline"),
            "trimFinalNewlines": self.config.bool("files.trimFinalNewlines"),
        })
    }

    /// Lets a server format a document. `then` runs afterwards, whether that worked or not; false
    /// when there is nobody to ask.
    pub fn format(&mut self, id: DocumentId, range: Option<std::ops::Range<usize>>, then: impl FnOnce(&mut App) + 'static) -> bool {
        match self.formatter_for(id, range.is_some()) {
            super::formatters::Chosen::Server(client) => self.format_with(client, id, range, then),
            super::formatters::Chosen::Unsettled(why) => {
                self.note_unsettled(id, &why);
                false
            }
            super::formatters::Chosen::Nobody => false,
        }
    }

    /// The same, by a server that has been chosen.
    pub fn format_with(&mut self, client: u32, id: DocumentId, range: Option<std::ops::Range<usize>>, then: impl FnOnce(&mut App) + 'static) -> bool {
        let Some(document) = self.documents.get(&id) else { return false };
        let version = document.buffer.version;
        let mut params = json!({"options": self.format_options(id)});
        let method = match &range {
            Some(range) => {
                params["range"] = lsp::range(&document.buffer, range);
                "textDocument/rangeFormatting"
            }
            None => "textDocument/formatting",
        };
        self.ask_client(client, id, method, params, move |app, found| {
            if let Some(document) = app.documents.get(&id).filter(|d| d.buffer.version == version) {
                let edits = text_edits(&document.buffer, &found);
                app.edit_document(id, edits);
            }
            then(app);
        })
    }

    /// Text was pasted from `from` on: formats it, if the settings want that.
    pub fn pasted(&mut self, from: usize) {
        let Some((view, document)) = self.active() else { return };
        let (id, to) = (document.id, view.head());
        if view.selections.len() == 1 && to > from && self.config.bool_for("editor.formatOnPaste", &document.language) {
            self.format(id, Some(from..to), |_| {});
        }
    }

    fn format_command(&mut self, selection: bool) {
        let Some((view, document)) = self.active() else { return };
        let (id, range) = (document.id, view.selections.primary().range());
        let language = self.languages.name(&document.language);
        let range = (selection && !range.is_empty()).then_some(range);
        if let super::formatters::Chosen::Unsettled(why) = self.formatter_for(id, range.is_some()) {
            return self.ask_formatter(id, range, &why);
        }
        if !self.format(id, range, |_| {}) {
            self.inform(&format!("There is no formatter for '{language}' files installed."));
        }
    }

    // Problems.

    /// Goes to the next problem in the file, or in all files.
    fn next_problem(&mut self, forward: bool, everywhere: bool) {
        let Some((view, document)) = self.active() else { return };
        let head = view.head();
        let mut list: Vec<&Diagnostic> = document.diagnostics.iter().filter(|d| d.severity != Severity::Hint).collect();
        list.sort_by_key(|d| d.range.start);
        let shown = matches!(&self.zone, Some(z) if matches!(z.what, super::zone::What::Problem(_)));
        let found = if forward {
            list.iter().find(|d| if shown { d.range.start > head } else { d.range.start >= head }).copied()
        } else {
            list.iter().rev().find(|d| d.range.start < head).copied()
        };
        let path = document.path().map(PathBuf::from);
        if found.is_none() && everywhere {
            let files: Vec<&PathBuf> = self.problems.files.iter().filter(|(_, p)| p.iter().any(|p| p.severity != Severity::Hint)).map(|(f, _)| f).collect();
            let at = path.as_ref().and_then(|p| files.iter().position(|f| *f == p));
            let next = match (at, forward) {
                (Some(at), true) => (at + 1) % files.len().max(1),
                (Some(at), false) => (at + files.len() - 1) % files.len().max(1),
                (None, _) => 0,
            };
            if let Some(next) = files.get(next).map(|p| (*p).clone()).filter(|n| Some(n) != path.as_ref()) {
                let first = self.problems.files[&next].iter().find(|p| p.severity != Severity::Hint).map(|p| p.at);
                self.open(&next, Show { at: first, ..Show::default() });
                return;
            }
        }
        // Around the end it goes on from the start.
        let Some(problem) = found.or(if forward { list.first().copied() } else { list.last().copied() }).cloned() else { return self.status("No problems") };
        self.go_to_problem(problem);
    }

    /// Puts the cursor on a problem and opens the box about it.
    pub fn go_to_problem(&mut self, problem: Diagnostic) {
        if let Some((view, document)) = self.active_mut() {
            view.select(Selections::single(Selection::caret(problem.range.start.min(document.buffer.len()))));
            view.reveal = Some(crate::editor::view::Reveal::CenterIfOutside);
        }
        self.show_problem(problem);
    }

    // Symbols.

    /// The symbols of the active file, for `@` in the box at the top.
    pub fn go_to_offset(&mut self, at: usize) {
        self.visited();
        if let Some((view, document)) = self.active_mut() {
            view.select(Selections::single(Selection::caret(at.min(document.buffer.len()))));
            view.reveal_folded(&document.buffer);
            view.reveal = Some(crate::editor::view::Reveal::Center);
        }
        self.focus_editor();
        self.visited();
    }

    /// Offers the symbols on the same level as the one around the cursor that is nested so deep.
    pub fn pick_symbol_beside(&mut self, depth: usize) {
        let Some(head) = self.active().map(|(view, _)| view.head()) else { return };
        let around = self.symbols_at(head);
        let mut level = &self.outline.symbols;
        for symbol in around.iter().take(depth) {
            match level.iter().find(|s| s.range == symbol.range) {
                Some(found) => level = &found.children,
                None => return,
            }
        }
        let theme = self.theme.clone();
        let current = around.get(depth).and_then(|own| level.iter().position(|s| s.range == own.range));
        let items = level
            .iter()
            .map(|symbol| {
                let (icon, color) = kind_icon(symbol.kind, &theme);
                let at = symbol.name_range.start;
                Item { icon: Some((codicon(icon), Some(color))), ..Item::new(symbol.name.clone(), move |app| app.go_to_offset(at)).describe(symbol.detail.clone()) }
            })
            .collect();
        self.pick("Go to a symbol", items);
        if let (Some(quick), Some(current)) = (&mut self.quick, current) {
            quick.list.focus_on(current);
        }
    }

    pub fn symbol_items(&mut self, query: &str) -> Vec<Item> {
        self.want_symbols();
        let (by_kind, query) = match query.strip_prefix(':') {
            Some(rest) => (true, rest.trim()),
            None => (false, query.trim()),
        };
        // Where more than one word is typed, the others may be found in the names around a symbol.
        let (name, around) = query.split_once(char::is_whitespace).map_or((query, ""), |(name, rest)| (name, rest.trim()));
        let mut found: Vec<(i32, &'static str, Item)> = Vec::new();
        let rows = self.all_symbols();
        for row in &rows {
            let symbol = &row.symbol;
            let (score, in_label, in_description) = if query.is_empty() {
                (0, Vec::new(), Vec::new())
            } else if let Some((score, marks)) = fuzzy::score(query, &symbol.name) {
                (score, marks, Vec::new())
            } else {
                let Some((score, marks)) = fuzzy::score(name, &symbol.name).filter(|_| !around.is_empty()) else { continue };
                let Some((more, within)) = fuzzy::score(around, &row.around) else { continue };
                (score + more, marks, within)
            };
            let (icon, color) = kind_icon(symbol.kind, &self.theme);
            let start = symbol.name_range.start;
            let item = Item::new(symbol.name.trim(), move |app| app.go_to_offset(start))
                .describe(row.around.clone())
                .at(symbol.range.clone(), start)
                .button("split-horizontal", "Open to the Side", move |app| app.go_to_offset_beside(start));
            found.push((score, symbol.kind, Item { icon: Some((codicon(icon), Some(color))), in_label, in_description, ..item }));
        }
        let kinds = |kind: &str| match kind {
            "class" => "classes".to_string(),
            "enum" => "enumerations".into(),
            "enum-member" => "enumeration members".into(),
            "" | "null" | "property" => "properties".into(),
            kind => format!("{}s", kind.replace('-', " ")),
        };
        if by_kind {
            found.sort_by(|a, b| kinds(a.1).cmp(&kinds(b.1)).then(b.0.cmp(&a.0)));
        } else if !query.is_empty() {
            found.sort_by_key(|(score, ..)| std::cmp::Reverse(*score));
        }
        let mut headings: Vec<(usize, String)> = Vec::new();
        if by_kind {
            for (at, (_, kind, _)) in found.iter().enumerate() {
                if at == 0 || found[at - 1].1 != *kind {
                    headings.push((at, format!("{} ({})", kinds(kind), found.iter().filter(|(_, k, _)| k == kind).count())));
                }
            }
        } else if !found.is_empty() {
            headings.push((0, format!("symbols ({})", found.len())));
        }
        let mut out: Vec<Item> = found.into_iter().map(|(_, _, item)| item).collect();
        for (at, text) in headings {
            out[at].heading = Some(text);
        }
        if out.is_empty() {
            out.push(Item::note(if self.active().is_none() {
                "To go to a symbol, first open a text editor with symbol information."
            } else if self.outline.waiting {
                "Loading symbols..."
            } else if !query.is_empty() {
                "No matching editor symbols"
            } else {
                "The active text editor does not provide symbol information."
            }));
        }
        out
    }

    /// Shows the text in a second group, at another place.
    fn go_to_offset_beside(&mut self, at: usize) {
        let Some(id) = self.active().map(|(_, document)| document.id) else { return };
        self.open_document(id, &super::documents::Show { beside: true, ..Default::default() });
        self.go_to_offset(at);
    }

    /// Looks for symbols in all files, for `#` in the box at the top.
    pub fn ask_workspace_symbols(&mut self, query: &str) {
        let Some(quick) = &mut self.quick else { return };
        let round = quick.round;
        let query = query.trim().to_string();
        let clients: Vec<u32> = self.services.clients.iter().filter(|c| c.ready && c.can("workspaceSymbolProvider")).map(|c| c.id).collect();
        if clients.is_empty() || query.is_empty() {
            let text = if clients.is_empty() { "No language server is running that knows symbols." } else { "Type to search for symbols" };
            quick.show(vec![Item::note(text)]);
            return;
        }
        quick.busy = true;
        for id in clients {
            let asked = query.clone();
            let Some(client) = self.services.clients.iter_mut().find(|c| c.id == id) else { continue };
            client.request("workspace/symbol", json!({"query": query}), move |app, answer| {
                let found = answer.unwrap_or(Value::Null);
                let mut scored: Vec<(i32, Item)> = Vec::new();
                for value in found.as_array().into_iter().flatten().take(2000) {
                    let name = value["name"].as_str().unwrap_or_default();
                    let Some((score, marks)) = fuzzy::score(&asked, name) else { continue };
                    let Some(location) = Location::read(&value["location"]) else { continue };
                    let kind = super::outline::KINDS.get(value["kind"].as_u64().unwrap_or(0) as usize).copied().unwrap_or_default();
                    let (icon, color) = kind_icon(kind, &app.theme);
                    let around = value["containerName"].as_str().unwrap_or_default();
                    let place = app.relative(&location.path);
                    let description = if around.is_empty() { place } else { format!("{around} • {place}") };
                    let item = Item::new(name, move |app: &mut App| {
                        app.visited();
                        app.open(&location.path.clone(), location.show());
                        app.visited();
                    })
                    .describe(description);
                    scored.push((score, Item { icon: Some((codicon(icon), Some(color))), in_label: marks, ..item }));
                }
                scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
                let Some(quick) = app.quick.as_mut().filter(|q| q.round == round) else { return };
                let mut items: Vec<Item> = scored.into_iter().map(|(_, item)| item).take(500).collect();
                if items.is_empty() {
                    items.push(Item::note("No matching workspace symbols"));
                }
                quick.show(items);
            });
        }
    }

    /// Runs a command about code that a server knows. False when `id` is not one.
    pub fn code_command(&mut self, id: &str) -> bool {
        match id {
            "editor.action.revealDefinition" | "editor.action.goToDeclaration" => self.go_to("definition", "definitionProvider", "textDocument/definition", false, false),
            "editor.action.revealDefinitionAside" => self.go_to("definition", "definitionProvider", "textDocument/definition", false, true),
            "editor.action.peekDefinition" => self.go_to("definition", "definitionProvider", "textDocument/definition", true, false),
            "editor.action.revealDeclaration" => self.go_to("declaration", "declarationProvider", "textDocument/declaration", false, false),
            "editor.action.peekDeclaration" => self.go_to("declaration", "declarationProvider", "textDocument/declaration", true, false),
            "editor.action.goToTypeDefinition" => self.go_to("type definition", "typeDefinitionProvider", "textDocument/typeDefinition", false, false),
            "editor.action.peekTypeDefinition" => self.go_to("type definition", "typeDefinitionProvider", "textDocument/typeDefinition", true, false),
            "editor.action.goToImplementation" => self.go_to("implementation", "implementationProvider", "textDocument/implementation", false, false),
            "editor.action.peekImplementation" => self.go_to("implementation", "implementationProvider", "textDocument/implementation", true, false),
            "editor.action.goToReferences" | "editor.action.referenceSearch.trigger" | "references-view.findReferences" => self.find_references(id != "editor.action.goToReferences"),
            "editor.showCallHierarchy" => self.show_hierarchy(false),
            // There is no view of it in the side bar: the peek view stands in for that. Its key is
            // the one that turns the tree around, and this command comes first for it.
            "references-view.showCallHierarchy" => match self.hierarchy_shown(false) {
                Some(up) => self.turn_hierarchy(!up),
                None => self.show_hierarchy(false),
            },
            "editor.showTypeHierarchy" => self.show_hierarchy(true),
            "editor.showIncomingCalls" | "editor.showSupertypes" => self.turn_hierarchy(true),
            "editor.showOutgoingCalls" | "editor.showSubtypes" => self.turn_hierarchy(false),
            "editor.refocusCallHierarchy" | "editor.refocusTypeHierarchy" => self.refocus_hierarchy(),
            "closeReferenceSearch" | "closeMarkersNavigation" | "closeDirtyDiff" | "editor.closeCallHierarchy" | "editor.closeTypeHierarchy" => {
                if self.zone.is_none() {
                    return false;
                }
                self.close_zone();
            }
            "goToNextReference" | "goToPreviousReference" => {
                let step = if id.contains("Next") { 1isize } else { -1 };
                let rows = &self.references.rows;
                let count = rows.len() as isize;
                let mut at = self.list(super::Area::References).and_then(|l| l.focus).unwrap_or(0) as isize;
                for _ in 0..count {
                    at = (at + step).rem_euclid(count);
                    if matches!(rows[at as usize], super::references::ReferenceRow::Place(..)) {
                        break;
                    }
                }
                self.list_mut(super::Area::References).focus_on(at.max(0) as usize);
            }
            "editor.action.rename" => self.begin_rename_symbol(),
            "acceptRenameInput" | "acceptRenameInputWithPreview" => self.finish_rename(true),
            "cancelRenameInput" => self.finish_rename(false),
            "editor.action.formatDocument" => self.format_command(false),
            "editor.action.formatDocument.multiple" => self.format_with_command(false),
            "editor.action.formatSelection.multiple" => self.format_with_command(true),
            "editor.action.formatSelection" => self.format_command(true),
            "editor.action.marker.next" | "editor.action.marker.prev" => self.next_problem(id.ends_with("next"), false),
            "editor.action.marker.nextInFiles" | "editor.action.marker.prevInFiles" => self.next_problem(id.contains("next"), true),
            "editor.action.dirtydiff.next" | "workbench.action.editor.nextChange" if self.zone.is_some() || id.contains("dirtydiff") => self.show_change(None, 1),
            "editor.action.dirtydiff.previous" | "workbench.action.editor.previousChange" if self.zone.is_some() || id.contains("dirtydiff") => self.show_change(None, -1),
            "git.stageChange" => self.change_command(false),
            "git.revertChange" => self.change_command(true),
            "editor.action.wordHighlight.next" | "editor.action.wordHighlight.prev" => self.next_occurrence(id.ends_with("next")),
            "workbench.action.gotoSymbol" => self.quick_open("@"),
            "workbench.action.showAllSymbols" => self.quick_open("#"),
            "ttycode.restartLanguageServers" => self.restart_servers(),
            "ttycode.languageServers" => self.server_menu(),
            _ => return self.suggest_command(id) || self.snippet_command(id) || self.signature_command(id),
        }
        true
    }
}

impl App {
    /// Goes to the next of the places that are lit up because they mean the same as what is under
    /// the cursor.
    fn next_occurrence(&mut self, forward: bool) {
        let Some((id, _, places)) = self.services.occurrences.clone().filter(|(.., places)| !places.is_empty()) else { return };
        let Some((view, document)) = self.active_mut().filter(|(_, d)| d.id == id) else { return };
        let (head, count) = (view.head(), places.len());
        let on = places.iter().position(|(r, _)| r.start <= head && head <= r.end);
        let next = match (on, forward) {
            (Some(at), true) => (at + 1) % count,
            (Some(at), false) => (at + count - 1) % count,
            (None, true) => 0,
            (None, false) => count.saturating_sub(2),
        };
        if let Some((range, _)) = places.get(next) {
            view.select(crate::text::Selections::single(crate::text::Selection::caret(range.start.min(document.buffer.len()))));
            view.reveal = Some(crate::editor::view::Reveal::CenterIfOutside);
        }
    }
}
