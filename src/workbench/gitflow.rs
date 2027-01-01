//! What is done with git, and all that is asked on the way: committing, branches, remotes and
//! stashes. The questions are those of the original.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::json;

use super::editors::file_name;
use super::multidiff::Source;
use super::quick::{Action, Item, Quick, Remark};
use super::{App, now_ms};
use crate::editor::DocumentId;
use crate::git::{self, Git, Group, RefKind, Reply, Stash, Unfinished};

const LOG: &str = "Open Git Log";

/// How to commit, and which questions were answered already.
#[derive(Clone, Copy, Default)]
pub struct Commit {
    /// Everything that changed, not only what is staged.
    pub all: bool,
    pub amend: bool,
    pub signed: bool,
    pub empty: bool,
    /// Without running hooks.
    pub unverified: bool,
    /// Runs when it is done.
    pub then: Option<&'static str>,
    saved: bool,
    smart: bool,
    sure: bool,
    unprotected: bool,
}

/// How a push is made.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Push {
    pub force: bool,
    /// To a remote that is asked for.
    pub to: bool,
    /// Tags on what is pushed go along.
    pub follow_tags: bool,
    /// Nothing but tags.
    pub tags: bool,
    sure: bool,
}

fn cancel() -> (&'static str, Action) {
    ("Cancel", Rc::new(|_: &mut App| {}))
}

/// A name git takes for a branch: what it does not allow becomes `mark`.
pub fn branch_name(name: &str, mark: &str) -> String {
    static WRONG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\.|/\.|\.\.|~|\^|:|/$|\.lock$|\.lock/|\\|\*|\s|^\s*$|\.$|\[|\]$").expect("it is well formed"));
    let name = name.trim().trim_start_matches('-');
    if name.is_empty() { String::new() } else { WRONG.replace_all(name, regex::NoExpand(mark)).into_owned() }
}

fn tag_name(name: &str) -> String {
    static WRONG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\.|/\.|\.\.|~|\^|:|/$|\.lock$|\.lock/|\\|\*|\s|^\s*$|\.$").expect("it is well formed"));
    WRONG.replace_all(name, "-").into_owned()
}

/// What is said about a command that failed, and how.
#[derive(Debug, PartialEq)]
pub struct Trouble {
    pub severity: &'static str,
    pub message: String,
    /// In a dialog that has to be answered.
    pub modal: bool,
    /// The log can be looked at.
    pub log: bool,
    /// The changes should be looked at.
    pub changes: bool,
    pub learn: bool,
}

impl Trouble {
    pub fn of(reply: &Reply) -> Trouble {
        let (err, out) = (reply.err.as_str(), reply.text());
        let what = reply.asked.split(' ').find(|a| !a.starts_with('-') && !a.contains('=')).unwrap_or_default();
        let conflict = out.lines().any(|l| l.starts_with("CONFLICT "));
        let modal = |message: &str| Trouble { severity: "error", message: message.into(), modal: true, log: true, changes: false, learn: false };
        let mild = |severity, message: &str| Trouble { severity, modal: false, log: false, ..modal(message) };
        if what == "stash" && conflict {
            return Trouble { changes: true, ..mild("warning", "There are merge conflicts while applying the stash. Please resolve them before committing your changes.") };
        }
        if what == "cherry-pick" && err.contains("The previous cherry-pick is now empty") {
            return mild("info", "The changes are already present in the current branch.");
        }
        if what == "cherry-pick" && (conflict || err.contains("could not apply")) {
            return Trouble { changes: true, log: true, ..mild("warning", "There were merge conflicts while cherry picking the changes. Resolve the conflicts before committing them.") };
        }
        if conflict {
            return Trouble { changes: true, ..mild("warning", "There are merge conflicts. Please resolve them before committing your changes.") };
        }
        if err.contains("Aborting commit due to empty commit message") {
            return mild("info", "Commit operation was cancelled due to empty commit message.");
        }
        if ["Please tell me who you are", "empty ident name", "auto-detection is disabled"].iter().any(|t| err.contains(t)) {
            return Trouble { learn: true, ..modal("Make sure you configure your \"user.name\" and \"user.email\" in git.") };
        }
        if what == "push" && err.contains("failed to push some refs to") {
            if err.contains("(stale info)") || err.contains("(remote ref updated since checkout)") {
                return modal("Can't force push refs to remote. The tip of the remote-tracking branch has been updated since the last checkout. Try running \"Pull\" first to pull the latest changes from the remote branch first.");
            }
            return modal("Can't push refs to remote. Try running \"Pull\" first to integrate your changes.");
        }
        if let Some(rest) = err.split("Authentication failed").nth(1) {
            let place = rest.strip_prefix(" for '").and_then(|r| r.split('\'').next());
            return modal(&place.map_or("Failed to authenticate to git remote.".to_string(), |p| format!("Failed to authenticate to git remote:\n\n{p}")));
        }
        let dirty = ["commit your changes or stash them", "commit your changes before you can merge", "would be overwritten by", "you have unmerged files", "You have unstaged changes"];
        if matches!(what, "checkout" | "pull" | "merge" | "rebase") && dirty.iter().any(|t| err.contains(t)) && !err.contains("untracked working tree files") {
            return modal("Please clean your repository working tree before checkout.");
        }
        let text = if err.is_empty() { &out } else { err };
        let text = text.strip_prefix("error: ").map(String::from).unwrap_or_else(|| text.replacen("\nerror: ", "\n", 1));
        let mut lines = text.lines().filter(|l| !l.is_empty() && !l.starts_with("> husky"));
        let line = if out.is_empty() { lines.next() } else { lines.last() };
        modal(&line.map_or("Git error".to_string(), |l| format!("Git: {l}")))
    }
}

impl App {
    /// Tells that a git command failed.
    pub fn git_failed(&mut self, reply: &Reply) {
        let trouble = Trouble::of(reply);
        let mut offers: Vec<(&str, Action)> = Vec::new();
        if trouble.log {
            offers.push((LOG, Rc::new(|app: &mut App| app.show_output("Git"))));
        }
        if trouble.log && !reply.err.is_empty() {
            let text = format!("> git {}\n{}", reply.asked, reply.err);
            offers.push(("Show Command Output", Rc::new(move |app: &mut App| {
                let name = format!("git-error-{}", now_ms());
                let id = app.virtual_document(&name, Path::new(&name), &text);
                app.open_document(id, &super::documents::Show::default());
            })));
        }
        if trouble.changes {
            offers.push(("Show Changes", Rc::new(|app: &mut App| app.run("workbench.view.scm"))));
        }
        if trouble.learn {
            offers.push(("Learn More", Rc::new(|app: &mut App| app.follow("https://aka.ms/vscode-setup-git"))));
        }
        if trouble.modal {
            offers.push(cancel());
            self.ask(trouble.severity, &trouble.message, "", offers);
        } else {
            self.git_says(trouble.severity, &trouble.message, offers);
        }
    }

    fn git_says(&mut self, severity: &'static str, message: &str, offers: Vec<(&str, Action)>) {
        self.notify_from("Git", severity, message, offers);
    }

    /// Runs something once git was asked again and everything is up to date.
    fn after_git(&mut self, then: Action) {
        self.scm.after.push(then);
        self.refresh_git();
    }

    /// The files of a repository with changes that are not saved. With something staged only
    /// those that are staged count.
    fn unsaved_in(&self, at: usize, setting: &str) -> Vec<(DocumentId, PathBuf, bool)> {
        let repository = &self.scm.repositories[at];
        let how = self.config.str(setting);
        if how == "never" {
            return Vec::new();
        }
        let staged = |path: &Path| repository.state.changes.iter().any(|c| c.group == Group::Index && c.path == path);
        let any_staged = repository.state.count(Group::Index) > 0;
        self.documents
            .values()
            .filter(|d| d.is_dirty())
            .filter_map(|d| Some((d.id, d.path()?.to_path_buf())))
            .filter(|(_, path)| path.starts_with(&repository.root))
            .map(|(id, path)| { let staged = staged(&path); (id, path, staged) })
            .filter(|(_, _, staged)| *staged || how != "staged" && !any_staged)
            .collect()
    }

    // Committing.

