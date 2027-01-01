//! Completions while typing: when they are asked for, which of them fit, and taking one. What the
//! list looks like is in `suggestview.rs`.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::fuzzy::{Matches, Scorer};
use super::list::List;
use super::suggestview::Look;
use super::{App, language};
use crate::editor::{Document, DocumentId};
use crate::lang::tokenizer::TokenKind;
use crate::lsp;
use crate::text::Buffer;
use crate::text::buffer::{Edit, EditKind};
use crate::text::words::{SEPARATORS, word_at};

/// The kinds of completions, as numbered by the protocol.
const KINDS: [&str; 26] = [
    "text", "text", "method", "function", "constructor", "field", "variable", "class", "interface", "module", "property", "unit", "value", "enum", "keyword", "snippet", "color", "file", "reference", "folder", "enum-member", "constant", "struct", "event", "operator", "type-parameter",
];

/// The settings that leave a kind of completion out, in the order of `KINDS`.
const SHOWN: [&str; 26] = [
    "showWords", "showWords", "showMethods", "showFunctions", "showConstructors", "showFields", "showVariables", "showClasses", "showInterfaces", "showModules", "showProperties", "showUnits", "showValues", "showEnums", "showKeywords", "showSnippets", "showColors", "showFiles", "showReferences", "showFolders", "showEnumMembers", "showConstants", "showStructs", "showEvents", "showOperators", "showTypeParameters",
];

/// The rank of one with nothing typed that it could fit.
const UNRATED: i32 = -100;

/// How much is known of an item that a server only tells the rest of when asked.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Told {
    #[default]
    Part,
    /// Asked for, and since when.
    Asked(Instant),
    All,
}

#[derive(Debug, Clone, Default)]
pub struct Suggestion {
    pub label: String,
    /// What follows the name, such as parameters, and where it is from.
    pub signature: String,
    pub qualifier: String,
    /// Whether the server gave those two apart from the detail.
    pub labelled: bool,
    pub kind: &'static str,
    pub detail: String,
    pub documentation: Option<(String, bool)>,
    /// In small letters.
    pub sort: String,
    /// What has to match instead of the label.
    pub filter: Option<String>,
    pub insert: String,
    pub snippet: bool,
    /// What it replaces, up to the cursor as of when it was made.
    pub from: usize,
    /// How far beyond the cursor it goes, when inserting and when replacing.
    until: usize,
    beyond: usize,
    /// Further edits, such as an import. `None` as long as the server has not told of any.
    extra: Option<Vec<Edit>>,
    pub commit: Vec<char>,
    preselect: bool,
    pub deprecated: bool,
    /// The server it is from, and how that has it.
    server: Option<u32>,
    raw: Value,
    pub told: Told,
    /// Made anew with every letter.
    emmet: bool,
    /// One of the choices for a place in a snippet; the next place follows.
    choice: bool,
}

impl Suggestion {
    /// What an Emmet abbreviation expands to.
    pub fn emmet(label: String, filter: String, insert: String, from: usize, documentation: String) -> Suggestion {
        Suggestion { label, kind: "property", detail: "Emmet Abbreviation".into(), documentation: Some((documentation, true)), filter: Some(filter), insert, snippet: true, from, told: Told::All, emmet: true, ..Suggestion::default() }
    }

    pub fn snippet(prefix: &str, detail: String, documentation: String, insert: String) -> Suggestion {
        Suggestion { label: prefix.to_string(), kind: "snippet", detail, documentation: Some((documentation, true)), sort: format!("z-{}", prefix.to_lowercase()), insert, snippet: true, told: Told::All, ..Suggestion::default() }
    }

    /// Whether there is more to say than its name.
    pub fn has_details(&self) -> bool {
        self.documentation.is_some() || !self.detail.is_empty() && self.detail != self.label
    }

    /// Whether replacing takes away more than inserting does.
    pub fn replaces_more(&self) -> bool {
        self.beyond != self.until
    }
}

/// An item of the list: its number among all, its rank, and the letters that matched.
#[derive(Debug, Clone)]
pub struct Row {
    pub item: usize,
    pub score: i32,
    pub marks: Matches,
}

/// Completions for one place, first on their way and then as a list below the cursor.
pub struct Suggest {
    document: DocumentId,
    /// Where the word begins, and the cursor when they were asked for.
    start: usize,
    asked_at: usize,
    /// What the line began and ended with then.
    space: String,
    after: usize,
    pub all: Vec<Suggestion>,
    pub shown: Vec<Row>,
    pub list: List,
    /// Servers that have more to say as the word grows.
    incomplete: Vec<u32>,
    /// Opened by a character of a server.
    trigger: Option<char>,
    /// Came by itself rather than because someone asked.
    auto: bool,
    /// Never shows: the best one is taken as soon as all are there, as the tab key can.
    best: bool,
    /// What shows no longer fits what is typed, but someone asked for it.
    pub frozen: bool,
    round: u64,
    waiting: usize,
    since: Instant,
    /// The text and the cursor the list was filtered for.
    filtered: (u64, usize),
    pub look: Look,
}

/// What was taken last, for going on to the next one with the tab key.
struct Others {
    list: Suggest,
    at: usize,
    /// How many steps could be undone before.
    depth: usize,
    /// Where the cursor was left: elsewhere it is over.
    head: usize,
}

/// An item that was taken before its server had told of all its edits.
struct Late {
    round: u64,
    label: String,
    document: DocumentId,
    /// Edits before this place can still be made.
    until: usize,
}

/// What to ask for.
#[derive(Default)]
struct Ask {
    auto: bool,
    trigger: Option<char>,
    best: bool,
    /// Only these servers; from the others is what they said last.
    only: Option<Vec<u32>>,
    reuse: Vec<Suggestion>,
    /// Where the cursor was when those were asked for.
    reused_from: usize,
}

