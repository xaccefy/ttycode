//! Keyboard shortcuts: which keys run which command, and when.

pub mod when;

use std::fmt::Write;

use serde_json::Value;

use crate::term::input::{Key, KeyEvent, Mods};
use when::{Context, When};

/// One key press with what is held down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Stroke {
    pub mods: Mods,
    pub key: Key,
}

impl Stroke {
    pub fn from_event(event: &KeyEvent) -> Stroke {
        let mut stroke = Stroke { mods: event.mods, key: event.key };
        // Terminals tell `?` where a keybinding says `shift+/`.
        if let Key::Char(c) = stroke.key {
            if let Some(base) = unshifted(c) {
                stroke.key = Key::Char(base);
                stroke.mods.shift = true;
            } else if c.is_uppercase() {
                stroke.key = Key::Char(c.to_lowercase().next().unwrap_or(c));
                stroke.mods.shift = true;
            }
        }
        stroke
    }

    /// Reads `ctrl+shift+p`.
    pub fn parse(text: &str) -> Option<Stroke> {
        let mut mods = Mods::NONE;
        let mut rest = text.trim();
        loop {
            // The key itself may be a plus sign.
            let Some((head, tail)) = rest.split_once('+').filter(|(head, tail)| !head.is_empty() && !tail.is_empty()) else { break };
            match head.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => mods.ctrl = true,
                "shift" => mods.shift = true,
                "alt" | "option" => mods.alt = true,
                "meta" | "cmd" | "win" | "super" | "command" => mods.meta = true,
                _ => return None,
            }
            rest = tail;
        }
        let lower = rest.to_ascii_lowercase();
        let key = match lower.as_str() {
            "enter" | "numpadenter" | "[enter]" => Key::Enter,
            "tab" | "[tab]" => Key::Tab,
            "backspace" | "[backspace]" => Key::Backspace,
            "escape" | "esc" | "[escape]" => Key::Escape,
            "delete" | "del" | "[delete]" => Key::Delete,
            "insert" | "[insert]" => Key::Insert,
            "up" | "[arrowup]" => Key::Up,
            "down" | "[arrowdown]" => Key::Down,
            "left" | "[arrowleft]" => Key::Left,
            "right" | "[arrowright]" => Key::Right,
            "home" | "[home]" => Key::Home,
            "end" | "[end]" => Key::End,
            "pageup" | "[pageup]" => Key::PageUp,
            "pagedown" | "[pagedown]" => Key::PageDown,
            "space" | "[space]" => Key::Char(' '),
            "contextmenu" => Key::Menu,
            "numpad_add" => Key::Char('+'),
            "numpad_subtract" => Key::Char('-'),
            "numpad_multiply" => Key::Char('*'),
            "numpad_divide" => Key::Char('/'),
            "numpad_decimal" => Key::Char('.'),
            "[backquote]" | "oem_3" => Key::Char('`'),
            "[minus]" | "oem_minus" => Key::Char('-'),
            "[equal]" | "oem_plus" => Key::Char('='),
            "[bracketleft]" | "oem_4" => Key::Char('['),
            "[bracketright]" | "oem_6" => Key::Char(']'),
            "[backslash]" | "oem_5" => Key::Char('\\'),
            "[semicolon]" | "oem_1" => Key::Char(';'),
            "[quote]" | "oem_7" => Key::Char('\''),
            "[comma]" | "oem_comma" => Key::Char(','),
            "[period]" | "oem_period" => Key::Char('.'),
            "[slash]" | "oem_2" => Key::Char('/'),
            name => {
                let name = name.strip_prefix("numpad").unwrap_or(name);
                if let Some(number) = name.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()).filter(|n| (1..=24).contains(n)) {
                    Key::F(number)
                } else if let Some(letter) = name.strip_prefix("[key").and_then(|n| n.strip_suffix(']')) {
                    Key::Char(letter.chars().next()?)
                } else if let Some(digit) = name.strip_prefix("[digit").and_then(|n| n.strip_suffix(']')) {
                    Key::Char(digit.chars().next()?)
                } else {
                    let mut chars = name.chars();
                    let c = chars.next()?;
                    if chars.next().is_some() {
                        return None;
                    }
                    Key::Char(c)
                }
            }
        };
        let mut stroke = Stroke { mods, key };
        if let Key::Char(c) = key
            && let Some(base) = unshifted(c)
        {
            stroke.key = Key::Char(base);
            stroke.mods.shift = true;
        }
        Some(stroke)
    }

    /// As menus show it, such as `Ctrl+Shift+P`.
    pub fn label(&self) -> String {
        let mut out = String::new();
        let mac = cfg!(target_os = "macos");
        for (held, name, symbol) in [
            (self.mods.ctrl, "Ctrl+", "⌃"),
            (self.mods.shift, "Shift+", "⇧"),
            (self.mods.alt, "Alt+", "⌥"),
            (self.mods.meta, "Meta+", "⌘"),
        ] {
            if held {
                out.push_str(if mac { symbol } else { name });
            }
        }
        match self.key {
            Key::Char(' ') => out.push_str("Space"),
            Key::Char(c) => out.extend(c.to_uppercase()),
            Key::Enter => out.push_str("Enter"),
            Key::Tab => out.push_str("Tab"),
            Key::Backspace => out.push_str("Backspace"),
            Key::Escape => out.push_str("Escape"),
            Key::Delete => out.push_str("Delete"),
            Key::Insert => out.push_str("Insert"),
            Key::Up => out.push_str("UpArrow"),
            Key::Down => out.push_str("DownArrow"),
            Key::Left => out.push_str("LeftArrow"),
            Key::Right => out.push_str("RightArrow"),
            Key::Home => out.push_str("Home"),
            Key::End => out.push_str("End"),
            Key::PageUp => out.push_str("PageUp"),
            Key::PageDown => out.push_str("PageDown"),
            Key::F(n) => {
                let _ = write!(out, "F{n}");
            }
            Key::Menu => out.push_str("ContextMenu"),
            Key::Other => out.push_str("Unknown"),
        }
        out
    }

    /// The key alone, without what is held down.
    pub fn key_label(&self) -> String {
        Stroke { mods: Mods::NONE, key: self.key }.label()
    }

    /// In words, as it is read out.
    pub fn spoken(&self) -> String {
        let mut out = String::new();
        let (alt, meta) = if cfg!(target_os = "macos") { ("Option+", "Command+") } else { ("Alt+", "Super+") };
        for (held, name) in [(self.mods.ctrl, "Control+"), (self.mods.shift, "Shift+"), (self.mods.alt, alt), (self.mods.meta, meta)] {
            if held {
                out.push_str(name);
            }
        }
        out + &self.key_label()
    }

    /// As `keybindings.json` writes it.
    pub fn code(&self) -> String {
        KeyEvent { key: self.key, mods: self.mods, text: None }.to_string()
    }
}