    pub fn commit(&mut self, how: Commit) {
        let Some(at) = self.repository() else { return self.no_repository() };
        let mut how = how;
        let state = self.scm.repositories[at].state.clone();
        let mixed = self.config.str("git.untrackedChanges") == "mixed";
        let unstaged: Vec<Group> = state.changes.iter().map(|c| c.group).filter(|g| *g == Group::Working || mixed && *g == Group::Untracked).collect();
        let none_staged = state.count(Group::Index) == 0;
        let again = |next: Commit| -> Action { Rc::new(move |app: &mut App| app.commit(next)) };
        if how.empty && !how.sure && self.config.bool("git.confirmEmptyCommits") {
            let next = Commit { sure: true, ..how };
            let never: Action = Rc::new(move |app: &mut App| {
                app.write_setting("git.confirmEmptyCommits", json!(false));
                app.commit(next);
            });
            return self.ask("warning", "Are you sure you want to create an empty commit?", "", vec![("Yes", again(next)), ("Yes, Don't Show Again", never), cancel()]);
        }
        if !how.empty && !how.saved {
            let unsaved = self.unsaved_in(at, "git.promptToSaveFilesBeforeCommit");
            if !unsaved.is_empty() {
                let message = match unsaved.as_slice() {
                    [(_, one, _)] => format!("The following file has unsaved changes which won't be included in the commit if you proceed: {}.\n\nWould you like to save it before committing?", file_name(one)),
                    many => format!("There are {} unsaved files.\n\nWould you like to save them before committing?", many.len()),
                };
                let next = Commit { saved: true, ..how };
                let save: Action = Rc::new(move |app: &mut App| {
                    unsaved.iter().for_each(|(id, _, _)| app.save(*id, true));
                    // What was staged of them is staged as it is now.
                    let staged: Vec<String> = unsaved.iter().filter(|(_, _, staged)| *staged).map(|(_, path, _)| path.to_string_lossy().into_owned()).collect();
                    if let Some(git) = app.git(at).filter(|_| !staged.is_empty()) {
                        let mut args = vec!["add", "-A", "--"];
                        args.extend(staged.iter().map(String::as_str));
                        git.run(&args);
                    }
                    app.after_git(Rc::new(move |app: &mut App| app.commit(next)));
                });
                return self.ask("warning", &message, "", vec![("Save All & Commit Changes", save), ("Commit Changes", again(next)), cancel()]);
            }
        }
        if !how.empty {
            let mut smart = how.smart || self.config.bool("git.enableSmartCommit");
            if !unstaged.is_empty() && none_staged && !smart && !how.all && !how.amend {
                if !self.config.bool("git.suggestSmartCommit") {
                    return;
                }
                let next = Commit { smart: true, ..how };
                let always: Action = Rc::new(move |app: &mut App| {
                    app.write_setting("git.enableSmartCommit", json!(true));
                    app.commit(next);
                });
                let never: Action = Rc::new(|app: &mut App| app.write_setting("git.suggestSmartCommit", json!(false)));
                let message = "There are no staged changes to commit.\n\nWould you like to stage all your changes and commit them directly?";
                return self.ask("warning", message, "", vec![("Yes", again(next)), ("Always", always), ("Never", never), cancel()]);
            }
            smart &= !how.all;
            if smart {
                how.all = none_staged;
            }
        }
        let only_known = self.config.str("git.smartCommitChanges") == "tracked";
        let nothing = none_staged && (unstaged.is_empty() || !how.all || only_known && unstaged.iter().all(|g| *g == Group::Untracked));
        if nothing && !how.amend && !how.empty && !matches!(state.unfinished, Some(Unfinished::Merge | Unfinished::Rebase)) {
            let next = Commit { empty: true, sure: true, saved: true, ..how };
            return self.git_says("info", "There are no changes to commit.", vec![("Create Empty Commit", again(next))]);
        }
        if how.unverified && !self.config.bool("git.allowNoVerifyCommit") {
            return self.git_says("error", "Commits without verification are not allowed, please enable them with the \"git.allowNoVerifyCommit\" setting.", Vec::new());
        }
        if how.unverified && !how.sure && self.config.bool("git.confirmNoVerifyCommit") {
            let next = Commit { sure: true, ..how };
            let never: Action = Rc::new(move |app: &mut App| {
                app.write_setting("git.confirmNoVerifyCommit", json!(false));
                app.commit(next);
            });
            let message = "You are about to commit your changes without verification, this skips pre-commit hooks and can be undesirable.\n\nAre you sure to continue?";
            return self.ask("warning", message, "", vec![("OK", again(next)), ("OK, Don't Ask Again", never), cancel()]);
        }
        let message = self.scm.repositories[at].message.text().trim_end().to_string();
        if message.trim().is_empty() && !how.amend && !self.config.bool("git.useEditorAsCommitInput") {
            let branch = state.head.branch.clone();
            let hint = branch.map_or("Commit message".to_string(), |b| format!("Message (commit on \"{b}\")"));
            return self.prompt_for(&hint, "Please provide a commit message", "", |_, _| None, move |app, text| {
                if !text.trim().is_empty() {
                    app.commit_guarded(at, how, text.to_string());
                }
            });
        }
        self.commit_guarded(at, how, message);
    }

    /// Whether commits to a branch should rather go to a new one.
    fn is_protected(&self, branch: &str) -> bool {
        let patterns = self.config.get("git.branchProtection").as_array().cloned().unwrap_or_default();
        patterns.iter().filter_map(|p| p.as_str()).map(str::trim).filter(|p| !p.is_empty()).any(|p| p == branch || globset::Glob::new(p).is_ok_and(|g| g.compile_matcher().is_match(branch)))
    }

    fn commit_guarded(&mut self, at: usize, how: Commit, message: String) {
        let branch = self.scm.repositories[at].state.head.branch.clone().unwrap_or_default();
        let prompt = self.config.str("git.branchProtectionPrompt").to_string();
        if how.unprotected || prompt == "alwaysCommit" || !self.is_protected(&branch) {
            return self.commit_now(at, how, message);
        }
        let next = Commit { unprotected: true, ..how };
        let said = message.clone();
        let elsewhere: Action = Rc::new(move |app: &mut App| {
            let said = said.clone();
            app.ask_branch_name("", move |app, name| {
                let Some(git) = app.git(at) else { return };
                let reply = git.run(&["checkout", "-q", "-b", name, "--no-track"]);
                if !reply.ok {
                    return app.git_failed(&reply);
                }
                app.commit_now(at, next, said.clone());
            });
        });
        if prompt == "alwaysCommitToNewBranch" {
            return elsewhere(self);
        }
        let anyway: Action = Rc::new(move |app: &mut App| app.commit_now(at, next, message.clone()));
        self.ask("warning", "You are trying to commit to a protected branch. How would you like to proceed?", "", vec![("Commit to a New Branch", elsewhere), ("Commit Anyway", anyway), cancel()]);
    }

    fn commit_now(&mut self, at: usize, how: Commit, message: String) {
        let Some(repository) = self.scm.repositories.get(at) else { return };
        let root = repository.root.clone();
        let rebasing = repository.state.unfinished == Some(Unfinished::Rebase);
        let known = self.config.str("git.smartCommitChanges") == "tracked" || self.config.str("git.untrackedChanges") != "mixed";
        let on = |name: &str| self.config.bool(name);
        let mut args: Vec<&'static str> = Vec::new();
        if on("git.requireGitUserConfig") {
            args.extend(["-c", "user.useConfigOnly=true"]);
        }
        args.extend(["commit", "--quiet"]);
        let edited = message.trim().is_empty() && on("git.useEditorAsCommitInput");
        if !message.trim().is_empty() {
            args.extend(["--allow-empty-message", "--file", "-"]);
        } else if how.amend && !edited {
            args.push("--no-edit");
        }
        let extra = [
            (edited && on("git.verboseCommit"), "--verbose"),
            (how.amend, "--amend"),
            (how.signed || on("git.alwaysSignOff"), "--signoff"),
            (on("git.enableCommitSigning"), "-S"),
            (how.empty, "--allow-empty"),
            (how.unverified, "--no-verify"),
        ];
        args.extend(extra.into_iter().filter(|(on, _)| *on).map(|(_, arg)| arg));
        let after = how.then.or(match self.config.str("git.postCommitCommand") {
            "push" => Some("git.push"),
            "sync" => Some("git.sync"),
            _ => None,
        });
        self.git_work(
            at,
            "Commit",
            move |git| {
                if how.all {
                    let added = git.run(if known { &["add", "-u", "--", "."] } else { &["add", "-A", "--", "."] });
                    if !added.ok {
                        return added;
                    }
                }
                if rebasing {
                    return git.run(&["rebase", "--continue"]);
                }
                let input = (!message.trim().is_empty()).then_some(message.as_bytes());
                git.run_with(&args, input)
            },
            move |app, reply| {
                if !reply.ok {
                    return;
                }
                if let Some(repository) = app.scm.repositories.iter_mut().find(|r| r.root == root) {
                    let said = repository.message.text().to_string();
                    if !said.is_empty() {
                        repository.said.push(said);
                    }
                    repository.message.set("");
                }
                app.save_message(&root);
                if let Some(command) = after {
                    app.after_git(Rc::new(move |app: &mut App| app.run(command)));
                }
            },
        );
    }

