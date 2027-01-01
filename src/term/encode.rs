//! What a terminal sends to the program in it for keys and the mouse, the way xterm.js does.

use super::input::{Button, Key, KeyEvent, Mods, MouseKind};

/// How the program asked for keys.
#[derive(Debug, Clone, Copy, Default)]
pub struct KeyMode {
    pub app_cursor: bool,
    /// What it asked for in the keyboard protocol of kitty; 0 for the old way.
    pub kitty: u8,
}

/// Parts of the keyboard protocol of kitty.
pub mod kitty {
    pub const DISAMBIGUATE: u8 = 1;
    pub const EVENTS: u8 = 2;
    pub const ALTERNATES: u8 = 4;
    pub const ALL: u8 = 8;
    pub const TEXT: u8 = 16;
}

fn param(mods: Mods) -> u8 {
    1 + u8::from(mods.shift) + 2 * u8::from(mods.alt) + 4 * u8::from(mods.ctrl) + 8 * u8::from(mods.meta)
}

/// The bytes for a key; empty for keys that send nothing.
pub fn key(event: &KeyEvent, mode: KeyMode) -> Vec<u8> {
    if mode.kitty != 0 {
        return key_of_kitty(event, mode.kitty);
    }
    let mods = event.mods;
    let code = param(mods);
    let letter = |c: char| if code > 1 { format!("\x1b[1;{code}{c}") } else { format!("\x1b{}{c}", if mode.app_cursor { 'O' } else { '[' }) }.into_bytes();
    let tilde = |n: u8| if code > 1 { format!("\x1b[{n};{code}~") } else { format!("\x1b[{n}~") }.into_bytes();
    let escaped = |bytes: &[u8]| {
        let mut out = Vec::with_capacity(bytes.len() + 1);
        if mods.alt {
            out.push(0x1b);
        }
        out.extend_from_slice(bytes);
        out
    };
    match event.key {
        Key::Up | Key::Down | Key::Right | Key::Left if mods.meta => Vec::new(),
        Key::Up => letter('A'),
        Key::Down => letter('B'),
        Key::Right => letter('C'),
        Key::Left => letter('D'),
        Key::Home => letter('H'),
        Key::End => letter('F'),
        // With these two it copies and pastes on some systems.
        Key::Insert if mods.shift || mods.ctrl => Vec::new(),
        Key::Insert => b"\x1b[2~".to_vec(),
        Key::Delete => tilde(3),
        // With Shift they scroll what is shown.
        Key::PageUp | Key::PageDown => {
            let n = if event.key == Key::PageUp { 5 } else { 6 };
            if mods.ctrl { tilde(n) } else { format!("\x1b[{n}~").into_bytes() }
        }
        Key::F(n @ 1..=4) => {
            let c = (b'P' + n - 1) as char;
            if code > 1 { format!("\x1b[1;{code}{c}") } else { format!("\x1bO{c}") }.into_bytes()
        }
        Key::F(n @ 5..=12) => tilde([15, 17, 18, 19, 20, 21, 23, 24][n as usize - 5]),
        Key::Enter => escaped(b"\r"),
        Key::Escape => escaped(b"\x1b"),
        Key::Tab if mods.shift => b"\x1b[Z".to_vec(),
        Key::Tab => b"\t".to_vec(),
        Key::Backspace if mods.ctrl => escaped(b"\x08"),
        Key::Backspace => escaped(b"\x7f"),
        Key::Char(_) if mods.meta => Vec::new(),
        Key::Char(c) if mods.ctrl => {
            let c = c.to_ascii_lowercase();
            let byte = match c {
                'a'..='z' if !mods.shift || mods.alt => c as u8 - b'a' + 1,
                ' ' if !mods.shift || mods.alt => 0,
                '-' | '_' if mods.shift => 0x1f,
                '2' | '@' if mods.shift => 0,
                '6' | '^' if mods.shift => 0x1e,
                _ if mods.shift => return Vec::new(),
                '[' | '3' => 0x1b,
                '\\' | '4' => 0x1c,
                ']' | '5' => 0x1d,
                '6' => 0x1e,
                '/' | '7' => 0x1f,
                '8' => 0x7f,
                // Terminals of the old kind cannot tell what these are held with, and what they
                // tell is one of these.
                '_' => 0x1f,
                '^' => 0x1e,
                '@' => 0,
                _ => return Vec::new(),
            };
            escaped(&[byte])
        }
        Key::Char(c) => {
            let typed = event.text.clone().unwrap_or_else(|| if mods.shift { shifted(c) } else { c.to_string() });
            escaped(typed.as_bytes())
        }
        _ => Vec::new(),
    }
}

