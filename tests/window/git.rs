//! What is done with git from the window.

use super::{Place, Window};

/// A project with one commit, and a remote repository beside it if there is to be one.
fn project(name: &str, remote: bool) -> Place {
    let place = Place::new(name);
    place.write("a.txt", "one\ntwo\n");
    place.write("b.txt", "bee\n");
    place.git(&["init", "-q"]);
    place.git(&["add", "-A"]);
    place.git(&["commit", "-qm", "First"]);
    if remote {
        let there = place.root.join("there.git").display().to_string();
        place.git(&["init", "-q", "--bare", &there]);
        place.git(&["remote", "add", "origin", &there]);
    }
    place
}

fn click(window: &mut Window, x: u32, y: u32) {
    use vterm::MouseAction::{Press, Release};
    window.session.mouse(Press, 0, "", x, y).unwrap();
    window.session.mouse(Release, 0, "", x, y).unwrap();
    window.settle();
}

fn subjects(place: &Place) -> String {
    place.git(&["log", "--format=%s"]).replace('\n', "|")
}

#[test]
fn changes_are_committed_with_a_message() {
    let place = project("commit", false);
    place.write("a.txt", "one\nTWO\n");
    let mut window = place.open(&["."]);
    window.keys("ctrl+shift+g");
    window.text("Second");
    window.keys("ctrl+enter");
    // Nothing is staged: it asks whether to take everything.
    window.keys("enter");
    window.until("the commit", || subjects(&place) == "Second|First");
    assert_eq!(place.git(&["status", "--porcelain"]), "");
    window.run("git.undoCommit");
    window.until("undoing it", || subjects(&place) == "First");
    assert_eq!(place.git(&["status", "--porcelain"]), " M a.txt");
    assert_eq!(place.read("a.txt"), "one\nTWO\n");
}

#[test]
fn without_a_message_one_is_written_in_an_editor() {
    let place = project("editor", false);
    place.write("a.txt", "one\nTWO\n");
    place.git(&["add", "-A"]);
    let mut window = place.open(&["."]);
    window.run("git.commitStaged");
    window.until("the message being edited", || place.project().join(".git/COMMIT_EDITMSG").exists());
    window.text("Written here");
    window.keys("ctrl+s ctrl+w");
    window.until("the commit", || subjects(&place) == "Written here|First");
}

#[test]
fn a_branch_is_made_published_and_brought_up_to_date() {
    let place = project("remote", true);
    let there = place.root.join("there.git");
    let mut window = place.open(&["."]);
    window.run("git.branch");
    window.text("my topic");
    window.keys("enter");
    window.until("the branch", || place.git(&["branch", "--show-current"]) == "my-topic");
    window.run("git.push");
    // It is not known elsewhere yet: it asks whether to publish it.
    window.keys("enter");
    window.until("publishing it", || place.command(&there, "git", &["branch", "--format=%(refname:short)"]) == "my-topic");

    // Someone else adds to it.
    let other = place.root.join("other");
    place.command(&place.root, "git", &["clone", "-q", "-b", "my-topic", &there.display().to_string(), "other"]);
    std::fs::write(other.join("c.txt"), "sea\n").unwrap();
    place.command(&other, "git", &["add", "-A"]);
    place.command(&other, "git", &["commit", "-qm", "From elsewhere"]);
    place.command(&other, "git", &["push", "-q"]);
    window.run("git.pull");
    window.until("pulling", || subjects(&place) == "From elsewhere|First");
    assert_eq!(place.read("c.txt"), "sea\n");

    // And we do; both ways at once.
    place.write("b.txt", "wasp\n");
    place.git(&["commit", "-qam", "From here"]);
    window.run("git.refresh");
    window.run("git.sync");
    window.keys("enter");
    window.until("syncing", || place.command(&there, "git", &["log", "--format=%s", "-1", "my-topic"]) == "From here");
}

#[test]
fn changes_are_put_aside_and_brought_back() {
    let place = project("stash", false);
    place.write("a.txt", "one\nTWO\n");
    let mut window = place.open(&["."]);
    window.run("git.stash");
    window.text("half done");
    window.keys("enter");
    window.until("the stash", || place.git(&["stash", "list"]).ends_with("On main: half done"));
    assert_eq!(place.read("a.txt"), "one\ntwo\n");
    window.run("git.stashPopLatest");
    window.until("having it back", || place.read("a.txt") == "one\nTWO\n");
    assert_eq!(place.git(&["stash", "list"]), "");
}