/// The key that types `c` together with Shift on a US keyboard.
fn unshifted(c: char) -> Option<char> {
    Some(match c {
        '~' => '`',
        '!' => '1',
        '@' => '2',
        '#' => '3',
        '$' => '4',
        '%' => '5',
        '^' => '6',
        '&' => '7',
        '*' => '8',
        '(' => '9',
        ')' => '0',
        '_' => '-',
        '+' => '=',
        '{' => '[',
        '}' => ']',
        '|' => '\\',
        ':' => ';',
        '"' => '\'',
        '<' => ',',
        '>' => '.',
        '?' => '/',
        _ => return None,
    })
}

/// Keys pressed one after the other, such as `ctrl+k ctrl+s`.
pub fn parse_chord(text: &str) -> Option<Vec<Stroke>> {
    let strokes: Vec<Stroke> = text.split_whitespace().map(Stroke::parse).collect::<Option<_>>()?;
    (!strokes.is_empty()).then_some(strokes)
}

/// Keys as `keybindings.json` writes them.
pub fn chord_code(chord: &[Stroke]) -> String {
    chord.iter().map(Stroke::code).collect::<Vec<_>>().join(" ")
}

pub fn chord_label(chord: &[Stroke]) -> String {
    chord.iter().map(Stroke::label).collect::<Vec<_>>().join(" ")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Default,
    Ttycode,
    Extension,
    User,
}

