//! The window around the content: tabs and groups, menus, the box at the top, notifications.

use super::Place;

/// The middle of a row of the tree, which begins with the folder's name.
fn row(index: u32) -> (u32, u32) {
    (60, 133 + 22 * index)
}

#[test]
fn a_file_is_dropped_on_the_editor_and_into_the_text() {
    let place = Place::new("drop");
    place.write("docs/guide.md", "# Guide\n");
    place.write("a.txt", "one\n");
    place.write("b.txt", "two\n");
    let mut window = place.open(&["a.txt", "."]);
    // At the right edge it opens in a group of its own.
    window.drag(row(2), (1420, 600), "");
    window.text("new ");
    window.keys("ctrl+s");
    window.until("typing in the file that was dropped", || place.read("b.txt") == "new two\n");
    window.keys("ctrl+1");
    window.text("still ");
    window.keys("ctrl+s");
    window.until("the first group keeps its file", || place.read("a.txt") == "still one\n");
    // With Shift held its path goes into the text.
    window.drag(row(2), (600, 300), "shift");
    window.keys("ctrl+s");
    window.until("the path in the text", || place.read("a.txt") == "still one\nb.txt");
    // Where the language has links it is one, and its text can be typed at once.
    window.keys("ctrl+p");
    window.text("guide");
    window.keys("enter");
    window.shows("guide.md");
    window.drag(row(3), (600, 300), "shift");
    window.text("the other");
    window.keys("ctrl+s");
    window.until("the link", || place.read("docs/guide.md") == "# Guide\n[the other](../b.txt)");
}

#[test]
fn tabs_stay_where_they_were_put() {
    let place = Place::new("pins");
    for name in ["a.txt", "b.txt", "c.txt"] {
        place.write(name, "\n");
    }
    let mut window = place.open(&["a.txt", "b.txt", "c.txt", "."]);
    // The first tab goes to the end, and the last one is pinned before the others.
    window.drag((350, 47), (900, 47), "");
    window.run("workbench.action.pinEditor");
    window.keys("ctrl+q enter");
    assert!(window.session.wait_exit(std::time::Duration::from_secs(5)).is_some_and(|s| s.success()));
    drop(window);
    let mut window = place.open(&["."]);
    for (key, name) in [("alt+1", "a.txt"), ("alt+2", "b.txt"), ("alt+3", "c.txt")] {
        window.keys(key);
        window.text(key);
        window.keys("ctrl+s");
        window.until("each in its place", || place.read(name) == format!("{key}\n"));
    }
}

#[test]
fn what_saves_itself_anyway_is_closed_without_a_question() {
    let place = Place::new("closing-saved");
    place.write("a.txt", "one\n");
    let mut window = place.open(&["a.txt", "."]);
    // Closed before the delay of auto save has passed.
    window.session.text("new ").unwrap();
    window.session.key("ctrl+w").unwrap();
    window.until("saved on the way out", || place.read("a.txt") == "new one\n");
    window.until("and the tab is gone", || window.session.with(|t| !t.title.starts_with("a.txt")));
}

#[test]
fn a_shortcut_the_terminal_has_no_bytes_for_still_works_there() {
    let place = Place::new("terminal-leaves");
    place.user_file("keybindings.json", r#"[{ "key": "ctrl+shift+y", "command": "workbench.action.files.newUntitledFile" }]"#);
    let mut window = place.open(&["."]);
    window.keys("ctrl+`");
    window.session.settle(std::time::Duration::from_millis(500), std::time::Duration::from_secs(10));
    window.keys("ctrl+shift+y");
    window.shows("Untitled-1");
}
