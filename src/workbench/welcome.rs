//! The first start: offers to bring things over from other editors, and to set shortcuts free
//! that the terminal keeps for itself. Also asks for passwords on behalf of git and ssh.

use std::rc::Rc;

use super::App;
use super::quick::{Action, Item, Quick};
use crate::shortcuts::{Conflict, Terminal, words};

impl App {
    /// What happens once the first window ever is open.
    pub fn onboard(&mut self) {
        if self.files.is_remote() {
            return;
        }
        self.onboard = super::onboard::Onboard::first();
        if self.onboard.is_none() {
            self.offer_shortcuts();
        }
    }

    /// Mentions shortcuts the terminal takes, once.
    pub fn offer_shortcuts(&mut self) {
        let Some(terminal) = Terminal::here().filter(|_| !crate::shortcuts::decided() && self.store.get("shortcuts.offered").is_null()) else { return };
        self.spawn(move || terminal.conflicts(&crate::keys::Keymap::builtin()).map(|c| c.into_iter().filter(|c| !c.freed).count()).unwrap_or(0), move |app, count| {
            app.remember("shortcuts.offered", serde_json::json!(true));
            if count > 0 {
                let choose: Action = Rc::new(|app: &mut App| app.pick_shortcuts());
                app.notify("info", &format!("{} takes {count} shortcuts that ttycode has a use for.", terminal.name()), vec![("Choose...", choose), ("Not Now", Rc::new(|_: &mut App| {}))]);
            }
        });
    }

    /// Lists every shortcut both want, to be given to one or the other.
    pub fn pick_shortcuts(&mut self) {
        let Some(terminal) = Terminal::here() else {
            return self.inform("This terminal has no known shortcuts that get in the way. Ghostty and kitty are supported.");
        };
        match terminal.conflicts(&self.keymap) {
            Err(error) => self.warn(&format!("The shortcuts of {} could not be read: {error}.", terminal.name())),
            Ok(conflicts) if conflicts.is_empty() => self.inform(&format!("{} and ttycode do not get in each other's way.", terminal.name())),
            Ok(conflicts) => self.show_shortcuts(terminal, conflicts, 0),
        }
    }

    fn show_shortcuts(&mut self, terminal: Terminal, conflicts: Vec<Conflict>, focus: usize) {
        let name = terminal.name();
        let titles: std::collections::HashMap<&str, &str> = super::commands::all().map(|c| (c.id, c.title)).collect();
        let shared = Rc::new(conflicts);
        let all_free = shared.iter().all(|c| c.freed);
        let mut items = Vec::new();
        let list = shared.clone();
        items.push(Item::new("Apply", move |app| app.apply_shortcuts(terminal, &list)).icon("check").describe(format!("write {name}'s configuration")));
        let list = shared.clone();
        items.push(
            Item::new(if all_free { format!("Leave all to {name}") } else { "Give all to ttycode".into() }, move |app| {
                let mut next = (*list).clone();
                next.iter_mut().for_each(|c| c.freed = !all_free);
                app.show_shortcuts(terminal, next, 1);
            })
            .icon("checklist"),
        );
        for (index, conflict) in shared.iter().enumerate() {
            let list = shared.clone();
            let keys = crate::keys::parse_chord(&conflict.chord).map(|c| crate::keys::chord_label(&c)).unwrap_or_else(|| conflict.chord.clone());
            let mine = titles.get(conflict.command.as_str()).map_or_else(|| words(&conflict.command), |t| t.to_string());
            let label = if conflict.freed { mine.clone() } else { format!("{name}: {}", conflict.doing) };
            let other = if conflict.freed { format!("instead of {name}: {}", conflict.doing) } else { format!("instead of {mine}") };
            let item = Item::new(label, move |app| {
                let mut next = (*list).clone();
                next[index].freed ^= true;
                app.show_shortcuts(terminal, next, index + 2);
            });
            let item = Item { keys: vec![keys], ..item.describe(other).icon(if conflict.freed { "pass-filled" } else { "circle-large" }) };
            items.push(if index == 0 { item.heading("shortcuts both want") } else { item });
        }
        let mut quick = Quick::pick(&format!("Enter gives a shortcut to ttycode or leaves it to {name}"), items);
        quick.list.focus = Some(focus);
        quick.list.reveal = true;
        self.open_quick(quick);
    }

    fn apply_shortcuts(&mut self, terminal: Terminal, conflicts: &[Conflict]) {
        match terminal.apply(conflicts) {
            Ok(file) => {
                let count = conflicts.iter().filter(|c| c.freed).count();
                let place = crate::paths::tildify(&file);
                if terminal.reload() {
                    self.inform(&format!("{count} shortcuts reach ttycode now. They are listed in {place}."));
                } else {
                    self.inform(&format!("{count} shortcuts were freed in {place}: {}.", terminal.reload_hint()));
                }
            }
            Err(error) => self.error(&format!("The configuration of {} could not be written: {error}", terminal.name())),
        }
    }
}
