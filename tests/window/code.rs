//! Writing code: suggestions, renaming, hierarchies, and what language servers tell.

use super::server::{command, formatting_settings, heard, settings};
use super::{Place, Window};

impl Window<'_> {
    /// Puts the cursor at a line and a column.
    fn go(&mut self, place: &str) {
        self.keys("ctrl+g");
        self.text(place);
        self.keys("enter");
        self.pause(400);
    }

    /// Leaves servers and timers time to do their part.
    fn pause(&self, ms: u64) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
        self.settle();
    }

    /// Saves the active file and waits until it holds this text.
    fn saves(&mut self, name: &str, text: &str) {
        self.keys("ctrl+s");
        self.until(&format!("{name} being {text:?}"), || self.place.read(name) == text);
    }
}

#[test]
fn the_box_about_a_name_is_read_with_the_keyboard() {
    let place = Place::new("hover");
    settings(&place, "");
    place.write("a.toy", "def one\n  two\ndef two\n");
    let mut window = place.open(&["a.toy"]);
    window.go("1:5");
    // Shown, then entered: from there Tab goes to the buttons.
    window.keys("ctrl+k ctrl+i");
    window.pause(300);
    window.keys("ctrl+k ctrl+i tab enter");
    window.pause(300);
    window.keys("tab tab enter");
    assert_eq!(window.session.with(|t| t.clipboard.clone()), "one at level 1");
    // It is put away without a trace, and typing goes on.
    window.keys("escape");
    window.text("n");
    window.saves("a.toy", "def none\n  two\ndef two\n");
}

#[test]
fn problems_are_fixed_from_the_bulb_and_the_list() {
    let place = Place::new("fixes");
    settings(&place, "\"editor.codeLens\": false");
    place.write("a.toy", "import b\nimport a\ndef one\n    fixme fixme now\n");
    let mut window = place.open(&["a.toy"]);
    window.until("the server", || heard(&place, &["didOpen", "a.toy"]));
    window.go("4:7");
    // The bulb stands before the text of the line, and opens a list with the first in focus.
    window.session.click(374, 150).unwrap();
    window.pause(300);
    window.keys("enter");
    window.saves("a.toy", "import b\nimport a\ndef one\n    fixed fixme now\n");
    // What is wrong on the same line can be fixed from anywhere in it.
    window.go("4:20");
    window.keys("ctrl+.");
    window.pause(300);
    window.keys("down enter");
    window.saves("a.toy", "import b\nimport a\ndef one\n    fixed  now\n");
    window.keys("shift+alt+o");
    window.pause(300);
    window.saves("a.toy", "import a\nimport b\ndef one\n    fixed  now\n");
    // Only one of the refactorings is possible here, and it is worked out when it is chosen.
    window.go("3:2");
    window.keys("ctrl+shift+r");
    window.pause(300);
    window.keys("enter");
    window.pause(300);
    window.saves("a.toy", "import a\nimport b\nDEF ONE\n    fixed  now\n");
}

#[test]
fn a_missing_server_is_fetched_once_that_is_wanted() {
    let mut place = Place::new("fetch");
    place.bare = true;
    place.write("a.ts", "def one\n");
    // Stands for npm: what it puts there is the server of the tests.
    let server = format!("#!/bin/sh\n{}\n", command(&place));
    std::fs::write(place.root.join("tsc"), server).unwrap();
    place.script("npm", "#!/bin/sh\necho \"$@\" >> \"$HOME/npm.log\"\nwhile [ \"$1\" != --prefix ]; do shift; done\nmkdir -p \"$2/node_modules/.bin\" \"$2/node_modules/typescript/lib\"\n: > \"$2/node_modules/typescript/lib/getExePath.js\"\ncp \"$HOME/../tsc\" \"$2/node_modules/.bin/tsc\"\nchmod +x \"$2/node_modules/.bin/tsc\"\n");
    let asked = || std::fs::read_to_string(place.root.join("home/npm.log")).unwrap_or_default();
    let mut window = place.open(&["a.ts"]);
    window.pause(300);
    assert_eq!(asked(), "", "nobody wanted it yet");
    window.run("notification.acceptPrimaryAction");
    window.until("the server", || heard(&place, &["didOpen", "a.ts"]));
    assert!(asked().contains("--ignore-scripts") && asked().contains("typescript@7"), "{}", asked());
    drop(window);
    // The next time it is there from the start.
    std::fs::remove_file(place.root.join("server.log")).unwrap();
    let window = place.open(&["a.ts"]);
    window.until("the server again", || heard(&place, &["didOpen", "a.ts"]));
    assert_eq!(asked().lines().count(), 1);
}

