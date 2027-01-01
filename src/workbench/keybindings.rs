//! The keyboard shortcuts editor: every command with its keys, to be searched and changed.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::OnceLock;

use serde_json::{Value, json};

use super::documents::Show;
use super::field::{Field, Letters, Look, Outcome};
use super::groups::{Content, GroupId};
use super::list::List;
use super::popups::{Entry, Menu};
use super::quick::{KeysLook, keys_width};
use super::{App, Area, Focus, Hit, fuzzy};
use crate::gfx::{Ink, Painter, Pointer, Rect, system_mono, icons::codicon};
use crate::keys::{Source, Stroke, chord_code, chord_label, parse_chord};
use crate::term::input::{Key, KeyEvent};

const ROW: f32 = 24.0;
/// The numbers of what can be clicked on the page; rows count from `ROWS` on.
const RECORD: usize = 3;
const SORT: usize = 4;
const CLEAR: usize = 5;
const WHEN: usize = 6;
const ROWS: usize = 16;
const PENCILS: usize = 1 << 20;
const OWNERS: usize = 2 << 20;
const NAMES: usize = 3 << 20;

/// A shortcut, or a command that has none.
#[derive(Debug, Clone, PartialEq)]
struct Shortcut {
    command: String,
    /// What the command is called, if it has a name.
    title: String,
    chord: Vec<Stroke>,
    when: String,
    source: Source,
    /// The extension it came with: its id and its name.
    owner: Option<std::rc::Rc<(String, String)>>,
}

impl Shortcut {
    fn from(&self) -> &str {
        match (&self.owner, self.source) {
            (Some(owner), _) => &owner.1,
            (None, Source::User) => "User",
            (None, Source::Extension) => "Extension",
            _ => "System",
        }
    }
}

/// A shortcut as the list shows it: with the letters that were searched for.
#[derive(Debug, Clone, PartialEq)]
struct Line {
    of: Shortcut,
    in_title: Vec<usize>,
    in_command: Vec<usize>,
    in_when: Vec<usize>,
    in_source: Vec<usize>,
    /// Which of the keys.
    keys: Vec<usize>,
}

impl Line {
    fn new(of: Shortcut) -> Line {
        Line { of, in_title: Vec::new(), in_command: Vec::new(), in_when: Vec::new(), in_source: Vec::new(), keys: Vec::new() }
    }

    /// The id of the command is written below its name when that is where the text was found.
    fn height(&self) -> f32 {
        if !self.of.title.is_empty() && !self.in_command.is_empty() { 40.0 } else { ROW }
    }
}

/// The condition of a shortcut being typed.
struct Condition {
    index: usize,
    field: Field,
    /// Names that begin like the word at the cursor, and the one in focus.
    names: Vec<String>,
    focus: usize,
}

#[derive(Default)]
pub struct KeybindingsView {
    pub field: Field,
    pub list: List,
    lines: Vec<Line>,
    /// What the lines were made for: the text, the order, and how many shortcuts there were.
    made_for: Option<(String, bool, usize)>,
    /// Whether they are listed in the order they count.
    by_weight: bool,
    /// The keys pressed while keys are looked for instead of text.
    recorded: Option<Vec<Stroke>>,
    editing: Option<Condition>,
}

impl KeybindingsView {
    pub fn changed(&mut self) {
        self.made_for = None;
        self.list.scroll = 0.0;
        self.list.focus = None;
    }

    pub fn when_field(&mut self) -> Option<&mut Field> {
        self.editing.as_mut().map(|e| &mut e.field)
    }
}

/// Keys being pressed for a new shortcut.
pub struct Recording {
    group: GroupId,
    of: Shortcut,
    pub strokes: Vec<Stroke>,
    /// Whether the shortcut there is stays.
    more: bool,
}

/// What VS Code calls commands that are not in the palette.
fn other_titles() -> &'static HashMap<&'static str, &'static str> {
    static TITLES: OnceLock<HashMap<&str, &str>> = OnceLock::new();
    TITLES.get_or_init(|| crate::assets::COMMAND_TITLES.lines().filter_map(|l| l.split_once('\t')).collect())
}

/// Orders names as a dictionary does: signs, digits, letters, and case last.
fn alphabetical(a: &str, b: &str) -> Ordering {
    let key = |c: char| {
        const SIGNS: &str = "_-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";
        let class = if c.is_whitespace() { 0 } else if c.is_alphabetic() { 3 } else if c.is_numeric() { 2 } else { 1 };
        (class, SIGNS.find(c).unwrap_or(0), c.to_lowercase().next().unwrap_or(c))
    };
    a.chars().map(key).cmp(b.chars().map(key)).then_with(|| b.cmp(a))
}

/// The value after `name:`, which may be in quotes, and the text without it.
fn tagged(text: &str, name: &str) -> Option<(String, String)> {
    let at = text.to_ascii_lowercase().find(name)?;
    let rest = text[at + name.len()..].trim_start();
    let skipped = text.len() - rest.len();
    let (value, end) = match rest.strip_prefix('"').and_then(|r| r.split_once('"')) {
        Some((inside, _)) => (inside, inside.len() + 2),
        None => {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            (&rest[..end], end)
        }
    };
    (!value.is_empty()).then(|| (value.to_string(), format!("{}{}", &text[..at], &text[skipped + end..])))
}

/// Finds a text in `target` whole, or every one of its words.
fn found(text: Option<&str>, words: &[&str], target: &str, of_word: impl Fn(&str) -> Option<Vec<usize>>) -> Option<Vec<usize>> {
    if target.is_empty() {
        return None;
    }
    if let Some(marks) = text.and_then(|t| fuzzy::piece(t, target).or_else(|| fuzzy::beginnings(t, target, false))) {
        return Some(marks);
    }
    let mut marks: Vec<usize> = Vec::new();
    for word in words {
        marks.extend(of_word(word)?);
    }
    marks.sort_unstable();
    marks.dedup();
    Some(marks)
}

/// What of a stroke was asked for: ctrl, shift, alt, meta, and the key.
type Pressed = [bool; 5];

fn has(stroke: &Stroke) -> Pressed {
    [stroke.mods.ctrl, stroke.mods.shift, stroke.mods.alt, stroke.mods.meta, true]
}

/// Whether a word names a key that is held down, and which.
fn modifier(word: &str) -> Option<usize> {
    match word.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Some(0),
        "shift" => Some(1),
        "alt" | "option" => Some(2),
        "meta" | "cmd" | "command" | "super" | "win" => Some(3),
        _ => None,
    }
}