#[derive(Debug, Clone)]
pub struct Binding {
    pub chord: Vec<Stroke>,
    pub command: String,
    pub args: Value,
    pub when: When,
    /// The condition as written.
    pub when_text: String,
    pub source: Source,
    /// The extension it came with: its id and its name.
    pub owner: Option<std::rc::Rc<(String, String)>>,
}

/// What a key press leads to.
#[derive(Debug, Clone, PartialEq)]
pub enum Resolved {
    Nothing,
    /// The keys so far begin a longer chord.
    More,
    Command { id: String, args: Value },
}

#[derive(Default)]
pub struct Keymap {
    /// Later ones win.
    pub bindings: Vec<Binding>,
}

impl Keymap {
    /// VS Code's own shortcuts, with those of the original on top.
    pub fn builtin() -> Keymap {
        let mut keymap = Keymap::default();
        for line in crate::assets::KEYMAP.lines() {
            let mut fields = line.split('\t');
            let (Some(key), Some(command)) = (fields.next(), fields.next()) else { continue };
            let when = fields.next().unwrap_or("");
            let args = fields.next().filter(|a| !a.is_empty()).and_then(|a| serde_json::from_str(a).ok()).unwrap_or(Value::Null);
            keymap.add(key, command, when, args, Source::Default);
        }
        for (key, command, when) in TTYCODE_BINDINGS {
            keymap.add(key, command, when, Value::Null, Source::Ttycode);
        }
        keymap
    }

    pub fn add(&mut self, key: &str, command: &str, when: &str, args: Value, source: Source) {
        let Some(chord) = parse_chord(key) else { return };
        self.bindings.push(Binding { chord, command: command.to_string(), args, when: When::parse(when), when_text: when.to_string(), source, owner: None });
    }

    /// Adds the entries of a `keybindings.json`; a command that starts with `-` takes a shortcut away.
    pub fn add_file(&mut self, value: &Value, source: Source) {
        for entry in value.as_array().into_iter().flatten() {
            let command = entry["command"].as_str().unwrap_or("");
            let key = entry["key"].as_str().unwrap_or("");
            let when = entry["when"].as_str().unwrap_or("");
            if let Some(removed) = command.strip_prefix('-') {
                let chord = parse_chord(key);
                self.bindings.retain(|b| {
                    let same = b.command == removed && (key.is_empty() || chord.as_ref() == Some(&b.chord)) && (when.is_empty() || when == b.when_text);
                    !same || b.source == Source::User
                });
            } else {
                self.add(key, command, when, entry["args"].clone(), source);
            }
        }
    }

    /// Finds what the keys pressed so far do in `context`.
    pub fn resolve(&self, pressed: &[Stroke], context: &dyn Context) -> Resolved {
        for binding in self.bindings.iter().rev() {
            if !binding.chord.starts_with(pressed) || !binding.when.holds(context) {
                continue;
            }
            if binding.chord.len() > pressed.len() {
                return Resolved::More;
            }
            // An empty command turns the shortcut off.
            if binding.command.is_empty() {
                return Resolved::Nothing;
            }
            return Resolved::Command { id: binding.command.clone(), args: binding.args.clone() };
        }
        Resolved::Nothing
    }

    /// The shortcut to show next to a command: the one that counts most among those that could
    /// apply in `context`, or any at all.
    pub fn lookup(&self, command: &str, context: Option<&dyn Context>) -> Option<&Binding> {
        let of_command = || self.bindings.iter().rev().filter(|b| b.command == command);
        context.and_then(|context| of_command().find(|b| b.when.holds(context))).or_else(|| of_command().next())
    }

    pub fn label(&self, command: &str) -> Option<String> {
        self.lookup(command, None).map(|b| chord_label(&b.chord))
    }
}

/// `ctrl+q` quits, as in the original; `ctrl+c` explains how to leave where it would do nothing.
const TTYCODE_BINDINGS: &[(&str, &str, &str)] = &[
    ("ctrl+c", "ttycode.quitHint", "!textInputFocus && !terminalFocus && !listFocus && !inQuickOpen && !editorTextFocus && !webviewFindWidgetVisible"),
    ("ctrl+q", "ttycode.confirmQuit", ""),
    // The window of the original sees to these itself, without a command.
    ("ctrl+=", "workbench.action.zoomIn", ""),
    ("ctrl+-", "workbench.action.zoomOut", ""),
];