    fn undo_commit(&mut self, sure: bool) {
        let Some(at) = self.repository() else { return self.no_repository() };
        let Some(git) = self.git(at) else { return };
        let Some(last) = git.log(&["HEAD"], 1, 0, None).pop() else { return self.git_says("warning", "Can't undo because HEAD doesn't point to any commit.", Vec::new()) };
        if last.parents.len() > 1 && !sure {
            let undo: Action = Rc::new(|app: &mut App| app.undo_commit(true));
            return self.ask("warning", "The last commit was a merge commit. Are you sure you want to undo it?", "", vec![("Undo merge commit", undo), cancel()]);
        }
        let message = last.message.clone();
        let first = last.parents.is_empty();
        self.git_work(
            at,
            "Reset",
            move |git| {
                if !first {
                    return git.run(&["reset", "HEAD~"]);
                }
                let gone = git.run(&["update-ref", "-d", "HEAD"]);
                if gone.ok { git.run(&["rm", "--cached", "-r", "-q", "--", "."]) } else { gone }
            },
            move |app, reply| {
                // What git says about unstaged files is not a failure.
                if (reply.ok || reply.code == 1) && let Some(repository) = app.scm.repositories.get_mut(at) {
                    repository.message.set(&message);
                }
            },
        );
    }

    // Branches and tags.

    /// Branches and tags to choose from. `others` leaves out the current branch and the one it follows.
    fn ref_items(&self, at: usize, kinds: &[RefKind], others: bool, act: impl Fn(&mut App, &git::Ref) + 'static) -> Vec<Item> {
        let Some(git) = self.git(at) else { return Vec::new() };
        let act = Rc::new(act);
        let now = (now_ms() / 1000) as i64;
        let head = &self.scm.repositories[at].state.head;
        let details = self.config.bool("git.showReferenceDetails");
        let letters = self.config.number("git.commitShortHashLength").clamp(4.0, 40.0) as usize;
        let refs = git.refs_by(self.config.str("git.branchSortOrder") != "alphabetically");
        let mut out = Vec::new();
        for kind in kinds {
            let mut heading = Some(match kind {
                RefKind::Branch => "branches",
                RefKind::Remote => "remote branches",
                RefKind::Tag => "tags",
            });
            for one in refs.iter().filter(|r| r.kind == *kind) {
                if others && (*kind == RefKind::Branch && head.branch.as_ref() == Some(&one.name) || *kind == RefKind::Remote && head.upstream.as_ref() == Some(&one.name)) {
                    continue;
                }
                let icon = match kind {
                    RefKind::Branch if self.is_protected(&one.name) => "lock",
                    RefKind::Branch => "git-branch",
                    RefKind::Remote => "cloud",
                    RefKind::Tag => "tag",
                };
                let short: String = one.commit.chars().take(letters).collect();
                let detailed = details && !one.parents.is_empty() && !one.author.is_empty() && !one.subject.is_empty();
                let track = one.track.filter(|_| details).map(|(behind, ahead)| format!("{behind}↓ {ahead}↑"));
                let when = detailed.then(|| git::ago(one.time, now));
                let mut beside: Vec<String> = track.into_iter().chain(when).collect();
                if beside.is_empty() {
                    beside.push(match kind {
                        RefKind::Branch => short.clone(),
                        RefKind::Remote => format!("Remote branch at {short}"),
                        RefKind::Tag => format!("Tag at {short}"),
                    });
                }
                let (act, again) = (act.clone(), one.clone());
                let mut item = Item::new(one.name.clone(), move |app| act(app, &again)).describe(beside.join(" • ")).icon(icon);
                if detailed {
                    item = item.detail(format!("{} • {short} • {}", one.author, one.subject));
                }
                if let Some(heading) = heading.take() {
                    item = item.heading(heading);
                }
                out.push(item);
            }
        }
        out
    }

    fn pick_ref(&mut self, placeholder: &str, kinds: &[RefKind], act: impl Fn(&mut App, usize, &git::Ref) + 'static) {
        let Some(at) = self.repository() else { return self.no_repository() };
        let items = self.ref_items(at, kinds, true, move |app, one| act(app, at, one));
        self.pick(placeholder, items);
    }

    pub fn checkout_picker(&mut self, detached: bool) {
        let Some(at) = self.repository() else { return self.no_repository() };
        let mut items = Vec::new();
        if !detached {
            items = vec![
                Item::new("Create new branch...", |app: &mut App| app.create_branch(None, true)).icon("plus"),
                Item::new("Create new branch from...", |app: &mut App| { let name = app.typed_quick.clone(); app.branch_from(&name) }).icon("plus"),
                Item::new("Checkout detached...", |app: &mut App| app.checkout_picker(true)).icon("debug-disconnect"),
            ];
            items.iter_mut().for_each(|i| i.always = true);
        }
        let kinds: &[RefKind] = if detached { &[RefKind::Branch, RefKind::Remote] } else { &[RefKind::Branch, RefKind::Remote, RefKind::Tag] };
        items.extend(self.ref_items(at, kinds, false, move |app, one| app.checkout(at, one, detached)));
        let mut quick = Quick::pick(if detached { "Select a branch to checkout in detached mode" } else { "Select a branch or tag to checkout" }, items);
        quick.offers_last = true;
        self.open_quick(quick);
    }

    pub fn checkout(&mut self, at: usize, one: &git::Ref, detached: bool) {
        let mut args: Vec<String> = vec!["checkout".into(), "-q".into()];
        let target = match one.kind {
            _ if detached => {
                args.push("--detach".into());
                one.commit.clone()
            }
            // A remote branch is checked out as the local one that follows it.
            RefKind::Remote => {
                let local = self.git(at).and_then(|g| g.refs().into_iter().find(|r| r.kind == RefKind::Branch && r.upstream == one.name));
                match local {
                    Some(local) => local.name,
                    None => {
                        args.push("--track".into());
                        one.name.clone()
                    }
                }
            }
            _ => one.name.clone(),
        };
        args.push(target);
        self.checkout_with(at, args, false);
    }

    pub fn checkout_with(&mut self, at: usize, args: Vec<String>, unstash: bool) {
        let Some(git) = self.git(at) else { return };
        let root = git.root.clone();
        self.scm.repositories[at].running.push("Checkout");
        let again = args.clone();
        self.spawn(
            move || git.run(&args.iter().map(String::as_str).collect::<Vec<_>>()),
            move |app, reply| {
                if let Some(repository) = app.scm.repositories.iter_mut().find(|r| r.root == root) {
                    repository.running.retain(|r| *r != "Checkout");
                }
                app.log_git("Checkout", &reply);
                if !reply.ok && ["commit your changes or stash them", "would be overwritten by"].iter().any(|t| reply.err.contains(t)) {
                    let go = |unstash: bool| -> Action {
                        let again = again.clone();
                        Rc::new(move |app: &mut App| {
                            let again = again.clone();
                            app.stash_away(at, true, false, false, Some(Rc::new(move |app: &mut App| app.checkout_with(at, again.clone(), unstash))));
                        })
                    };
                    let force: Action = {
                        let again = again.clone();
                        Rc::new(move |app: &mut App| {
                            let (changes, again) = (app.scm.repositories[at].state.changes.clone(), again.clone());
                            app.discard_then(at, changes, Some(Rc::new(move |app: &mut App| app.checkout_with(at, again.clone(), false))));
                        })
                    };
                    app.ask("warning", "Your local changes would be overwritten by checkout.", "", vec![("Stash & Checkout", go(false)), ("Migrate Changes", go(true)), ("Force Checkout", force), cancel()]);
                } else if !reply.ok {
                    app.git_failed(&reply);
                } else if unstash {
                    app.run("git.stashPopLatest");
                }
                app.refresh_git();
                app.look_for_changes();
                app.refresh_explorer();
            },
        );
    }