/// Finds the words of a search among the keys of a shortcut; all of them have to be there. With
/// `whole` nothing else may be.
fn keys_found(chord: &[Stroke], text: &str, words: &[&str], whole: bool) -> Option<Vec<usize>> {
    let marks_of = |found: &[Pressed]| {
        let mut out = Vec::new();
        let mut number = 0;
        for (stroke, asked) in chord.iter().zip(found) {
            for (there, asked) in has(stroke).iter().zip(asked) {
                if *there {
                    if *asked {
                        out.push(number);
                    }
                    number += 1;
                }
            }
        }
        out
    };
    let spoken = chord.iter().map(Stroke::spoken).collect::<Vec<_>>().join(" ");
    if chord.is_empty() {
        return None;
    }
    if [chord_code(chord), chord_label(chord), spoken].iter().any(|t| t.eq_ignore_ascii_case(text)) {
        return Some(marks_of(&chord.iter().map(has).collect::<Vec<_>>()));
    }
    let take = |stroke: Option<&Stroke>, into: &mut Pressed, word: &str| -> bool {
        let Some(stroke) = stroke else { return false };
        let mut taken = false;
        if let Some(which) = modifier(word).filter(|w| has(stroke)[*w]) {
            into[which] = true;
            taken = true;
        }
        let name = stroke.key_label();
        let same = if whole || name.chars().count() == 1 || word.chars().count() == 1 { name.eq_ignore_ascii_case(word) } else { fuzzy::piece(word, &name).is_some() };
        if same {
            into[4] = true;
            taken = true;
        }
        taken
    };
    let mut parts = [Pressed::default(); 2];
    let (mut in_first, mut in_second): (HashSet<usize>, HashSet<usize>) = Default::default();
    let mut begins = true;
    for (index, word) in words.iter().enumerate() {
        begins = begins && !parts[0][4];
        let mut second = !parts[1][4];
        if begins && take(chord.first(), &mut parts[0], word) {
            in_first.insert(index);
            if parts[0][4] {
                // With the key the first stroke is complete, and nothing before it was of the second.
                parts[1] = Pressed::default();
                in_second.clear();
                second = false;
            }
        }
        if second && take(chord.get(1), &mut parts[1], word) {
            in_second.insert(index);
        }
        begins = begins && modifier(word).is_some();
    }
    if in_first.union(&in_second).count() != words.len() || words.is_empty() {
        return None;
    }
    let complete = |stroke: Option<&Stroke>, asked: &Pressed| stroke.is_none_or(|s| has(s).iter().zip(asked).all(|(there, asked)| !there || *asked));
    if whole && (!complete(chord.first(), &parts[0]) || (parts[1] != Pressed::default() && !complete(chord.get(1), &parts[1]))) {
        return None;
    }
    parts.iter().any(|p| p.contains(&true)).then(|| marks_of(&parts))
}

impl App {
    pub fn open_keybindings(&mut self, query: &str) {
        let open = self.groups.iter().find_map(|g| g.tabs.iter().position(|t| matches!(t.content, Content::Keybindings(_))).map(|at| (g.id, at)));
        match open {
            Some((group, at)) => {
                self.active_group = group;
                self.group_mut().activate(at);
            }
            None => self.open_content(Content::Keybindings(Box::default()), &Show::default()),
        }
        if !query.is_empty() && let Some(view) = self.shortcuts_view() {
            view.field.set(query);
            view.changed();
        }
        self.focus = Focus::KeybindingsField;
    }

    fn shortcuts_view(&mut self) -> Option<&mut KeybindingsView> {
        match self.group_mut().tab_mut().map(|t| &mut t.content) {
            Some(Content::Keybindings(view)) => Some(view),
            _ => None,
        }
    }

    /// The shortcut the list has in focus.
    fn chosen_shortcut(&self) -> Option<Shortcut> {
        match self.group().tab().map(|t| &t.content) {
            Some(Content::Keybindings(view)) => view.lines.get(view.list.focus?).map(|l| l.of.clone()),
            _ => None,
        }
    }

    /// All shortcuts, those that count most last, and then the commands without any.
    fn shortcuts(&self, by_weight: bool) -> Vec<Shortcut> {
        let titles: HashMap<&str, &str> = super::commands::all().map(|c| (c.id, c.title)).collect();
        let title = |id: &str| titles.get(id).or_else(|| other_titles().get(id)).map_or_else(String::new, |t| t.to_string());
        let mut out: Vec<Shortcut> = Vec::new();
        let mut seen: HashSet<(String, String, String)> = HashSet::new();
        for binding in self.keymap.bindings.iter().filter(|b| !b.command.is_empty()) {
            if seen.insert((binding.command.clone(), chord_code(&binding.chord), binding.when_text.clone())) {
                out.push(Shortcut {
                    title: title(&binding.command),
                    command: binding.command.clone(),
                    chord: binding.chord.clone(),
                    when: binding.when_text.clone(),
                    source: binding.source,
                    owner: binding.owner.clone(),
                });
            }
        }
        let bound: HashSet<String> = out.iter().map(|s| s.command.clone()).collect();
        for (id, title) in super::commands::all().map(|c| (c.id.to_string(), c.title.to_string())).chain(self.extensions.commands()) {
            if !bound.contains(&id) {
                out.push(Shortcut { command: id, title, chord: Vec::new(), when: String::new(), source: Source::Default, owner: None });
            }
        }
        if !by_weight {
            out.sort_by(|a, b| {
                (a.chord.is_empty().cmp(&b.chord.is_empty()))
                    .then(a.title.is_empty().cmp(&b.title.is_empty()))
                    .then_with(|| alphabetical(&a.title, &b.title))
                    .then_with(|| if a.command == b.command { (b.source == Source::User).cmp(&(a.source == Source::User)) } else { alphabetical(&a.command, &b.command) })
            });
        }
        out
    }

