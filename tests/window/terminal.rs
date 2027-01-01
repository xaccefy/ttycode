//! The terminal inside the window: shells that get what is typed, programs that take the whole
//! screen, and what the window does with what they write.

use std::time::{Duration, Instant};

use vterm::MouseAction;

use super::{Place, Window};

/// A window with a terminal that has the keyboard. Commands tell by files what became of them.
fn terminal<'a>(place: &'a Place, args: &[&str]) -> Window<'a> {
    let mut window = place.open(args);
    window.keys("ctrl+`");
    line(&mut window, "echo ready > ready.txt");
    window.until("the shell", || place.read("ready.txt") == "ready\n");
    window
}

/// Runs a command line.
fn line(window: &mut Window<'_>, text: &str) {
    window.text(text);
    window.keys("enter");
}

/// Runs a program that takes everything typed, up to so many bytes, into `keys.bin`.
fn listen(window: &mut Window<'_>, before: &str, count: usize) {
    line(window, &format!("rm -f keys.bin; stty raw -echo; printf '{before}'; echo > listening; head -c {count} > keys.part; mv keys.part keys.bin; stty sane"));
    let place = window.place;
    window.until("the program", || place.project().join("listening").exists());
    let _ = std::fs::remove_file(place.project().join("listening"));
    std::thread::sleep(Duration::from_millis(50));
}

fn heard(window: &Window<'_>) -> String {
    let file = window.place.project().join("keys.bin");
    window.until("everything typed", || file.exists());
    let bytes = std::fs::read(&file).unwrap();
    String::from_utf8_lossy(&bytes).replace('\x1b', "^")
}

#[test]
fn programs_get_the_keys_they_ask_for() {
    let place = Place::new("keys");
    let mut window = terminal(&place, &["."]);
    // What the editor has for a key does not matter where the shell can use it.
    listen(&mut window, "", 14);
    window.keys("ctrl+s ctrl+d up alt+b ctrl+left backspace");
    assert_eq!(heard(&window), "\x13\x04^[A^b^[1;5D\x7f".to_string());
    // The same in the way of kitty, which tells Escape apart from everything else.
    listen(&mut window, "\\033[>1u", 21);
    window.keys("a escape ctrl+a shift+enter enter");
    assert_eq!(heard(&window), "a^[27u^[97;5u^[13;2u\r".to_string());
    // A paste of several lines is told apart from typing.
    listen(&mut window, "\\033[<u\\033[?2004h", 19);
    window.session.paste("one\ntwo").unwrap();
    assert_eq!(heard(&window), "^[200~one\rtwo^[201~".to_string());
}

#[test]
fn programs_get_the_mouse_if_they_ask_for_it() {
    let place = Place::new("mouse");
    let mut window = terminal(&place, &["."]);
    listen(&mut window, "\\033[?1002h\\033[?1006h", 9 * 2 + 11);
    // The first cell is right of the room for marks.
    let (x, y) = (320 + 4, 624 + 9);
    window.session.mouse(MouseAction::Press, 0, "", x, y).unwrap();
    window.session.mouse(MouseAction::Release, 0, "", x, y).unwrap();
    window.session.mouse(MouseAction::WheelDown, 0, "", x + 84, y).unwrap();
    // One notch is one report, and moving without a button none.
    window.session.mouse(MouseAction::Move, 0, "", x + 200, y).unwrap();
    assert_eq!(heard(&window), "^[<0;1;1M^[<0;1;1m^[<65;11;1M".to_string());
}

#[test]
fn selected_text_is_copied_and_pasted() {
    let place = Place::new("copy");
    let mut window = terminal(&place, &["."]);
    line(&mut window, "clear; echo touch one.txt two");
    window.settle();
    // The first row has what was written; twice on a word takes the word.
    let (x, y) = (320, 624 + 9);
    for _ in 0..2 {
        window.session.click(x + 8 * 8, y).unwrap();
    }
    window.settle();
    window.keys("ctrl+shift+c");
    window.text("touch ");
    window.keys("ctrl+shift+v enter");
    window.until("the word as it was", || place.project().join("one.txt").exists());
    // Several lines are asked about where a shell would run each at once.
    line(&mut window, "clear; printf 'echo a >> two\\necho b >> two\\n'");
    window.settle();
    window.session.mouse(MouseAction::Press, 0, "", x + 2, y).unwrap();
    window.session.mouse(MouseAction::Drag, 0, "", x + 200, y + 19).unwrap();
    window.session.mouse(MouseAction::Release, 0, "", x + 200, y + 19).unwrap();
    window.settle();
    window.keys("ctrl+shift+c ctrl+shift+v");
    assert!(!place.project().join("two").exists(), "not before the question is answered");
    window.keys("enter enter");
    window.until("both lines", || place.read("two") == "a\nb\n");
}

