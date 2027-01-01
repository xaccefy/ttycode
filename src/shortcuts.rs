//! Shortcuts the terminal keeps for itself, so that they never reach the editor. They can be set
//! free: one file of ours goes into the terminal's configuration, and one line that includes it.
//! Files and decisions are those of the original.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use crate::keys::{Keymap, Stroke};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Terminal {
    Ghostty,
    Kitty,
}

/// A shortcut both want.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// As the editor writes it: `ctrl+shift+t`.
    pub chord: String,
    /// As the terminal writes it.
    pub trigger: String,
    /// What the terminal does with it, or did before it was set free.
    pub action: Option<String>,
    pub doing: String,
    /// The command it is for the editor.
    pub command: String,
    pub freed: bool,
}

/// `new_tab` and `workbench.action.closeWindow` in words.
pub fn words(id: &str) -> String {
    let mut segments: Vec<&str> = id.split('.').collect();
    let mut tail = segments.pop().unwrap_or(id).to_string();
    if tail.len() <= 6 && segments.len() > 1 {
        tail = format!("{} {tail}", segments.pop().unwrap_or_default());
    }
    let mut out = String::new();
    let mut last = ' ';
    for c in tail.replace('_', " ").chars() {
        if c.is_uppercase() && (last.is_lowercase() || last.is_ascii_digit()) {
            out.push(' ');
        }
        out.extend(c.to_lowercase());
        last = c;
    }
    out.trim().to_string()
}

/// Brings a chord into the order `ctrl+shift+alt+cmd+key`.
fn canonical(chord: &str) -> Option<String> {
    let mut parts: Vec<String> = chord.to_lowercase().split('+').map(|p| p.trim().to_string()).collect();
    let key = parts.pop().filter(|k| !k.is_empty())?;
    let order = ["ctrl", "shift", "alt", "cmd"];
    let mods: BTreeSet<usize> = parts.iter().filter_map(|p| order.iter().position(|o| o == p)).collect();
    if mods.len() != parts.len() {
        return None;
    }
    Some(mods.into_iter().map(|m| order[m].to_string()).chain([key]).collect::<Vec<_>>().join("+"))
}

impl Terminal {
    pub fn detect(env: &dyn Fn(&str) -> Option<String>) -> Option<Terminal> {
        // Tern says it is kitty, for programs that look for its graphics.
        if env("TERN_PANE").is_some() {
            None
        } else if env("TERM_PROGRAM").as_deref() == Some("ghostty") || env("GHOSTTY_RESOURCES_DIR").is_some() {
            Some(Terminal::Ghostty)
        } else if env("TERM").as_deref() == Some("xterm-kitty") || env("KITTY_WINDOW_ID").is_some() || env("KITTY_PID").is_some() {
            Some(Terminal::Kitty)
        } else {
            None
        }
    }

    pub fn here() -> Option<Terminal> {
        Self::detect(&|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
    }

    pub fn name(self) -> &'static str {
        match self {
            Terminal::Ghostty => "Ghostty",
            Terminal::Kitty => "kitty",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Terminal::Ghostty => "ghostty",
            Terminal::Kitty => "kitty",
        }
    }

    pub fn config_dir(self) -> PathBuf {
        let home = crate::paths::home();
        let (dirs, file) = match self {
            Terminal::Ghostty => (vec![crate::paths::config_home().join("ghostty"), home.join("Library/Application Support/com.mitchellh.ghostty")], "config"),
            Terminal::Kitty => {
                let own = std::env::var_os("KITTY_CONFIG_DIRECTORY").map(PathBuf::from).filter(|p| p.is_absolute());
                (own.into_iter().chain([crate::paths::config_home().join("kitty"), home.join("Library/Preferences/kitty")]).collect(), "kitty.conf")
            }
        };
        dirs.iter().find(|d| d.join(file).is_file()).unwrap_or(&dirs[0]).clone()
    }

