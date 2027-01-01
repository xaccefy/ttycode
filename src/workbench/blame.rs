//! Who wrote the line the cursor is in, for the status bar.

use std::path::PathBuf;

use super::App;
use crate::git::{self, Blamed};

/// Where every line of a file is from.
#[derive(Default)]
pub struct Blame {
    /// The file, and the commit it was read at.
    of: Option<(PathBuf, String)>,
    found: Blamed,
    reading: bool,
}

/// What the status bar says about a line.
pub struct Said {
    pub text: String,
    pub tooltip: String,
    /// The commit, unless the line is in none yet.
    pub commit: Option<String>,
}

impl App {
    fn blames(&self) -> bool {
        self.config.bool("git.enabled") && self.config.bool("git.blame.statusBarItem.enabled")
    }

    /// Reads where the lines of the active file are from, once for every commit.
    pub fn follow_blame(&mut self) {
        if !self.blames() || self.blame.reading {
            return;
        }
        let Some(path) = self.active_path() else { return };
        let Some(at) = self.scm.of(&path) else { return };
        let state = &self.scm.repositories[at].state;
        // Files that git does not know have no lines in a commit.
        if state.files.get(&path).is_some_and(|(group, _)| *group == git::Group::Untracked) {
            return;
        }
        let Some(head) = state.head.commit.clone() else { return };
        let wanted = Some((path.clone(), head));
        if self.blame.of == wanted {
            return;
        }
        let Some(git) = self.git(at) else { return };
        self.blame = Blame { of: wanted, found: Blamed::default(), reading: true };
        self.spawn(move || git.blame(&path), |app, found| {
            app.blame.found = found;
            app.blame.reading = false;
        });
    }

    /// What there is to say about the line of the cursor.
    pub fn blamed_here(&self) -> Option<Said> {
        if !self.blames() || self.blame.reading {
            return None;
        }
        let (view, document) = self.active()?;
        let (path, _) = self.blame.of.as_ref()?;
        if document.path() != Some(path) || self.blame.found.lines.is_empty() {
            return None;
        }
        let line = document.buffer.line_of(view.head());
        let hunks = document.known_changes();
        if hunks.iter().any(|h| h.new.contains(&line)) {
            return Some(Said { text: "Not Committed Yet".into(), tooltip: "Git Blame Information".into(), commit: None });
        }
        // The line it was before the changes above it.
        let moved = hunks.iter().take_while(|h| h.new.end <= line).last().map_or(0, |h| h.old.end as isize - h.new.end as isize);
        let line = usize::try_from(line as isize + moved).ok()?;
        let one = self.blame.found.commits.get(*self.blame.found.lines.get(line)? as usize)?;
        let now = (super::now_ms() / 1000) as i64;
        let value = |name: &str| match name {
            "authorName" => one.author.clone(),
            "authorEmail" => one.email.clone(),
            "authorDateAgo" => git::ago(one.time, now),
            "authorDate" => git::date(one.time),
            "subject" => one.subject.clone(),
            "hash" => one.id.clone(),
            "hashShort" => one.id.chars().take(7).collect(),
            _ => String::new(),
        };
        let mut text = String::new();
        let mut rest = self.config.str("git.blame.statusBarItem.template");
        while let Some(at) = rest.find("${") {
            text.push_str(&rest[..at]);
            let Some(end) = rest[at..].find('}') else { break };
            text.push_str(&value(&rest[at + 2..at + end]));
            rest = &rest[at + end + 1..];
        }
        text.push_str(rest);
        let tooltip = format!("{}, {} ({})\n\n{}\n\n{}", one.author, value("authorDateAgo"), value("authorDate"), one.subject, value("hashShort"));
        Some(Said { text, tooltip, commit: Some(one.id.clone()) })
    }

    /// Shows the commit that the line of the cursor is from.
    pub fn show_blamed(&mut self) {
        let Some(id) = self.blamed_here().and_then(|s| s.commit) else { return };
        let Some(at) = self.blame.of.as_ref().and_then(|(path, _)| self.scm.of(path)) else { return };
        let Some(git) = self.git(at) else { return };
        self.spawn(move || git.log(&[&id], 1, 0, None), move |app, found| {
            if let Some(commit) = found.first() {
                app.show_commit(at, commit);
            }
        });
    }
}
