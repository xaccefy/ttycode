//! A list written straight onto the terminal, to pick from with the arrow keys: what the original
//! asks with where there is no window yet.

use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use base64::Engine;

use super::input::{Decoder, Event, Key, KeyEvent};
use super::tty::Tty;

/// Whether the terminal is one that shows pictures. Asking it would take a round trip, so this goes
/// by what it calls itself.
fn shows_pictures(env: &dyn Fn(&str) -> Option<String>) -> bool {
    env("TERM_PROGRAM").as_deref() == Some("ghostty") || env("GHOSTTY_RESOURCES_DIR").is_some() || env("KITTY_WINDOW_ID").is_some() || env("TERM").is_some_and(|t| t.contains("kitty"))
}

/// A picture one line tall and two cells wide, which leaves the cursor where it was.
fn picture(png: &[u8]) -> String {
    let data = base64::engine::general_purpose::STANDARD.encode(png);
    let mut out = String::new();
    let mut chunks = data.as_bytes().chunks(4096).peekable();
    let mut keys = "a=T,f=100,r=1,c=2,C=1,";
    while let Some(chunk) = chunks.next() {
        let more = u8::from(chunks.peek().is_some());
        out.push_str(&format!("\x1b_G{keys}m={more};{}\x1b\\", String::from_utf8_lossy(chunk)));
        keys = "";
    }
    out
}

enum Answer {
    Move(usize),
    Pick(usize),
    Cancel,
    Nothing,
}

fn answer(key: &KeyEvent, at: usize, count: usize) -> Answer {
    match key.key {
        Key::Enter => Answer::Pick(at),
        Key::Escape => Answer::Cancel,
        Key::Up => Answer::Move(at.saturating_sub(1)),
        Key::Down => Answer::Move((at + 1).min(count - 1)),
        // The keys of the shell for the same.
        Key::Char('c') if key.mods.ctrl => Answer::Cancel,
        Key::Char('p') if key.mods.ctrl => Answer::Move(at.saturating_sub(1)),
        Key::Char('n') if key.mods.ctrl => Answer::Move((at + 1).min(count - 1)),
        Key::Char('q') if key.mods.types_text() => Answer::Cancel,
        Key::Char(digit @ '1'..='9') if digit as usize - '0' as usize <= count => Answer::Pick(digit as usize - '1' as usize),
        _ => Answer::Nothing,
    }
}

/// Lets one of `items` be chosen: each a label, with a picture in front of it if there is one.
pub fn select(title: &str, items: &[(String, Option<PathBuf>)]) -> Option<usize> {
    let mut tty = Tty::open().ok().filter(|_| !items.is_empty())?;
    let pictures = shows_pictures(&|name| std::env::var(name).ok().filter(|v| !v.is_empty()));
    let pictures: Vec<Option<String>> = items.iter().map(|(_, png)| png.as_ref().filter(|_| pictures).and_then(|p| std::fs::read(p).ok()).map(|png| picture(&png))).collect();
    let column = if pictures.iter().any(Option::is_some) { 6 } else { 3 };
    let mut at = 0;
    let marker = |index: usize, at: usize| if index == at { "❯" } else { " " };
    let label = |index: usize, at: usize| format!("\x1b[{}m{}\x1b[0m", if index == at { 1 } else { 2 }, items[index].0);
    let mut out = format!("\x1b[1m{title}\x1b[0m\r\n\r\n");
    for (index, picture) in pictures.iter().enumerate() {
        out.push_str(&format!("\x1b[1G{}", marker(index, at)));
        if let Some(picture) = picture {
            out.push_str(&format!("\x1b[3G{picture}"));
        }
        out.push_str(&format!("\x1b[{column}G{}\r\n", label(index, at)));
    }
    out.push_str("\x1b[?25l");
    let _ = std::io::stdout().flush();
    tty.raw().ok()?;
    let _ = tty.write_all(out.as_bytes());
    let mut buf = [0u8; 64];
    let mut decoder = Decoder::default();
    let mut events = Vec::new();
    let picked = 'asking: loop {
        // An escape that nothing follows is the key.
        let patience = if decoder.pending() { Duration::from_millis(25) } else { Duration::from_secs(3600) };
        match tty.read_timeout(&mut buf, patience) {
            Ok(0) => decoder.flush(&mut events),
            Ok(read) => decoder.feed(&buf[..read], &mut events),
            Err(_) => break None,
        }
        for event in events.drain(..) {
            let Event::Key(key) = event else { continue };
            match answer(&key, at, items.len()) {
                Answer::Pick(index) => break 'asking Some(index),
                Answer::Cancel => break 'asking None,
                Answer::Move(to) if to != at => {
                    let from = std::mem::replace(&mut at, to);
                    for index in [from, to] {
                        let up = items.len() - index;
                        let _ = tty.write_all(format!("\x1b[{up}A\x1b[1G{}\x1b[{column}G\x1b[0K{}\x1b[{up}B\x1b[1G", marker(index, at), label(index, at)).as_bytes());
                    }
                }
                _ => {}
            }
        }
    };
    let _ = tty.write_all(b"\x1b[?25h");
    tty.restore();
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_move_choose_and_leave() {
        let does = |bytes: &[u8], at| {
            let (mut decoder, mut events) = (Decoder::default(), Vec::new());
            decoder.feed(bytes, &mut events);
            decoder.flush(&mut events);
            let [Event::Key(key)] = &events[..] else { panic!("{events:?}") };
            match answer(key, at, 3) {
                Answer::Move(to) => format!("to {to}"),
                Answer::Pick(index) => format!("pick {index}"),
                Answer::Cancel => "cancel".into(),
                Answer::Nothing => "nothing".into(),
            }
        };
        assert_eq!([does(b"\x1b[B", 0), does(b"\x0e", 2), does(b"\x1b[A", 0), does(b"\x10", 2)], ["to 1", "to 2", "to 0", "to 1"]);
        assert_eq!([does(b"\r", 1), does(b"3", 0), does(b"4", 0), does(b"q", 0), does(b"\x1b", 0), does(b"x", 0)], ["pick 1", "pick 2", "nothing", "cancel", "cancel", "nothing"]);
    }

    #[test]
    fn pictures_go_in_pieces() {
        let text = picture(&[7; 6000]);
        assert_eq!(text.matches("\x1b_G").count(), 2);
        assert!(text.starts_with("\x1b_Ga=T,f=100,r=1,c=2,C=1,m=1;") && text.contains("\x1b_Gm=0;"));
    }
}