    /// The configuration of the terminal, our file, and the line that includes it.
    fn files(self, dir: &Path) -> (PathBuf, PathBuf, &'static str) {
        match self {
            Terminal::Ghostty => (dir.join("config"), dir.join("ttycode/keybinds.ghostty"), "config-file = ?ttycode/keybinds.ghostty"),
            Terminal::Kitty => (dir.join("kitty.conf"), dir.join("ttycode/keybinds.kitty.conf"), "include ttycode/keybinds.kitty.conf"),
        }
    }

    fn from_trigger(self, trigger: &str) -> Option<String> {
        let part = |part: &str| -> Option<String> {
            Some(match part {
                "super" | "command" => "cmd".into(),
                "opt" | "option" => "alt".into(),
                "control" => "ctrl".into(),
                "page_up" => "pageup".into(),
                "page_down" => "pagedown".into(),
                "grave_accent" => "`".into(),
                "copy" | "paste" | "plus" | "insert" | "menu" | "print_screen" => return None,
                _ if part.starts_with("kp_") => return None,
                _ => part.strip_prefix("arrow_").or_else(|| part.strip_prefix("digit_")).unwrap_or(part).to_string(),
            })
        };
        canonical(&trigger.split('+').map(part).collect::<Option<Vec<_>>>()?.join("+"))
    }

    /// Shortcuts the terminal has at the moment: trigger, what it does, and how that is called.
    fn bindings(self) -> Result<Vec<(String, String)>, String> {
        let run = |program: &str, args: &[&str]| -> Result<String, String> {
            let output = Command::new(program).args(args).output().map_err(|_| format!("the {program} cli is not on PATH, so its {} cannot be read", if self == Terminal::Kitty { "keymap" } else { "keybinds" }))?;
            if !output.status.success() {
                return Err(format!("{program} could not list its shortcuts: {}", String::from_utf8_lossy(&output.stderr).trim()));
            }
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        };
        match self {
            Terminal::Ghostty => Ok(parse_ghostty(&run("ghostty", &["+list-keybinds"])?)),
            Terminal::Kitty => {
                let text = run("kitty", &["+runpy", KITTY_DUMP])?;
                let list: Vec<(String, String)> = serde_json::from_str(&text).map_err(|e| e.to_string())?;
                Ok(list)
            }
        }
    }

    /// Whether an action is of no concern to the editor: it does nothing where the editor shows,
    /// or lets the key through.
    fn is_harmless(self, action: &str) -> bool {
        let name = action.split([' ', ':']).next().unwrap_or(action);
        match self {
            Terminal::Ghostty => {
                matches!(name, "unbind" | "ignore" | "text" | "csi" | "esc" | "end_search" | "navigate_search" | "jump_to_prompt" | "scroll_to_prompt" | "search_selection" | "adjust_selection" | "scroll_to_selection")
                    || name.starts_with("copy_to_clipboard")
                    || name.starts_with("paste_from")
            }
            Terminal::Kitty => name == "copy_or_noop" || name.starts_with("scroll_"),
        }
    }

    /// Triggers our file has set free, with what they did before where that is known.
    fn freed(self, dir: &Path) -> BTreeSet<String> {
        let (_, file, _) = self.files(dir);
        let text = std::fs::read_to_string(file).unwrap_or_default();
        text.lines()
            .filter_map(|line| match self {
                Terminal::Ghostty => {
                    let (trigger, action) = line.strip_prefix("keybind = ")?.rsplit_once('=')?;
                    (action == "unbind").then(|| trigger.to_string())
                }
                Terminal::Kitty => {
                    let mut words = line.strip_prefix("map ")?.split_whitespace();
                    let trigger = words.next()?.to_string();
                    words.next().is_none_or(|a| a == "copy_or_noop").then_some(trigger)
                }
            })
            .collect()
    }

    /// Every shortcut the terminal takes that the editor has a use for.
    pub fn conflicts(self, keymap: &Keymap) -> Result<Vec<Conflict>, String> {
        let past = decisions();
        Ok(self.compare(self.bindings()?, &self.freed(&self.config_dir()), keymap, &|chord| past["choices"][chord]["action"].as_str().map(str::to_string)))
    }