    /// The shortcuts that fit a text, by the rules of VS Code: `@command:`, `@source:`, `@ext:` and
    /// `@keybinding:` narrow it down, and in quotes only the very same keys count.
    fn shortcut_lines(&self, text: &str, by_weight: bool) -> Vec<Line> {
        let mut all = self.shortcuts(by_weight);
        if let Some((_, rest)) = text.split_once("@command:") {
            let (command, when) = rest.split_once("+when:").map_or((rest, None), |(c, w)| (c, Some(w.trim())));
            let mut own: Vec<Shortcut> = all.into_iter().filter(|s| s.command == command.trim()).collect();
            if let (Some(when), Some(first)) = (when, own.first().cloned()) {
                own.retain(|s| s.when == when);
                if own.is_empty() {
                    own.push(Shortcut { chord: Vec::new(), when: when.to_string(), ..first });
                }
            }
            return own.into_iter().map(Line::new).collect();
        }
        let mut text = text.to_string();
        if let Some((source, rest)) = tagged(&text, "@source:") {
            all.retain(|s| match source.to_ascii_lowercase().as_str() {
                "user" => s.source == Source::User,
                "extension" => s.source == Source::Extension,
                "default" | "system" => !matches!(s.source, Source::User | Source::Extension),
                _ => true,
            });
            text = rest;
        } else if let Some((id, rest)) = tagged(&text, "@ext:") {
            all.retain(|s| s.owner.as_ref().is_some_and(|o| o.0.eq_ignore_ascii_case(&id) || o.1.eq_ignore_ascii_case(&id)));
            text = rest;
        } else if let Some((keys, _)) = tagged(&text, "@keybinding:") {
            text = format!("\"{keys}\"");
        }
        let text = text.trim();
        if text.is_empty() {
            return all.into_iter().map(Line::new).collect();
        }
        let whole = text.len() > 1 && text.starts_with('"') && text.ends_with('"');
        let text = text.trim_matches('"').trim();
        let words: Vec<&str> = text.split(' ').collect();
        let keys: Vec<&str> = words.iter().flat_map(|w| w.split('+')).filter(|w| !w.is_empty()).collect();
        let find = |of: Shortcut| -> Option<Line> {
            let mut line = Line { keys: keys_found(&of.chord, text, &keys, whole).unwrap_or_default(), ..Line::new(of) };
            let mut hit = !line.keys.is_empty();
            if !whole {
                let of = &line.of;
                let loose = |target: &str| {
                    let target = target.to_string();
                    move |word: &str| fuzzy::beginnings(word, &target, false).or_else(|| fuzzy::humps(word, &target))
                };
                let strict = |target: &str| {
                    let target = target.to_string();
                    move |word: &str| fuzzy::beginnings(word, &target, true)
                };
                let command = found(Some(text), &words, &of.command, loose(&of.command));
                let title = found(Some(text), &words, &of.title, strict(&of.title));
                let when = found(None, &words, &of.when, loose(&of.when));
                let source = found(Some(text), &words, of.from(), strict(of.from()));
                hit = hit || command.is_some() || title.is_some() || when.is_some() || source.is_some();
                (line.in_command, line.in_title, line.in_when, line.in_source) = (command.unwrap_or_default(), title.unwrap_or_default(), when.unwrap_or_default(), source.unwrap_or_default());
            }
            hit.then_some(line)
        };
        all.into_iter().filter_map(find).collect()
    }

    pub fn keybindings_command(&mut self, id: &str) -> bool {
        let focus = self.focus;
        let Some(view) = self.shortcuts_view() else { return false };
        match id {
            "keybindings.editor.recordSearchKeys" => {
                self.record_search(true);
                return true;
            }
            "keybindings.editor.toggleSortByPrecedence" => {
                view.by_weight = !view.by_weight;
                return true;
            }
            "keybindings.editor.clearSearchResults" => {
                view.field.set("");
                view.changed();
                return true;
            }
            "keybindings.editor.searchKeybindings" | "widgetNavigation.focusPrevious" => {
                view.field.select_all();
                self.focus = Focus::KeybindingsField;
                return true;
            }
            "keybindings.editor.acceptWhenExpression" => {
                self.finish_condition(true);
                return true;
            }
            "keybindings.editor.rejectWhenExpression" => {
                self.finish_condition(false);
                return true;
            }
            _ => {}
        }
        if focus == Focus::KeybindingsField {
            if matches!(id, "list.focusDown" | "keybindings.editor.focusKeybindings" | "widgetNavigation.focusNext") {
                let at = view.list.focus.unwrap_or(0);
                view.list.focus_on(at);
                self.focus = Focus::Keybindings;
                return true;
            }
            return false;
        }
        if focus != Focus::Keybindings {
            return false;
        }
        if view.list.command(id) {
            return true;
        }
        let copied = |app: &mut App, of: fn(&Shortcut) -> String| {
            if let Some(text) = app.chosen_shortcut().map(|s| of(&s)) {
                app.clipboard.write_text(&text);
            }
        };
        match id {
            "list.select" | "keybindings.editor.defineKeybinding" => self.record_shortcut(false),
            "keybindings.editor.addKeybinding" => self.record_shortcut(true),
            "keybindings.editor.defineWhenExpression" => self.edit_condition(),
            "keybindings.editor.removeKeybinding" => self.remove_shortcut(),
            "keybindings.editor.resetKeybinding" => self.reset_shortcut(),
            "keybindings.editor.showConflicts" | "keybindings.editor.showSameKeybindings" => {
                if let Some(chosen) = self.chosen_shortcut().filter(|s| !s.chord.is_empty()) {
                    self.show_same_keys(&chosen.chord);
                }
            }
            "keybindings.editor.copyKeybindingEntry" => copied(self, |s| {
                let mut entry = json!({"key": chord_code(&s.chord), "command": s.command});
                if !s.when.is_empty() {
                    entry["when"] = json!(s.when);
                }
                serde_json::to_string_pretty(&entry).unwrap_or_default()
            }),
            "keybindings.editor.copyCommandKeybindingEntry" => copied(self, |s| s.command.clone()),
            "keybindings.editor.copyCommandTitle" => copied(self, |s| s.title.clone()),
            _ => return false,
        }
        true
    }

    fn show_same_keys(&mut self, chord: &[Stroke]) {
        let text = format!("\"{}\"", chord.iter().map(Stroke::spoken).collect::<Vec<_>>().join(" "));
        if let Some(view) = self.shortcuts_view() {
            view.field.set(&text);
            view.changed();
        }
        self.focus = Focus::KeybindingsField;
    }

    /// Lets the search box take keys instead of text, or text again.
    fn record_search(&mut self, on: bool) {
        if let Some(view) = self.shortcuts_view() {
            view.recorded = on.then(Vec::new);
            view.field.select_all();
        }
        self.focus = Focus::KeybindingsField;
    }

    /// Whether keys that are pressed are looked for.
    pub fn records_search(&mut self) -> bool {
        self.focus == Focus::KeybindingsField && self.shortcuts_view().is_some_and(|v| v.recorded.is_some())
    }

    pub fn record_search_key(&mut self, event: &KeyEvent) {
        if event.key == Key::Escape && !event.mods.any() {
            return self.record_search(false);
        }
        let Some(view) = self.shortcuts_view() else { return };
        let Some(strokes) = view.recorded.as_mut().filter(|_| event.key != Key::Other) else { return };
        if strokes.len() >= 2 {
            strokes.clear();
        }
        strokes.push(Stroke::from_event(event));
        let text = format!("\"{}\"", chord_code(strokes));
        view.field.set(&text);
        view.changed();
    }