    /// Asks for the name of a branch, and makes something git takes of it.
    pub fn ask_branch_name(&mut self, value: &str, then: impl Fn(&mut App, &str) + 'static) {
        let known: Vec<String> = self.repository().and_then(|at| self.git(at)).map(|g| g.refs().into_iter().filter(|r| r.kind == RefKind::Branch).map(|r| r.name).collect()).unwrap_or_default();
        let mark = self.config.str("git.branchWhitespaceChar").to_string();
        let pattern = self.config.str("git.branchValidationRegex").to_string();
        let prefix = self.config.str("git.branchPrefix").to_string();
        let start = if value.is_empty() { prefix.clone() } else { value.to_string() };
        let same = mark.clone();
        let check = move |_: &App, text: &str| {
            let name = branch_name(text, &mark);
            if known.contains(&name) {
                return Some(Remark::Wrong(format!("Branch \"{name}\" already exists")));
            }
            if !Regex::new(&pattern).is_ok_and(|r| r.is_match(&name)) {
                return Some(Remark::Wrong(format!("Branch name needs to match regex: {pattern}")));
            }
            (name != text).then(|| Remark::Note(format!("The new branch will be \"{name}\"")))
        };
        self.prompt_for("Branch name", "Please provide a new branch name", &start, check, move |app, text| {
            let name = branch_name(text, &same);
            if !name.is_empty() {
                then(app, &name);
            }
        });
        if value.starts_with(&prefix) && let Some(quick) = &mut self.quick {
            quick.field.select(prefix.len()..start.len());
        }
    }

    /// Makes a branch and checks it out. What was typed to find one is its name if it is `typed`.
    pub fn create_branch(&mut self, from: Option<String>, typed: bool) {
        let Some(at) = self.repository() else { return self.no_repository() };
        let mark = self.config.str("git.branchWhitespaceChar").to_string();
        let name = if typed { branch_name(&self.typed_quick, &mark) } else { String::new() };
        let make = move |app: &mut App, name: &str| {
            let mut args: Vec<String> = ["checkout", "-q", "-b", name, "--no-track"].map(String::from).to_vec();
            args.push(from.clone().unwrap_or_else(|| "HEAD".into()));
            // There is nothing to start from before the first commit.
            if app.scm.repositories.get(at).is_some_and(|r| r.state.head.commit.is_none()) {
                args.truncate(4);
            }
            app.checkout_with(at, args, false);
        };
        if name.is_empty() { self.ask_branch_name("", make) } else { make(self, &name) }
    }

    fn branch_from(&mut self, name: &str) {
        let Some(at) = self.repository() else { return self.no_repository() };
        let letters = self.config.number("git.commitShortHashLength").clamp(4.0, 40.0) as usize;
        let head: String = self.scm.repositories[at].state.head.commit.clone().unwrap_or_default().chars().take(letters).collect();
        let name = name.to_string();
        let act = Rc::new(move |app: &mut App, from: String| {
            app.typed_quick.clone_from(&name);
            app.create_branch(Some(from), true);
        });
        let first = act.clone();
        let mut items = vec![Item { always: true, ..Item::new("HEAD", move |app| first(app, "HEAD".into())).describe(head) }];
        items.extend(self.ref_items(at, &[RefKind::Branch, RefKind::Remote, RefKind::Tag], false, move |app, one| act(app, one.name.clone())));
        self.pick("Select a ref to create the branch from", items);
    }

    fn delete_branch(&mut self, at: usize, name: &str, force: bool) {
        let again = name.to_string();
        let args = vec!["branch".to_string(), if force { "-D" } else { "-d" }.into(), name.into()];
        self.git_work(at, "DeleteBranch", move |git| git.run(&args.iter().map(String::as_str).collect::<Vec<_>>()), move |app, reply| {
            if !reply.ok && reply.err.contains("not fully merged") {
                app.dialog = None;
                let message = format!("The branch \"{again}\" is not fully merged. Delete anyway?");
                let force: Action = Rc::new(move |app: &mut App| app.delete_branch(at, &again, true));
                app.ask("warning", &message, "", vec![("Delete Branch", force), cancel()]);
            }
        });
    }

    pub fn create_tag(&mut self, at: Option<String>) {
        let Some(repository) = self.repository() else { return self.no_repository() };
        self.prompt_for("Tag name", "Please provide a tag name", "", |_, _| None, move |app, name| {
            if name.is_empty() {
                return;
            }
            let (name, at) = (tag_name(name), at.clone());
            app.prompt_for("Message", "Please provide a message to annotate the tag", "", |_, _| None, move |app, message| {
                let mut args: Vec<String> = vec!["tag".into()];
                if message.is_empty() { args.push(name.clone()) } else { args.extend(["-a".into(), name.clone(), "-m".into(), message.to_string()]) }
                args.extend(at.clone());
                app.git_run(repository, "Tag", args, |_, _| {});
            });
        });
    }

    fn delete_remote_tag(&mut self) {
        self.pick_remote("Select a remote to delete a tag from", ("error", "Your repository has no remotes configured to push to."), |app, at, remote| {
            let Some(git) = app.git(at) else { return };
            let remote = remote.to_string();
            let letters = app.config.number("git.commitShortHashLength").clamp(4.0, 40.0) as usize;
            app.spawn(
                { let remote = remote.clone(); move || git.run(&["ls-remote", "--tags", &remote]) },
                move |app, reply| {
                    if !reply.ok {
                        return app.git_failed(&reply);
                    }
                    let mut seen: Vec<String> = Vec::new();
                    let mut items = Vec::new();
                    for line in reply.text().lines() {
                        let Some((commit, name)) = line.split_once('\t') else { continue };
                        let name = name.trim_start_matches("refs/tags/").trim_end_matches("^{}").to_string();
                        if seen.contains(&name) {
                            continue;
                        }
                        seen.push(name.clone());
                        let short: String = commit.chars().take(letters).collect();
                        let args = vec!["push".to_string(), remote.clone(), "--delete".into(), name.clone()];
                        items.push(Item::new(name, move |app: &mut App| app.git_run(at, "Push", args.clone(), |_, _| {})).describe(format!("Remote tag at {short}")).icon("tag"));
                    }
                    if items.is_empty() {
                        items.push(Item::note(format!("Remote \"{remote}\" has no tags.")).icon("info"));
                    }
                    app.pick("Select a remote tag to delete", items);
                },
            );
        });
    }

    // Remotes.

