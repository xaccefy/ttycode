//! The explorer, search and the other trees.

use super::{Place, Window};

/// The middle of a row of the tree, which begins below the folder's name.
fn row(index: u32) -> (u32, u32) {
    (100, 133 + 22 * index)
}

impl Window<'_> {
    fn click(&mut self, (x, y): (u32, u32)) {
        self.session.click(x, y).unwrap();
        self.settle();
    }

    /// Whether a file or folder is there.
    fn there(&self, name: &str) -> bool {
        self.place.project().join(name).exists()
    }

    fn comes(&self, name: &str) {
        self.until(&format!("{name} coming"), || self.there(name));
    }

    fn goes(&self, name: &str) {
        self.until(&format!("{name} going"), || !self.there(name));
    }
}

#[test]
fn files_are_made_named_copied_and_taken_back() {
    let place = Place::new("tree");
    place.write("docs/guide.md", "guide\n");
    place.write("notes.txt", "notes\n");
    let mut window = place.open(&["."]);
    // The name without its ending is what typing replaces.
    window.click(row(1));
    window.keys("ctrl+shift+e f2");
    window.text("words");
    window.keys("enter");
    window.comes("words.txt");
    assert_eq!(place.read("words.txt"), "notes\n");
    // Copies are called as in the original, beside what was copied.
    window.keys("ctrl+c ctrl+v");
    window.comes("words copy.txt");
    window.click(row(2));
    window.keys("ctrl+c ctrl+v");
    window.comes("words copy 2.txt");
    // A new file goes into the folder in focus, with the folders its name has.
    window.click(row(0));
    window.run("explorer.newFile");
    window.text("deep/er/new.txt");
    window.keys("enter");
    window.comes("docs/deep/er/new.txt");
    window.shows("new.txt");
    // What was done last is taken back first, and done again.
    window.keys("ctrl+shift+e ctrl+z enter");
    window.goes("docs/deep/er/new.txt");
    window.keys("ctrl+z enter");
    window.goes("words copy 2.txt");
    window.keys("ctrl+y");
    window.comes("words copy 2.txt");
}

#[test]
fn files_are_moved_with_the_mouse_and_deleted_with_what_is_chosen() {
    let place = Place::new("moving");
    place.write("into/there.txt", "there\n");
    for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
        place.write(name, "\n");
    }
    let mut window = place.open(&["."]);
    // It is asked about first.
    window.drag(row(1), row(0), "");
    assert!(window.there("a.txt"));
    window.keys("enter");
    window.comes("into/a.txt");
    window.goes("a.txt");
    // The folder has opened to show it; closed again b.txt is next. With Ctrl held it is copied,
    // without a question.
    window.run("workbench.files.action.collapseExplorerFolders");
    window.drag(row(1), row(0), "ctrl");
    window.comes("into/b.txt");
    assert!(window.there("b.txt"));
    // Several rows go at once, and nothing else.
    window.run("workbench.files.action.collapseExplorerFolders");
    window.click(row(2));
    window.keys("ctrl+shift+e shift+down shift+delete enter");
    window.goes("c.txt");
    window.goes("d.txt");
    assert!(window.there("b.txt") && window.there("into/there.txt"));
}

#[test]
fn the_tree_follows_what_others_do_and_the_settings() {
    let place = Place::new("following");
    place.settings(r#"{ "explorer.sortOrder": "type", "files.exclude": { "**/*.map": true }, "explorer.fileNesting.enabled": true }"#);
    for name in ["b.ts", "b.js", "b.map", "a.zig"] {
        place.write(name, "\n");
    }
    let mut window = place.open(&["."]);
    // By their endings `ts` comes before `zig`, with the script it makes below it, and what is
    // excluded does not show.
    window.click(row(0));
    window.shows("b.ts");
    window.keys("ctrl+shift+e down down enter");
    window.shows("a.zig");
    window.click(row(1));
    window.shows("b.js");
    // Something new takes its place among them.
    place.write("c.md", "\n");
    std::thread::sleep(std::time::Duration::from_millis(600));
    window.click(row(0));
    window.shows("c.md");
}

#[test]
fn files_are_searched_and_what_was_found_is_replaced() {
    let place = Place::new("search");
    place.write("a.txt", "cat one\nCat two\n");
    place.write("deep/er/b.txt", "a cat\n");
    place.write("deep/c.md", "cat\n");
    let mut window = place.open(&["."]);
    // Only what the patterns name is looked into; the match is gone to with F4.
    window.keys("ctrl+shift+h");
    window.text("cat");
    window.keys("tab");
    window.text("dog");
    window.keys("ctrl+shift+j");
    window.text("*.txt");
    window.keys("enter");
    std::thread::sleep(std::time::Duration::from_millis(400));
    window.keys("f4");
    window.shows("a.txt ↔ a.txt (Replace Preview)");
    window.keys("alt+p f4 f4");
    window.shows("b.txt ↔ b.txt (Replace Preview)");
    // One file is taken out of the results; the next has the keyboard then, and is replaced in.
    window.keys("ctrl+shift+f ctrl+down ctrl+down ctrl+down ctrl+down home delete ctrl+shift+enter");
    window.until("replacing", || place.read("deep/er/b.txt") == "a dog\n");
    assert_eq!((place.read("a.txt"), place.read("deep/c.md")), ("cat one\nCat two\n".into(), "cat\n".into()));
}

#[test]
fn results_follow_what_is_typed_in_the_files() {
    let place = Place::new("live");
    place.write("a.txt", "one\n");
    place.write("b.txt", "needle\n");
    let mut window = place.open(&["b.txt", "."]);
    window.keys("ctrl+shift+f");
    window.text("needle");
    window.keys("enter");
    std::thread::sleep(std::time::Duration::from_millis(400));
    window.keys("ctrl+1 ctrl+home");
    window.text("a needle and a ");
    std::thread::sleep(std::time::Duration::from_millis(500));
    window.settle();
    // There are two of them now, and copying says where.
    window.keys("ctrl+shift+f ctrl+down home ctrl+c");
    let copied = window.session.with(|t| t.clipboard.clone());
    assert_eq!(copied, format!("{}/b.txt\n  1,3: a needle and a needle\n  1,16: a needle and a needle", place.project().display()));
}

#[test]
fn the_open_editors_are_listed_when_asked_for() {
    let place = Place::new("open-editors");
    place.write("a.txt", "one\n");
    place.write("b.txt", "two\n");
    let mut window = place.open(&["."]);
    // The section is not there until its command asks for it.
    window.click(row(0));
    window.click(row(1));
    window.keys("ctrl+k e");
    window.shows("b.txt");
    // Its heading is where the folder's name was, its rows below: a.txt was only looked at, so b.txt
    // took its place and is the only one.
    window.keys("ctrl+n");
    window.text("unsaved words");
    window.settle();
    // A double click on a row goes to its editor.
    window.session.click(100, 133).unwrap();
    window.session.click(100, 133).unwrap();
    window.settle();
    window.shows("b.txt");
    window.keys("ctrl+end");
    window.text("!");
    window.keys("ctrl+s");
    window.until("saving", || place.read("b.txt") == "two\n!");
    // The button before a name closes it: the other one is left.
    window.click((18, 133));
    window.shows("unsaved words");
}
