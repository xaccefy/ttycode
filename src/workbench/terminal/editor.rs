//! Terminals as tabs among the editors, moving them there and back, and starting one anew.

use super::{Launch, Spot, Terminal};
use crate::workbench::groups::{Content, GroupId, TabId};
use crate::workbench::panel::PanelView;
use crate::workbench::quick::Action;
use crate::gfx::{Painter, Rect};
use crate::workbench::{App, Focus, Hit, documents::Show};

/// Parts of a notice that comes in several pieces: its name, title and text.
#[derive(Default, Clone)]
pub struct Notice {
    name: String,
    title: String,
    body: String,
    buttons: String,
}

impl App {
    /// The tab a terminal is in.
    fn tab_of_terminal(&self, id: u32) -> Option<(GroupId, usize, TabId)> {
        self.groups.iter().find_map(|g| g.tabs.iter().enumerate().find(|(_, t)| matches!(t.content, Content::Terminal(own) if own == id)).map(|(at, t)| (g.id, at, t.id)))
    }

    pub fn show_terminal_tab(&mut self, id: u32, focus: bool) {
        let Some((group, at, _)) = self.tab_of_terminal(id) else { return };
        if let Some(group) = self.group_by_id(group) {
            group.activate(at);
        }
        self.activate_group(group);
        if focus {
            self.focus_editor();
        }
    }

    /// Makes a tab for a terminal that has no place yet.
    pub fn open_terminal_tab(&mut self, id: u32, show: Show) {
        self.open_content(Content::Terminal(id), &Show { preview: false, ..show });
        self.terminals.activate(id);
        self.focus = Focus::Terminal;
    }

    pub fn new_terminal_tab(&mut self, beside: bool) {
        if let Some(id) = self.new_terminal(Launch::default(), Spot::Editor) {
            self.open_terminal_tab(id, Show { beside, ..Show::default() });
        }
    }

    /// Paints a terminal as the content of a tab.
    pub fn paint_terminal_tab(&mut self, p: &mut Painter<Hit>, id: u32, body: Rect) {
        self.paint_terminal(p, id, body, false);
        if self.terminals.find.open && self.terminals.active == Some(id) {
            self.paint_terminal_find(p, body);
        }
    }

    /// The button went down on a terminal, which has the keyboard from then on.
    pub fn press_terminal(&mut self, id: u32) {
        if self.terminals.in_editor(id)
            && let Some((group, ..)) = self.tab_of_terminal(id)
        {
            self.activate_group(group);
        }
        self.activate_terminal(id);
        self.focus = Focus::Terminal;
    }

    /// Goes on with the bar below a terminal that is wider than its place.
    pub fn drag_terminal_sideways(&mut self, id: u32, by: f32) {
        if let Some(terminal) = self.terminals.get_mut(id) {
            let shown = f32::from(terminal.size.columns) * terminal.cell.0 / (terminal.place.w + terminal.sideways).max(1.0);
            terminal.sideways = (terminal.sideways + by * shown.max(1.0)).max(0.0);
        }
    }

    /// Takes a terminal out of the panel and makes a tab of it.
    pub fn move_to_editor(&mut self, id: u32, show: Show) {
        let Some(group) = self.terminals.group_of(id) else { return };
        let listed = self.terminals.listed();
        let at = listed.iter().position(|i| *i == id).unwrap_or(0);
        self.terminals.groups[group].retain(|i| *i != id);
        self.terminals.groups.retain(|g| !g.is_empty());
        if self.terminals.shown == Some(id) {
            let left = self.terminals.listed();
            self.terminals.shown = left.get(at.min(left.len().saturating_sub(1))).copied();
        }
        self.terminals.tabs.forget(id);
        if self.terminals.groups.is_empty() && self.shows(PanelView::Terminal) {
            self.hide_terminal();
        }
        self.open_terminal_tab(id, show);
    }

    /// Takes the terminal of the active tab into the panel.
    pub fn move_to_panel(&mut self) {
        let Some(id) = self.terminals.active.filter(|id| self.terminals.in_editor(*id)) else { return };
        self.take_from_editors(id);
        self.terminals.activate(id);
        self.show_terminal(true);
    }

    /// Gives a terminal that is a tab among the editors a place in the panel.
    pub fn take_from_editors(&mut self, id: u32) {
        if !self.terminals.in_editor(id) {
            return;
        }
        self.terminals.groups.push(vec![id]);
        // What is in a group is not ended with its tab.
        if let Some((.., tab)) = self.tab_of_terminal(id) {
            self.close_tab_now(tab);
        }
    }

    /// Takes away the tab of a terminal that has ended.
    pub(super) fn close_terminal_tab(&mut self, id: u32) {
        if let Some((.., tab)) = self.tab_of_terminal(id) {
            self.close_tab_now(tab);
        }
    }