/// What a key types with Shift, on a keyboard as in the United States.
fn shifted(c: char) -> String {
    const PAIRS: [(char, char); 21] = [
        ('1', '!'), ('2', '@'), ('3', '#'), ('4', '$'), ('5', '%'), ('6', '^'), ('7', '&'), ('8', '*'), ('9', '('), ('0', ')'),
        ('-', '_'), ('=', '+'), ('[', '{'), (']', '}'), ('\\', '|'), (';', ':'), ('\'', '"'), (',', '<'), ('.', '>'), ('/', '?'), ('`', '~'),
    ];
    PAIRS.iter().find(|(own, _)| *own == c).map_or_else(|| c.to_uppercase().collect(), |(_, other)| other.to_string())
}

/// The same in the protocol of kitty, which tells keys apart that were one before.
fn key_of_kitty(event: &KeyEvent, asked: u8) -> Vec<u8> {
    let has = |part: u8| asked & part != 0;
    let mods = event.mods;
    let code = param(mods);
    let letter = |c: char, plain: char| if code > 1 { format!("\x1b[1;{code}{c}") } else { format!("\x1b{plain}{c}") }.into_bytes();
    let tilde = |n: u8| if code > 1 { format!("\x1b[{n};{code}~") } else { format!("\x1b[{n}~") }.into_bytes();
    let typed = event.text.clone().or_else(|| match event.key {
        Key::Char(c) => Some(if mods.shift { shifted(c) } else { c.to_string() }),
        _ => None,
    });
    let (number, special) = match event.key {
        Key::Up => return letter('A', '['),
        Key::Down => return letter('B', '['),
        Key::Right => return letter('C', '['),
        Key::Left => return letter('D', '['),
        Key::Home => return letter('H', '['),
        Key::End => return letter('F', '['),
        Key::F(n @ 1..=4) => return letter((b'P' + n - 1) as char, 'O'),
        Key::Insert => return tilde(2),
        Key::Delete => return tilde(3),
        Key::PageUp => return tilde(5),
        Key::PageDown => return tilde(6),
        Key::F(n @ 5..=12) => return tilde([15, 17, 18, 19, 20, 21, 23, 24][n as usize - 5]),
        Key::F(n) => (57376 + u32::from(n) - 13, true),
        Key::Menu => (57363, true),
        Key::Escape => (27, true),
        Key::Enter => (13, true),
        Key::Tab => (9, true),
        Key::Backspace => (127, true),
        Key::Char(c) => (u32::from(c.to_lowercase().next().unwrap_or(c)), false),
        Key::Other => return Vec::new(),
    };
    // Return, Tab and Backspace stay what they are, so that a shell can still be used when the
    // program did not clean up behind itself.
    let old = matches!(event.key, Key::Enter | Key::Tab | Key::Backspace);
    let told = has(kitty::DISAMBIGUATE | kitty::EVENTS) && (special && !old || code > 1 && special || code > 2);
    if !has(kitty::ALL) && !told {
        return match event.key {
            Key::Enter => b"\r".to_vec(),
            Key::Tab => b"\t".to_vec(),
            Key::Backspace => b"\x7f".to_vec(),
            _ => typed.filter(|_| mods.types_text()).unwrap_or_default().into_bytes(),
        };
    }
    let mut out = format!("\x1b[{number}");
    let one = typed.as_deref().and_then(|t| t.chars().next()).filter(|_| !special);
    if let Some(upper) = one.filter(|_| has(kitty::ALTERNATES) && mods.shift) {
        out += &format!(":{}", u32::from(upper));
    }
    let text = one.filter(|_| has(kitty::TEXT) && !mods.ctrl);
    if code > 1 || text.is_some() {
        out.push(';');
        if code > 1 {
            out += &code.to_string();
        }
    }
    if let Some(text) = text {
        out += &format!(";{}", u32::from(text));
    }
    out.push('u');
    out.into_bytes()
}