    /// Chooses one of the remotes; if there is only one, that. `none` is said when there are none.
    fn pick_remote(&mut self, placeholder: &str, none: (&'static str, &str), act: impl Fn(&mut App, usize, &str) + 'static) {
        let Some(at) = self.repository() else { return self.no_repository() };
        let remotes = self.git(at).map(|g| g.remotes()).unwrap_or_default();
        let act = Rc::new(act);
        match remotes.as_slice() {
            [] => self.git_says(none.0, none.1, Vec::new()),
            [(one, _)] => act(self, at, one),
            many => {
                let items = many.iter().map(|(name, address)| { let (act, name) = (act.clone(), name.clone()); Item::new(name.clone(), move |app| act(app, at, &name)).describe(address.clone()) }).collect();
                self.pick(placeholder, items);
            }
        }
    }

    fn pick_target(&mut self, branch: &str, act: impl Fn(&mut App, &str) + 'static) {
        let Some(at) = self.repository() else { return self.no_repository() };
        let remotes = self.git(at).map(|g| g.remotes()).unwrap_or_default();
        let act = Rc::new(act);
        let mut items: Vec<Item> = remotes.into_iter().map(|(name, address)| { let (act, name) = (act.clone(), name.clone()); Item::new(name.clone(), move |app| act(app, &name)).describe(address) }).collect();
        let more = Item::new("Add a new remote...", move |app| { let act = act.clone(); app.add_remote(Some(Rc::new(move |app: &mut App, name: &str| act(app, name)))) });
        items.push(Item { always: true, ..more.icon("plus") });
        self.pick(&format!("Pick a remote to publish the branch \"{branch}\" to:"), items);
    }

    fn fetch(&mut self) {
        let Some(at) = self.repository() else { return self.no_repository() };
        let mut remotes = self.git(at).map(|g| g.remotes()).unwrap_or_default();
        if remotes.len() < 2 {
            return self.fetch_with(at, remotes.is_empty(), &[]);
        }
        // The one the branch follows comes first.
        let follows = self.scm.repositories[at].state.head.upstream.as_ref().and_then(|u| u.split_once('/')).map(|(r, _)| r.to_string());
        remotes.sort_by_key(|(name, _)| Some(name) != follows.as_ref());
        let mut items: Vec<Item> = remotes.into_iter().map(|(name, address)| Item::new(name.clone(), move |app: &mut App| app.fetch_with(at, false, &[&name])).describe(address).icon("cloud")).collect();
        items.push(Item::new("Fetch all remotes", move |app: &mut App| app.fetch_with(at, false, &["--all"])).icon("cloud-download").heading(""));
        self.pick("Select a remote to fetch", items);
    }

    fn fetch_with(&mut self, at: usize, none: bool, more: &[&str]) {
        if none {
            return self.git_says("warning", "This repository has no remotes configured to fetch from.", Vec::new());
        }
        let mut args = vec!["fetch".to_string()];
        args.extend(more.iter().map(|a| a.to_string()));
        if self.config.bool("git.pruneOnFetch") && !more.contains(&"--prune") {
            args.push("--prune".into());
        }
        self.git_run(at, "Fetch", args, |_, _| {});
    }

    /// The remote and the branch there that the current one follows.
    fn follows(&self, at: usize) -> Option<(String, String)> {
        let head = &self.scm.repositories[at].state.head;
        head.upstream.as_ref()?.split_once('/').map(|(r, b)| (r.to_string(), b.to_string()))
    }

    fn pull_args(&self, at: usize, rebase: bool, from: Option<(String, String)>) -> Vec<String> {
        let mut args = vec!["pull".to_string()];
        if self.config.bool("git.pullTags") {
            args.push("--tags".into());
        }
        let dirty = self.scm.repositories[at].state.count(Group::Working) > 0;
        if self.config.bool("git.autoStash") && dirty {
            args.push("--autostash".into());
        }
        if rebase {
            args.push("-r".into());
        }
        if let Some((remote, branch)) = from {
            args.extend([remote, branch]);
        }
        args
    }

    fn pull(&mut self, rebase: bool, from: Option<(String, String)>) {
        let Some(at) = self.repository() else { return self.no_repository() };
        if self.scm.repositories[at].state.remotes.is_empty() {
            return self.git_says("warning", "Your repository has no remotes configured to pull from.", Vec::new());
        }
        let from = from.or_else(|| self.follows(at));
        let args = self.pull_args(at, rebase, from);
        let first = self.config.bool("git.fetchOnPull");
        self.git_work(
            at,
            "Pull",
            move |git| {
                if first {
                    let fetched = git.run(&["fetch", "--all"]);
                    if !fetched.ok {
                        return fetched;
                    }
                }
                git.run(&args.iter().map(String::as_str).collect::<Vec<_>>())
            },
            |_, _| {},
        );
    }

    fn pull_from(&mut self) {
        self.pick_remote("Pick a remote to pull the branch from", ("warning", "Your repository has no remotes configured to pull from."), |app, at, remote| {
            let remote = remote.to_string();
            let prefix = format!("{remote}/");
            let from = prefix.clone();
            let mut items = app.ref_items(at, &[RefKind::Remote], false, move |app, one| {
                let branch = one.name.strip_prefix(&from).unwrap_or(&one.name).to_string();
                app.pull(false, Some((remote.clone(), branch)));
            });
            items.retain(|i| i.label.starts_with(&prefix));
            items.iter_mut().for_each(|i| i.heading = None);
            app.pick("Pick a branch to pull from", items);
        });
    }

    pub fn push(&mut self, how: Push) {
        let Some(at) = self.repository() else { return self.no_repository() };
        if self.scm.repositories[at].state.remotes.is_empty() {
            let add: Action = Rc::new(|app: &mut App| app.add_remote(None));
            return self.git_says("warning", "Your repository has no remotes configured to push to.", vec![("Add Remote", add)]);
        }
        let mut force: Vec<String> = Vec::new();
        if how.force {
            if !self.config.bool("git.allowForcePush") {
                return self.git_says("error", "Force push is not allowed, please enable it with the \"git.allowForcePush\" setting.", Vec::new());
            }
            if self.config.bool("git.confirmForcePush") && !how.sure {
                let next = Push { sure: true, ..how };
                let go: Action = Rc::new(move |app: &mut App| app.push(next));
                let never: Action = Rc::new(move |app: &mut App| {
                    app.write_setting("git.confirmForcePush", json!(false));
                    app.push(next);
                });
                let message = "You are about to force push your changes, this can be destructive and could inadvertently overwrite changes made by others.\n\nAre you sure to continue?";
                return self.ask("warning", message, "", vec![("OK", go), ("OK, Don't Ask Again", never), cancel()]);
            }
            match (self.config.bool("git.useForcePushWithLease"), self.config.bool("git.useForcePushIfIncludes")) {
                (true, true) => force.extend(["--force-with-lease".into(), "--force-if-includes".into()]),
                (true, false) => force.push("--force-with-lease".into()),
                _ => force.push("--force".into()),
            }
        }
        let with = |more: &[&str]| -> Vec<String> { std::iter::once("push".to_string()).chain(force.iter().cloned()).chain(more.iter().map(|a| a.to_string())).collect() };
        if how.follow_tags {
            return self.git_run(at, "Push", with(&["--follow-tags"]), App::pushed);
        }
        if how.tags {
            return self.git_run(at, "Push", with(&["--tags"]), App::pushed);
        }
        let Some(branch) = self.scm.repositories[at].state.head.branch.clone() else {
            return self.git_says("warning", "Please check out a branch to push to a remote.", Vec::new());
        };
        if how.to {
            let again = branch.clone();
            return self.pick_target(&branch, move |app, remote| {
                let mut args: Vec<String> = std::iter::once("push".to_string()).chain(force.iter().cloned()).collect();
                args.extend([remote.to_string(), again.clone()]);
                app.git_run(at, "Push", args, App::pushed);
            });
        }
        match self.follows(at) {
            Some((remote, there)) => self.git_run(at, "Push", with(&[&remote, &format!("{branch}:{there}")]), App::pushed),
            None if self.store.get("git.confirmBranchPublish") == false => self.publish(),
            None => {
                let message = format!("The branch \"{branch}\" has no remote branch. Would you like to publish this branch?");
                let go: Action = Rc::new(|app: &mut App| app.publish());
                let never: Action = Rc::new(|app: &mut App| {
                    app.remember("git.confirmBranchPublish", json!(false));
                    app.publish();
                });
                self.ask("warning", &message, "", vec![("OK", go), ("OK, Don't Ask Again", never), cancel()]);
            }
        }
    }

    fn pushed(app: &mut App, reply: &Reply) {
        if reply.ok && app.config.bool("git.showPushSuccessNotification") {
            app.git_says("info", "Successfully pushed.", Vec::new());
        }
    }

    pub fn publish(&mut self) {
        let Some(at) = self.repository() else { return self.no_repository() };
        let branch = self.scm.repositories[at].state.head.branch.clone().unwrap_or_default();
        let again = branch.clone();
        let publish = move |app: &mut App, remote: &str| app.git_run(at, "Push", vec!["push".into(), "-u".into(), remote.into(), again.clone()], App::pushed);
        match self.scm.repositories[at].state.remotes.as_slice() {
            // Somewhere to publish to is the first thing it needs.
            [] => self.add_remote(Some(Rc::new(publish))),
            [one] => { let one = one.clone(); publish(self, &one) }
            _ => self.pick_target(&branch, publish),
        }
    }

    fn sync(&mut self, rebase: bool, sure: bool) {
        let Some(at) = self.repository() else { return self.no_repository() };
        let Some((remote, branch)) = self.follows(at) else { return self.push(Push::default()) };
        if self.config.bool("git.confirmSync") && !sure {
            let go: Action = Rc::new(move |app: &mut App| app.sync(rebase, true));
            let never: Action = Rc::new(move |app: &mut App| {
                app.write_setting("git.confirmSync", json!(false));
                app.sync(rebase, true);
            });
            let message = format!("This action will pull and push commits from and to \"{remote}/{branch}\".");
            return self.ask("warning", &message, "", vec![("OK", go), ("OK, Don't Show Again", never), cancel()]);
        }
        let own = self.scm.repositories[at].state.head.branch.clone().unwrap_or_default();
        let pull = self.pull_args(at, rebase, Some((remote.clone(), branch.clone())));
        let (all, tags) = (self.config.bool("git.fetchOnPull"), self.config.bool("git.followTagsWhenSync"));
        self.git_work(
            at,
            "Sync",
            move |git| {
                if all {
                    let fetched = git.run(&["fetch", "--all"]);
                    if !fetched.ok {
                        return fetched;
                    }
                }
                let pulled = git.run(&pull.iter().map(String::as_str).collect::<Vec<_>>());
                let ahead = git.run(&["rev-list", "--count", "@{upstream}..HEAD"]).text().trim() != "0";
                if !pulled.ok || !ahead {
                    return pulled;
                }
                let target = format!("{own}:{branch}");
                let mut args = vec!["push"];
                if tags {
                    args.push("--follow-tags");
                }
                args.extend([remote.as_str(), &target]);
                git.run(&args)
            },
            |_, _| {},
        );
    }

    /// Asks for the address of a repository. What is typed is offered below, as `label` says.
    fn ask_address(&mut self, label: &str, then: impl Fn(&mut App, &str) + 'static) {
        let mut typed = Item::new(label, move |app: &mut App| { let text = app.typed_quick.trim().to_string(); then(app, &text) });
        typed.echo = true;
        self.pick("Provide repository URL or pick a repository source.", vec![typed]);
    }

    fn add_remote(&mut self, then: Option<Rc<dyn Fn(&mut App, &str)>>) {
        let Some(at) = self.repository() else { return self.no_repository() };
        self.ask_address("Add remote from URL", move |app, address| {
            let (address, then) = (address.to_string(), then.clone());
            let known = app.scm.repositories[at].state.remotes.clone();
            let check = move |_: &App, text: &str| {
                if text.is_empty() {
                    None
                } else if known.iter().any(|k| k == text) {
                    Some(Remark::Wrong(format!("Remote \"{text}\" already exists.")))
                } else {
                    None
                }
            };
            app.prompt_for("Remote name", "Please provide a remote name", "", check, move |app, name| {
                let name = tag_name(name.trim());
                if name.trim_matches('-').is_empty() {
                    return;
                }
                let Some(git) = app.git(at) else { return };
                let added = git.run(&["remote", "add", &name, &address]);
                app.log_git("Remote", &added);
                if !added.ok {
                    return app.git_failed(&added);
                }
                if let Some(repository) = app.scm.repositories.get_mut(at) {
                    // Known right away, for what comes next.
                    let mut state = (*repository.state).clone();
                    state.remotes.push(name.clone());
                    repository.state = std::sync::Arc::new(state);
                }
                match &then {
                    Some(then) => then(app, &name),
                    None => app.git_run(at, "Fetch", vec!["fetch".into(), name], |_, _| {}),
                }
            });
        });
    }

    fn remove_remote(&mut self) {
        let Some(at) = self.repository() else { return self.no_repository() };
        let remotes = self.git(at).map(|g| g.remotes()).unwrap_or_default();
        if remotes.is_empty() {
            return self.git_says("error", "Your repository has no remotes.", Vec::new());
        }
        let items = remotes.into_iter().map(|(name, address)| Item::new(name.clone(), move |app: &mut App| app.git_run(at, "Remote", vec!["remote".into(), "remove".into(), name.clone()], |_, _| {})).describe(address).icon("cloud")).collect();
        self.pick("Pick a remote to remove", items);
    }

    // Stashes.

    /// Puts changes aside, and runs `then` when that is done.
    fn stash_away(&mut self, at: usize, untracked: bool, staged: bool, saved: bool, then: Option<Action>) {
        let state = self.scm.repositories[at].state.clone();
        let mixed = self.config.str("git.untrackedChanges") == "mixed";
        let working = state.changes.iter().any(|c| c.group == Group::Working || c.group == Group::Untracked && (mixed || untracked));
        let any_staged = state.count(Group::Index) > 0;
        if staged && !any_staged {
            return self.git_says("info", "There are no staged changes to stash.", Vec::new());
        }
        if !staged && !any_staged && !working {
            return self.git_says("info", "There are no changes to stash.", Vec::new());
        }
        let unsaved = if saved { Vec::new() } else { self.unsaved_in(at, "git.promptToSaveFilesBeforeStash") };
        if !unsaved.is_empty() {
            let message = match unsaved.as_slice() {
                [(_, one, _)] => format!("The following file has unsaved changes which won't be included in the stash if you proceed: {}.\n\nWould you like to save it before stashing?", file_name(one)),
                many => format!("There are {} unsaved files.\n\nWould you like to save them before stashing?", many.len()),
            };
            let go: Action = { let then = then.clone(); Rc::new(move |app: &mut App| app.stash_away(at, untracked, staged, true, then.clone())) };
            let save: Action = Rc::new(move |app: &mut App| {
                unsaved.iter().for_each(|(id, _, _)| app.save(*id, true));
                app.stash_away(at, untracked, staged, true, then.clone());
            });
            return self.ask("warning", &message, "", vec![("Save All & Stash", save), ("Stash Anyway", go), cancel()]);
        }
        let start = if self.config.bool("git.useCommitInputAsStashMessage") { self.scm.repositories[at].message.text().to_string() } else { String::new() };
        self.prompt_for("Stash message", "Optionally provide a stash message", &start, |_, _| None, move |app, message| {
            let mut args = vec!["stash", "push"];
            if untracked {
                args.push("--include-untracked");
            }
            if staged {
                args.push("--staged");
            }
            if !message.is_empty() {
                args.extend(["-m", message]);
            }
            let args: Vec<String> = args.into_iter().map(String::from).collect();
            let then = then.clone().map(|then| app.park(then));
            app.git_quietly(at, "Stash", args, move |app, reply| {
                let then = then.and_then(|key| app.unpark(key));
                if reply.err.contains("do not have the initial commit yet") {
                    app.git_says("info", "The repository does not have any commits. Please make an initial commit before creating a stash.", Vec::new());
                } else if !reply.ok {
                    app.git_failed(reply);
                } else if let Some(then) = then {
                    then(app);
                }
            });
        });
    }

    /// Asks for all that was put aside, and goes on with it.
    fn with_stashes(&mut self, then: impl FnOnce(&mut App, usize, Vec<Stash>) + Send + 'static) {
        let Some(at) = self.repository() else { return self.no_repository() };
        self.with_stashes_of(at, then);
    }

    fn with_stashes_of(&mut self, at: usize, then: impl FnOnce(&mut App, usize, Vec<Stash>) + Send + 'static) {
        let Some(git) = self.git(at) else { return };
        self.spawn(move || git.stashes(), move |app, stashes| then(app, at, stashes));
    }

    fn pick_stash(&mut self, placeholder: &'static str, act: fn(&mut App, usize, &Stash)) {
        self.with_stashes(move |app, at, stashes| {
            let now = (now_ms() / 1000) as i64;
            let item = |stash: Stash| {
                let beside = [git::ago(stash.time, now).trim_end_matches(" ago").to_string(), stash.branch.clone()].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" • ");
                Item::new(format!("#{}: {}", stash.index, stash.label), move |app| act(app, at, &stash)).describe(beside)
            };
            let mut items: Vec<Item> = stashes.into_iter().map(item).collect();
            if items.is_empty() {
                items.push(Item::note("This repository has no stashes.").icon("info"));
            }
            app.pick(placeholder, items);
        });
    }