    pub fn press_keybindings(&mut self, group: GroupId, index: usize, count: u32) {
        if self.focus == Focus::KeybindingsWhen && index != WHEN {
            self.finish_condition(false);
        }
        match index {
            RECORD => {
                let on = self.records_search();
                return self.record_search(!on);
            }
            SORT => {
                self.keybindings_command("keybindings.editor.toggleSortByPrecedence");
                return;
            }
            CLEAR => {
                self.keybindings_command("keybindings.editor.clearSearchResults");
                self.focus = Focus::KeybindingsField;
                return;
            }
            WHEN => {
                self.focus = Focus::KeybindingsWhen;
                return;
            }
            NAMES.. => {
                self.take_name(index - NAMES);
                return;
            }
            _ => {}
        }
        self.focus = Focus::Keybindings;
        let row = match index {
            OWNERS.. => index - OWNERS,
            PENCILS.. => index - PENCILS,
            ROWS.. => index - ROWS,
            _ => {
                if let Some(view) = self.shortcuts_view() {
                    view.list.focus = None;
                }
                return;
            }
        };
        if let Some(view) = self.shortcuts_view() {
            view.list.focus = Some(row);
        }
        if (OWNERS..NAMES).contains(&index) {
            if let Some(owner) = self.chosen_shortcut().and_then(|s| s.owner) {
                self.show_installed(&owner.0);
            }
        } else if (PENCILS..OWNERS).contains(&index) || count == 2 {
            self.active_group = group;
            self.record_shortcut(false);
        }
    }

    pub fn shortcut_menu(&mut self, group: GroupId, index: usize) {
        self.press_keybindings(group, if index >= NAMES { return } else { ROWS + (index & (PENCILS - 1)) - if index >= PENCILS { 0 } else { ROWS } }, 1);
        let Some(chosen) = self.chosen_shortcut() else { return };
        let has = !chosen.chord.is_empty();
        let command = |app: &App, label: &str, id: &str| Entry::command(app, label, id);
        let mut entries = vec![
            command(self, "Copy", "keybindings.editor.copyKeybindingEntry"),
            command(self, "Copy Command ID", "keybindings.editor.copyCommandKeybindingEntry"),
            command(self, "Copy Command Title", "keybindings.editor.copyCommandTitle").enabled(!chosen.title.is_empty()),
            Entry::Separator,
            command(self, if has { "Change Keybinding..." } else { "Add Keybinding..." }, "keybindings.editor.defineKeybinding"),
        ];
        if has {
            entries.push(command(self, "Add Keybinding...", "keybindings.editor.addKeybinding"));
        }
        entries.extend([
            Entry::Separator,
            command(self, "Remove Keybinding", "keybindings.editor.removeKeybinding").enabled(has),
            command(self, "Reset Keybinding", "keybindings.editor.resetKeybinding").enabled(chosen.source == Source::User),
            Entry::Separator,
            command(self, "Change When Expression", "keybindings.editor.defineWhenExpression").enabled(has),
            Entry::Separator,
            command(self, "Show Same Keybindings", "keybindings.editor.showConflicts").enabled(has),
        ]);
        let at = self.mouse;
        self.open_menu(Menu::new(at, entries));
    }

    // The condition of a shortcut.

    fn edit_condition(&mut self) {
        let Some(when) = self.chosen_shortcut().filter(|s| !s.chord.is_empty()).map(|s| s.when) else { return };
        let Some(view) = self.shortcuts_view() else { return };
        let Some(index) = view.list.focus else { return };
        let mut field = Field::new(&when);
        field.select_all();
        view.editing = Some(Condition { index, field, names: Vec::new(), focus: 0 });
        self.focus = Focus::KeybindingsWhen;
    }

    fn finish_condition(&mut self, accept: bool) {
        let open = self.shortcuts_view().and_then(|v| v.editing.as_ref()).is_some_and(|e| !e.names.is_empty());
        if open {
            // The names are nearer than the field they are for.
            if accept {
                self.take_name(usize::MAX);
            } else if let Some(editing) = self.shortcuts_view().and_then(|v| v.editing.as_mut()) {
                editing.names.clear();
            }
            return;
        }
        let Some(editing) = self.shortcuts_view().and_then(|v| v.editing.take()) else { return };
        self.focus = Focus::Keybindings;
        let when = editing.field.text().trim().to_string();
        if let Some(chosen) = self.chosen_shortcut().filter(|s| accept && s.when != when) {
            let key = chosen.chord.clone();
            self.bind(&chosen, &key, &when, false);
        }
    }

    /// Keys for the condition that is typed, before its field gets them. True when one was for the
    /// names that are offered.
    pub fn condition_key(&mut self, event: &KeyEvent) -> bool {
        let Some(editing) = self.shortcuts_view().and_then(|v| v.editing.as_mut()).filter(|e| !e.names.is_empty()) else { return false };
        let count = editing.names.len();
        match event.key {
            Key::Down => editing.focus = (editing.focus + 1) % count,
            Key::Up => editing.focus = (editing.focus + count - 1) % count,
            Key::Tab => self.take_name(usize::MAX),
            _ => return false,
        }
        true
    }

    /// Offers the names of what conditions can ask for that begin like the word at the cursor.
    pub fn condition_changed(&mut self, outcome: Outcome) {
        let known: BTreeSet<String> = self
            .keymap
            .bindings
            .iter()
            .flat_map(|b| b.when_text.split(|c: char| !(c.is_alphanumeric() || matches!(c, '.' | '_' | '-'))))
            .filter(|n| n.len() > 2 && n.starts_with(char::is_alphabetic) && !matches!(*n, "true" | "false"))
            .map(str::to_string)
            .collect();
        let Some(editing) = self.shortcuts_view().and_then(|v| v.editing.as_mut()) else { return };
        let before = &editing.field.text()[..editing.field.head];
        let word = &before[before.rfind(|c: char| !(c.is_alphanumeric() || c == '.')).map_or(0, |i| i + 1)..];
        editing.focus = 0;
        editing.names = if outcome != Outcome::Changed || word.is_empty() {
            Vec::new()
        } else {
            let mut scored: Vec<(i32, String)> = known.into_iter().filter(|n| n != word).filter_map(|n| fuzzy::suggestion(word, &n).map(|(score, _)| (score, n))).collect();
            scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
            scored.into_iter().map(|(_, n)| n).take(50).collect()
        };
    }