    /// Whether the tabs of terminals in which something runs may be closed; asks if not, and does
    /// `then` once that is settled.
    pub fn may_close_terminals(&mut self, tabs: &[TabId], then: Action) -> bool {
        if !matches!(self.config.str("terminal.integrated.confirmOnKill"), "editor" | "always") {
            return true;
        }
        let busy: Vec<u32> = tabs
            .iter()
            .filter_map(|id| self.tab_by_id(*id))
            .filter_map(|(g, i)| self.groups.iter().find(|x| x.id == g)?.tabs.get(i))
            .filter_map(|tab| if let Content::Terminal(id) = tab.content { Some(id) } else { None })
            .filter(|id| self.terminals.get(*id).is_some_and(Terminal::is_busy))
            .collect();
        let names: Vec<String> = busy.iter().filter_map(|id| Some(self.terminal_label(self.terminals.get(*id)?))).collect();
        let detail = match names.len() {
            0 => return true,
            1 => "Closing will terminate the running processes in the terminal.".to_string(),
            _ => format!("{}\n\nClosing will terminate the running processes in the terminals.", names.join("\n")),
        };
        self.ask("warning", "Do you want to terminate running processes?", &detail, vec![("Terminate", then), ("Cancel", std::rc::Rc::new(|app: &mut App| app.focus_editor()))]);
        false
    }

    /// Ends what runs in a terminal and starts the same again in its place.
    pub fn relaunch_terminal(&mut self, id: u32) {
        let Some(terminal) = self.terminals.get(id) else { return };
        let (again, folder) = (terminal.again.clone(), terminal.began.clone());
        let (name, sign, tint) = (terminal.name.clone(), terminal.sign, terminal.tint.clone());
        let launch = Launch { program: again.program, env: again.env, shell: again.shell, folder: Some(folder), name, sign, tint, ..Launch::default() };
        let placed = self.terminals.group_of(id).and_then(|g| Some((g, self.terminals.groups[g].iter().position(|i| *i == id)?)));
        let Some(new) = self.new_terminal(launch, Spot::Editor) else { return };
        match placed {
            Some((group, at)) => self.terminals.groups[group][at] = new,
            None => {
                if let Some((group, at, _)) = self.tab_of_terminal(id)
                    && let Some(tab) = self.group_by_id(group).and_then(|g| g.tabs.get_mut(at))
                {
                    tab.content = Content::Terminal(new);
                }
            }
        }
        self.terminals.all.retain(|t| t.id != id);
        self.terminals.activate(new);
    }

    /// A program wants to be heard, in the way kitty has for it.
    pub(super) fn terminal_notice(&mut self, id: u32, text: &str) {
        if !self.config.bool("terminal.integrated.enableNotifications") {
            return;
        }
        let (about, payload) = text.split_once(';').unwrap_or((text, ""));
        let of = |key: &str| about.split(':').filter_map(|p| p.split_once('=')).rfind(|(k, _)| *k == key).map(|(_, v)| v);
        let name: String = of("i").unwrap_or("").chars().filter(|c| c.is_ascii_alphanumeric() || "_-+.".contains(*c)).collect();
        let kind = of("p").filter(|p| !p.is_empty()).unwrap_or("title");
        if kind == "?" {
            let answer = format!("\x1b]99;{}p=?;a=report,focus:o=always,unfocused,invisible:p=title,body,buttons,?:u=0,1,2:w=1\x1b\\", if name.is_empty() { String::new() } else { format!("i={name}:") });
            if let Some(terminal) = self.terminals.get(id) {
                terminal.write(answer);
            }
            return;
        }
        let payload = if of("e") == Some("1") {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD.decode(payload).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
        } else {
            payload.to_string()
        };
        let at = self.terminals.notices.iter().position(|n| n.name == name).unwrap_or_else(|| {
            self.terminals.notices.push(Notice { name: name.clone(), ..Notice::default() });
            self.terminals.notices.len() - 1
        });
        let notice = &mut self.terminals.notices[at];
        match kind {
            "title" => notice.title += &payload,
            "body" => notice.body += &payload,
            "buttons" => notice.buttons += &payload,
            _ => return,
        }
        if of("d") == Some("0") {
            return;
        }
        let notice = self.terminals.notices.remove(at);
        let seen = self.window_focused;
        if of("o") == Some("unfocused") && seen || of("o") == Some("invisible") && (seen || self.terminals.shown == Some(id)) {
            return;
        }
        let message = match (notice.title.trim(), notice.body.trim()) {
            ("", "") => return,
            (title, "") => title.to_string(),
            ("", body) => body.to_string(),
            (title, body) => format!("{title}: {body}"),
        };
        let focus: Action = std::rc::Rc::new(move |app: &mut App| {
            app.activate_terminal(id);
            app.show_terminal(true);
        });
        let labels: Vec<&str> = notice.buttons.split('\u{2028}').filter(|b| !b.is_empty()).collect();
        let buttons = labels.into_iter().map(|label| (label, focus.clone())).collect();
        self.notify_from("Terminal", if of("u") == Some("2") { "warning" } else { "info" }, &message, buttons);
    }
}