    /// Takes the latest stash, or all of them.
    fn latest_stash(&mut self, what: &'static str) {
        self.with_stashes(move |app, at, stashes| {
            if stashes.is_empty() {
                return app.git_says("info", "There are no stashes in the repository.", Vec::new());
            }
            if what != "clear" {
                return app.git_run(at, "Stash", vec!["stash".into(), what.into()], |_, _| {});
            }
            let go: Action = Rc::new(move |app: &mut App| app.git_run(at, "Stash", vec!["stash".into(), "clear".into()], |_, _| {}));
            let message = match stashes.len() {
                1 => "Are you sure you want to drop ALL stashes? There is 1 stash that will be subject to pruning, and MAY BE IMPOSSIBLE TO RECOVER.".to_string(),
                count => format!("Are you sure you want to drop ALL stashes? There are {count} stashes that will be subject to pruning, and MAY BE IMPOSSIBLE TO RECOVER."),
            };
            app.ask("warning", &message, "", vec![("Yes", go), cancel()]);
        });
    }

    fn use_stash(&mut self, at: usize, what: &str, stash: &Stash) {
        self.git_run(at, "Stash", vec!["stash".into(), what.into(), format!("stash@{{{}}}", stash.index)], |_, _| {});
    }

    /// Drops a stash after asking, and then does something more.
    fn drop_stash(&mut self, at: usize, stash: &Stash, then: fn(&mut App)) {
        let dropped = stash.clone();
        let go: Action = Rc::new(move |app: &mut App| {
            app.use_stash(at, "drop", &dropped);
            then(app);
        });
        self.ask("warning", &format!("Are you sure you want to drop the stash: {}?", stash.label), "", vec![("Yes", go), cancel()]);
    }