    /// Writes a name that was offered in the place of the word at the cursor.
    fn take_name(&mut self, index: usize) {
        let Some(editing) = self.shortcuts_view().and_then(|v| v.editing.as_mut()) else { return };
        let names = std::mem::take(&mut editing.names);
        let Some(name) = names.get(if index == usize::MAX { editing.focus } else { index }) else { return };
        let head = editing.field.head;
        let start = editing.field.text()[..head].rfind(|c: char| !(c.is_alphanumeric() || c == '.')).map_or(0, |i| i + 1);
        editing.field.select(start..head);
        editing.field.insert(name);
        self.focus = Focus::KeybindingsWhen;
    }

    // Changing shortcuts.

    fn record_shortcut(&mut self, more: bool) {
        let Some(of) = self.chosen_shortcut() else { return };
        let more = more || of.chord.is_empty();
        self.recording = Some(Recording { group: self.active_group, of, strokes: Vec::new(), more });
    }

    /// A key pressed while a shortcut is recorded.
    pub fn record_key(&mut self, event: &KeyEvent) {
        let Some(recording) = &mut self.recording else { return };
        match (event.key, event.mods.any()) {
            (Key::Escape, false) if recording.strokes.is_empty() => self.recording = None,
            (Key::Escape, false) => recording.strokes.clear(),
            (Key::Enter, false) => {
                if let Some(recording) = self.recording.take().filter(|r| !r.strokes.is_empty()) {
                    self.bind(&recording.of, &recording.strokes, &recording.of.when, recording.more);
                }
            }
            (Key::Other, _) => {}
            _ => {
                // A third key begins anew.
                if recording.strokes.len() >= 2 {
                    recording.strokes.clear();
                }
                recording.strokes.push(Stroke::from_event(event));
            }
        }
    }

    /// How many other commands have the keys that were pressed.
    fn taken(&self, strokes: &[Stroke]) -> usize {
        let same = self.keymap.bindings.iter().filter(|b| !strokes.is_empty() && b.chord == strokes);
        same.map(|b| (b.command.as_str(), b.when_text.as_str())).collect::<HashSet<_>>().len()
    }

    /// A click while a shortcut is recorded: on the line below it, or beside it all.
    pub fn press_recording(&mut self, hit: Option<Hit>) {
        let Some(recording) = self.recording.take() else { return };
        match hit {
            Some(Hit::RecordingTaken) => self.show_same_keys(&recording.strokes),
            Some(Hit::Nothing) => self.recording = Some(recording),
            _ => {}
        }
    }

    /// The user's own shortcuts, as they are in the file.
    fn user_shortcuts() -> Vec<Value> {
        let text = std::fs::read_to_string(crate::paths::keybindings_file()).unwrap_or_default();
        crate::jsonc::parse(&text).and_then(|v| v.as_array().cloned()).unwrap_or_default()
    }

    fn write_shortcuts(&mut self, list: &[Value]) {
        let mut text = String::from("// Place your key bindings in this file to override the defaults\n[");
        for (index, value) in list.iter().enumerate() {
            let pretty = serde_json::to_string_pretty(value).unwrap_or_default().replace("\n", "\n    ").replace("      \"", "        \"");
            text.push_str(if index > 0 { ",\n    " } else { "\n    " });
            text.push_str(&pretty);
        }
        text.push_str("\n]\n");
        if let Err(error) = crate::paths::write_atomic(&crate::paths::keybindings_file(), text.as_bytes()) {
            self.error(&format!("Unable to write the keybindings: {error}"));
        }
        self.load_keybindings();
        if let Some(view) = self.shortcuts_view() {
            view.made_for = None;
        }
    }

    /// Whether an entry of the file is the shortcut.
    fn is_entry(entry: &Value, of: &Shortcut) -> bool {
        entry["command"] == of.command.as_str() && entry["key"].as_str().and_then(parse_chord).as_ref() == Some(&of.chord) && entry["when"].as_str().unwrap_or_default() == of.when
    }

    /// The entry that takes a built-in shortcut away.
    fn without(of: &Shortcut) -> Value {
        let mut gone = json!({"key": chord_code(&of.chord), "command": format!("-{}", of.command)});
        if !of.when.is_empty() {
            gone["when"] = json!(of.when);
        }
        gone
    }

    /// Gives a command keys, in the place of those it has or as well.
    fn bind(&mut self, of: &Shortcut, chord: &[Stroke], when: &str, more: bool) {
        let mut list = Self::user_shortcuts();
        let mut binding = json!({"key": chord_code(chord), "command": of.command});
        if !when.is_empty() {
            binding["when"] = json!(when);
        }
        match list.iter().position(|b| Self::is_entry(b, of)) {
            Some(at) if !more => list[at] = binding,
            _ => {
                if !more && !of.chord.is_empty() {
                    list.push(Self::without(of));
                }
                list.push(binding);
            }
        }
        self.write_shortcuts(&list);
    }

    fn remove_shortcut(&mut self) {
        let Some(of) = self.chosen_shortcut().filter(|s| !s.chord.is_empty()) else { return };
        let mut list = Self::user_shortcuts();
        match list.iter().position(|b| Self::is_entry(b, &of)) {
            Some(at) => drop(list.remove(at)),
            None => list.push(Self::without(&of)),
        }
        self.write_shortcuts(&list);
    }

    fn reset_shortcut(&mut self) {
        let Some(of) = self.chosen_shortcut() else { return };
        let mut list = Self::user_shortcuts();
        let minus = format!("-{}", of.command);
        list.retain(|b| b["command"] != of.command.as_str() && b["command"] != minus.as_str());
        self.write_shortcuts(&list);
    }

    // Painting.