#[derive(Default)]
pub struct Suggesting {
    pub now: Option<Suggest>,
    /// Asked for, and not all there yet.
    pending: Option<Suggest>,
    /// When to ask, of which text, and with the cursor where: asking waits for a pause.
    due: Option<(Instant, DocumentId, usize)>,
    round: u64,
    others: Option<Others>,
    late: Option<Late>,
    /// What was taken lately, by language and by what was typed for it.
    taken: Vec<(String, String, String)>,
    pub snippets: HashMap<String, Rc<Vec<Suggestion>>>,
}

/// The word that ends at a place or goes on there.
fn word_near(buffer: &Buffer, at: usize) -> Option<Range<usize>> {
    word_at(buffer, at, SEPARATORS)
}

/// Whether completions come by themselves here: at the end of a word that is no number, or right
/// after its first letter.
fn inviting(buffer: &Buffer, at: usize) -> bool {
    word_near(buffer, at).filter(|w| w.start < at).is_some_and(|w| (w.end == at || w.start + 1 == at) && buffer.slice(w).parse::<f64>().is_err())
}

impl App {
    pub fn suggesting(&self) -> bool {
        self.suggest.now.is_some() || self.suggest.pending.as_ref().is_some_and(|p| self.says_loading(p))
    }

    /// Whether nothing is there yet that someone waits for.
    pub fn says_loading(&self, pending: &Suggest) -> bool {
        !pending.auto && !pending.best && pending.since.elapsed() > Duration::from_millis(50)
    }

    pub fn close_suggest(&mut self) {
        (self.suggest.now, self.suggest.pending, self.suggest.due) = (None, None, None);
    }

    /// Text was typed into the active editor: narrows the list down, or opens it.
    pub fn typed(&mut self, text: &str) {
        let Some(last) = text.chars().next_back() else { return };
        let Some((view, document)) = self.active_mut() else { return };
        if document.read_only {
            return;
        }
        let (id, head) = (document.id, view.head());
        let snippet = view.snippet.is_some();
        let language = document.language.clone();
        let kind = {
            let position = document.buffer.position(head);
            document.highlight(position.line + 1, Duration::from_millis(20));
            document.highlighter.kind_at(&document.buffer, position.line, position.column.saturating_sub(1))
        };
        if self.config.bool("editor.parameterHints.enabled") {
            let trigger = language::triggers(self, id, "signatureHelpProvider", "triggerCharacters").contains(&last);
            if trigger || self.signature.is_some() {
                self.ask_signature(trigger.then_some(last));
            }
        }
        self.suggest_follow();
        let Some(buffer) = self.documents.get(&id).map(|d| &d.buffer) else { return };
        if !inviting(buffer, head) {
            let mut only = Vec::new();
            if self.config.bool_for("editor.suggestOnTriggerCharacters", &language) {
                only.extend(self.servers_of(id).into_iter().filter(|server| self.server_triggers(*server, last)));
            }
            // Abbreviations have more than letters in them.
            let short = ("!.}:*$]/>-#%".contains(last) || last.is_ascii_digit()) && self.emmet_here(false).is_some();
            if !only.is_empty() || short {
                let (reuse, reused_from) = self.suggest.now.take().map(|now| (now.all, now.asked_at)).unwrap_or_default();
                self.ask_with(Ask { auto: true, trigger: Some(last), only: Some(only), reuse, reused_from, ..Ask::default() });
            }
            return;
        }
        if self.suggest.now.is_some() || self.suggest.pending.is_some() || snippet && self.config.bool("editor.suggest.snippetsPreventQuickSuggestions") {
            return;
        }
        let quick = self.config.get_for("editor.quickSuggestions", &language);
        let allowed = |key: &str, default: bool| match quick {
            Value::Bool(on) => *on,
            other => match &other[key] {
                Value::String(text) => text != "off" && text != "inline",
                Value::Bool(on) => *on,
                _ => default,
            },
        };
        let on = match kind {
            TokenKind::Comment => allowed("comments", false),
            TokenKind::String => allowed("strings", false),
            _ => allowed("other", true),
        };
        if on {
            let delay = Duration::from_millis(self.config.number("editor.quickSuggestionsDelay").max(0.0) as u64);
            self.suggest.due = Some((Instant::now() + delay, id, head));
            self.wake_in(delay);
        }
    }

    /// Sees to it that the loop wakes when asking is due, and when waiting is to be said.
    pub fn suggest_wake(&mut self) {
        let now = Instant::now();
        let shows = self.suggest.pending.as_ref().filter(|p| !p.auto && !p.best && self.suggest.now.is_none()).map(|p| p.since + Duration::from_millis(51));
        for at in [shows.filter(|at| *at > now), self.suggest.due.map(|(at, ..)| at)].into_iter().flatten() {
            self.wake_in(at.saturating_duration_since(now));
        }
    }

    /// Asks for what was put off until typing paused, and looks after what is on its way.
    pub fn suggest_late(&mut self) {
        self.suggest_wake();
        let Some((_, id, head)) = self.suggest.due.filter(|(at, ..)| *at <= Instant::now()) else { return };
        self.suggest.due = None;
        if self.active().is_some_and(|(view, document)| document.id == id && view.head() == head) && self.suggest.now.is_none() && self.suggest.pending.is_none() {
            self.ask_with(Ask { auto: true, ..Ask::default() });
        }
    }

    fn server_triggers(&self, server: u32, c: char) -> bool {
        let Some(client) = self.services.clients.iter().find(|client| client.id == server && client.ready) else { return false };
        let registered = client.registered.get("completionProvider").into_iter().flatten().map(|(_, options)| options);
        std::iter::once(&client.capabilities["completionProvider"]).chain(registered).any(|options| options["triggerCharacters"].as_array().is_some_and(|t| t.iter().any(|t| t.as_str().is_some_and(|t| t.starts_with(c)))))
    }