    /// Does something with the stash the active tab is about, and closes that.
    fn use_shown_stash(&mut self, what: &'static str) {
        let Some(Source::Stash { root, commit }) = self.multi().map(|m| m.source.clone()) else { return };
        let Some(at) = self.scm.repositories.iter().position(|r| r.root == root) else { return };
        let close = |app: &mut App| {
            app.run("workbench.action.closeActiveEditor");
        };
        // Its number may be another one by now.
        self.with_stashes_of(at, move |app, at, stashes| {
            let Some(stash) = stashes.into_iter().find(|s| s.commit == commit) else { return };
            if what == "drop" {
                return app.drop_stash(at, &stash, close);
            }
            close(app);
            app.use_stash(at, what, &stash);
        });
    }

    // Repositories.

    fn clone_repository(&mut self, recursive: bool) {
        self.ask_address("Clone from URL", move |app, address| {
            let address = address.to_string();
            let folder = app.config.get("git.defaultCloneDirectory").as_str().map(|f| f.to_string());
            let start = folder.map_or_else(|| app.home(), |f| app.resolve(&f));
            let title = format!("Choose a folder to clone {address} into");
            app.ask_folder(&title, "Select as Repository Destination", Some(start), move |app, folder| app.clone_into(&address, &folder, recursive));
        });
    }

    fn clone_into(&mut self, address: &str, folder: &Path, recursive: bool) {
        let base = address.trim_end_matches('/').trim_end_matches(".git").rsplit(['/', ':']).next().filter(|n| !n.is_empty()).unwrap_or("repository").to_string();
        // A name that is taken gets a number.
        let name = std::iter::once(base.clone()).chain((1..20).map(|n| format!("{base}-{n}"))).find(|n| !self.files.exists(&folder.join(n))).unwrap_or(base);
        let target = folder.join(&name);
        let git: Git = self.git_at(folder);
        let notice = self.notify_from("Git", "info", &format!("Cloning git repository \"{address}\"..."), Vec::new());
        self.set_progress(notice, Some(None));
        let address = address.to_string();
        self.spawn(
            move || {
                let mut args = vec!["clone", &address, &name, "--progress"];
                if recursive {
                    args.push("--recursive");
                }
                git.run(&args)
            },
            move |app, reply| {
                app.dismiss(notice);
                app.log_git("Clone", &reply);
                if !reply.ok {
                    return app.git_failed(&reply);
                }
                let how = app.config.str("git.openAfterClone").to_string();
                if how == "always" || how == "whenNoFolderOpen" && app.folders.is_empty() {
                    return app.open_folder(target);
                }
                app.offer_repository(target, "repository", true);
            },
        );
    }

    /// Offers to open a repository that was made or fetched.
    fn offer_repository(&mut self, target: PathBuf, what: &str, modal: bool) {
        let open: Action = { let target = target.clone(); Rc::new(move |app: &mut App| app.open_folder(target.clone())) };
        let add: Action = Rc::new(move |app: &mut App| app.add_folder(target.clone()));
        let mut offers = vec![("Open", open)];
        let message = if self.folders.is_empty() {
            format!("Would you like to open the {what}?")
        } else {
            offers.push(("Add to Workspace", add));
            format!("Would you like to open the {what}, or add it to the current workspace?")
        };
        if modal {
            offers.push(cancel());
            self.ask("info", &message, "", offers);
        } else {
            self.git_says("info", &message, offers);
        }
    }

    fn init_repository(&mut self) {
        if let ([folder], None) = (self.folders.as_slice(), self.quick.as_ref()) {
            let folder = folder.clone();
            return self.init_in(&folder, false);
        }
        let mut items: Vec<Item> = self.folders.iter().map(|folder| { let folder = folder.clone(); Item::new(file_name(&folder), { let folder = folder.clone(); move |app: &mut App| app.init_in(&folder, false) }).describe(folder.display().to_string()) }).collect();
        let choose = |app: &mut App| {
            let start = app.folders.first().cloned().unwrap_or_else(|| app.home());
            app.ask_folder("Initialize Repository", "Initialize Repository", Some(start), |app, folder| {
                if app.home() != folder {
                    return app.init_in(&folder, !app.folders.contains(&folder));
                }
                let message = format!("This will create a Git repository in \"{}\". Are you sure you want to continue?", folder.display());
                let go: Action = Rc::new(move |app: &mut App| app.init_in(&folder, true));
                app.git_says("warning", &message, vec![("Initialize Repository", go)]);
            });
        };
        if items.is_empty() {
            return choose(self);
        }
        items.push(Item::new("Choose Folder...", choose));
        self.pick("Pick workspace folder to initialize git repo in", items);
    }

    fn init_in(&mut self, folder: &Path, offer: bool) {
        let git = self.git_at(folder);
        let mark = self.config.str("git.branchWhitespaceChar").to_string();
        let branch = branch_name(self.config.str("git.defaultBranchName"), &mark);
        let folder = folder.to_path_buf();
        self.spawn(
            move || if branch.is_empty() { git.run(&["init"]) } else { git.run(&["init", "-b", &branch]) },
            move |app, reply| {
                app.log_git("Init", &reply);
                if !reply.ok {
                    return app.git_failed(&reply);
                }
                app.refresh_git();
                if offer {
                    app.offer_repository(folder, "initialized repository", false);
                }
            },
        );
    }