#[test]
fn changes_in_the_way_go_along_to_another_branch() {
    let place = project("migrate", false);
    place.git(&["branch", "side"]);
    place.write("a.txt", "one\ntwo\nthree\n");
    place.git(&["commit", "-qam", "Second"]);
    // This would be overwritten by going back.
    place.write("a.txt", "zero\none\ntwo\nthree\n");
    let mut window = place.open(&["."]);
    window.run("git.checkout");
    window.text("side");
    window.keys("enter");
    window.settle();
    // "Stash & Checkout" is what is suggested; the message may stay empty.
    window.keys("enter enter");
    window.until("the other branch", || place.git(&["branch", "--show-current"]) == "side");
    assert_eq!(place.read("a.txt"), "one\ntwo\n");
    assert!(!place.git(&["stash", "list"]).is_empty());
}

#[test]
fn tags_and_branches_come_and_go() {
    let place = project("refs", false);
    let mut window = place.open(&["."]);
    window.run("git.createTag");
    window.text("v 1");
    window.keys("enter");
    window.text("The first");
    window.keys("enter");
    window.until("the tag", || place.git(&["tag", "-n"]).split_whitespace().collect::<Vec<_>>() == ["v-1", "The", "first"]);
    place.git(&["checkout", "-qb", "extra"]);
    place.write("a.txt", "extra\n");
    place.git(&["commit", "-qam", "Extra"]);
    place.git(&["checkout", "-q", "main"]);
    window.run("git.refresh");
    window.run("git.deleteBranch");
    window.text("extra");
    window.keys("enter");
    window.until("being asked", || true);
    // It is not merged: once more.
    window.keys("enter");
    window.until("the branch being gone", || place.git(&["branch", "--format=%(refname:short)"]) == "main");
    window.run("git.deleteTag");
    window.keys("enter");
    window.until("the tag being gone", || place.git(&["tag"]).is_empty());
}

#[test]
fn everything_is_discarded_after_asking() {
    let place = project("discard", false);
    place.write("a.txt", "changed\n");
    place.write("new.txt", "new\n");
    let mut window = place.open(&["."]);
    window.run("git.cleanAll");
    // Escape takes nothing away.
    window.keys("escape");
    assert_eq!(place.read("a.txt"), "changed\n");
    window.run("git.cleanAll");
    // From the one that is suggested to that for all files, new ones as well.
    window.keys("left left enter");
    window.until("everything being gone", || place.git(&["status", "--porcelain"]).is_empty());
    assert_eq!(place.read("a.txt"), "one\ntwo\n");
    let trash = place.root.join("home/.local/share/Trash/files/new.txt");
    assert_eq!(std::fs::read_to_string(trash).unwrap(), "new\n", "it can be had back");
}

#[test]
fn a_repository_is_cloned_and_opened() {
    let place = project("clone", true);
    place.git(&["push", "-q", "origin", "main"]);
    let folder = place.root.join("clones");
    std::fs::create_dir_all(&folder).unwrap();
    let mut window = place.open(&["."]);
    window.run("git.clone");
    window.text(&place.root.join("there.git").display().to_string());
    window.keys("enter");
    // Where to: the path is typed over the home directory.
    window.keys("ctrl+a");
    window.text(&format!("{}/", folder.display()));
    window.keys("enter");
    window.until("the clone", || folder.join("there/a.txt").exists() && folder.join("there/.git/HEAD").exists());
    window.until("the offer to open it", || true);
}

#[test]
fn what_git_has_to_say_is_told() {
    let place = project("trouble", true);
    // Nobody is there.
    place.git(&["remote", "set-url", "origin", &place.root.join("nowhere.git").display().to_string()]);
    let mut window = place.open(&["."]);
    let before = window.session.screenshot();
    window.run("git.fetch");
    window.settle();
    std::thread::sleep(std::time::Duration::from_millis(400));
    window.settle();
    assert!(window.session.screenshot().difference(&before, 8) > 0.05, "a dialog darkens the window");
    window.keys("escape");
    window.until("the window as before", || window.session.screenshot().difference(&before, 8) < 0.05);
}