    pub fn paint_keybindings(&mut self, p: &mut Painter<Hit>, id: GroupId, body: Rect, view: &mut KeybindingsView) {
        let theme = self.theme.clone();
        self.system_mono = true;
        p.fill(body, theme.color("editor.background"));
        p.region(body, Hit::Page(id, 0), Pointer::Default);
        let key = (view.field.text().to_string(), view.by_weight, self.keymap.bindings.len());
        if view.made_for.as_ref() != Some(&key) {
            view.lines = self.shortcut_lines(&key.0, key.1);
            view.made_for = Some(key);
        }
        let left = body.x + 27.0;
        let field = Rect::new(left, body.y + 11.0, (body.right() - 10.0 - left).max(100.0), 30.0);
        let recording = view.recorded.is_some();
        let badge = if recording && body.w >= 400.0 { p.measure("Recording Keys", crate::gfx::ui(11.0)) + 8.0 } else { 0.0 };
        let look = Look {
            placeholder: if recording { "Recording Keys. Press Escape to exit" } else { "Type to search in keybindings" },
            focused: self.focus == Focus::KeybindingsField,
            size: 14.0,
            invalid: false,
            right: 90.0 + if badge > 0.0 { badge + 8.0 } else { 0.0 },
            letters: Letters::Own,
        };
        view.field.paint_in(p, field, 11.0, &theme, look, Hit::PageField(id));
        if badge > 0.0 {
            let place = Rect::new(field.right() - 96.0 - badge, field.y + 4.0, badge, 22.0);
            p.rounded(place, 2.0, theme.color("badge.background"));
            p.text(Rect { x: place.x + 4.0, ..place }, "Recording Keys", Ink::new(11.0, theme.color("badge.foreground")));
        }
        let button = |at: usize| Rect::new(field.right() - 88.0 + at as f32 * 26.0, field.y + 4.0, 22.0, 22.0);
        self.paint_page_toggle(p, button(0), "record-keys", &self.hint("Record Keys", "keybindings.editor.recordSearchKeys"), recording, Hit::Page(id, RECORD));
        self.paint_page_toggle(p, button(1), "sort-precedence", &self.hint("Sort by Precedence (Highest first)", "keybindings.editor.toggleSortByPrecedence"), view.by_weight, Hit::Page(id, SORT));
        let clear = self.hint("Clear Keybindings Search Input", "keybindings.editor.clearSearchResults");
        if view.field.is_empty() {
            p.icon(button(2), codicon("clear-all"), 16.0, theme.color("disabledForeground"));
        } else {
            self.paint_action(p, button(2), "clear-all", theme.color("foreground"), &clear, Hit::Page(id, CLEAR));
        }
        // The columns share the width as a table of VS Code does: by weight, at least 120 each, and
        // the last one takes what is left.
        let whole = (body.right() - left).max(520.0);
        let mut widths = [40.0, (whole * 0.3).round(), (whole * 0.2).round(), (whole * 0.35).round(), 0.0];
        widths[4] = whole - widths.iter().sum::<f32>();
        let mut missing = (120.0 - widths[4]).max(0.0);
        widths[4] += missing;
        for at in [3, 2, 1] {
            let less = missing.min((widths[at] - 120.0).max(0.0));
            widths[at] -= less;
            missing -= less;
        }
        let mut starts = [left; 5];
        for at in 1..5 {
            starts[at] = starts[at - 1] + widths[at - 1];
        }
        let head = Rect::new(left, field.bottom() + 11.0, whole, 30.0);
        let ink = Ink::new(13.0, theme.color("foreground"));
        p.fill(head, theme.color("keybindingTable.headerBackground"));
        for (at, name) in ["Command", "Keybinding", "When", "Source"].into_iter().enumerate() {
            p.text_fit(Rect::new(starts[at + 1] + 10.0, head.y, widths[at + 1] - 10.0, head.h), name, ink);
        }
        let list = Rect::new(left, head.bottom() + 1.0, body.right() - left, (body.bottom() - head.bottom() - 1.0).max(0.0));
        view.list.row = Some(ROW);
        view.list.layout_rows(view.lines.iter().map(Line::height), list.h);
        let focused = matches!(self.focus, Focus::Keybindings | Focus::KeybindingsWhen);
        let over = list.contains(self.mouse.0, self.mouse.1);
        p.clipped(list, |p| {
            for index in view.list.visible() {
                let row = view.list.rect(list, index);
                let one = &view.lines[index];
                let (chosen, hovered) = (view.list.focus == Some(index), self.hovered(row));
                let back = if chosen {
                    Some(if self.focus == Focus::Keybindings { "list.activeSelectionBackground" } else { "list.inactiveSelectionBackground" })
                } else if hovered {
                    Some("list.hoverBackground")
                } else if index % 2 == 1 {
                    Some("keybindingTable.rowsBackground")
                } else {
                    None
                };
                if let Some(back) = back {
                    p.fill(row, theme.color(back));
                }
                let front = if chosen && self.focus == Focus::Keybindings {
                    theme.get("list.activeSelectionForeground")
                } else if chosen {
                    theme.get("list.inactiveSelectionForeground")
                } else if hovered {
                    theme.get("list.hoverForeground")
                } else {
                    None
                };
                let ink = ink.color(front.unwrap_or(ink.color));
                // Where a row is selected, what was found keeps its color.
                let bright = (!(chosen && self.focus == Focus::Keybindings)).then(|| theme.color("list.highlightForeground"));
                p.region(row, Hit::Page(id, ROWS + index), Pointer::Default);
                self.paint_shortcut(p, id, index, one, row, &starts, &widths, ink, bright);
                if chosen || hovered {
                    let (icon, tip) = if one.of.chord.is_empty() { ("add", "Add Keybinding") } else { ("edit", "Change Keybinding") };
                    let place = Rect::new(starts[0] + 20.0, row.y + ((row.h - 22.0) / 2.0).floor(), 22.0, 22.0);
                    self.paint_action(p, place, icon, ink.color, &self.hint(tip, "keybindings.editor.defineKeybinding"), Hit::Page(id, PENCILS + index));
                }
                if chosen && self.focus == Focus::Keybindings {
                    p.border(Rect { w: whole, ..row }, 0.0, p.hairline(), theme.get("list.focusAndSelectionOutline").unwrap_or(theme.color("list.focusOutline")));
                }
            }
            if over && let Some(line) = theme.get("tree.tableColumnsBorder") {
                for x in &starts[1..] {
                    p.fill(Rect::new(*x, list.y, 1.0, list.h), line);
                }
            }
        });
        let state = self.bar_state(list, &Area::Page(id));
        view.list.paint_scrollbar(p, list, &theme, state, Hit::Scrollbar(Area::Page(id)));
        let focus = self.focus == Focus::KeybindingsWhen && focused;
        if let Some(editing) = view.editing.as_mut().filter(|e| view.list.visible().contains(&e.index)) {
            let row = view.list.rect(list, editing.index);
            let place = Rect::new(starts[3], row.y + ((row.h - 24.0) / 2.0).floor(), widths[3], 24.0);
            p.fill(place, theme.color("editor.background"));
            let look = Look { placeholder: "", focused: focus, size: 13.0, invalid: false, right: 0.0, letters: Letters::System };
            editing.field.paint_in(p, place, 11.0, &theme, look, Hit::Page(id, WHEN));
            self.paint_names(p, id, editing, place);
        }
    }

