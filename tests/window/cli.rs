//! What the command line does, alone and with a window that is open.

use std::path::Path;
use std::time::Duration;

use vterm::Config;

use super::Place;

#[test]
fn files_open_in_the_window_that_is_there() {
    let place = Place::new("ipc");
    place.write("a.txt", "one\ntwo\nthree\n");
    place.write("b.txt", "bee\n");
    std::fs::create_dir_all(place.root.join("more")).unwrap();
    let mut window = place.open(&["."]);
    let socket = window.socket();
    let inside = [("TTYCODE_IPC", socket.as_str())];
    assert!(place.ttycode(&["--goto", "a.txt:2:2"], &inside).0);
    window.settle();
    window.text("X");
    window.keys("ctrl+s");
    window.until("the text at the place", || place.read("a.txt") == "one\ntXwo\nthree\n");
    // Something else waits for the file to be closed.
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| place.ttycode(&["--wait", "b.txt"], &inside));
        std::thread::sleep(Duration::from_millis(700));
        window.settle();
        assert!(!waiting.is_finished(), "the file is open still");
        window.text("a ");
        window.keys("ctrl+s ctrl+w");
        assert!(waiting.join().unwrap().0);
    });
    assert_eq!(place.read("b.txt"), "a bee\n");
    assert!(place.ttycode(&["--add", "../more"], &inside).0);
    assert!(place.ttycode(&["--diff", "a.txt", "b.txt"], &inside).0);
    let (fine, text) = place.ttycode(&["--shutdown"], &[]);
    assert!(fine && text.contains("closed 1 window"), "{text}");
    assert!(window.session.wait_exit(Duration::from_secs(5)).is_some_and(|s| s.success()));
}

/// An archive with files that are not compressed.
pub fn archive(files: &[(&str, &str)]) -> Vec<u8> {
    let sum = |bytes: &[u8]| {
        !bytes.iter().fold(!0u32, |mut crc, byte| {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 { crc >> 1 ^ 0xedb8_8320 } else { crc >> 1 };
            }
            crc
        })
    };
    let (mut out, mut list) = (Vec::new(), Vec::new());
    for (name, text) in files {
        let at = out.len() as u32;
        let mut head = Vec::new();
        for n in [20u16, 0, 0, 0, 0] {
            head.extend(n.to_le_bytes());
        }
        for n in [sum(text.as_bytes()), text.len() as u32, text.len() as u32] {
            head.extend(n.to_le_bytes());
        }
        head.extend((name.len() as u16).to_le_bytes());
        head.extend(0u16.to_le_bytes());
        out.extend(b"PK\x03\x04");
        out.extend(&head);
        out.extend(name.as_bytes());
        out.extend(text.as_bytes());
        list.extend(b"PK\x01\x02\x14\x00");
        list.extend(&head);
        list.extend([0u8; 10]);
        list.extend(at.to_le_bytes());
        list.extend(name.as_bytes());
    }
    let start = out.len() as u32;
    let count = files.len() as u16;
    out.extend(&list);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend((list.len() as u32).to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend([0, 0]);
    out
}

#[test]
fn an_extension_is_installed_used_and_removed() {
    let place = Place::new("vsix");
    let package = r##"{"name": "paper", "publisher": "test", "version": "1.2.0", "engines": {"vscode": "*"}, "contributes": {
        "themes": [{"label": "Paper", "uiTheme": "vs", "path": "./paper.json"}],
        "languages": [{"id": "ink", "extensions": [".ink"], "aliases": ["Ink"]}],
        "snippets": [{"language": "ink", "path": "./ink.json"}]}}"##;
    let theme = r##"{"name": "Paper", "type": "light", "colors": {"editor.background": "#fdf6e3"}, "tokenColors": []}"##;
    let snippets = r#"{"Hello": {"prefix": "hello", "body": "Hello ${1:you}!$0"}}"#;
    let file = place.root.join("paper.vsix");
    std::fs::write(&file, archive(&[("extension/package.json", package), ("extension/paper.json", theme), ("extension/ink.json", snippets)])).unwrap();
    let (fine, text) = place.ttycode(&["--install-extension", &file.display().to_string()], &[]);
    assert_eq!((fine, text.as_str()), (true, "Installing extensions...\nExtension 'paper.vsix' was successfully installed.\nopen ttycode again to pick it up\n"));
    assert_eq!(place.ttycode(&["--list-extensions", "--show-versions"], &[]), (true, "test.paper@1.2.0\n".into()));

    place.settings(r#"{"workbench.colorTheme": "Paper"}"#);
    place.write("a.ink", "");
    let mut window = place.open(&["a.ink"]);
    window.text("hello");
    window.keys("tab");
    window.text("world");
    window.keys("ctrl+s");
    window.until("the snippet", || place.read("a.ink").starts_with("Hello world!"));
    assert_eq!(window.background(), [0xfd, 0xf6, 0xe3]);
    drop(window);
    let (fine, text) = place.ttycode(&["--uninstall-extension", "test.paper"], &[]);
    assert_eq!((fine, text.as_str()), (true, "Uninstalling test.paper...\nExtension 'test.paper' was successfully uninstalled!\n"));
    assert_eq!(place.ttycode(&["--list-extensions"], &[]).1, "");
    let (fine, text) = place.ttycode(&["--uninstall-extension", "test.paper"], &[]);
    assert!(!fine && text.starts_with("Extension 'test.paper' is not installed.\nMake sure you use the full extension ID"), "{text}");
}