    fn compare(self, bindings: Vec<(String, String)>, freed: &BTreeSet<String>, keymap: &Keymap, past: &dyn Fn(&str) -> Option<String>) -> Vec<Conflict> {
        let mut found: BTreeMap<String, Conflict> = BTreeMap::new();
        let known: Vec<(String, Option<String>)> = bindings.into_iter().filter(|(t, _)| !freed.contains(t)).map(|(t, a)| (t, Some(a))).chain(freed.iter().map(|t| (t.clone(), None))).collect();
        for (trigger, action) in known {
            if action.as_ref().is_some_and(|a| self.is_harmless(a)) {
                continue;
            }
            let Some(chord) = self.from_trigger(&trigger) else { continue };
            let Some(stroke) = Stroke::parse(&chord) else { continue };
            // What it does without a condition says best what it is for.
            let mine = |b: &&crate::keys::Binding| b.chord.first() == Some(&stroke) && !b.command.is_empty();
            let command = keymap.bindings.iter().rev().filter(mine).find(|b| b.chord.len() == 1 && b.when_text.is_empty()).or_else(|| keymap.bindings.iter().rev().find(mine));
            let Some(command) = command.map(|b| b.command.clone()) else { continue };
            let is_freed = action.is_none();
            let action = action.or_else(|| past(&chord));
            let doing = action.as_deref().map_or_else(
                || "what it ran before".to_string(),
                |a| {
                    let mut parts = a.split([' ', ':']);
                    let name = parts.next().unwrap_or(a);
                    words(&if name == "kitten" { format!("kitten {}", parts.next().unwrap_or_default()) } else { name.to_string() })
                },
            );
            found.entry(chord.clone()).or_insert(Conflict { chord, trigger, action, doing, command, freed: is_freed });
        }
        found.into_values().collect()
    }

    /// Writes our file for the shortcuts to be free, and the line that includes it; without any,
    /// both go. Says which file it was.
    pub fn apply(self, conflicts: &[Conflict]) -> std::io::Result<PathBuf> {
        let dir = self.config_dir();
        let file = self.write(&dir, conflicts)?;
        let choices: serde_json::Map<String, Value> = conflicts
            .iter()
            .map(|c| {
                let mut choice = json!({"choice": if c.freed { "terminal" } else { "keep" }});
                if let Some(action) = &c.action {
                    choice["action"] = json!(action);
                }
                (c.chord.clone(), choice)
            })
            .collect();
        let text = serde_json::to_string_pretty(&json!({"version": 1, "terminal": self.id(), "choices": choices})).unwrap_or_default() + "\n";
        crate::paths::write_atomic(&decisions_file(), text.as_bytes())?;
        Ok(file)
    }

    fn write(self, dir: &Path, conflicts: &[Conflict]) -> std::io::Result<PathBuf> {
        let (config, file, include) = self.files(dir);
        let freed: Vec<&Conflict> = conflicts.iter().filter(|c| c.freed).collect();
        if freed.is_empty() {
            self.remove(dir)?;
            return Ok(file);
        }
        let mut text = format!("# written by ttycode --shortcut-setup — frees the chords the editor needs from {}\n", self.id());
        for conflict in freed {
            let shared = conflict.action.as_deref().is_some_and(|a| a.starts_with("copy_to_clipboard"));
            text.push_str(&match self {
                Terminal::Ghostty => format!("keybind = {}=unbind\n", conflict.trigger),
                // kitty can copy when it has a selection of its own, and pass the key on otherwise.
                Terminal::Kitty if shared => format!("map {} copy_or_noop\n", conflict.trigger),
                Terminal::Kitty => format!("map {}\n", conflict.trigger),
            });
        }
        crate::paths::write_atomic(&file, text.as_bytes())?;
        let mut own = std::fs::read_to_string(&config).unwrap_or_default();
        if !own.lines().any(|l| l.trim() == include) {
            if !own.is_empty() && !own.ends_with('\n') {
                own.push('\n');
            }
            own.push_str(include);
            own.push('\n');
            write_through(&config, &own)?;
        }
        Ok(file)
    }

    /// Takes back all that was written. Says whether there was anything.
    pub fn undo(self) -> std::io::Result<bool> {
        let _ = std::fs::remove_file(decisions_file());
        self.remove(&self.config_dir())
    }