/// Which mouse events the program asked for, and how it wants them written.
#[derive(Debug, Clone, Copy, Default)]
pub struct MouseMode {
    pub clicks: bool,
    pub drags: bool,
    pub moves: bool,
    pub sgr: bool,
}

/// The bytes for a mouse event over a cell; empty when the program did not ask for it.
pub fn mouse(kind: MouseKind, column: usize, row: usize, mods: Mods, mode: MouseMode) -> Vec<u8> {
    let number = |button: Button| match button {
        Button::Left => 0u8,
        Button::Middle => 1,
        Button::Right => 2,
    };
    let any = mode.clicks || mode.drags || mode.moves;
    let (mut code, release) = match kind {
        MouseKind::Press(button) if any => (number(button), false),
        MouseKind::Release(button) if any => (number(button), true),
        MouseKind::Drag(button) if mode.drags || mode.moves => (number(button) + 32, false),
        MouseKind::Move if mode.moves => (35, false),
        MouseKind::Wheel(_, dy) if any && dy != 0 => (if dy < 0 { 64 } else { 65 }, false),
        MouseKind::Wheel(dx, _) if any && dx != 0 => (if dx < 0 { 66 } else { 67 }, false),
        _ => return Vec::new(),
    };
    code += 4 * u8::from(mods.shift) + 8 * u8::from(mods.alt) + 16 * u8::from(mods.ctrl);
    if mode.sgr {
        return format!("\x1b[<{code};{};{}{}", column + 1, row + 1, if release { 'm' } else { 'M' }).into_bytes();
    }
    if column > 222 || row > 222 {
        return Vec::new();
    }
    // The old way does not say which button was let go.
    let code = if release { code | 3 } else { code };
    vec![0x1b, b'[', b'M', 32 + code, 33 + column as u8, 33 + row as u8]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::Stroke;

    fn pressed(name: &str) -> KeyEvent {
        let stroke = Stroke::parse(name).unwrap();
        let text = match stroke.key {
            Key::Char(c) if stroke.mods.types_text() => Some(if stroke.mods.shift { c.to_uppercase().to_string() } else { c.to_string() }),
            _ => None,
        };
        KeyEvent { key: stroke.key, mods: stroke.mods, text }
    }

    fn press(name: &str, mode: KeyMode) -> String {
        String::from_utf8(key(&pressed(name), mode)).unwrap()
    }

    #[test]
    fn keys_are_those_of_xterm() {
        let plain = KeyMode::default();
        let app = KeyMode { app_cursor: true, kitty: 0 };
        for (name, mode, bytes) in [
            ("a", plain, "a"),
            ("shift+a", plain, "A"),
            ("ctrl+c", plain, "\x03"),
            ("alt+b", plain, "\x1bb"),
            ("ctrl+space", plain, "\0"),
            ("ctrl+/", plain, "\x1f"),
            ("up", plain, "\x1b[A"),
            ("up", app, "\x1bOA"),
            ("ctrl+left", app, "\x1b[1;5D"),
            ("shift+tab", plain, "\x1b[Z"),
            ("enter", plain, "\r"),
            ("backspace", plain, "\x7f"),
            ("ctrl+backspace", plain, "\x08"),
            ("alt+shift+1", plain, "\x1b!"),
            ("ctrl+shift+a", plain, ""),
            ("ctrl+-", plain, ""),
            ("ctrl+shift+-", plain, "\x1f"),
            ("ctrl+alt+a", plain, "\x1b\x01"),
            ("shift+insert", plain, ""),
            ("alt+pageup", plain, "\x1b[5~"),
            ("ctrl+pageup", plain, "\x1b[5;5~"),
            ("alt+backspace", plain, "\x1b\x7f"),
            ("delete", plain, "\x1b[3~"),
            ("f1", plain, "\x1bOP"),
            ("f5", plain, "\x1b[15~"),
            ("ctrl+f5", plain, "\x1b[15;5~"),
        ] {
            assert_eq!(press(name, mode), bytes, "{name}");
        }
    }

    #[test]
    fn programs_can_ask_for_keys_as_kitty_has_them() {
        use kitty::{ALL, ALTERNATES, DISAMBIGUATE, TEXT};
        for (name, asked, bytes) in [
            ("a", DISAMBIGUATE, "a"),
            ("shift+a", DISAMBIGUATE, "A"),
            ("ctrl+a", DISAMBIGUATE, "\x1b[97;5u"),
            ("ctrl+shift+a", DISAMBIGUATE, "\x1b[97;6u"),
            ("alt+a", DISAMBIGUATE, "\x1b[97;3u"),
            ("escape", DISAMBIGUATE, "\x1b[27u"),
            ("enter", DISAMBIGUATE, "\r"),
            ("shift+enter", DISAMBIGUATE, "\x1b[13;2u"),
            ("backspace", DISAMBIGUATE, "\x7f"),
            ("up", DISAMBIGUATE, "\x1b[A"),
            ("f1", DISAMBIGUATE, "\x1bOP"),
            ("ctrl+f5", DISAMBIGUATE, "\x1b[15;5~"),
            ("ctrl+delete", DISAMBIGUATE, "\x1b[3;5~"),
            ("a", ALL, "\x1b[97u"),
            ("enter", ALL, "\x1b[13u"),
            ("shift+a", ALL | ALTERNATES, "\x1b[97:65;2u"),
            ("a", ALL | TEXT, "\x1b[97;;97u"),
            ("shift+a", ALL | ALTERNATES | TEXT, "\x1b[97:65;2;65u"),
            ("ctrl+a", ALL | TEXT, "\x1b[97;5u"),
        ] {
            assert_eq!(press(name, KeyMode { app_cursor: true, kitty: asked }), bytes, "{name} with {asked}");
        }
    }

    #[test]
    fn the_mouse_is_told_only_as_asked() {
        let all = MouseMode { clicks: true, drags: true, moves: true, sgr: true };
        let text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).into_owned();
        assert_eq!(text(mouse(MouseKind::Press(Button::Left), 4, 9, Mods::NONE, all)), "\x1b[<0;5;10M");
        assert_eq!(text(mouse(MouseKind::Release(Button::Right), 0, 0, Mods::NONE, all)), "\x1b[<2;1;1m");
        assert_eq!(text(mouse(MouseKind::Wheel(0, 1), 0, 0, Mods::NONE, all)), "\x1b[<65;1;1M");
        let clicks = MouseMode { clicks: true, sgr: false, ..MouseMode::default() };
        assert_eq!(mouse(MouseKind::Press(Button::Left), 0, 0, Mods::NONE, clicks), b"\x1b[M !!");
        assert!(mouse(MouseKind::Move, 0, 0, Mods::NONE, clicks).is_empty());
        assert!(mouse(MouseKind::Press(Button::Left), 0, 0, Mods::NONE, MouseMode::default()).is_empty());
    }
}