#[test]
fn a_theme_is_set_from_a_file_and_taken_back() {
    let place = Place::new("theme");
    place.write("a.txt", "one\n");
    place.write("red.json", r##"{"type": "dark", "colors": {"editor.background": "#401010"}, "tokenColors": []}"##);
    let window = place.open(&["a.txt"]);
    let before = window.background();
    let (fine, text) = place.ttycode(&["--theme", "red.json"], &[]);
    assert!(fine, "{text}");
    window.until("the new color", || window.background() == [0x40, 0x10, 0x10]);
    assert!(place.ttycode(&["--theme"], &[]).0);
    window.until("the old color", || window.background() == before);
    assert!(!place.ttycode(&["--theme", "nowhere.json"], &[]).0);
    assert!(!place.ttycode(&["--theme", "a.txt"], &[]).0);
}

#[test]
fn another_editor_is_brought_over() {
    let place = Place::new("import");
    let write = |path: &str, text: &str| {
        let path = place.root.join("home").join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(".config/Code/User/globalStorage/state.vscdb", "");
    write(".config/Code/User/settings.json", "{\n  // Mine\n  \"editor.tabSize\": 3,\n  \"workbench.colorTheme\": \"Theirs\",\n}");
    write(".config/Code/User/keybindings.json", r#"[{"key": "ctrl+alt+9", "command": "workbench.action.files.saveAll"}]"#);
    write(".config/Code/User/snippets/rust.json", "{}");
    write(".vscode/extensions/extensions.json", r#"[{"identifier": {"id": "a.b"}, "version": "1.0.0", "relativeLocation": "a.b-1.0.0"}]"#);
    write(".vscode/extensions/a.b-1.0.0/package.json", r#"{"name": "b", "publisher": "a", "version": "1.0.0", "engines": {"vscode": "*"}}"#);
    let (fine, text) = place.ttycode(&["--import"], &[]);
    assert!(fine && text.contains("Code") && text.contains("1 extensions, settings, keybindings, 1 snippet files"), "{text}");
    let (fine, text) = place.ttycode(&["--import", "code"], &[]);
    assert!(fine && text.contains("extensions") && text.contains("1 copied"), "{text}");
    assert_eq!(place.ttycode(&["--list-extensions"], &[]).1, "a.b\n");
    let (_, skill) = place.ttycode(&["--skill"], &[]);
    let file = skill.lines().find_map(|l| l.strip_prefix("- ")?.split(" — settings").next().filter(|p| p.ends_with("settings.json"))).unwrap().to_string();
    let settings = std::fs::read_to_string(file).unwrap();
    assert!(settings.contains("\"editor.tabSize\": 3") && !settings.contains("Theirs"), "{settings}");
}

#[test]
fn the_original_is_imported_with_its_names_changed() {
    let place = Place::new("import-original");
    let write = |path: &str, text: &str| {
        let path = place.root.join("home/.local/share").join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("tode/vscode/user-data/User/settings.json", r#"{"editor.tabSize": 3, "tode.transparent": true}"#);
    write("tode/vscode/user-data/User/keybindings.json", r#"[{"key": "ctrl+alt+9", "command": "tode.quit", "when": "!tode.transparent"}]"#);
    let (fine, text) = place.ttycode(&["--import", "tode"], &[]);
    assert!(fine && text.contains("2 entries"), "{text}");
    let own = |name: &str| std::fs::read_to_string(place.root.join("home/.local/share/ttycode/vscode/user-data/User").join(name)).unwrap();
    let settings = own("settings.json");
    assert!(settings.contains("\"ttycode.transparent\": true") && settings.contains("\"editor.tabSize\": 3"), "{settings}");
    let keys = own("keybindings.json");
    assert!(keys.contains("\"ttycode.quit\"") && keys.contains("\"!ttycode.transparent\""), "{keys}");
    assert!(place.root.join("home/.local/share/tode/vscode/user-data/User/settings.json").exists(), "nothing of theirs is changed");
}

#[test]
fn files_of_another_machine_are_worked_on() {
    let place = Place::new("ssh");
    place.write("far/a.txt", "far\n");
    // Stands for ssh: it opens and closes the connection, and runs what it is given here.
    place.script("ssh", "#!/bin/sh\necho \"$@\" >> \"$HOME/ssh.log\"\nfor last; do :; done\ncase \" $* \" in\n  *\" -N \"*|*\" -O \"*) exit 0;;\nesac\nexec sh -c \"$last\"\n");
    let far = place.project().join("far").display().to_string();
    let mut window = place.open(&["--ssh", "me@far", &far]);
    window.run("workbench.action.files.openFile");
    window.text("a.txt");
    window.keys("enter");
    window.text("so ");
    window.keys("ctrl+s");
    window.until("the text there", || place.read("far/a.txt") == "so far\n");
    window.keys("ctrl+q");
    window.keys("enter");
    assert!(window.session.wait_exit(Duration::from_secs(5)).is_some());
    let log = std::fs::read_to_string(place.root.join("home/ssh.log")).unwrap();
    assert!(log.lines().next().unwrap().starts_with("-f -N ") && log.lines().next().unwrap().ends_with(" me@far") && log.lines().last().unwrap().contains("-O exit"), "{log}");
    let (fine, text) = place.ttycode(&["--ssh", "me@far", "--list-extensions"], &[]);
    assert!(!fine && text.contains("does not apply"), "{text}");
}

#[test]
fn another_pane_is_opened_by_the_terminal() {
    let place = Place::new("split");
    place.script("tmux", "#!/bin/sh\nfor a; do echo \"$a\"; done > \"$HOME/tmux.log\"\n");
    let inside = [("TMUX", "/tmp/x,1,0"), ("TMUX_PANE", "%4")];
    let (fine, text) = place.ttycode(&["--split", "left", "--size", "0.3", "a b.txt"], &inside);
    assert!(fine, "{text}");
    let log = std::fs::read_to_string(place.root.join("home/tmux.log")).unwrap();
    let words: Vec<&str> = log.lines().collect();
    assert_eq!(&words[..7], ["split-window", "-h", "-b", "-l", "30%", "-t", "%4"]);
    assert!(words[7].ends_with("a b.txt'"), "{log}");
    assert_eq!(place.ttycode(&["--split", "right"], &[("TERM_PROGRAM", "foot")]), (false, "unrecognized terminal\n".into()));
    assert!(!place.ttycode(&["--split", "sideways"], &inside).0);
}

#[test]
fn unsaved_text_is_there_again_when_the_terminal_goes_away() {
    let place = Place::new("hangup");
    place.write("a.txt", "one\n");
    let mut window = place.open(&["a.txt"]);
    window.text("unsaved ");
    place.command(Path::new("/"), "kill", &["-HUP", &window.session.pid().to_string()]);
    assert!(window.session.wait_exit(Duration::from_secs(5)).is_some());
    drop(window);
    assert_eq!(place.read("a.txt"), "one\n");
    let mut window = place.open(&["a.txt"]);
    window.settle();
    window.keys("ctrl+s");
    window.until("the text of before", || place.read("a.txt") == "unsaved one\n");
}

#[test]
fn uninstalling_takes_everything_away() {
    let place = Place::new("uninstall");
    place.write("a.txt", "one\n");
    drop(place.open(&["a.txt"]));
    let home = place.root.join("home");
    assert!(home.join(".local/share/ttycode").exists());
    assert!(!place.ttycode(&["--uninstall"], &[]).0, "it asks first");
    let (fine, text) = place.ttycode(&["--uninstall", "--yes"], &[]);
    assert!(fine && text.contains("done"), "{text}");
    assert!(!home.join(".local/share/ttycode").exists() && !home.join(".local/state/ttycode").exists() && !home.join(".cache/ttycode").exists());
    assert_eq!(place.read("a.txt"), "one\n");
}

#[test]
fn a_terminal_without_pictures_is_told_about() {
    let place = Place::new("plain");
    for (args, said) in [(&["--version"][..], env!("CARGO_PKG_VERSION")), (&["--help"], "Usage: ttycode"), (&["--timing"], "no timing recorded yet"), (&["--upgrade"], "github.com/xaccefy/ttycode/releases"), (&["--bogus"], "unknown option --bogus"), (&["-"], "unknown option -")] {
        let (_, text) = place.ttycode(args, &[]);
        assert!(text.contains(said), "{args:?}: {text}");
    }
    let mut session = place.terminal(&place.project(), &["."], Config { graphics: false, ..Config::default() });
    let status = session.wait_exit(Duration::from_secs(10)).expect("it ends");
    assert_eq!(status.code(), Some(1));
    let said = session.with(|t| t.text.clone());
    assert!(said.contains("Unsupported terminal: this terminal cannot display graphics") && said.contains("https://ghostty.org/download"), "{said}");
}

#[test]
fn an_editor_to_import_from_is_picked_with_the_arrows() {
    let place = Place::new("pick");
    for (name, size) in [("Code", 3), ("Cursor", 5)] {
        let user = place.root.join("home/.config").join(name).join("User");
        std::fs::create_dir_all(user.join("globalStorage")).unwrap();
        std::fs::write(user.join("settings.json"), format!("{{\"editor.tabSize\": {size}}}")).unwrap();
        std::fs::write(user.join("globalStorage/state.vscdb"), "").unwrap();
        // The one used last comes first.
        std::thread::sleep(Duration::from_millis(20));
    }
    let settings = place.root.join("home/.local/share/ttycode/vscode/user-data/User/settings.json");
    let shown = |session: &vterm::Session, what: &str| assert!(session.wait_until(Duration::from_secs(10), |t| t.text.contains(what)), "{what:?} is missing: {}", session.with(|t| t.text.clone()));
    let mut session = place.terminal(&place.project(), &["--import"], Config::default());
    shown(&session, "Import from which editor?");
    session.key("escape").unwrap();
    shown(&session, "cancelled");
    assert!(session.wait_exit(Duration::from_secs(5)).is_some_and(|s| s.success()) && !settings.exists());
    session = place.terminal(&place.project(), &["--import"], Config::default());
    shown(&session, "Code");
    session.key("down").unwrap();
    session.key("enter").unwrap();
    shown(&session, "importing from Code");
    assert!(session.wait_exit(Duration::from_secs(5)).is_some_and(|s| s.success()));
    assert!(std::fs::read_to_string(settings).unwrap().contains("\"editor.tabSize\": 3"));
}

#[test]
fn a_window_nobody_touches_rests() {
    let place = Place::new("idle");
    let line = "fn long(value: usize) -> usize { value + 1 } // a line like others\n";
    place.write("long.rs", &line.repeat(3000));
    let mut window = place.open(&["long.rs", "."]);
    window.keys("ctrl+end ctrl+home");
    // The lines out of sight are colored first.
    let busy = |window: &super::Window<'_>| {
        let before = window.session.processor_time().0;
        std::thread::sleep(Duration::from_millis(1000));
        window.session.processor_time().0.saturating_sub(before)
    };
    let mut used = busy(&window);
    for _ in 0..15 {
        if used < Duration::from_millis(20) {
            break;
        }
        used = busy(&window);
    }
    assert!(used < Duration::from_millis(20), "{used:?} of every second are used for nothing");
    // Nothing is left behind by frames that were shown.
    let before = window.session.memory().proportional;
    for _ in 0..8 {
        window.keys("enter enter enter enter enter backspace backspace backspace backspace backspace");
    }
    let grown = window.session.memory().proportional.saturating_sub(before);
    assert!(grown < 12 << 20, "{} KB more after 80 keys", grown >> 10);
}

#[test]
fn git_has_its_messages_written_in_the_window() {
    let place = Place::new("editor");
    place.write("a.txt", "one\n");
    place.git(&["init", "-q"]);
    place.git(&["add", "."]);
    place.git(&["commit", "-qm", "first"]);
    place.write("a.txt", "two\n");
    let mut window = place.open(&["."]);
    window.keys("ctrl+`");
    std::thread::sleep(Duration::from_millis(500));
    // As someone would set it up in their shell.
    window.text(&format!("EDITOR='{} --wait' git commit -a; echo done > said", env!("CARGO_BIN_EXE_ttycode")));
    window.keys("enter");
    window.until("the message file", || place.project().join(".git/COMMIT_EDITMSG").exists());
    std::thread::sleep(Duration::from_millis(800));
    window.settle();
    assert!(!place.project().join("said").exists(), "git waits for the message");
    window.text("Written here");
    window.keys("ctrl+s ctrl+w");
    window.until("the commit", || place.project().join("said").exists());
    assert_eq!(place.git(&["log", "-1", "--format=%s"]), "Written here");
}

#[test]
fn the_first_start_offers_to_bring_things_over() {
    let place = Place::new("first");
    place.write("a.txt", "one\n");
    let user = place.root.join("home/.config/Code/User");
    std::fs::create_dir_all(user.join("globalStorage")).unwrap();
    std::fs::write(user.join("globalStorage/state.vscdb"), "").unwrap();
    std::fs::write(user.join("settings.json"), "{\"editor.fontSize\": 17}").unwrap();
    let settings = place.root.join("home/.local/share/ttycode/vscode/user-data/User/settings.json");
    let mut window = place.open(&["a.txt"]);
    // What is typed is not for the file behind the page.
    window.text("x");
    window.keys("enter");
    window.until("the import", || std::fs::read_to_string(&settings).is_ok_and(|t| t.contains("17")));
    window.keys("enter");
    window.text("then ");
    window.keys("ctrl+s");
    window.until("the text", || place.read("a.txt") == "then one\n");
    drop(window);
    // It is asked once.
    let mut window = place.open(&["a.txt"]);
    window.text("now ");
    window.keys("ctrl+s");
    window.until("the text", || place.read("a.txt").contains("now "));
}

#[test]
fn shortcuts_are_taken_from_the_terminal_and_given_back() {
    let place = Place::new("shortcuts");
    // Says it is ghostty, and finds a program that lists shortcuts as ghostty does.
    place.script("ghostty", "#!/bin/sh\n[ \"$1\" = +list-keybinds ] && printf 'keybind = ctrl+shift+t=new_tab\\nkeybind = ctrl+shift+p=toggle_command_palette\\n'\n");
    let run = |args: &[&str]| place.ttycode(args, &[("TERM_PROGRAM", "ghostty")]);
    assert_eq!(run(&["--shortcut-setup"]).1, "run ttycode --shortcut-setup in a terminal to continue\n");
    assert_eq!(run(&["--shortcut-setup", "--undo"]).1, "nothing to undo\n");
    let config = place.root.join("home/.config/ghostty/config");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(&config, "font-size = 12\n").unwrap();
    let mut session = place.terminal_with(&["--shortcut-setup"], &[("TERM_PROGRAM", "ghostty")]);
    assert!(session.wait_until(Duration::from_secs(10), |t| t.graphics.image_count() > 0));
    session.settle(Duration::from_millis(300), Duration::from_secs(10));
    // The first shortcut goes to the editor, then Apply.
    for key in ["down", "down", "enter", "up", "up", "enter"] {
        session.key(key).unwrap();
        session.settle(Duration::from_millis(60), Duration::from_secs(5));
    }
    session.settle(Duration::from_millis(300), Duration::from_secs(10));
    let ours = std::fs::read_to_string(place.root.join("home/.config/ghostty/ttycode/keybinds.ghostty")).unwrap();
    assert_eq!(ours.lines().skip(1).collect::<Vec<_>>(), ["keybind = ctrl+shift+p=unbind"]);
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "font-size = 12\nconfig-file = ?ttycode/keybinds.ghostty\n");
    drop(session);
    let (fine, text) = run(&["--shortcut-setup", "--undo"]);
    assert!(fine && text.starts_with("removed ttycode's Ghostty overrides\nreload ghostty"), "{text}");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "font-size = 12\n");
}

#[test]
fn a_lost_connection_comes_back() {
    let place = Place::new("lost");
    place.write("a.txt", "far\n");
    // Stands for ssh: notes who holds the connection, and asks for a passphrase to open another.
    place.script(
        "ssh",
        "#!/bin/sh\nfor last; do :; done\ncase \" $* \" in\n  *\" -O \"*) exit 0;;\n  *\" -N \"*)\n    [ -e \"$HOME/hold\" ] || exit 0\n    [ -e \"$HOME/down\" ] && exit 255\n    [ \"$($SSH_ASKPASS 'Enter passphrase for key')\" = open ] && exit 0\n    echo 'Permission denied (publickey).' >&2; exit 255;;\n  *\"exec cat\"*) echo $$ > \"$HOME/hold\"; exec cat;;\nesac\nexec sh -c \"$last\"\n",
    );
    let project = place.project().display().to_string();
    let mut window = place.open(&["--ssh", "me@far", &format!("{project}/a.txt")]);
    let hold = place.root.join("home/hold");
    window.until("the connection", || std::fs::read_to_string(&hold).is_ok_and(|t| t.ends_with('\n')));
    std::fs::write(place.root.join("home/down"), "").unwrap();
    let holder = std::fs::read_to_string(&hold).unwrap();
    place.command(Path::new("/"), "kill", &[holder.trim()]);
    std::thread::sleep(Duration::from_millis(500));
    window.settle();
    window.text("x");
    window.keys("ctrl+s");
    assert_eq!(place.read("a.txt"), "far\n", "nothing is written without a connection");
    std::fs::remove_file(place.root.join("home/down")).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    window.settle();
    window.text("open");
    window.keys("enter");
    window.until("a new connection", || std::fs::read_to_string(&hold).is_ok_and(|t| t.ends_with('\n') && t != holder));
    window.keys("ctrl+s");
    window.until("the text there", || place.read("a.txt") == "xfar\n");
}

#[test]
fn colors_follow_those_of_the_terminal() {
    let place = Place::new("colors");
    place.write("a.txt", "one\n");
    let mut window = place.open(&["a.txt"]);
    assert_eq!(window.background(), [13, 15, 19]);
    window.session.set_colors([250, 251, 252], [20, 20, 20]).unwrap();
    window.until("the light color", || window.background() == [250, 251, 252]);
    window.session.set_colors([30, 20, 10], [220, 220, 220]).unwrap();
    window.until("the dark color", || window.background() == [30, 20, 10]);
}

#[test]
fn a_browser_is_served_until_shutdown() {
    use std::io::{Read, Write};
    let place = Place::new("serve");
    let (fine, text) = place.ttycode(&["--serve", "."], &[]);
    let address = text.trim().strip_prefix("READY http://").unwrap_or_else(|| panic!("{text}")).to_string();
    assert!(fine);
    let (host, path) = address.split_once('/').unwrap();
    let ask = |path: &str| {
        let mut stream = std::net::TcpStream::connect(host).unwrap();
        write!(stream, "GET /{path} HTTP/1.1\r\nhost: {host}\r\n\r\n").unwrap();
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer);
        answer
    };
    assert!(ask(path).starts_with("HTTP/1.1 200 OK") && ask("?token=guess").starts_with("HTTP/1.1 403"));
    assert_eq!(place.ttycode(&["--shutdown"], &[]), (true, "ttycode stopped\n".into()));
    let gone = (0..200).any(|_| {
        std::thread::sleep(Duration::from_millis(10));
        std::net::TcpStream::connect(host).is_err()
    });
    assert!(gone, "it still serves");
    assert_eq!(place.ttycode(&["--shutdown"], &[]).1, "nothing was running\n");
}

#[test]
fn the_terminal_is_in_order_however_it_ends() {
    use std::io::Write;
    for crash in [false, true] {
        let place = Place::new("ends");
        place.write("a.txt", "one\n");
        let mut window = place.open(&["a.txt"]);
        window.text("unsaved ");
        assert!(window.session.with(|t| t.modes.contains(&1049) && !t.keyboard.is_empty()));
        if crash {
            let mut socket = std::os::unix::net::UnixStream::connect(window.socket()).unwrap();
            socket.write_all(b"{\"view\": \"crash\"}\n").unwrap();
        } else {
            place.command(Path::new("/"), "kill", &["-TERM", &window.session.pid().to_string()]);
        }
        let status = window.session.wait_exit(Duration::from_secs(10)).expect("it ends");
        assert_eq!(status.code(), Some(if crash { 1 } else { 130 }));
        let (modes, keyboard, images, text) = window.session.with(|t| (t.modes.clone(), t.keyboard.clone(), t.graphics.placement_count(), t.text.clone()));
        // All that is left is the cursor.
        assert!(modes.iter().all(|m| *m == 25) && keyboard.is_empty() && images == 0, "{modes:?} {keyboard:?} {images}");
        assert_eq!(text.contains("something went wrong: asked to crash"), crash, "{text}");
        drop(window);
        let mut window = place.open(&["a.txt"]);
        window.keys("ctrl+s");
        window.until("the text of before", || place.read("a.txt") == "unsaved one\n");
    }
}