    fn remove(self, dir: &Path) -> std::io::Result<bool> {
        let (config, file, include) = self.files(dir);
        let mut changed = std::fs::remove_file(&file).is_ok();
        let _ = file.parent().map(std::fs::remove_dir);
        if let Ok(own) = std::fs::read_to_string(&config)
            && own.lines().any(|l| l.trim() == include)
        {
            let rest: String = own.split_inclusive('\n').filter(|l| l.trim() != include).collect();
            write_through(&config, &rest)?;
            changed = true;
        }
        Ok(changed)
    }

    /// Tells the terminal this runs in to read its configuration again.
    pub fn reload(self) -> bool {
        let mut pid = std::process::id() as i32;
        for _ in 0..16 {
            let Ok(output) = Command::new("ps").args(["-o", "ppid=", "-p", &pid.to_string()]).output() else { return false };
            let Ok(parent) = String::from_utf8_lossy(&output.stdout).trim().parse::<i32>() else { return false };
            if parent <= 1 {
                return false;
            }
            let name = crate::term::pty::process_name(parent).unwrap_or_default().to_lowercase();
            if name.trim_start_matches('.').starts_with(self.id()) {
                let signal = if self == Terminal::Kitty { libc::SIGUSR1 } else { libc::SIGUSR2 };
                // SAFETY: sends a signal the terminal documents for this.
                return unsafe { libc::kill(parent, signal) } == 0;
            }
            pid = parent;
        }
        false
    }

    pub fn reload_hint(self) -> &'static str {
        match self {
            Terminal::Ghostty if cfg!(target_os = "macos") => "reload ghostty (cmd+shift+,) or restart it for this to take effect",
            Terminal::Ghostty => "reload ghostty (ctrl+shift+,) or restart it for this to take effect",
            Terminal::Kitty => "reload kitty (ctrl+shift+f5) or restart it for this to take effect",
        }
    }
}

/// Writes a file that may be a link into someone's collection of dotfiles, which stays one.
fn write_through(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(path, text)
}

fn parse_ghostty(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix("keybind")?.trim_start().strip_prefix('=')?.trim();
            // The key itself can be `=`.
            let split = rest.char_indices().skip(1).find(|(at, c)| *c == '=' && !rest[..*at].ends_with('+')).map(|(at, _)| at)?;
            let (mut trigger, action) = (&rest[..split], &rest[split + 1..]);
            while let Some((prefix, tail)) = trigger.split_once(':').filter(|(p, _)| matches!(*p, "global" | "all" | "unconsumed" | "performable" | "physical")) {
                // Keys that are only taken when there is something to do reach the editor.
                if matches!(prefix, "unconsumed" | "performable") {
                    return None;
                }
                trigger = tail;
            }
            Some((trigger.to_string(), action.to_string()))
        })
        .collect()
}

/// Has kitty itself say what its shortcuts are, defaults and all.
const KITTY_DUMP: &str = r#"
def main():
    import json
    from kitty.config import load_config
    from kitty.constants import defconf
    from kitty.fast_data_types import SingleKey
    from kitty.types import human_repr_of_single_key

    def spell(k):
        name = human_repr_of_single_key(SingleKey(mods=k.mods, is_native=k.is_native, key=k.key), 0)
        return name[:-1] + 'plus' if name.endswith('++') or name == '+' else name

    opts = load_config(defconf)
    out = []
    for key, defs in opts.keyboard_modes[""].keymap.items():
        last = list(defs)[-1]
        if last.definition:
            out.append([spell(key), 'key sequence' if last.is_sequence else last.definition])
    print(json.dumps(out))
main()
"#;

fn decisions_file() -> PathBuf {
    crate::paths::data_dir().join("shortcuts.json")
}