#[cfg(test)]
mod tests {
    use super::*;
    use when::Fixed;

    fn press(text: &str) -> Vec<Stroke> {
        parse_chord(text).unwrap()
    }

    #[test]
    fn keys_are_read_and_written_as_vscode_does() {
        assert_eq!(chord_label(&press("ctrl+k ctrl+s")), "Ctrl+K Ctrl+S");
        assert_eq!(chord_label(&press("shift+alt+f12")), "Shift+Alt+F12");
        assert_eq!(press("ctrl++"), press("ctrl+shift+="));
        assert_eq!(press("ctrl+[Backquote]"), press("ctrl+`"));
        assert_eq!(press("cmd+p")[0].mods.meta, true);
        assert_eq!(press("ctrl+shift+p")[0].code(), "ctrl+shift+p");
        assert!(parse_chord("ctrl+nothing").is_none());
    }

    #[test]
    fn every_default_shortcut_is_understood() {
        let keymap = Keymap::builtin();
        let lines = crate::assets::KEYMAP.lines().count();
        let read = keymap.bindings.iter().filter(|b| b.source == Source::Default).count();
        assert!(read * 100 >= lines * 99, "only {read} of {lines}");
    }

    #[test]
    fn the_context_decides_between_commands_on_one_key() {
        let keymap = Keymap::builtin();
        let run = |keys: &str, context: &[(&str, &str)]| keymap.resolve(&press(keys), &Fixed::new(context));
        let command = |id: &str| Resolved::Command { id: id.into(), args: Value::Null };
        let editor = [("textInputFocus", "true"), ("editorTextFocus", "true"), ("editorFocus", "true")];
        assert_eq!(run("ctrl+p", &editor), command("workbench.action.quickOpen"));
        assert_eq!(run("ctrl+shift+p", &editor), command("workbench.action.showCommands"));
        assert_eq!(run("down", &editor), command("cursorDown"));
        assert_eq!(run("down", &[("listFocus", "true")]), command("list.focusDown"));
        let suggesting = [("textInputFocus", "true"), ("suggestWidgetVisible", "true"), ("suggestWidgetMultipleSuggestions", "true")];
        assert_eq!(run("down", &suggesting), command("selectNextSuggestion"));
        assert_eq!(run("ctrl+k", &editor), Resolved::More);
        assert_eq!(run("ctrl+k ctrl+s", &editor), command("workbench.action.openGlobalKeybindings"));
        assert_eq!(run("ctrl+/", &editor), command("editor.action.commentLine"));
        assert_eq!(run("ctrl+q", &editor), command("ttycode.confirmQuit"));
        assert_eq!(run("x", &editor), Resolved::Nothing);
    }

    #[test]
    fn users_add_change_and_remove_shortcuts() {
        let mut keymap = Keymap::builtin();
        keymap.add_file(
            &serde_json::json!([
                {"key": "ctrl+p", "command": "my.command", "args": {"a": 1}},
                {"key": "ctrl+shift+p", "command": "-workbench.action.showCommands"},
                {"key": "f1", "command": ""},
            ]),
            Source::User,
        );
        let context = Fixed::new(&[]);
        assert_eq!(keymap.resolve(&press("ctrl+p"), &context), Resolved::Command { id: "my.command".into(), args: serde_json::json!({"a": 1}) });
        assert_ne!(
            keymap.resolve(&press("ctrl+shift+p"), &context),
            Resolved::Command { id: "workbench.action.showCommands".into(), args: Value::Null }
        );
        assert_eq!(keymap.resolve(&press("f1"), &context), Resolved::Nothing);
    }

    #[test]
    fn shifted_characters_match_the_key_they_are_on() {
        let event = KeyEvent { key: Key::Char('?'), mods: Mods { ctrl: true, ..Mods::NONE }, text: None };
        assert_eq!(Stroke::from_event(&event), press("ctrl+shift+/")[0]);
    }
}