#[test]
fn a_program_that_never_stops_writing_holds_nothing_up() {
    let place = Place::new("flood");
    let mut window = terminal(&place, &["."]);
    let before = window.session.memory().processes.iter().find(|p| p.0 == window.session.pid()).map_or(0, |p| p.2);
    line(&mut window, "yes some words to fill the line with");
    std::thread::sleep(Duration::from_secs(3));
    // The editor still does what it is told, at once.
    let begun = Instant::now();
    window.session.key("ctrl+p").unwrap();
    let calm = window.session.screenshot();
    window.session.wait_until(Duration::from_secs(5), |t| {
        let now = t.screenshot();
        now.pixel(720, 60) != calm.pixel(720, 60) || begun.elapsed() > Duration::from_secs(5)
    });
    assert!(begun.elapsed() < Duration::from_secs(2), "it took {:?}", begun.elapsed());
    window.session.key("escape").unwrap();
    let after = window.session.memory().processes.iter().find(|p| p.0 == window.session.pid()).map_or(0, |p| p.2);
    assert!(after < before + (30 << 20), "it grew from {} to {} MB", before >> 20, after >> 20);
    window.session.key("ctrl+c").unwrap();
    line(&mut window, "echo over > over.txt");
    window.until("the end of it", || place.read("over.txt") == "over\n");
}

#[test]
fn a_terminal_can_be_a_tab_among_the_editors() {
    let place = Place::new("tab");
    place.write("a.txt", "one\n");
    let mut window = place.open(&[".", "a.txt"]);
    window.run("workbench.action.createTerminalEditor");
    line(&mut window, "echo $$ > first.txt");
    window.until("the shell in a tab", || !place.read("first.txt").is_empty());
    // It is the same shell in the panel, and in a tab again.
    window.run("workbench.action.terminal.moveToTerminalPanel");
    line(&mut window, "echo $$ > second.txt");
    window.until("the shell in the panel", || place.read("second.txt") == place.read("first.txt"));
    window.run("workbench.action.terminal.moveToEditor");
    line(&mut window, "echo $$ > third.txt");
    window.until("the shell in a tab again", || place.read("third.txt") == place.read("first.txt"));
    // Closing the tab ends it, and the file is there again.
    let pid = place.read("first.txt").trim().to_string();
    window.keys("ctrl+w");
    window.until("the end of the shell", || !std::path::Path::new(&format!("/proc/{pid}")).exists());
    window.text("x");
    window.keys("ctrl+s");
    window.until("typing in the file", || place.read("a.txt") == "xone\n");
}

#[test]
fn tasks_keep_their_rules() {
    let place = Place::new("rules");
    place.write(
        ".vscode/tasks.json",
        r#"{ "version": "2.0.0", "tasks": [
            {"label": "opens", "type": "shell", "command": "echo opened >> log", "problemMatcher": [], "runOptions": {"runOn": "folderOpen"}},
            {"label": "watch", "type": "shell", "isBackground": true, "command": "echo BEGIN; echo 'a.txt:2:1: error: wrong here'; echo END; sleep 60",
             "problemMatcher": {"owner": "own", "pattern": "$gcc", "background": {"beginsPattern": "^BEGIN", "endsPattern": "^END"}}},
            {"label": "after", "type": "shell", "command": "echo after >> log", "problemMatcher": [], "dependsOn": ["watch"], "presentation": {"close": true}},
            {"label": "bare", "type": "shell", "command": "echo bare >> log"}
        ]}"#,
    );
    let mut window = place.open(&["."]);
    // What begins with the folder asks first.
    assert!(!place.project().join("log").exists());
    // One task goes on once the other did its first round, though that keeps running.
    window.run("workbench.action.tasks.runTask");
    window.text("after");
    window.keys("enter");
    window.until("the task after the first round", || place.read("log") == "after\n");
    // Without a matcher it is asked what to look for; the answer is kept if it is to be.
    window.run("workbench.action.tasks.runTask");
    window.text("bare");
    window.keys("enter");
    window.text("Never scan the task output for this");
    window.keys("enter");
    window.until("the bare task", || place.read("log") == "after\nbare\n");
    assert!(place.read(".vscode/tasks.json").contains("\"problemMatcher\": []"));
    // The last one once more, now without a question.
    window.run("workbench.action.tasks.reRunTask");
    window.until("the bare task again", || place.read("log") == "after\nbare\nbare\n");
}

#[test]
fn the_panel_keeps_its_place_and_its_views() {
    let place = Place::new("panel");
    let mut window = place.open(&["."]);
    let color = |window: &Window<'_>, x: u32, y: u32| {
        let [r, g, b, _] = window.session.screenshot().pixel(x, y);
        [r, g, b]
    };
    let (side, panel) = (color(&window, 100, 700), color(&window, 1000, 700));
    assert_ne!(side, panel);
    // The panel reaches below the side bar.
    window.run("workbench.action.alignPanelJustify");
    window.run("workbench.action.output.toggleOutput");
    assert_eq!(color(&window, 100, 800), panel);
    // It does so after leaving, too.
    window.run("ttycode.quit");
    window.session.wait_until(Duration::from_secs(10), |t| t.graphics.image_count() == 0);
    drop(window);
    let mut window = place.open(&["."]);
    assert_eq!(color(&window, 100, 800), side, "the panel itself does not come back");
    window.run("workbench.action.output.toggleOutput");
    assert_eq!(color(&window, 100, 800), panel);
}
