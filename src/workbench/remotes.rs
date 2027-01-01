//! What git needs from the user while it talks to others, a name, a password or a yes, and
//! fetching from remotes from time to time.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::App;
use super::quick::{Action, Item};
use crate::git::Reply;

/// What is asked, by the words of git and ssh.
#[derive(Debug, PartialEq)]
enum Question {
    /// Which of them, and for which address.
    Login { what: String, host: String },
    /// For a key, if that is named.
    Passphrase(Option<String>),
    /// A host nobody has talked to yet, and its fingerprint.
    Trust { host: String, fingerprint: String },
    Other(String),
}

impl Question {
    fn read(text: &str) -> Question {
        let quoted = || Some(text.split('\'').nth(1)?.to_string());
        let after = |mark: &str| text.split_once(mark).and_then(|(_, rest)| rest.split_whitespace().next()).map(|w| w.trim_end_matches(['.', ':']).to_string());
        let lower = text.to_lowercase();
        if lower.starts_with("username for") || lower.starts_with("password for") {
            return Question::Login { what: text.split(' ').next().unwrap_or_default().to_string(), host: quoted().unwrap_or_default() };
        }
        if lower.contains("passphrase") {
            return Question::Passphrase(quoted());
        }
        if lower.contains("authenticity of host") {
            return Question::Trust { host: quoted().and_then(|h| h.split(' ').next().map(str::to_string)).unwrap_or_default(), fingerprint: after("fingerprint is ").unwrap_or_default() };
        }
        Question::Other(text.trim().to_string())
    }
}

/// When remotes were fetched from, and whether that was offered.
#[derive(Default)]
pub struct Fetching {
    last: Option<Instant>,
    offered: bool,
    /// Someone wanted a password: that would only go wrong again.
    refused: bool,
    running: usize,
}

impl App {
    /// Asks a question of git or ssh. The answer to one about a password is not shown.
    pub fn ask_for(&mut self, question: &str, reply: crate::ipc::Reply) {
        let reply = Rc::new(RefCell::new(Some(reply)));
        let answer = { let reply = reply.clone(); move |text: &str| if let Some(reply) = reply.borrow_mut().take() { reply.say(text) } };
        let refuse: Action = Rc::new(move |_| if let Some(reply) = reply.borrow_mut().take() { reply.refuse("cancelled") });
        let (secret, placeholder, says) = match Question::read(question) {
            Question::Trust { host, fingerprint } => {
                let items = ["yes", "no"].map(|word| { let answer = answer.clone(); Item::new(word, move |_: &mut App| answer(word)) }).into();
                self.pick("Are you sure you want to continue connecting?", items);
                if let Some(quick) = &mut self.quick {
                    quick.title = Some(format!("\"{host}\" has fingerprint \"{fingerprint}\""));
                    (quick.on_cancel, quick.stays) = (Some(refuse), true);
                }
                return;
            }
            Question::Login { what, host } => (what == "Password", what, format!("Git: {host}")),
            Question::Passphrase(key) => (true, "Passphrase".to_string(), key.map(|k| format!("SSH Key: {k}")).unwrap_or_default()),
            Question::Other(text) => (["password", "pin", "token"].iter().any(|w| text.to_lowercase().contains(w)), text, String::new()),
        };
        self.prompt_for(&placeholder, &says, "", |_, _| None, move |_, text| answer(text));
        if let Some(quick) = &mut self.quick {
            quick.field.secret = secret;
            (quick.on_cancel, quick.stays) = (Some(refuse), true);
        }
    }

    // Fetching.

    fn fetches(&self) -> bool {
        matches!(self.config.get("git.autofetch"), Value::Bool(true)) || self.config.str("git.autofetch") == "all"
    }

    /// Something was done with a remote for the first time: offers to look there now and then.
    pub fn offer_fetching(&mut self) {
        const KNOWN: &str = "git.autofetch.didInformUser";
        if std::mem::replace(&mut self.scm.fetching.offered, true) || self.store.get(KNOWN) == true {
            return;
        }
        if self.fetches() {
            return self.remember(KNOWN, json!(true));
        }
        let yes: Action = Rc::new(|app: &mut App| {
            app.write_setting("git.autofetch", json!(true));
            app.remember(KNOWN, json!(true));
        });
        let no: Action = Rc::new(|app: &mut App| app.remember(KNOWN, json!(true)));
        let message = "Would you like ttycode to [periodically run \"git fetch\"](https://go.microsoft.com/fwlink/?linkid=865294)?";
        self.notify_from("Git", "info", message, vec![("Yes", yes), ("No", no), ("Ask Me Later", Rc::new(|_: &mut App| {}))]);
    }

    /// Fetches from remotes when it is time for that and nothing else goes on.
    pub fn fetch_tick(&mut self) {
        if !self.fetches() {
            // Turned on again it starts anew.
            (self.scm.fetching.last, self.scm.fetching.refused) = (None, false);
            return;
        }
        let state = &self.scm.fetching;
        if state.refused || state.running > 0 || !self.window_focused || self.scm.repositories.is_empty() {
            return;
        }
        let period = Duration::from_secs(self.config.number("git.autofetchPeriod").max(1.0) as u64);
        if let Some(left) = state.last.and_then(|at| period.checked_sub(at.elapsed())).filter(|l| !l.is_zero()) {
            return self.wake_in(left);
        }
        if self.scm.repositories.iter().any(|r| !r.running.is_empty()) {
            return;
        }
        self.scm.fetching.last = Some(Instant::now());
        let all = self.config.str("git.autofetch") == "all";
        for at in 0..self.scm.repositories.len() {
            if self.scm.repositories[at].state.remotes.is_empty() {
                continue;
            }
            let mut args = vec!["fetch"];
            if all {
                args.push("--all");
            }
            if self.config.bool("git.pruneOnFetch") {
                args.push("--prune");
            }
            self.scm.fetching.running += 1;
            // Nobody waits for this, so nobody is asked anything.
            self.git_silently(at, "Fetch", args.into_iter().map(String::from).collect(), |app, reply: &Reply| {
                app.scm.fetching.running -= 1;
                app.scm.fetching.refused |= !reply.ok && ["Authentication failed", "could not read", "Permission denied"].iter().any(|t| reply.err.contains(t));
            });
        }
        self.wake_in(period);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions_are_told_apart() {
        let login = |what: &str, host: &str| Question::Login { what: what.into(), host: host.into() };
        assert_eq!(Question::read("Username for 'https://git.example.org': "), login("Username", "https://git.example.org"));
        assert_eq!(Question::read("Password for 'https://ann@git.example.org': "), login("Password", "https://ann@git.example.org"));
        assert_eq!(Question::read("Enter passphrase for key '/home/ann/.ssh/id_ed25519': "), Question::Passphrase(Some("/home/ann/.ssh/id_ed25519".into())));
        assert_eq!(Question::read("Enter passphrase: "), Question::Passphrase(None));
        let trust = "The authenticity of host 'git.example.org (192.0.2.1)' can't be established.\nED25519 key fingerprint is SHA256:abc.\nThis key is not known by any other names.\nAre you sure you want to continue connecting (yes/no/[fingerprint])? ";
        assert_eq!(Question::read(trust), Question::Trust { host: "git.example.org".into(), fingerprint: "SHA256:abc".into() });
        assert_eq!(Question::read("ann@git.example.org's password: "), Question::Other("ann@git.example.org's password:".into()));
    }
}