    /// Whether the settings let an item be shown.
    fn keeps(&self, item: &Suggestion) -> bool {
        let kind = KINDS.iter().rposition(|k| *k == item.kind).unwrap_or(1);
        let setting = self.config.get(&format!("editor.suggest.{}", SHOWN[kind]));
        *setting != Value::Bool(false)
            && !(item.kind == "snippet" && self.config.str("editor.snippetSuggestions") == "none")
            && !(item.deprecated && *self.config.get("editor.suggest.showDeprecated") == Value::Bool(false))
    }

    pub fn ask_suggestions(&mut self, auto: bool) {
        self.ask_with(Ask { auto, ..Ask::default() });
    }

    fn ask_with(&mut self, what: Ask) {
        let Some((view, document)) = self.active() else { return };
        if document.read_only {
            return;
        }
        let (id, head) = (document.id, view.head());
        let begun = Suggest::new(document, head);
        let start = begun.start;
        let place = lsp::position(&document.buffer, head);
        self.suggest.round += 1;
        let round = self.suggest.round;
        let able: Vec<u32> = self.servers_of(id).into_iter().filter(|c| self.services.clients.iter().any(|client| client.id == *c && client.ready && client.can("completionProvider"))).collect();
        let servers: Vec<u32> = able.iter().copied().filter(|s| what.only.as_ref().is_none_or(|only| only.contains(s))).collect();
        // What lay behind the cursor then still does, however far that has moved.
        let moved = |at: usize| (at + head).saturating_sub(what.reused_from);
        let reuse = what.reuse.into_iter().filter(|s| s.server.is_none_or(|s| !servers.contains(&s)) && !s.emmet);
        let reuse = reuse.map(|s| Suggestion { until: moved(s.until), beyond: moved(s.beyond), ..s });
        let mut pending = Suggest {
            all: reuse.collect(),
            trigger: what.trigger,
            auto: what.auto,
            best: what.best,
            round,
            waiting: servers.len(),
            ..begun
        };
        if what.trigger.is_none() && !pending.all.iter().any(|s| s.kind == "snippet" && s.server.is_none()) {
            pending.all.extend(self.snippets_for(id).iter().map(|s| Suggestion { from: start, until: head, beyond: head, ..s.clone() }));
        }
        self.suggest.pending = Some(pending);
        self.suggest.due = None;
        let context = match what.trigger {
            Some(c) => json!({"triggerKind": 2, "triggerCharacter": c.to_string()}),
            None if what.only.is_some() => json!({"triggerKind": 3}),
            None => json!({"triggerKind": 1}),
        };
        for server in &servers {
            let server = *server;
            self.ask_client(server, id, "textDocument/completion", json!({"position": place, "context": context}), move |app, found| app.take_suggestions(server, round, &found));
        }
        if servers.is_empty() {
            self.all_suggested();
        }
    }

    fn take_suggestions(&mut self, server: u32, round: u64, found: &Value) {
        let Some(mut pending) = self.suggest.pending.take_if(|p| p.round == round) else { return };
        if let Some(document) = self.documents.get(&pending.document) {
            let items = found["items"].as_array().or(found.as_array());
            if found["isIncomplete"] == true {
                pending.incomplete.push(server);
            }
            let word = word_near(&document.buffer, pending.asked_at).map_or(pending.asked_at, |w| w.end.max(pending.asked_at));
            let reader = Reader { defaults: &found["itemDefaults"], buffer: &document.buffer, start: pending.start, head: pending.asked_at, end: word, server };
            pending.all.extend(items.into_iter().flatten().take(20_000).map(|item| reader.read(item)));
        }
        pending.waiting = pending.waiting.saturating_sub(1);
        let done = pending.waiting == 0;
        self.suggest.pending = Some(pending);
        if done {
            self.all_suggested();
        }
    }