#[test]
fn all_changes_are_worked_on_in_one_tab() {
    let place = project("all-changes", false);
    let long: String = (1..=60).map(|n| format!("line {n}\n")).collect();
    place.write("b.txt", &long);
    place.git(&["commit", "-qam", "Second"]);
    place.write("a.txt", "one\nTWO\n");
    place.write("b.txt", &long.replace("line 5\n", "line five\n").replace("line 50\n", "").replace("line 58\n", "line fifty-eight\n"));
    let mut window = place.open(&["."]);
    window.run("git.viewChanges");
    window.shows("Git: Changes (2 files)");
    // From the change of the first file to those of the second, and back over a line that is gone.
    window.keys("alt+f5 alt+f5 alt+f5 shift+alt+f5 shift+alt+f5");
    window.text("this is ");
    window.keys("ctrl+s");
    window.until("the second file being saved", || place.read("b.txt").contains("\nthis is line five\n"));
    assert_eq!(place.read("a.txt"), "one\nTWO\n", "the first was left alone");
    // Around the start to the last change of the last file.
    window.keys("shift+alt+f5 shift+alt+f5");
    window.text("so ");
    window.keys("ctrl+s");
    window.until("the end of it being saved", || place.read("b.txt").ends_with("\nso line fifty-eight\nline 59\nline 60\n"));
    // What nothing is left of leaves the list.
    place.git(&["checkout", "-q", "--", "a.txt"]);
    window.run("git.refresh");
    window.shows("Git: Changes (1 file)");
}

#[test]
fn single_changes_are_staged_and_taken_back() {
    let place = project("single-changes", false);
    place.write("a.txt", "one\ntwo\nthree\nfour\nfive");
    place.git(&["commit", "-qam", "Second"]);
    place.write("a.txt", "ONE\ntwo\nthree\nfour\nFIVE\nsix");
    let mut window = place.open(&["a.txt"]);
    window.run("git.openChange");
    window.shows("a.txt (Working Tree)");
    // The cursor is on the first change.
    window.run("git.stageSelectedRanges");
    window.until("the first being staged", || place.git(&["show", ":a.txt"]) == "ONE\ntwo\nthree\nfour\nfive");
    window.keys("ctrl+end");
    window.run("git.stageSelectedRanges");
    window.until("the last being staged", || place.git(&["show", ":a.txt"]) == "ONE\ntwo\nthree\nfour\nFIVE\nsix");
    // And back again, in the file.
    place.git(&["reset", "-q"]);
    window.run("git.refresh");
    window.keys("ctrl+end");
    window.run("git.revertSelectedRanges");
    window.keys("ctrl+s");
    window.until("the last being taken back", || place.read("a.txt") == "ONE\ntwo\nthree\nfour\nfive");
}

#[test]
fn a_stash_shows_all_its_files() {
    let place = project("stash-view", false);
    place.write("a.txt", "one\nTWO\n");
    place.write("new.txt", "new\n");
    place.git(&["stash", "push", "-u", "-m", "half done"]);
    let mut window = place.open(&["."]);
    window.run("git.stashView");
    window.keys("enter");
    // With the file that git did not know.
    window.shows("Git Stash #0: half done (2 files)");
    // It is taken from there, and the tab goes away.
    click(&mut window, 1261, 48);
    window.until("having it back", || place.read("a.txt") == "one\nTWO\n" && place.read("new.txt") == "new\n");
    assert!(place.git(&["stash", "list"]).contains("half done"), "it is still there");
}

/// A merge that stopped: two conflicts in `a.txt`, and `b.txt` is gone on one side.
fn conflicted(name: &str) -> Place {
    let place = project(name, false);
    let lines = |one: &str, two: &str| format!("1\n{one}\n3\n4\n5\n6\n7\n{two}\n9\n");
    place.write("a.txt", &lines("2", "8"));
    place.git(&["commit", "-qam", "Second"]);
    place.git(&["checkout", "-qb", "topic"]);
    place.write("a.txt", &lines("two there", "eight there"));
    place.write("b.txt", "changed there\n");
    place.git(&["commit", "-qam", "Theirs"]);
    place.git(&["checkout", "-q", "main"]);
    place.write("a.txt", &lines("two here", "eight here"));
    place.git(&["rm", "-q", "b.txt"]);
    place.git(&["commit", "-qam", "Ours"]);
    place.git(&["merge", "topic"]);
    place
}