pub fn decisions() -> Value {
    std::fs::read_to_string(decisions_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn decided() -> bool {
    decisions_file().is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_put_in_words() {
        assert_eq!(words("new_tab"), "new tab");
        assert_eq!(words("workbench.action.closeWindow"), "close window");
        assert_eq!(words("editor.action.x"), "action x");
    }

    #[test]
    fn shortcuts_are_spelled_for_each_side() {
        let g = Terminal::Ghostty;
        assert_eq!(g.from_trigger("shift+ctrl+arrow_left").as_deref(), Some("ctrl+shift+left"));
        assert_eq!(g.from_trigger("super+digit_1").as_deref(), Some("cmd+1"));
        assert_eq!(Terminal::Kitty.from_trigger("ctrl+shift+page_up").as_deref(), Some("ctrl+shift+pageup"));
        assert_eq!(Terminal::Kitty.from_trigger("ctrl+kp_add"), None);
    }

    #[test]
    fn what_both_want_is_found() {
        let list = parse_ghostty("keybind = ctrl+shift+t=new_tab\nkeybind = performable:ctrl+c=copy_to_clipboard\nkeybind = ctrl+==increase_font_size:1\nkeybind = ctrl+shift+f13=quit\nkeybind = ctrl+shift+p=text:x\n");
        assert_eq!(list[1], ("ctrl+=".to_string(), "increase_font_size:1".to_string()));
        let found = Terminal::Ghostty.compare(list, &BTreeSet::from(["ctrl+shift+n".to_string()]), &Keymap::builtin(), &|_| None);
        let chords: Vec<(&str, &str, bool)> = found.iter().map(|c| (c.chord.as_str(), c.doing.as_str(), c.freed)).collect();
        assert!(chords.contains(&("ctrl+shift+t", "new tab", false)), "{chords:?}");
        assert!(chords.contains(&("ctrl+=", "increase font size", false)));
        assert!(!chords.iter().any(|(c, ..)| *c == "ctrl+c" || *c == "ctrl+shift+p" || *c == "ctrl+shift+f13"), "{chords:?}");
        assert_eq!(found.iter().find(|c| c.chord == "ctrl+shift+t").unwrap().command, "workbench.action.reopenClosedEditor");
    }

    #[test]
    fn the_terminal_s_own_configuration_only_gets_one_line() {
        let dir = std::env::temp_dir().join(format!("ttycode-shortcuts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("kitty.conf"), "font_size 12").unwrap();
        let conflict = |trigger: &str, action: &str, freed| Conflict { chord: trigger.into(), trigger: trigger.into(), action: Some(action.into()), doing: String::new(), command: String::new(), freed };
        let list = [conflict("ctrl+shift+t", "new_tab", true), conflict("ctrl+shift+c", "copy_to_clipboard", true), conflict("ctrl+shift+n", "new_os_window", false)];
        for _ in 0..2 {
            Terminal::Kitty.write(&dir, &list).unwrap();
        }
        assert_eq!(std::fs::read_to_string(dir.join("kitty.conf")).unwrap(), "font_size 12\ninclude ttycode/keybinds.kitty.conf\n");
        let ours = std::fs::read_to_string(dir.join("ttycode/keybinds.kitty.conf")).unwrap();
        assert!(ours.contains("map ctrl+shift+t\n") && ours.contains("map ctrl+shift+c copy_or_noop\n") && !ours.contains("ctrl+shift+n"));
        assert_eq!(Terminal::Kitty.freed(&dir), BTreeSet::from(["ctrl+shift+t".to_string(), "ctrl+shift+c".to_string()]));
        assert!(Terminal::Kitty.remove(&dir).unwrap());
        assert_eq!(std::fs::read_to_string(dir.join("kitty.conf")).unwrap(), "font_size 12\n");
        assert!(!Terminal::Kitty.remove(&dir).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tern_is_not_taken_for_kitty() {
        let env = |pairs: &'static [(&'static str, &'static str)]| move |name: &str| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string());
        assert_eq!(Terminal::detect(&env(&[("TERM", "xterm-kitty"), ("TERN_PANE", "x")])), None);
        assert_eq!(Terminal::detect(&env(&[("TERM", "xterm-kitty")])), Some(Terminal::Kitty));
        assert_eq!(Terminal::detect(&env(&[("TERM_PROGRAM", "ghostty")])), Some(Terminal::Ghostty));
        assert_eq!(Terminal::detect(&env(&[("TERM", "foot")])), None);
    }
}