    /// All answers are there: what was on its way becomes the list.
    fn all_suggested(&mut self) {
        let Some(mut pending) = self.suggest.pending.take() else { return };
        // The words of the files are for when nobody knows better.
        if pending.trigger.is_none() && !pending.all.iter().any(|s| s.server.is_some() || s.choice) {
            pending.all.retain(|s| s.kind != "text");
            self.add_words(&mut pending);
        }
        pending.all.retain(|item| self.keeps(item));
        let order = self.snippet_order();
        let rank = |s: &Suggestion| if s.kind == "snippet" { order } else { 0 };
        let kind = |s: &Suggestion| KINDS.iter().position(|k| *k == s.kind);
        pending.all.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.sort.cmp(&b.sort)).then_with(|| a.label.cmp(&b.label)).then_with(|| kind(a).cmp(&kind(b))));
        // Where the details were and how large, stays from list to list.
        if let Some(old) = &self.suggest.now {
            pending.look = old.look.carried();
        }
        self.suggest.now = Some(pending);
        self.suggest_follow();
    }

    /// -1 when snippets stand above everything else, 1 when below.
    fn snippet_order(&self) -> i32 {
        match self.config.str("editor.snippetSuggestions") {
            "top" => -1,
            "bottom" => 1,
            _ => 0,
        }
    }

    /// Adds the words of the open files.
    fn add_words(&self, suggest: &mut Suggest) {
        let mode = self.config.str("editor.wordBasedSuggestions");
        let Some(own) = self.documents.get(&suggest.document).filter(|_| mode != "off") else { return };
        let typed = suggest.start;
        let mut seen: HashSet<String> = suggest.all.iter().map(|s| s.label.clone()).collect();
        for document in self.documents.values() {
            let fits = document.id == own.id || match mode {
                "allDocuments" => true,
                "currentDocument" => false,
                _ => document.language == own.language,
            };
            if !fits || document.buffer.len() > 1 << 20 {
                continue;
            }
            let text = document.buffer.plain();
            let mut at = 0;
            for word in text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')) {
                let length = word.chars().count();
                let being_typed = document.id == own.id && at == typed;
                at += length + 1;
                if length < 2 || being_typed || word.starts_with(|c: char| c.is_ascii_digit()) || seen.contains(word) {
                    continue;
                }
                seen.insert(word.to_string());
                suggest.all.push(Suggestion { label: word.into(), kind: "text", sort: word.to_lowercase(), insert: word.into(), from: suggest.start, until: suggest.asked_at, beyond: suggest.asked_at, told: Told::All, ..Suggestion::default() });
                if seen.len() > 10_000 {
                    return;
                }
            }
        }
    }

    /// The cursor moved or the text changed: the list follows, is asked for anew, or goes.
    pub fn suggest_follow(&mut self) {
        let Some(context) = self.suggest.pending.as_ref().or(self.suggest.now.as_ref()) else { return };
        let Some((view, document)) = self.active().filter(|(v, d)| d.id == context.document && v.selections.primary().is_empty()) else { return self.close_suggest() };
        let (buffer, head) = (&document.buffer, view.head());
        let here = (buffer.version, head);
        // Moving in the list changes neither.
        if self.suggest.pending.is_none() && context.filtered == here {
            return;
        }
        let line = buffer.line_of(head);
        let space: String = crate::text::leading_whitespace(&buffer.line(line)).chars().take(head - buffer.line_start(line)).collect();
        if line != buffer.line_of(context.asked_at.min(buffer.len())) || space != context.space {
            return self.close_suggest();
        }
        // The part of a word before the cursor.
        let word = word_near(buffer, head).map_or(head..head, |w| w.start.min(head)..head);
        let (auto, invites) = (context.auto, inviting(buffer, head));
        if head < context.asked_at {
            if word.is_empty() || context.all.iter().any(|s| s.choice) {
                return self.close_suggest();
            }
            return self.ask_with(Ask { auto, ..Ask::default() });
        }
        if self.suggest.pending.is_some() {
            return;
        }
        let Some(now) = &mut self.suggest.now else { return };
        now.filtered = here;
        let choices = now.all.iter().any(|s| s.choice);
        if !choices && !word.is_empty() && word.start > now.start {
            // Another word began: what is there may fit it as well.
            if invites {
                let (reuse, reused_from) = (std::mem::take(&mut now.all), now.asked_at);
                let only = Some(Vec::new());
                self.ask_with(Ask { auto, only, reuse, reused_from, ..Ask::default() });
            }
            return;
        }
        if head > now.asked_at && !now.incomplete.is_empty() && !word.is_empty() {
            // The server left some out, and may have better ones for the longer word.
            let (only, reuse, reused_from) = (Some(now.incomplete.clone()), now.all.clone(), now.asked_at);
            return self.ask_with(Ask { auto, only, reuse, reused_from, ..Ask::default() });
        }
        self.filter_suggestions(word.is_empty());
    }

    /// Finds out anew which items fit what is typed.
    fn filter_suggestions(&mut self, off_word: bool) {
        let emmet = self.emmet_item();
        let Some(mut suggest) = self.suggest.now.take() else { return };
        if suggest.trigger.is_some() || suggest.all.first().is_some_and(|s| s.emmet) || emmet.is_some() {
            suggest.all.retain(|s| !s.emmet);
            if let Some(emmet) = emmet {
                suggest.all.insert(0, Suggestion { until: suggest.asked_at, beyond: suggest.asked_at, ..emmet });
            }
        }
        let Some((view, document)) = self.active() else { return };
        let head = view.head();
        let mut scorer = Scorer::default();
        let weak = !self.config.bool("editor.suggest.matchOnWordStartOnly");
        let graceful = self.config.bool("editor.suggest.filterGraceful") && suggest.all.len() <= 2000;
        let mut words: HashMap<usize, String> = HashMap::new();
        let mut shown: Vec<Row> = Vec::new();
        for (index, item) in suggest.all.iter().enumerate() {
            // Some replace more than the word, such as a name in quotes.
            let word = words.entry(item.from).or_insert_with(|| {
                let text = document.buffer.slice(item.from.min(head)..head);
                text.trim_start_matches([' ', '\t']).to_string()
            });
            let (word, filter) = past_dot(word, item.filter.as_deref());
            let found = match filter {
                _ if word.is_empty() => Some((UNRATED, Vec::new())),
                Some(filter) => scorer.score(word, filter, weak, graceful).map(|(score, marks)| {
                    let same = filter.to_lowercase() == item.label.to_lowercase();
                    (score, if same { marks } else { scorer.marks(word, &item.label) })
                }),
                None => scorer.score(word, &item.label, weak, graceful),
            };
            if let Some((score, marks)) = found {
                shown.push(Row { item: index, score, marks: if item.deprecated { Vec::new() } else { marks } });
            }
        }
        let order = self.snippet_order();
        let rank = |row: &Row| if suggest.all[row.item].kind == "snippet" { order } else { 0 };
        shown.sort_by(|a, b| rank(a).cmp(&rank(b)).then(b.score.cmp(&a.score)));
        if suggest.best {
            suggest.shown = shown;
            return self.take_best(suggest);
        }
        if shown.is_empty() {
            // What someone asked for stays as it was, as long as a word goes on.
            if !suggest.auto && !suggest.shown.is_empty() && !off_word {
                suggest.frozen = true;
                self.suggest.now = Some(suggest);
            } else if !suggest.auto && suggest.shown.is_empty() {
                self.suggest.now = Some(suggest);
            }
            return;
        }
        (suggest.shown, suggest.frozen) = (shown, false);
        let focus = match self.config.str("editor.suggest.selectionMode") {
            _ if !suggest.auto => true,
            "never" => false,
            "whenTriggerCharacter" => suggest.trigger.is_some(),
            "whenQuickSuggestion" => suggest.trigger.is_none() || head != suggest.asked_at,
            _ => true,
        };
        let chosen = self.best_row(&suggest);
        suggest.list.count = suggest.shown.len();
        suggest.list.scroll = 0.0;
        suggest.list.focus = focus.then_some(chosen);
        suggest.list.reveal = true;
        suggest.look.scroll = 0.0;
        self.suggest.now = Some(suggest);
        self.resolve_suggestion();
    }

    /// The row that gets the focus first: one the server prefers among the best, or taken before.
    fn best_row(&self, suggest: &Suggest) -> usize {
        let Some(top) = suggest.shown.first().map(|r| r.score) else { return 0 };
        let equal = || suggest.shown.iter().take_while(|r| r.score == top).enumerate();
        let memory = self.config.str("editor.suggestSelection");
        if memory.starts_with("recentlyUsed")
            && let Some(document) = self.documents.get(&suggest.document)
        {
            let word = document.buffer.slice(suggest.start..suggest.filtered.1.max(suggest.start));
            let known = |label: &str| self.suggest.taken.iter().rposition(|(language, typed, taken)| *language == document.language && taken == label && (memory == "recentlyUsed" || *typed == word));
            let lately = if memory == "recentlyUsedByPrefix" { suggest.shown.iter().enumerate().collect::<Vec<_>>() } else { equal().collect() };
            if let Some((row, _)) = lately.into_iter().filter_map(|(row, r)| Some((row, known(&suggest.all[r.item].label)?))).max_by_key(|(_, at)| *at) {
                return row;
            }
        }
        equal().find(|(_, r)| suggest.all[r.item].preselect).map_or(0, |(row, _)| row)
    }

    /// The item with the focus.
    pub fn focused_suggestion(&self) -> Option<&Suggestion> {
        let now = self.suggest.now.as_ref()?;
        now.all.get(now.shown.get(now.list.focus?)?.item)
    }

    /// Asks for what is not told of an item until it gets the focus.
    fn resolve_suggestion(&mut self) {
        let Some(suggest) = &mut self.suggest.now else { return };
        let round = suggest.round;
        let Some(item) = suggest.list.focus.and_then(|f| suggest.shown.get(f)).and_then(|r| suggest.all.get_mut(r.item)) else { return };
        if item.told != Told::Part {
            return;
        }
        item.told = Told::Asked(Instant::now());
        let (raw, label, server) = (item.raw.clone(), item.label.clone(), item.server);
        if !self.ask_rest(server, raw, label, round) {
            self.with_item(round, None, |item, _| item.told = Told::All);
        }
    }

    /// Changes an item of the list, found by its name, or else the one with the focus.
    fn with_item(&mut self, round: u64, label: Option<(&str, &Value)>, change: impl FnOnce(&mut Suggestion, &Buffer)) {
        let Some(suggest) = self.suggest.now.as_mut().filter(|s| s.round == round) else { return };
        let Some(document) = self.documents.get(&suggest.document) else { return };
        let focused = suggest.list.focus.and_then(|f| suggest.shown.get(f)).map(|r| r.item);
        let item = match label {
            Some((label, raw)) => suggest.all.iter_mut().find(|i| i.label == label && i.raw == *raw),
            None => focused.and_then(|f| suggest.all.get_mut(f)),
        };
        if let Some(item) = item {
            change(item, &document.buffer);
            suggest.look.forget();
        }
    }

    /// Asks a server for the rest of an item. False when it has nothing more to say.
    fn ask_rest(&mut self, server: Option<u32>, raw: Value, label: String, round: u64) -> bool {
        let Some(client) = server.and_then(|s| self.services.clients.iter_mut().find(|c| c.id == s)) else { return false };
        let registered = client.registered.get("completionProvider").into_iter().flatten().map(|(_, options)| options);
        if !std::iter::once(&client.capabilities["completionProvider"]).chain(registered).any(|options| options["resolveProvider"] == true) {
            return false;
        }
        let was = raw.clone();
        client.request("completionItem/resolve", raw, move |app, answer| {
            let answer = answer.unwrap_or(Value::Null);
            // Taken meanwhile: only what is above can still be added.
            if let Some(late) = app.suggest.late.take_if(|l| l.round == round && l.label == label) {
                let Some(document) = app.documents.get(&late.document) else { return };
                let edits = language::text_edits(&document.buffer, &answer["additionalTextEdits"]);
                if edits.iter().all(|e| e.range.end <= late.until) {
                    app.edit_document(late.document, edits);
                }
                return;
            }
            app.with_item(round, Some((&label, &was)), |item, buffer| {
                item.told = Told::All;
                item.documentation = read_documentation(&answer["documentation"]).or(item.documentation.take());
                if let Some(detail) = answer["detail"].as_str() {
                    item.detail = detail.into();
                }
                if answer["additionalTextEdits"].is_array() && item.extra.is_none() {
                    item.extra = Some(language::text_edits(buffer, &answer["additionalTextEdits"]));
                }
                if answer["command"].is_object() {
                    item.raw["command"] = answer["command"].clone();
                }
            });
        });
        true
    }

    /// Commands of the list. False when it is not one, or nothing is open.
    pub fn suggest_command(&mut self, id: &str) -> bool {
        match id {
            "editor.action.triggerSuggest" => {
                self.ask_suggestions(false);
                return true;
            }
            "insertBestCompletion" => {
                self.ask_with(Ask { best: true, ..Ask::default() });
                return true;
            }
            "insertNextSuggestion" | "insertPrevSuggestion" => return self.take_other(id == "insertNextSuggestion"),
            "editor.action.resetSuggestSize" => {
                self.remember("suggestWidget.size", Value::Null);
                return true;
            }
            "hideSuggestWidget" if self.suggest.now.is_none() => {
                let open = self.suggest.pending.is_some();
                self.close_suggest();
                return open;
            }
            _ => {}
        }
        let details = self.details_shown();
        let page = self.suggest.now.as_ref().map_or(1, |s| (s.list.height / s.list.row_height()).floor().max(1.0) as usize);
        let Some(suggest) = &mut self.suggest.now else { return false };
        let count = suggest.shown.len();
        let at = suggest.list.focus;
        if suggest.look.focused && suggest.look.command(id) {
            return true;
        }
        let to = match id {
            "selectNextSuggestion" if count > 0 => at.map_or(0, |at| (at + 1) % count),
            "selectPrevSuggestion" if count > 0 => at.map_or(count - 1, |at| (at + count - 1) % count),
            "selectNextPageSuggestion" if count > 0 => (at.unwrap_or(0) + page - 1).max(at.unwrap_or(0) + 1).min(count - 1),
            "selectPrevPageSuggestion" if count > 0 => at.unwrap_or(0).saturating_sub(page.saturating_sub(1).max(1)),
            "selectFirstSuggestion" | "focusSuggestion" if count > 0 => 0,
            "selectLastSuggestion" if count > 0 => count - 1,
            "hideSuggestWidget" => {
                self.close_suggest();
                return true;
            }
            "acceptSelectedSuggestion" | "acceptSelectedSuggestionOnEnter" => {
                self.accept_suggestion(None, false);
                return true;
            }
            "focusAndAcceptSuggestion" => {
                self.accept_suggestion(Some(at.unwrap_or(0)), false);
                return true;
            }
            "acceptAlternativeSelectedSuggestion" => {
                self.accept_suggestion(None, true);
                return true;
            }
            "toggleSuggestionDetails" => {
                self.show_details(!details);
                return true;
            }
            "toggleSuggestionFocus" => {
                suggest.look.focused ^= true;
                if suggest.look.focused && !details {
                    self.show_details(true);
                }
                return true;
            }
            "toggleExplainMode" => {
                suggest.look.explain ^= true;
                suggest.look.forget();
                if !details {
                    self.show_details(true);
                }
                return true;
            }
            "suggestWidgetCopy" => {
                let text = suggest.look.text();
                self.clipboard.write_text(&text);
                return true;
            }
            _ => return false,
        };
        suggest.list.focus_on(to);
        suggest.look.scroll = 0.0;
        suggest.look.focused = false;
        self.resolve_suggestion();
        true
    }

    /// Whether a character typed now takes the item first, as `.` does after a name.
    pub fn commits(&self, c: char) -> bool {
        self.config.bool("editor.acceptSuggestionOnCommitCharacter") && self.suggest.now.as_ref().is_some_and(|s| !s.frozen) && self.focused_suggestion().is_some_and(|s| s.commit.contains(&c))
    }

    /// Whether the enter key takes the item: with `smart` only where that changes something.
    pub fn enter_takes(&self) -> bool {
        let Some(now) = &self.suggest.now else { return false };
        let Some(item) = self.focused_suggestion() else { return false };
        self.config.str("editor.acceptSuggestionOnEnter") != "smart" || !now.auto || self.makes_edit(item)
    }

    /// Whether taking an item changes the text at all.
    fn makes_edit(&self, item: &Suggestion) -> bool {
        item.snippet || item.extra.is_some() || self.active().is_none_or(|(view, document)| document.buffer.slice(item.from.min(view.head())..view.head()) != item.insert)
    }

    pub fn accept_suggestion(&mut self, row: Option<usize>, other: bool) {
        let Some(suggest) = self.suggest.now.take() else { return };
        self.close_suggest();
        let Some(at) = row.or(suggest.list.focus) else { return };
        self.take(suggest, at, other);
    }

    /// Writes the item of a row, and remembers the others for the tab key.
    fn take(&mut self, suggest: Suggest, at: usize, other: bool) {
        let Some(item) = suggest.shown.get(at).and_then(|r| suggest.all.get(r.item)).cloned() else { return };
        let Some((view, document)) = self.active() else { return };
        let (id, head, language) = (document.id, view.head(), document.language.clone());
        let depth = document.buffer.undo_depth();
        let replace = other != (self.config.str_for("editor.suggest.insertMode", &language) == "replace");
        let line_end = document.buffer.line_end(document.buffer.line_of(head));
        // What stands behind the cursor since then, such as a bracket that came by itself, goes too.
        let grown = (line_end - head) as isize - suggest.after as isize;
        let after = (if replace { item.beyond } else { item.until }).saturating_sub(suggest.asked_at) as isize + grown;
        let after = (after.max(0) as usize).min(line_end - head);
        let before = head.saturating_sub(item.from);
        let typed = document.buffer.slice(suggest.start.min(head)..head);
        let variables = if item.snippet { self.snippet_variables() } else { HashMap::new() };
        // Imports and the like come with it; they belong to the same step to undo.
        let moved = head as isize - suggest.asked_at as isize;
        let shift = |at: usize| if at > suggest.asked_at { (at as isize + moved).max(0) as usize } else { at };
        let extra: Vec<Edit> = item.extra.iter().flatten().map(|e| Edit::new(shift(e.range.start)..shift(e.range.end), e.text.clone())).filter(|e| e.range.end <= item.from || e.range.start >= head).collect();
        let source = if item.snippet { item.insert.clone() } else { escaped(&item.insert) };
        let literal = item.raw["insertTextMode"] == 1;
        self.edit(|editor| {
            editor.document.buffer.break_undo();
            if !extra.is_empty() {
                editor.edit_with(extra, EditKind::Other);
            }
            if literal {
                let edits = editor.view.selections.iter().map(|s| Edit::new(s.head.saturating_sub(before)..s.head + after, item.insert.clone())).collect();
                editor.edit_with(edits, EditKind::Other);
            } else {
                editor.put_snippet(&source, before, after, &|name| variables.get(name).cloned());
            }
            editor.document.buffer.join_undo(depth);
        });
        self.suggest.taken.retain(|(l, _, t)| !(*l == language && *t == item.label));
        self.suggest.taken.push((language, typed, item.label.clone()));
        if self.suggest.taken.len() > 200 {
            self.suggest.taken.remove(0);
        }
        self.suggest.late = None;
        if item.extra.is_none() && item.told != Told::All {
            let late = Late { round: suggest.round, label: item.label.clone(), document: id, until: item.from };
            self.suggest.late = Some(late);
            if item.told == Told::Part && !self.ask_rest(item.server, item.raw.clone(), item.label.clone(), suggest.round) {
                self.suggest.late = None;
            }
        }
        if let Some(head) = self.active().map(|(view, _)| view.head()).filter(|_| suggest.shown.len() > 1) {
            self.suggest.others = Some(Others { at, depth, head, list: suggest });
        }
        if item.choice {
            self.run("jumpToNextSnippetPlaceholder");
        } else if item.raw["command"]["command"] == "editor.action.triggerSuggest" {
            self.ask_suggestions(true);
        } else if let Some(server) = item.server.filter(|_| item.raw["command"].is_object()) {
            self.run_server_command(server, &item.raw["command"].clone());
        } else {
            self.offer_choices();
        }
    }

    /// Takes the best one without showing the list, or types a tab where there is none.
    fn take_best(&mut self, suggest: Suggest) {
        if self.active().is_none_or(|(view, _)| view.head() != suggest.asked_at) {
            return;
        }
        let best = self.best_row(&suggest);
        match suggest.shown.get(best).map(|r| self.makes_edit(&suggest.all[r.item])) {
            Some(true) => self.take(suggest, best, false),
            _ => self.run("tab"),
        }
    }

    /// Whether the last one taken can still be exchanged for another.
    pub fn has_others(&self) -> bool {
        let Some(others) = &self.suggest.others else { return false };
        self.active().is_some_and(|(view, document)| document.id == others.list.document && view.head() == others.head)
    }

    /// Puts the next or the last one of the list in the place of what was taken.
    fn take_other(&mut self, forward: bool) -> bool {
        if !self.has_others() {
            return false;
        }
        let Some(Others { list, at, depth, .. }) = self.suggest.others.take() else { return false };
        while self.active().is_some_and(|(_, d)| d.buffer.undo_depth() > depth) {
            self.edit(|editor| {
                editor.run("undo", &Value::Null);
            });
        }
        let count = list.shown.len();
        let mut next = at;
        for _ in 0..count {
            next = (next + if forward { 1 } else { count - 1 }) % count;
            if list.all[list.shown[next].item].extra.is_none() {
                break;
            }
        }
        self.take(list, next, false);
        true
    }

    /// Lists the choices for the place in a snippet the cursor just came to.
    pub fn offer_choices(&mut self) {
        let Some((view, document)) = self.active_mut() else { return };
        let Some(choices) = view.snippet.as_ref().map(|s| s.choices().to_vec()).filter(|c| !c.is_empty()) else { return };
        let selection = view.selections.primary();
        let (head, end) = (selection.start(), selection.end());
        view.select(view.selections.map(|s| crate::text::Selection::caret(s.start())));
        let all = choices.into_iter().map(|c| Suggestion { label: c.clone(), kind: "value", insert: c, from: head, until: end, beyond: end, told: Told::All, choice: true, ..Suggestion::default() }).collect();
        let list = Suggest { all, ..Suggest::new(document, head) };
        self.suggest.round += 1;
        self.suggest.pending = None;
        self.suggest.now = Some(Suggest { round: self.suggest.round, ..list });
        self.suggest_follow();
    }

    /// What is on its way, for saying so.
    pub fn pending_suggest(&self) -> Option<&Suggest> {
        self.suggest.pending.as_ref()
    }
}

