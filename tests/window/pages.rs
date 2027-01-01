//! Settings, shortcuts, extensions, previews and pictures.

use std::io::{BufRead, BufReader, Read, Write};
use std::sync::{Arc, Mutex};

use crate::Place;

/// A gallery on this machine that knows one extension, a color theme, in the version it is told.
fn gallery(place: &mut Place, version: &'static str) -> Arc<Mutex<&'static str>> {
    let newest = Arc::new(Mutex::new(version));
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", server.local_addr().unwrap());
    let service = serde_json::json!({"serviceUrl": address, "itemUrl": format!("{address}/item")}).to_string();
    place.more.push(("EXTENSIONS_GALLERY".into(), service));
    let known = newest.clone();
    std::thread::spawn(move || {
        for stream in server.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let mut head = Vec::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                head.push(line.to_lowercase());
            }
            let length = head.iter().find_map(|l| l.strip_prefix("content-length:")?.trim().parse().ok()).unwrap_or(0);
            let mut body = vec![0; length];
            let _ = reader.read_exact(&mut body);
            let version = *known.lock().unwrap();
            let asks = head.first().is_some_and(|l| l.contains("/extensionquery"));
            let answer = if asks { listing(&address, version).into_bytes() } else { package(version) };
            let _ = write!(reader.get_mut(), "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", answer.len());
            let _ = reader.get_mut().write_all(&answer);
        }
    });
    newest
}

fn listing(address: &str, version: &str) -> String {
    serde_json::json!({"results": [{"extensions": [{
        "publisher": {"publisherName": "test", "displayName": "Test"}, "extensionName": "paper", "displayName": "Paper",
        "shortDescription": "A theme", "statistics": [{"statisticName": "install", "value": 1234}],
        "versions": [{"version": version, "targetPlatform": "universal", "files": [{"assetType": "Microsoft.VisualStudio.Services.VSIXPackage", "source": format!("{address}/package")}]}]
    }], "resultMetadata": [{"metadataType": "ResultCount", "metadataItems": [{"name": "TotalCount", "count": 1}]}]}]})
    .to_string()
}

fn package(version: &str) -> Vec<u8> {
    let manifest = format!(r#"{{"name": "paper", "publisher": "test", "version": "{version}", "engines": {{"vscode": "*"}}, "contributes": {{"themes": [{{"label": "Paper", "uiTheme": "vs", "path": "./paper.json"}}]}}}}"#);
    let color = if version == "1.0.0" { "#fdf6e3" } else { "#e3f6fd" };
    let theme = format!(r##"{{"type": "light", "colors": {{"editor.background": "{color}"}}, "tokenColors": []}}"##);
    crate::cli::archive(&[("extension/package.json", &manifest), ("extension/paper.json", &theme)])
}

#[test]
fn an_extension_from_the_gallery_is_installed_and_updated() {
    let mut place = Place::new("gallery");
    let newest = gallery(&mut place, "1.0.0");
    place.settings(r#"{"extensions.autoUpdate": false, "extensions.ignoreRecommendations": true}"#);
    place.write("a.txt", "one\n");
    place.write(".vscode/extensions.json", r#"{"recommendations": ["test.paper"]}"#);
    place.user_file("keybindings.json", r#"[{"key": "ctrl+f9", "command": "workbench.extensions.action.installWorkspaceRecommendedExtensions"}]"#);
    let folder = |version: &str| place.root.join(format!("home/.local/share/ttycode/vscode/extensions/test.paper-{version}/package.json"));
    let mut window = place.open(&[".", "a.txt"]);
    let before = window.background();
    window.keys("ctrl+f9");
    window.until("installing", || folder("1.0.0").exists());
    // Its theme is offered at once and shows while it is looked at.
    window.until("the offer of the theme", || window.background() == [0xfd, 0xf6, 0xe3]);
    window.keys("escape");
    assert_eq!(window.background(), before);
    window.run("workbench.action.selectTheme");
    window.text("Paper");
    window.keys("enter");
    assert_eq!(window.background(), [0xfd, 0xf6, 0xe3]);

    *newest.lock().unwrap() = "1.1.0";
    window.run("workbench.extensions.action.checkForUpdates");
    window.run("workbench.extensions.action.updateAllExtensions");
    window.until("updating", || folder("1.1.0").exists() && !folder("1.0.0").exists());
    window.until("the new colors", || window.background() == [0xe3, 0xf6, 0xfd]);
}

#[test]
fn a_setting_is_searched_and_changed_with_the_keyboard() {
    let place = Place::new("settings");
    place.write("a.txt", "one\n");
    let own = || std::fs::read_to_string(place.root.join("home/.local/share/ttycode/vscode/user-data/User/settings.json")).unwrap_or_default();
    let mut window = place.open(&[".", "a.txt"]);
    window.keys("ctrl+,");
    window.text("tab size");
    window.keys("down enter ctrl+a");
    window.text("x");
    window.keys("enter");
    assert!(!own().contains("tabSize"), "what is no number is not taken");
    window.keys("enter ctrl+a");
    window.text("3");
    window.keys("enter");
    window.until("the setting", || own().contains("\"editor.tabSize\": 3"));
    // For one language, by a filter that is offered.
    window.keys("ctrl+f");
    window.text("@lang:rus");
    window.keys("tab");
    window.text("insert spaces");
    window.keys("down enter space");
    window.until("the setting for a language", || serde_json::from_str::<serde_json::Value>(&own()).is_ok_and(|v| v["[rust]"]["editor.insertSpaces"] == false));
    // From the setting to the contents, to the search, and out.
    window.keys("escape escape escape escape escape");
    window.text("two");
    window.keys("ctrl+s");
    window.until("the text", || place.read("a.txt").starts_with("two"));
}

#[test]
fn a_setting_is_changed_and_reset_with_the_mouse() {
    let place = Place::new("settings-mouse");
    place.write("a.txt", "one\n");
    let own = || std::fs::read_to_string(place.root.join("home/.local/share/ttycode/vscode/user-data/User/settings.json")).unwrap_or_default();
    let mut window = place.open(&[".", "a.txt"]);
    window.keys("ctrl+,");
    window.text("files auto save delay");
    // The field of the first setting that was found.
    window.session.click(420, 330).unwrap();
    window.settle();
    window.keys("ctrl+a");
    window.text("5");
    window.keys("enter");
    window.until("the setting", || own().contains("\"files.autoSaveDelay\": 5"));
    // The gear beside it, and "Reset Setting" in its menu.
    window.session.click(358, 254).unwrap();
    window.settle();
    window.session.click(420, 272).unwrap();
    window.settle();
    window.until("the reset", || !own().contains("autoSaveDelay"));
}