    /// The names offered for a condition, below its field.
    fn paint_names(&self, p: &mut Painter<Hit>, id: GroupId, editing: &Condition, field: Rect) {
        if editing.names.is_empty() {
            return;
        }
        let theme = &self.theme;
        let font = crate::gfx::reading_font(13.0);
        let shown = editing.names.len().min(12);
        let first = (editing.focus + 1).saturating_sub(shown);
        let place = Rect::new(field.x + 11.0, field.bottom(), 300.0f32.min(p.size.0 - field.x - 12.0), shown as f32 * 20.0 + 2.0);
        p.lifted(place, 8.0);
        p.rounded(place, 8.0, theme.color("editorSuggestWidget.background"));
        p.border(place, 8.0, p.hairline(), theme.color("editorSuggestWidget.border"));
        for (at, name) in editing.names.iter().enumerate().skip(first).take(shown) {
            let row = Rect::new(place.x + 1.0, place.y + 1.0 + (at - first) as f32 * 20.0, place.w - 2.0, 20.0);
            let chosen = at == editing.focus;
            if chosen {
                p.rounded(row, 6.0, theme.color("editorSuggestWidget.selectedBackground"));
            }
            let color = if chosen { theme.get("editorSuggestWidget.selectedForeground") } else { None }.unwrap_or(theme.color("editorSuggestWidget.foreground"));
            p.region(row, Hit::Page(id, NAMES + at), Pointer::Hand);
            p.text_fit(row.inset(6.0, 0.0), name, Ink { font, color });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_shortcut(&self, p: &mut Painter<Hit>, id: GroupId, index: usize, line: &Line, row: Rect, starts: &[f32; 5], widths: &[f32; 5], ink: Ink, bright: Option<crate::gfx::Color>) {
        const TEXT: f32 = 18.2;
        let of = &line.of;
        let cell = |at: usize, y: f32, h: f32| Rect::new(starts[at] + 10.0, y, widths[at] - 10.0, h);
        let code = Ink { font: system_mono(11.7), color: ink.color }.fade(0.8);
        let middle = row.y + (row.h - TEXT) / 2.0;
        let name = if of.title.is_empty() { of.command.clone() } else { format!("{} ({})", of.title, of.command) };
        p.region_with(Rect { x: starts[1], w: widths[1], ..row }, Hit::Page(id, ROWS + index), Pointer::Default, Some(name));
        if of.title.is_empty() {
            marked_code(p, cell(1, middle, TEXT), &of.command, &line.in_command, code, bright);
        } else if row.h > ROW {
            let top = row.y + (row.h - 2.0 * TEXT) / 2.0;
            super::text_marked(p, cell(1, top, TEXT), &of.title, &line.in_title, ink, bright.unwrap_or(ink.color));
            marked_code(p, cell(1, top + TEXT, TEXT), &of.command, &line.in_command, code, bright);
        } else {
            super::text_marked(p, cell(1, middle, TEXT), &of.title, &line.in_title, ink, bright.unwrap_or(ink.color));
        }
        if !of.chord.is_empty() {
            let look = KeysLook { color: (self.hovered(row) || ink.color != self.theme.color("foreground")).then_some(ink.color), lit: &line.keys, ..KeysLook::default() };
            p.clipped(Rect { x: starts[2], w: widths[2], ..row }, |p| self.paint_keys_at(p, starts[2] + 10.0, row, &chord_label(&of.chord), &look));
        }
        if of.when.is_empty() {
            p.text(Rect { x: starts[3] + 14.0, ..cell(3, middle, TEXT) }, "-", ink);
        } else {
            p.region_with(Rect { x: starts[3], w: widths[3], ..row }, Hit::Page(id, ROWS + index), Pointer::Default, Some(of.when.clone()));
            marked_code(p, cell(3, middle, TEXT), &of.when, &line.in_when, code, bright);
        }
        let from = cell(4, middle, TEXT);
        if let Some(owner) = &of.owner {
            let link = ink.color(self.theme.color("textLink.foreground"));
            let width = p.text_fit(from, &owner.1, link);
            p.region_with(Rect { w: width, ..from }, Hit::Page(id, OWNERS + index), Pointer::Hand, Some(format!("Extension ({})", owner.1)));
        } else {
            super::text_marked(p, from, of.from(), &line.in_source, ink, bright.unwrap_or(ink.color));
        }
    }

    /// A button in the search box that stays pressed.
    fn paint_page_toggle(&self, p: &mut Painter<Hit>, place: Rect, icon: &str, tooltip: &str, on: bool, hit: Hit) {
        let theme = &self.theme;
        if on {
            p.rounded(place, 3.0, theme.color("inputOption.activeBackground"));
            p.border(place, 3.0, p.hairline(), theme.color("inputOption.activeBorder"));
        } else if self.hovered(place) {
            p.rounded(place, 3.0, theme.color("inputOption.hoverBackground"));
        }
        p.icon(place, codicon(icon), 16.0, theme.color(if on { "inputOption.activeForeground" } else { "foreground" }));
        p.region_with(place, hit, Pointer::Hand, Some(tooltip.to_string()));
    }

    /// The box that asks for new keys, in the middle of the page.
    pub fn paint_recording(&mut self, p: &mut Painter<Hit>) {
        let Some(recording) = &self.recording else { return };
        let theme = self.theme.clone();
        let page = self.groups.iter().find(|g| g.id == recording.group).map_or(p.bounds(), |g| Rect { y: g.rect.y + 35.0, h: g.rect.h - 35.0, ..g.rect });
        p.region(p.bounds(), Hit::Behind, Pointer::Default);
        let place = Rect::new(
            (page.x + 27.0 + ((page.w - 400.0) / 2.0).round()).clamp(0.0, (p.size.0 - 422.0).max(0.0)),
            (page.y + 11.0 + ((page.h - 110.0) / 2.0).round()).clamp(0.0, (p.size.1 - 132.0).max(0.0)),
            422.0,
            132.0,
        );
        p.lifted(place, 8.0);
        p.rounded(place, 8.0, theme.color("editorWidget.background"));
        p.border(place, 8.0, p.hairline(), theme.get("editorWidget.border").unwrap_or(theme.color("widget.border")));
        p.region(place, Hit::Nothing, Pointer::Default);
        let ink = Ink::new(13.0, theme.color("editorWidget.foreground"));
        let line = |y: f32, h: f32| Rect::new(place.x + 11.0, place.y + y, 400.0, h);
        p.text_center(line(11.0, 18.2), "Press desired key combination and then press ENTER.", ink);
        let field = line(39.2, 30.0);
        p.rounded(field, 4.0, theme.color("input.background"));
        p.border(field, 4.0, p.hairline(), theme.color("focusBorder"));
        p.text_center(field, &chord_code(&recording.strokes), Ink::new(14.0, theme.color("input.foreground")));
        if recording.strokes.is_empty() {
            let caret = Rect::new(field.x + field.w / 2.0, field.y + 6.0, 1.0, 18.0);
            return p.fill(caret, theme.color("editorCursor.foreground"));
        }
        // The keys, with a word between the two of a chord.
        let labels: Vec<String> = recording.strokes.iter().map(Stroke::label).collect();
        let between = if labels.len() > 1 { p.measure("chord to", ink.font) + 8.0 } else { 0.0 };
        let mut x = field.x + (400.0 - labels.iter().map(|l| keys_width(p, l)).sum::<f32>() - between) / 2.0;
        let row = line(79.2, 18.0);
        for (at, label) in labels.iter().enumerate() {
            if at > 0 {
                p.text(Rect { x: x + 4.0, ..row }, "chord to", ink);
                x += between;
            }
            self.paint_keys_at(p, x, row, label, &KeysLook::default());
            x += keys_width(p, label);
        }
        let note = match self.taken(&recording.strokes) {
            0 => return,
            1 => "1 existing command has this keybinding".to_string(),
            n => format!("{n} existing commands have this keybinding"),
        };
        let row = line(107.2, 18.2);
        let width = p.measure(&note, ink.font);
        let text = Rect { x: row.x + (row.w - width) / 2.0, w: width, ..row };
        p.text(text, &note, ink);
        p.fill(Rect::new(text.x, text.bottom() - 2.0, width, 1.0), ink.color);
        p.region(text, Hit::RecordingTaken, Pointer::Hand);
    }
}

/// Text in the system's typewriter font, with some of its letters bold and in another color.
fn marked_code(p: &mut Painter<Hit>, rect: Rect, text: &str, marks: &[usize], ink: Ink, bright: Option<crate::gfx::Color>) {
    let shown = p.shorten(text, ink.font, rect.w).into_owned();
    let lit = Ink { color: bright.unwrap_or(ink.color), ..ink.weight(700) };
    let mut x = rect.x;
    let letters: Vec<char> = shown.chars().collect();
    let mut at = 0;
    while at < letters.len() {
        let on = marks.binary_search(&at).is_ok();
        let end = (at..letters.len()).find(|i| marks.binary_search(i).is_ok() != on).unwrap_or(letters.len());
        let run: String = letters[at..end].iter().collect();
        x += p.text(Rect { x, ..rect }, &run, if on { lit } else { ink });
        at = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(app: &App, text: &str) -> Vec<Line> {
        app.shortcut_lines(text, false)
    }

    #[test]
    fn shortcuts_are_found_as_vscode_finds_them() {
        let app = crate::workbench::tests::app();
        let all = lines(&app, "");
        assert!(all.len() > 500);
        // Those with keys first, then by name.
        let bare = all.iter().position(|l| l.of.chord.is_empty()).unwrap();
        assert!(all[bare..].iter().all(|l| l.of.chord.is_empty()));
        let named: Vec<&str> = all[..bare].iter().map(|l| l.of.title.as_str()).take_while(|t| !t.is_empty()).collect();
        assert!(named.windows(2).all(|w| alphabetical(w[0], w[1]) != Ordering::Greater));

        let copy = lines(&app, "copy line");
        let down = copy.iter().find(|l| l.of.command == "editor.action.copyLinesDownAction").unwrap();
        assert_eq!((down.in_title.len(), down.height()), (9, 40.0));
        assert!(lines(&app, "@command:editor.action.copyLinesDownAction").iter().all(|l| l.of.command == "editor.action.copyLinesDownAction" && l.height() == ROW));
        assert!(lines(&app, "@source:user").is_empty());
        assert!(lines(&app, "no such words").is_empty());
    }

    #[test]
    fn keys_are_searched_for_by_themselves() {
        let app = crate::workbench::tests::app();
        let keys = |text: &str| -> BTreeSet<String> { lines(&app, text).iter().map(|l| chord_label(&l.of.chord)).collect() };
        assert_eq!(keys("\"ctrl+k ctrl+s\""), BTreeSet::from(["Ctrl+K Ctrl+S".to_string()]));
        assert_eq!(keys("\"Control+P\""), BTreeSet::from(["Ctrl+P".to_string()]));
        assert_eq!(keys("@keybinding:ctrl+p"), BTreeSet::from(["Ctrl+P".to_string()]));
        let chord = |text: &str| parse_chord(text).unwrap();
        assert_eq!(keys_found(&chord("ctrl+shift+p"), "shift p", &["shift", "p"], false), Some(vec![1, 2]));
        assert_eq!(keys_found(&chord("ctrl+shift+p"), "shift p", &["shift", "p"], true), None);
        assert_eq!(keys_found(&chord("ctrl+k ctrl+s"), "ctrl s", &["ctrl", "s"], false), Some(vec![0, 2, 3]));
        assert_eq!(keys_found(&chord("ctrl+up"), "uparr", &["uparr"], false), Some(vec![1]));
        assert_eq!(keys_found(&chord("ctrl+up"), "alt", &["alt"], false), None);
    }

    #[test]
    fn what_is_changed_is_written_down() {
        let mut app = crate::workbench::tests::app();
        let _ = std::fs::create_dir_all(crate::paths::keybindings_file().parent().unwrap());
        app.open_keybindings("@command:workbench.action.quickOpen");
        let chosen = app.shortcuts(false).into_iter().find(|s| s.command == "workbench.action.quickOpen" && chord_label(&s.chord) == "Ctrl+P").unwrap();
        app.bind(&chosen, &parse_chord("ctrl+alt+j").unwrap(), &chosen.when, false);
        let own = |app: &App| -> Vec<String> { app.shortcuts(false).iter().filter(|s| s.source == Source::User).map(|s| format!("{} {} [{}]", s.command, chord_label(&s.chord), s.when)).collect() };
        assert_eq!(own(&app), ["workbench.action.quickOpen Ctrl+Alt+J []"]);
        assert!(!app.shortcuts(false).iter().any(|s| s.command == "workbench.action.quickOpen" && chord_label(&s.chord) == "Ctrl+P"));
        // Changing it once more leaves one entry for it.
        let mine = app.shortcuts(false).into_iter().find(|s| s.source == Source::User).unwrap();
        app.bind(&mine, &parse_chord("ctrl+alt+k").unwrap(), "editorFocus", false);
        assert_eq!(own(&app), ["workbench.action.quickOpen Ctrl+Alt+K [editorFocus]"]);
        assert_eq!(App::user_shortcuts().len(), 2);
        app.write_shortcuts(&[]);
        assert!(own(&app).is_empty());
    }
}