impl Suggest {
    /// Nothing yet, for a place in a document.
    fn new(document: &Document, head: usize) -> Suggest {
        let line = document.buffer.line_of(head);
        let column = head - document.buffer.line_start(line);
        Suggest {
            document: document.id,
            start: word_near(&document.buffer, head).map_or(head, |w| w.start.min(head)),
            asked_at: head,
            space: crate::text::leading_whitespace(&document.buffer.line(line)).chars().take(column).collect(),
            after: document.buffer.line_end(line) - head,
            all: Vec::new(),
            shown: Vec::new(),
            list: List::default(),
            incomplete: Vec::new(),
            trigger: None,
            auto: false,
            best: false,
            frozen: false,
            round: 0,
            waiting: 0,
            since: Instant::now(),
            filtered: (0, 0),
            look: Look::default(),
        }
    }

    /// Where the list hangs from.
    pub fn anchor(&self) -> (DocumentId, usize) {
        (self.document, self.asked_at)
    }

    /// The numbers behind the order, as developers of such lists want them.
    pub fn explained(&self, row: usize, document: &Document) -> Option<(String, String)> {
        let row = self.shown.get(row)?;
        let item = &self.all[row.item];
        let word = document.buffer.slice(item.from.min(self.filtered.1)..self.filtered.1);
        let from = match (&item.filter, item.sort.is_empty()) {
            (Some(filter), _) => format!("{filter} (filterText)"),
            (None, _) => item.label.clone(),
        };
        let commit: String = item.commit.iter().collect();
        let text = format!("score: {}\nprefix: {}\nword: {from}\ndistance: 0 (localityBonus-setting)\nindex: {}, based on sortText: \"{}\"\ncommit_chars: {commit}\n", row.score, if word.is_empty() { "(no prefix)" } else { &word }, row.item, item.sort);
        let provider = match (item.server, item.kind) {
            (Some(_), _) => "language server",
            (None, "snippet") => "snippetCompletions",
            _ => "wordbasedCompletions",
        };
        Some((format!("Provider: {provider}"), text))
    }
}