#[test]
fn json_has_help_without_a_server() {
    let place = Place::new("json");
    place.settings("{\"json.schemaDownload.enable\": false}");
    place.write(".vscode/settings.json", "{}\n");
    place.write("a.json", "{\"b\":[1,{\"c\":null}],\"a\":\"x\"}\n");
    let mut window = place.open(&["a.json"]);
    window.keys("ctrl+shift+i");
    window.pause(300);
    window.saves("a.json", "{\n    \"b\": [\n        1,\n        {\n            \"c\": null\n        }\n    ],\n    \"a\": \"x\"\n}\n");
    // The settings are known by name, with their values.
    drop(window);
    let mut window = place.open(&[".vscode/settings.json"]);
    window.go("1:2");
    window.text("\"editor.wordWr");
    window.pause(400);
    window.keys("enter");
    window.pause(400);
    window.keys("down enter");
    window.saves(".vscode/settings.json", "{\"editor.wordWrap\": \"off\"}\n");
}

#[test]
fn completions_are_chosen_and_taken() {
    let place = Place::new("suggest");
    settings(&place, "\"editor.codeLens\": false, \"editor.quickSuggestions\": false");
    place.write("a.toy", "\ndef first\ndef second\n");
    place.write("b.toy", "def distant\n");
    let mut window = place.open(&["a.toy"]);
    window.until("the server", || heard(&place, &["didOpen", "a.toy"]));
    let ask = |window: &mut Window<'_>, text: &str| {
        window.text(text);
        window.keys("ctrl+space");
        window.pause(200);
    };
    // Letters may be swapped, and the import comes although it is not known yet.
    window.go("1:1");
    ask(&mut window, "dsi");
    window.keys("enter");
    window.pause(1600);
    window.saves("a.toy", "import b\ndistant\ndef first\ndef second\n");
    window.keys("ctrl+z ctrl+z");
    window.pause(100);
    window.saves("a.toy", "dsi\ndef first\ndef second\n");
    // Another one of the list, taken by what is typed next.
    // The line is emptied and not the file, so that what it defines stays known.
    window.go("1:1");
    window.keys("end shift+home delete ctrl+space");
    window.pause(200);
    window.keys("down");
    window.text("(");
    window.saves("a.toy", "first()\ndef first\ndef second\n");
    // The server is still busy telling of the one that had the focus first.
    window.pause(1600);
    // After a point the one the server prefers.
    window.keys("ctrl+a");
    window.text("one.");
    window.pause(300);
    window.keys("tab");
    window.saves("a.toy", "one.far");
    // With shift the rest of the word goes, too.
    window.keys("ctrl+a");
    window.text("def second\nseXY");
    window.keys("left left ctrl+space");
    window.pause(200);
    window.keys("shift+enter");
    window.saves("a.toy", "def second\nsecond");
    // The choices of a snippet are a list of their own.
    window.keys("ctrl+a");
    ask(&mut window, "rep");
    window.keys("enter");
    window.pause(200);
    window.keys("down enter");
    window.text("!");
    window.saves("a.toy", "repeat slow times!");
}