#[test]
fn conflicts_are_decided_and_the_merge_goes_on() {
    let place = conflicted("conflicts");
    let mut window = place.open(&["a.txt"]);
    window.run("merge-conflict.next");
    window.run("merge-conflict.accept.incoming");
    window.run("merge-conflict.next");
    window.run("merge-conflict.accept.both");
    window.keys("ctrl+s");
    window.until("both being decided", || place.read("a.txt") == "1\ntwo there\n3\n4\n5\n6\n7\neight here\neight there\n9\n");
    window.keys("ctrl+z ctrl+s");
    window.until("the second being open again", || place.read("a.txt").matches("<<<<<<<").count() == 1);
    // Staged as it is only after asking.
    window.run("git.stage");
    window.keys("escape");
    assert!(place.git(&["status", "--porcelain"]).contains("UU a.txt"));
    window.keys("ctrl+shift+z ctrl+s");
    window.until("the second being decided again", || !place.read("a.txt").contains("<<<<<<<"));
    window.run("git.stage");
    window.until("staging", || place.git(&["status", "--porcelain"]).contains("M  a.txt"));
    // What to do with the file that is gone here has to be said.
    window.run("git.stageAllMerge");
    window.keys("enter");
    window.until("keeping their file", || place.git(&["status", "--porcelain"]).contains("A  b.txt"));
    window.run("git.refresh");
    window.run("git.commit");
    window.until("the merge", || place.git(&["log", "-1", "--format=%s"]) == "Merge branch 'topic'");
}

#[test]
fn both_sides_of_a_conflict_are_compared() {
    let place = conflicted("compare-conflict");
    let mut window = place.open(&["a.txt"]);
    window.run("merge-conflict.accept.selection");
    assert!(place.read("a.txt").contains("<<<<<<<"));
    // The links above the first conflict: the last of them compares.
    click(&mut window, 870, 107);
    window.shows("a.txt: Current Changes ↔ Incoming Changes");
}

#[test]
fn passwords_are_asked_for_in_the_window() {
    let place = project("askpass", true);
    let there = place.root.join("there.git");
    place.git(&["push", "-q", "-u", "origin", "main"]);
    place.git(&["remote", "set-url", "origin", &format!("ann@git.example.org:{}", there.display())]);
    // Stands for the program that talks to others: it wants a passphrase, and then serves the
    // repository beside the project.
    let answers = place.root.join("answers");
    place.script("ssh", &format!("#!/bin/sh\nanswer=$(\"$SSH_ASKPASS\" \"Enter passphrase for key '/keys/ann': \") || answer=refused\necho \"$answer\" >> {}\n[ \"$answer\" = \"open sesame\" ] || exit 255\nfor last; do :; done\nexec sh -c \"$last\"\n", answers.display()));
    let said = || std::fs::read_to_string(&answers).unwrap_or_default();
    let mut window = place.open(&["."]);
    window.run("git.fetch");
    std::thread::sleep(std::time::Duration::from_millis(300));
    window.settle();
    window.text("open sesame");
    // It stays when something else is pressed.
    click(&mut window, 900, 700);
    click(&mut window, 700, 48);
    window.keys("enter");
    window.until("the answer", || said() == "open sesame\n");
    // Refusing it is no answer.
    window.keys("escape");
    window.run("git.fetch");
    std::thread::sleep(std::time::Duration::from_millis(300));
    window.settle();
    window.keys("escape");
    window.until("being refused", || said() == "open sesame\nrefused\n");
}

#[test]
fn remotes_are_looked_at_from_time_to_time() {
    let place = project("autofetch", true);
    let there = place.root.join("there.git").display().to_string();
    place.git(&["push", "-q", "-u", "origin", "main"]);
    place.settings("{ \"git.autofetch\": true, \"git.autofetchPeriod\": 1 }");
    let window = place.open(&["."]);
    let other = place.root.join("other");
    place.command(&place.root, "git", &["clone", "-q", &there, "other"]);
    place.command(&other, "git", &["commit", "-q", "--allow-empty", "-m", "From elsewhere"]);
    place.command(&other, "git", &["push", "-q"]);
    window.until("hearing of it", || place.git(&["log", "-1", "--format=%s", "origin/main"]) == "From elsewhere");
}