/// What of a typed word and a filter text counts. Some items take the dot before the word with
/// them, to put `[…]` in its place: the dot is no part of the name, and matching it would lift them
/// above everything else. VS Code's TypeScript extension lets every member take it, so that none
/// gains by it; other servers do so only for the few that need it.
fn past_dot<'a>(word: &'a str, filter: Option<&'a str>) -> (&'a str, Option<&'a str>) {
    let dot = ['.', '?'];
    match filter {
        Some(filter) if word.starts_with(dot) && filter.starts_with(dot) => (word.trim_start_matches(dot), Some(filter.trim_start_matches(dot))),
        _ => (word, filter),
    }
}

/// Text as a snippet that stands for itself.
fn escaped(text: &str) -> String {
    text.chars().flat_map(|c| matches!(c, '$' | '}' | '\\').then_some('\\').into_iter().chain([c])).collect()
}

fn read_documentation(value: &Value) -> Option<(String, bool)> {
    match value {
        Value::String(text) if !text.is_empty() => Some((text.clone(), false)),
        Value::Object(_) => value["value"].as_str().filter(|t| !t.is_empty()).map(|t| (t.to_string(), value["kind"] == "markdown")),
        _ => None,
    }
}

/// Reads the items of an answer.
struct Reader<'a> {
    defaults: &'a Value,
    buffer: &'a Buffer,
    /// The word at the cursor, and the cursor.
    start: usize,
    head: usize,
    end: usize,
    server: u32,
}