#[test]
fn a_member_reached_with_brackets_does_not_come_first() {
    let place = Place::new("suggest-brackets");
    settings(&place, "\"editor.codeLens\": false, \"editor.quickSuggestions\": false");
    place.write("a.toy", "");
    let mut window = place.open(&["a.toy"]);
    window.until("the server", || heard(&place, &["didOpen", "a.toy"]));
    window.text("box.");
    window.pause(400);
    window.keys("enter");
    window.saves("a.toy", "box.lid");
    // Its name still finds it.
    window.keys("ctrl+a");
    window.text("box.");
    window.pause(400);
    window.text("od");
    window.pause(200);
    window.keys("enter");
    window.saves("a.toy", "box[\"odd one\"]");
}

#[test]
fn one_of_two_formatters_is_chosen_and_kept() {
    let place = Place::new("formatters");
    formatting_settings(&place);
    place.write("a.toy", "text\n");
    let mut window = place.open(&["a.toy"]);
    let both = || heard_twice(&place);
    window.until("both servers", both);
    window.pause(400);
    // Neither is named yet: the dialog asks, and what is picked then formats.
    window.run("editor.action.formatDocument");
    window.keys("enter");
    window.text("other");
    window.keys("enter");
    window.pause(400);
    window.keys("ctrl+s");
    window.saves("a.toy", "other text\n");
    let written = || std::fs::read_to_string(place.root.join("home/.local/share/ttycode/vscode/user-data/User/settings.json")).unwrap_or_default();
    assert!(written().contains("\"editor.defaultFormatter\": \"other\""), "{}", written());
    window.run("editor.action.formatDocument");
    window.pause(400);
    window.keys("ctrl+s");
    window.saves("a.toy", "other other text\n");
    // "Format Document With..." takes another one once, and leaves the setting alone.
    window.run("editor.action.formatDocument.multiple");
    window.text("toy");
    window.keys("enter");
    window.pause(400);
    window.keys("ctrl+s");
    window.saves("a.toy", "toy other other text\n");
    assert!(written().contains("\"editor.defaultFormatter\": \"other\""));
}

fn heard_twice(place: &Place) -> bool {
    super::server::told(place).iter().filter(|line| line.starts_with("textDocument/didOpen")).count() == 2
}

#[test]
fn calls_and_types_are_followed_in_the_peek_view() {
    let place = Place::new("hierarchy");
    settings(&place, "\"editor.codeLens\": false");
    place.write("a.toy", "def base\n\ndef middle\n  base\ndef top\n  middle\n\nclass Animal\nclass Dog < Animal\n");
    let mut window = place.open(&["a.toy"]);
    window.until("the server", || heard(&place, &["didOpen", "a.toy"]));
    window.pause(400);
    window.go("1:5");
    // The callers first: "middle", and what calls that once it is opened.
    window.keys("shift+alt+h");
    window.until("the callers", || heard(&place, &["incomingCalls", "\"base\""]));
    window.keys("right");
    window.until("their callers", || heard(&place, &["incomingCalls", "\"middle\""]));
    window.keys("down enter");
    window.text(">");
    window.saves("a.toy", "def base\n\ndef middle\n  base\ndef >top\n  middle\n\nclass Animal\nclass Dog < Animal\n");
    window.keys("ctrl+z ctrl+s");
    // The same key turns it around.
    window.go("3:5");
    window.keys("shift+alt+h");
    window.pause(300);
    window.keys("shift+alt+h");
    window.until("the calls", || heard(&place, &["outgoingCalls", "\"middle\""]));
    window.pause(300);
    window.keys("enter");
    window.text(">");
    window.saves("a.toy", "def >base\n\ndef middle\n  base\ndef top\n  middle\n\nclass Animal\nclass Dog < Animal\n");
    window.keys("ctrl+z ctrl+s");
    window.go("8:8");
    window.run("editor.showTypeHierarchy");
    window.until("the subtypes", || heard(&place, &["typeHierarchy/subtypes", "Animal"]));
    window.pause(300);
    window.keys("enter");
    window.text(">");
    window.saves("a.toy", "def base\n\ndef middle\n  base\ndef top\n  middle\n\nclass Animal\nclass >Dog < Animal\n");
}
