//! Working on files: opening and saving them, searching through them, and what the terminal and
//! tasks do beside.

use std::time::Duration;

use super::Place;

#[test]
fn a_folder_comes_back_the_way_it_was_left() {
    let place = Place::new("tabs");
    place.write("a.txt", "one\n");
    place.write("deep/b.txt", "bee\n");
    let mut window = place.open(&["."]);
    for name in ["a.txt", "deep/b.txt"] {
        window.keys("ctrl+p");
        window.text(name);
        window.keys("enter");
    }
    // Leaving is asked about first.
    window.keys("ctrl+q enter");
    assert!(window.session.wait_exit(Duration::from_secs(5)).is_some_and(|s| s.success()));
    drop(window);
    let mut window = place.open(&["."]);
    // The one that was active last is active again.
    window.keys("ctrl+1");
    window.text("sea ");
    window.keys("ctrl+s");
    window.until("saving the last file", || place.read("deep/b.txt") == "sea bee\n");
    window.keys("ctrl+pageup");
    window.text("the ");
    window.keys("ctrl+s");
    window.until("saving the one before", || place.read("a.txt") == "the one\n");
}

#[test]
fn a_new_file_is_named_when_it_is_saved() {
    let place = Place::new("new");
    place.write("deep/there.txt", "there\n");
    let mut window = place.open(&["."]);
    window.keys("ctrl+n");
    window.text("fresh");
    window.keys("ctrl+s ctrl+a");
    window.text(&format!("{}/deep/fresh.txt", place.project().display()));
    window.keys("enter");
    window.until("the new file", || place.read("deep/fresh.txt") == "fresh");
    // A name that is taken is asked about.
    window.run("workbench.action.files.saveAs");
    window.keys("ctrl+a");
    window.text(&format!("{}/deep/there.txt", place.project().display()));
    window.keys("enter escape");
    assert_eq!(place.read("deep/there.txt"), "there\n");
    window.keys("enter enter");
    window.until("writing over it", || place.read("deep/there.txt") == "fresh");
}

#[test]
fn a_word_is_replaced_in_all_files() {
    let place = Place::new("replace");
    place.write("a.txt", "cat and cat\n");
    place.write("deep/b.txt", "a Cat\nconcatenate\n");
    place.write("c.txt", "dog\n");
    let mut window = place.open(&["."]);
    window.keys("ctrl+shift+f");
    window.text("cat");
    window.keys("alt+w");
    // The box for what comes in its place opens with the shortcut of its own.
    window.keys("ctrl+shift+h");
    std::thread::sleep(Duration::from_millis(600));
    window.settle();
    window.keys("tab");
    window.text("fox");
    window.keys("ctrl+alt+enter enter");
    window.until("replacing", || place.read("a.txt") == "fox and fox\n");
    assert_eq!(place.read("deep/b.txt"), "a fox\nconcatenate\n");
    assert_eq!(place.read("c.txt"), "dog\n");
}

#[test]
fn files_are_made_renamed_and_deleted_in_the_explorer() {
    let place = Place::new("explorer");
    place.write("a.txt", "one\n");
    let mut window = place.open(&["."]);
    window.run("explorer.newFile");
    window.text("deep/new.txt");
    window.keys("enter");
    window.until("the new file", || place.project().join("deep/new.txt").exists());
    window.keys("ctrl+shift+e");
    window.text("a");
    window.keys("f2 ctrl+a");
    window.text("b.txt");
    window.keys("enter");
    window.until("the new name", || place.read("b.txt") == "one\n" && !place.project().join("a.txt").exists());
    window.keys("delete enter");
    window.until("the file being gone", || !place.project().join("b.txt").exists());
    assert!(place.root.join("home/.local/share/Trash/files/b.txt").exists());
}

#[test]
fn the_terminal_runs_what_is_typed() {
    let place = Place::new("terminal");
    place.write("a.txt", "one\n");
    let mut window = place.open(&["."]);
    window.run("workbench.action.terminal.toggleTerminal");
    std::thread::sleep(Duration::from_millis(500));
    window.text("pwd > where; tty > which");
    window.keys("enter");
    window.until("the shell working", || place.read("which").starts_with("/dev/"));
    assert_eq!(place.read("where").trim_end(), place.project().canonicalize().unwrap().display().to_string());
    // A second one beside it is another.
    window.run("workbench.action.terminal.split");
    std::thread::sleep(Duration::from_millis(500));
    window.text("tty > other");
    window.keys("enter");
    window.until("the other shell", || place.read("other").starts_with("/dev/"));
    assert_ne!(place.read("which"), place.read("other"));
}

#[test]
fn tasks_ask_for_what_they_need() {
    let place = Place::new("tasks");
    place.write(
        ".vscode/tasks.json",
        r#"{"version": "2.0.0",
            "tasks": [
                {"label": "first", "type": "shell", "command": "echo first >> log"},
                {"label": "second", "type": "shell", "command": "echo ${input:word} ${workspaceFolderBasename} >> log", "dependsOn": "first", "group": {"kind": "build", "isDefault": true}, "problemMatcher": []}],
            "inputs": [{"id": "word", "type": "promptString", "description": "Which word?", "default": "none"}]}"#,
    );
    let mut window = place.open(&["."]);
    window.keys("ctrl+shift+b");
    std::thread::sleep(Duration::from_millis(300));
    window.settle();
    window.text("given");
    window.keys("enter");
    window.until("both tasks", || place.read("log") == "first\ngiven project\n");
}