impl Reader<'_> {
    fn read(&self, item: &Value) -> Suggestion {
        let text = |key: &str| item[key].as_str().map(str::to_string);
        let label = text("label").unwrap_or_default();
        let edit = &item["textEdit"];
        let default_range = &self.defaults["editRange"];
        let offsets = |range: &Value| lsp::offsets(self.buffer, range);
        let (inserted, replaced): (Range<usize>, Range<usize>) = if edit["range"].is_object() {
            (offsets(&edit["range"]), offsets(&edit["range"]))
        } else if edit["insert"].is_object() {
            (offsets(&edit["insert"]), offsets(&edit["replace"]))
        } else if default_range["start"].is_object() {
            (offsets(default_range), offsets(default_range))
        } else if default_range["insert"].is_object() {
            (offsets(&default_range["insert"]), offsets(&default_range["replace"]))
        } else {
            (self.start..self.head, self.start..self.end)
        };
        let insert = edit["newText"].as_str().map(str::to_string).or_else(|| text("textEditText")).or_else(|| text("insertText")).unwrap_or_else(|| label.clone());
        let format = item["insertTextFormat"].as_u64().or(self.defaults["insertTextFormat"].as_u64());
        let commit = item["commitCharacters"].as_array().or(self.defaults["commitCharacters"].as_array());
        let mut raw = item.clone();
        for key in ["data", "insertTextMode"] {
            if raw[key].is_null() && !self.defaults[key].is_null() {
                raw[key] = self.defaults[key].clone();
            }
        }
        // Looking for something that is not there has left nothing behind.
        if let Some(raw) = raw.as_object_mut() {
            raw.retain(|_, value| !value.is_null());
        }
        Suggestion {
            kind: KINDS.get(item["kind"].as_u64().unwrap_or(10) as usize).copied().unwrap_or("text"),
            signature: item["labelDetails"]["detail"].as_str().unwrap_or_default().to_string(),
            qualifier: item["labelDetails"]["description"].as_str().unwrap_or_default().to_string(),
            labelled: item["labelDetails"].is_object(),
            detail: text("detail").unwrap_or_default(),
            documentation: read_documentation(&item["documentation"]),
            sort: text("sortText").unwrap_or_else(|| label.clone()).to_lowercase(),
            filter: text("filterText"),
            insert,
            snippet: format == Some(2),
            from: inserted.start.min(self.head),
            until: inserted.end.max(self.head),
            beyond: replaced.end.max(self.head),
            extra: item["additionalTextEdits"].is_array().then(|| language::text_edits(self.buffer, &item["additionalTextEdits"])),
            commit: commit.into_iter().flatten().filter_map(|c| c.as_str()?.chars().next()).collect(),
            preselect: item["preselect"] == true,
            deprecated: item["deprecated"] == true || item["tags"].as_array().is_some_and(|t| t.iter().any(|t| t == 1)),
            server: Some(self.server),
            raw,
            told: Told::Part,
            label,
            emmet: false,
            choice: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_of_servers_are_read_in_all_their_forms() {
        let buffer = Buffer::new("foo.printer();\n");
        let read = |item: Value, defaults: Value| Reader { defaults: &defaults, buffer: &buffer, start: 4, head: 7, end: 11, server: 1 }.read(&item);
        let plain = read(json!({"label": "print", "kind": 3}), Value::Null);
        assert_eq!((plain.insert.as_str(), plain.kind, plain.from, plain.until, plain.beyond, plain.snippet), ("print", "function", 4, 7, 11, false));
        let range = |from: u32, to: u32| json!({"start": {"line": 0, "character": from}, "end": {"line": 0, "character": to}});
        let edit = read(json!({"label": "print(…)", "filterText": "print", "insertTextFormat": 2, "textEdit": {"insert": range(4, 7), "replace": range(4, 9), "newText": "print($1)$0"}, "tags": [1]}), Value::Null);
        assert_eq!((edit.insert.as_str(), edit.from, edit.beyond, edit.snippet, edit.deprecated), ("print($1)$0", 4, 9, true, true));
        let default = read(json!({"label": "a", "textEditText": "aa"}), json!({"editRange": range(3, 7), "commitCharacters": ["."], "data": 5}));
        assert_eq!((default.insert.as_str(), default.from, default.commit.clone(), default.raw["data"].clone()), ("aa", 3, vec!['.'], json!(5)));
    }

    #[test]
    fn a_dot_that_an_item_takes_with_it_does_not_lift_it() {
        assert_eq!(past_dot(".", Some(".Symbol")), ("", Some("Symbol")));
        assert_eq!(past_dot(".Sy", Some(".Symbol")), ("Sy", Some("Symbol")));
        assert_eq!(past_dot(".", Some("?.name")), ("", Some("name")));
        assert_eq!(past_dot("foo.", Some("foo.if")), ("foo.", Some("foo.if")));
        assert_eq!(past_dot(".", None), (".", None));
    }

    #[test]
    fn they_come_by_themselves_only_with_words() {
        let buffer = Buffer::new("foo 12 a.b1");
        assert!(inviting(&buffer, 3) && inviting(&buffer, 1) && inviting(&buffer, 11));
        assert!(!inviting(&buffer, 2) && !inviting(&buffer, 0) && !inviting(&buffer, 6) && !inviting(&buffer, 9));
        assert_eq!(escaped("a${b}\\"), "a\\${b\\}\\\\");
    }
}