    /// Commands about history and what is elsewhere. False when `id` is not one.
    pub fn git_flow_command(&mut self, id: &str) -> bool {
        let commit = |all: bool| Commit { all, ..Commit::default() };
        // Those that skip hooks are the others with something added to their names.
        let (name, unverified) = match id.strip_suffix("NoVerify") {
            Some(name) => (name, true),
            None => (id, false),
        };
        let how = match name {
            "git.commit" | "scm.acceptInput" | "git.commitStaged" => Some(commit(false)),
            "git.commitAmend" | "git.commitStagedAmend" => Some(Commit { amend: true, ..commit(false) }),
            "git.commitSigned" | "git.commitStagedSigned" => Some(Commit { signed: true, ..commit(false) }),
            "git.commitEmpty" => Some(Commit { empty: true, ..commit(false) }),
            "git.commitAll" => Some(commit(true)),
            "git.commitAllSigned" => Some(Commit { signed: true, ..commit(true) }),
            "git.commitAllAmend" => Some(Commit { amend: true, ..commit(true) }),
            "git.commitPush" => Some(Commit { then: Some("git.push"), ..commit(false) }),
            "git.commitSync" => Some(Commit { then: Some("git.sync"), ..commit(false) }),
            _ => None,
        };
        if let Some(how) = how {
            self.commit(Commit { unverified, ..how });
            return true;
        }
        const ALL: &[RefKind] = &[RefKind::Branch, RefKind::Remote, RefKind::Tag];
        match id {
            "git.init" => self.init_repository(),
            "git.clone" => self.clone_repository(false),
            "git.cloneRecursive" => self.clone_repository(true),
            "git.undoCommit" => self.undo_commit(false),
            "git.checkout" => self.checkout_picker(false),
            "git.checkoutDetached" => self.checkout_picker(true),
            "git.branch" => self.create_branch(None, false),
            "git.branchFrom" => self.branch_from(""),
            "git.deleteBranch" => self.pick_ref("Select a branch to delete", &[RefKind::Branch], |app, at, one| app.delete_branch(at, &one.name, false)),
            "git.deleteRemoteBranch" => self.pick_ref("Select a remote branch to delete", &[RefKind::Remote], |app, at, one| {
                if let Some((remote, branch)) = one.name.split_once('/') {
                    app.git_run(at, "Push", vec!["push".into(), remote.into(), "--delete".into(), branch.into()], |_, _| {});
                }
            }),
            "git.renameBranch" => {
                let Some(at) = self.repository() else { self.no_repository(); return true };
                let current = self.scm.repositories[at].state.head.branch.clone().unwrap_or_default();
                self.ask_branch_name(&current, move |app, name| app.git_run(at, "RenameBranch", vec!["branch".into(), "-m".into(), name.into()], |_, _| {}));
            }
            "git.merge" => self.pick_ref("Select a branch or tag to merge from", ALL, |app, at, one| app.git_run(at, "Merge", vec!["merge".into(), one.name.clone()], |_, _| {})),
            "git.mergeAbort" => self.simple("MergeAbort", &["merge", "--abort"]),
            "git.rebase" => {
                let Some(at) = self.repository() else { self.no_repository(); return true };
                let go = move |app: &mut App, name: &str| app.git_run(at, "Rebase", vec!["rebase".into(), name.into()], |_, _| {});
                let mut items = self.ref_items(at, &[RefKind::Branch, RefKind::Remote], true, move |app, one| go(app, &one.name));
                if let Some(upstream) = self.scm.repositories[at].state.head.upstream.clone() {
                    items.insert(0, Item::new(upstream.clone(), move |app: &mut App| go(app, &upstream)).describe("(upstream)").icon("cloud"));
                }
                self.pick("Select a branch to rebase onto", items);
            }
            "git.rebaseAbort" => {
                let Some(at) = self.repository() else { self.no_repository(); return true };
                if self.scm.repositories[at].state.unfinished == Some(Unfinished::Rebase) {
                    self.simple("RebaseAbort", &["rebase", "--abort"]);
                } else {
                    self.git_says("info", "No rebase in progress.", Vec::new());
                }
            }
            "git.rebaseContinue" => self.simple("RebaseContinue", &["rebase", "--continue"]),
            "git.cherryPickAbort" => self.simple("CherryPickAbort", &["cherry-pick", "--abort"]),
            "git.cherryPick" => {
                let Some(at) = self.repository() else { self.no_repository(); return true };
                self.prompt_for("Commit Hash", "Please provide the commit hash", "", |_, _| None, move |app, hash| {
                    if !hash.trim().is_empty() {
                        app.git_run(at, "CherryPick", vec!["cherry-pick".into(), hash.trim().into()], |_, _| {});
                    }
                });
            }
            "git.createTag" => self.create_tag(None),
            "git.deleteTag" => {
                let Some(at) = self.repository() else { self.no_repository(); return true };
                let mut items = self.ref_items(at, &[RefKind::Tag], false, move |app, one| app.git_run(at, "DeleteTag", vec!["tag".into(), "-d".into(), one.name.clone()], |_, _| {}));
                items.iter_mut().for_each(|i| i.heading = None);
                if items.is_empty() {
                    items.push(Item::note("This repository has no tags.").icon("info"));
                }
                self.pick("Select a tag to delete", items);
            }
            "git.deleteRemoteTag" => self.delete_remote_tag(),
            "git.fetch" => self.fetch(),
            "git.fetchPrune" | "git.fetchAll" => {
                let Some(at) = self.repository() else { self.no_repository(); return true };
                let none = self.scm.repositories[at].state.remotes.is_empty();
                self.fetch_with(at, none, if id == "git.fetchAll" { &["--all"] } else { &["--prune"] });
            }
            "git.pull" => self.pull(false, None),
            "git.pullRebase" => self.pull(true, None),
            "git.pullFrom" => self.pull_from(),
            "git.push" => self.push(Push::default()),
            "git.pushForce" => self.push(Push { force: true, ..Push::default() }),
            "git.pushWithTags" => self.push(Push { follow_tags: true, ..Push::default() }),
            "git.pushWithTagsForce" => self.push(Push { follow_tags: true, force: true, ..Push::default() }),
            "git.pushTo" => self.push(Push { to: true, ..Push::default() }),
            "git.pushToForce" => self.push(Push { to: true, force: true, ..Push::default() }),
            "git.pushTags" => self.push(Push { tags: true, ..Push::default() }),
            "git.publish" => self.publish(),
            "git.sync" => self.sync(self.config.bool("git.rebaseWhenSync"), false),
            "git.syncRebase" => self.sync(true, false),
            "git.addRemote" => self.add_remote(None),
            "git.removeRemote" => self.remove_remote(),
            "git.stash" | "git.stashIncludeUntracked" | "git.stashStaged" => {
                let Some(at) = self.repository() else { self.no_repository(); return true };
                self.stash_away(at, id == "git.stashIncludeUntracked", id == "git.stashStaged", false, None);
            }
            "git.stashPopLatest" => self.latest_stash("pop"),
            "git.stashApplyLatest" => self.latest_stash("apply"),
            "git.stashDropAll" => self.latest_stash("clear"),
            "git.stashPop" => self.pick_stash("Pick a stash to pop", |app, at, stash| app.use_stash(at, "pop", stash)),
            "git.stashApply" => self.pick_stash("Pick a stash to apply", |app, at, stash| app.use_stash(at, "apply", stash)),
            "git.stashDrop" => self.pick_stash("Pick a stash to drop", |app, at, stash| app.drop_stash(at, stash, |_| {})),
            "git.stashPopEditor" => self.use_shown_stash("pop"),
            "git.stashApplyEditor" => self.use_shown_stash("apply"),
            "git.stashDropEditor" => self.use_shown_stash("drop"),
            "git.stashView" => self.pick_stash("Pick a stash to view", |app, at, stash| app.show_stash(at, stash)),
            "git.showOutput" => self.show_output("Git"),
            _ => return false,
        }
        true
    }

    /// Deletes a branch here or elsewhere, unless it is the one being worked on.
    pub fn delete_ref(&mut self, at: usize, kind: RefKind, name: &str) {
        let head = &self.scm.repositories[at].state.head;
        if kind == RefKind::Branch {
            if head.branch.as_deref() == Some(name) {
                return self.git_says("info", "The active branch cannot be deleted.", Vec::new());
            }
            return self.delete_branch(at, name, false);
        }
        if head.upstream.as_deref() == Some(name) {
            return self.git_says("info", "The remote branch of the active branch cannot be deleted.", Vec::new());
        }
        if let Some((remote, branch)) = name.split_once('/') {
            self.git_run(at, "Push", vec!["push".into(), remote.into(), "--delete".into(), branch.into()], |_, _| {});
        }
    }

    /// Compares a commit with a branch or tag that is chosen.
    pub fn compare_with_ref(&mut self, at: usize, commit: &git::Commit) {
        let (id, short) = (commit.id.clone(), commit.short().to_string());
        let items = self.ref_items(at, &[RefKind::Branch, RefKind::Remote, RefKind::Tag], false, move |app, one| app.compare_commits(at, &one.name, &id, &one.name, &short));
        self.pick("Select a reference to compare with", items);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_become_ones_git_takes() {
        assert_eq!(branch_name("  my new branch ", "-"), "my-new-branch");
        assert_eq!(branch_name("--a..b~c^d:e", "_"), "a_b_c_d_e");
        assert_eq!(branch_name("feature/x.lock", "-"), "feature/x-");
        assert_eq!(branch_name("  ", "-"), "");
        assert_eq!(tag_name("v 1.0."), "v-1.0-");
    }

    fn failed(asked: &str, out: &str, err: &str) -> Trouble {
        Trouble::of(&Reply { ok: false, code: 1, out: out.as_bytes().to_vec(), err: err.into(), asked: asked.into(), ..Reply::default() })
    }

    #[test]
    fn failures_are_told_as_in_the_original() {
        let said = |asked: &str, out: &str, err: &str| failed(asked, out, err).message;
        assert_eq!(said("push origin main:main", "", "To x\n ! [rejected] main -> main (fetch first)\nerror: failed to push some refs to 'x'"), "Can't push refs to remote. Try running \"Pull\" first to integrate your changes.");
        assert_eq!(said("fetch", "", "fatal: Authentication failed for 'https://example.org/a'"), "Failed to authenticate to git remote:\n\nhttps://example.org/a");
        assert_eq!(said("branch -d main", "", "error: Cannot delete branch 'main' checked out at '/x'"), "Git: Cannot delete branch 'main' checked out at '/x'");
        assert_eq!(said("frob", "", ""), "Git error");
        let conflict = failed("merge side", "Auto-merging f\nCONFLICT (content): Merge conflict in f\nAutomatic merge failed; fix conflicts and then commit the result.", "");
        assert_eq!((conflict.modal, conflict.changes, conflict.severity), (false, true, "warning"));
        assert_eq!(failed("stash pop", "CONFLICT (content): Merge conflict in f", "").message, "There are merge conflicts while applying the stash. Please resolve them before committing your changes.");
        assert!(failed("-c user.useConfigOnly=true commit --quiet", "", "fatal: no email was given and auto-detection is disabled").learn);
        assert_eq!(said("pull --tags origin main", "", "error: Your local changes to the following files would be overwritten by merge:\n\tf\nPlease commit your changes or stash them before you merge."), "Please clean your repository working tree before checkout.");
    }
}
