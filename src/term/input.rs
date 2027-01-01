//! What the terminal sends: keys, the mouse, pastes and its answers, out of one byte stream.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub meta: bool,
}

impl Mods {
    pub const NONE: Mods = Mods { ctrl: false, shift: false, alt: false, meta: false };

    /// From the parameter of the kitty and xterm encodings: one more than a bit set.
    fn from_param(param: u32) -> Mods {
        let bits = param.saturating_sub(1);
        Mods { shift: bits & 1 != 0, alt: bits & 2 != 0, ctrl: bits & 4 != 0, meta: bits & 8 != 0 }
    }

    pub fn any(self) -> bool {
        self != Mods::NONE
    }

    /// Whether a key held with these types text rather than running a command.
    pub fn types_text(self) -> bool {
        !self.ctrl && !self.alt && !self.meta
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    Char(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Delete,
    Insert,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    F(u8),
    Menu,
    /// A key nothing here uses, such as a modifier on its own.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub mods: Mods,
    /// What the key types, when it types.
    pub text: Option<String>,
}

impl KeyEvent {
    pub fn plain(key: Key) -> KeyEvent {
        KeyEvent { key, mods: Mods::NONE, text: None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseKind {
    Press(Button),
    Release(Button),
    Drag(Button),
    Move,
    /// Wheel steps, right and down positive.
    Wheel(i32, i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseEvent {
    pub kind: MouseKind,
    /// Zero based, in pixels or cells as the terminal was asked to report.
    pub x: i32,
    pub y: i32,
    pub mods: Mods,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Key(KeyEvent),
    Mouse(MouseEvent),
    Paste(String),
    Focus(bool),
    /// The answer to a graphics command: image id, and whether it worked.
    Graphics { id: u32, ok: bool, message: String },
    /// The answer to a status request, sent after everything before it was handled.
    Status,
    /// The color scheme changed: dark or not.
    ColorScheme { dark: bool },
    /// `OSC` answers, such as colors and the clipboard: number and text.
    Osc { code: u32, body: String },
    /// `CSI ? mode ; state $ y`
    Mode { mode: u32, state: u32 },
    /// The size of a cell in pixels.
    CellSize { width: u32, height: u32 },
    /// In-band resize: rows, columns and pixels.
    Resize { rows: u32, cols: u32, height: u32, width: u32 },
    KeyboardFlags(u32),
    DeviceAttributes,
    Version(String),
}

/// Turns bytes into events, keeping what is incomplete for the next read.
#[derive(Default)]
pub struct Decoder {
    held: Vec<u8>,
    pasting: Option<Vec<u8>>,
}

enum Found {
    Event(Event, usize),
    Skip(usize),
    More,
}

const PASTE_END: &[u8] = b"\x1b[201~";

impl Decoder {
    pub fn feed(&mut self, bytes: &[u8], out: &mut Vec<Event>) {
        self.held.extend_from_slice(bytes);
        let held = std::mem::take(&mut self.held);
        let mut at = 0;
        while at < held.len() {
            if let Some(paste) = &mut self.pasting {
                match find(&held[at..], PASTE_END) {
                    Some(end) => {
                        paste.extend_from_slice(&held[at..at + end]);
                        let text = String::from_utf8_lossy(paste).replace("\r\n", "\n").replace('\r', "\n");
                        out.push(Event::Paste(text));
                        self.pasting = None;
                        at += end + PASTE_END.len();
                    }
                    None => {
                        // The end marker may be cut in two between reads.
                        let keep = (1..PASTE_END.len()).rev().find(|n| held[at..].ends_with(&PASTE_END[..*n])).unwrap_or(0);
                        let end = held.len() - keep;
                        paste.extend_from_slice(&held[at..end]);
                        at = end;
                        break;
                    }
                }
                continue;
            }
            if held[at..].starts_with(b"\x1b[200~") {
                self.pasting = Some(Vec::new());
                at += 6;
                continue;
            }
            match decode(&held[at..]) {
                Found::Event(event, used) => {
                    out.push(event);
                    at += used;
                }
                Found::Skip(used) => at += used,
                Found::More => break,
            }
        }
        self.held = held[at..].to_vec();
    }

    /// Whether something incomplete is held, such as a lone escape that may start a sequence.
    pub fn pending(&self) -> bool {
        !self.held.is_empty() && self.pasting.is_none()
    }

    /// Takes a held escape as the Escape key: nothing followed it in time.
    pub fn flush(&mut self, out: &mut Vec<Event>) {
        let held = std::mem::take(&mut self.held);
        match held.as_slice() {
            [] => {}
            [0x1b] => out.push(Event::Key(KeyEvent::plain(Key::Escape))),
            [0x1b, rest @ ..] => {
                // An escape and a key typed faster than the timeout.
                out.push(Event::Key(KeyEvent::plain(Key::Escape)));
                let rest = rest.to_vec();
                self.feed(&rest, out);
            }
            _ => {}
        }
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn decode(buf: &[u8]) -> Found {
    match buf[0] {
        0x1b => escape(buf),
        byte if byte < 0x20 || byte == 0x7f => Found::Event(Event::Key(control(byte)), 1),
        _ => text(buf, false),
    }
}

/// A control byte as terminals sent them before there was a better way.
fn control(byte: u8) -> KeyEvent {
    let ctrl = Mods { ctrl: true, ..Mods::NONE };
    let with = |key, mods| KeyEvent { key, mods, text: None };
    match byte {
        b'\r' | b'\n' => with(Key::Enter, Mods::NONE),
        b'\t' => with(Key::Tab, Mods::NONE),
        0x7f => with(Key::Backspace, Mods::NONE),
        0x08 => with(Key::Backspace, ctrl),
        0 => with(Key::Char(' '), ctrl),
        1..=26 => with(Key::Char((byte + 96) as char), ctrl),
        28 => with(Key::Char('\\'), ctrl),
        29 => with(Key::Char(']'), ctrl),
        30 => with(Key::Char('6'), ctrl),
        31 => with(Key::Char('/'), ctrl),
        _ => with(Key::Other, Mods::NONE),
    }
}

fn text(buf: &[u8], alt: bool) -> Found {
    let len = match buf[0] {
        0..=0x7f => 1,
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        _ => return Found::Skip(1),
    };
    if buf.len() < len {
        return Found::More;
    }
    let Some(c) = std::str::from_utf8(&buf[..len]).ok().and_then(|s| s.chars().next()) else {
        return Found::Skip(1);
    };
    let upper = c.is_uppercase();
    let key = if alt && upper { c.to_lowercase().next().unwrap_or(c) } else { c };
    let mods = Mods { alt, shift: alt && upper, ..Mods::NONE };
    let text = (!alt).then(|| c.to_string());
    Found::Event(Event::Key(KeyEvent { key: Key::Char(key), mods, text }), len)
}

fn escape(buf: &[u8]) -> Found {
    let Some(&kind) = buf.get(1) else { return Found::More };
    match kind {
        b'[' => csi(buf),
        b'O' => {
            let Some(&last) = buf.get(2) else { return Found::More };
            let key = match last {
                b'A' => Key::Up,
                b'B' => Key::Down,
                b'C' => Key::Right,
                b'D' => Key::Left,
                b'H' => Key::Home,
                b'F' => Key::End,
                b'P'..=b'S' => Key::F(last - b'P' + 1),
                b'M' => Key::Enter,
                _ => return Found::Skip(3),
            };
            Found::Event(Event::Key(KeyEvent::plain(key)), 3)
        }
        b']' | b'P' | b'_' | b'^' => string(buf, kind),
        0x1b => {
            // Two escapes: the first one stands alone.
            Found::Event(Event::Key(KeyEvent::plain(Key::Escape)), 1)
        }
        byte if byte < 0x20 || byte == 0x7f => {
            let mut key = control(byte);
            key.mods.alt = true;
            Found::Event(Event::Key(key), 2)
        }
        _ => match text(&buf[1..], true) {
            Found::Event(event, used) => Found::Event(event, used + 1),
            Found::Skip(used) => Found::Skip(used + 1),
            Found::More => Found::More,
        },
    }
}

/// `OSC`, `DCS` and `APC`: text up to a terminator.
fn string(buf: &[u8], kind: u8) -> Found {
    let mut at = 2;
    let (body, used) = loop {
        match buf.get(at) {
            None => return Found::More,
            Some(7) if kind == b']' => break (&buf[2..at], at + 1),
            Some(0x1b) => match buf.get(at + 1) {
                None => return Found::More,
                Some(b'\\') => break (&buf[2..at], at + 2),
                Some(_) => at += 1,
            },
            Some(_) => at += 1,
        }
    };
    let body = String::from_utf8_lossy(body);
    let event = match kind {
        b']' => {
            let (code, rest) = body.split_once(';').unwrap_or((&body, ""));
            code.parse().ok().map(|code| Event::Osc { code, body: rest.to_string() })
        }
        b'_' => body.strip_prefix('G').map(|reply| {
            let (keys, message) = reply.split_once(';').unwrap_or((reply, ""));
            let id = keys.split(',').find_map(|k| k.strip_prefix("i=")).and_then(|i| i.parse().ok()).unwrap_or(0);
            Event::Graphics { id, ok: message.starts_with("OK"), message: message.to_string() }
        }),
        b'P' => body.strip_prefix(">|").map(|name| Event::Version(name.to_string())),
        _ => None,
    };
    match event {
        Some(event) => Found::Event(event, used),
        None => Found::Skip(used),
    }
}

fn csi(buf: &[u8]) -> Found {
    // The old mouse encoding carries raw bytes; nothing asks for it, but be sure to pass over it.
    if buf.get(2) == Some(&b'M') {
        return if buf.len() < 6 { Found::More } else { Found::Skip(6) };
    }
    let mut at = 2;
    let prefix = match buf.get(at) {
        None => return Found::More,
        Some(&b @ (b'?' | b'<' | b'>' | b'=')) => {
            at += 1;
            b
        }
        Some(_) => 0,
    };
    let start = at;
    // The mouse may be left of the window or above it.
    while buf.get(at).is_some_and(|b| (0x30..=0x3f).contains(b) || prefix == b'<' && *b == b'-') {
        at += 1;
    }
    let params = std::str::from_utf8(&buf[start..at]).unwrap_or("");
    let middle = at;
    while buf.get(at).is_some_and(|b| (0x20..=0x2f).contains(b)) {
        at += 1;
    }
    let dollar = buf[middle..at] == *b"$";
    let Some(&last) = buf.get(at) else { return Found::More };
    if (0x30..=0x3f).contains(&last) {
        // Nothing that is known. It is passed over to its end: none of it is text someone typed.
        return match buf[at..].iter().position(|b| !(0x20..=0x3f).contains(b)) {
            Some(rest) => Found::Skip(at + rest + usize::from(buf[at + rest] >= 0x40)),
            None => Found::More,
        };
    }
    let used = at + 1;
    let number = |index: usize| -> Option<u32> {
        params.split(';').nth(index)?.split(':').next()?.parse().ok()
    };
    let event = match (prefix, last) {
        (b'<', b'M' | b'm') => mouse(params, last == b'M'),
        (b'?', b'y') if dollar => Some(Event::Mode { mode: number(0).unwrap_or(0), state: number(1).unwrap_or(0) }),
        (b'?', b'u') => Some(Event::KeyboardFlags(number(0).unwrap_or(0))),
        (b'?', b'c') => Some(Event::DeviceAttributes),
        (b'?', b'n') if number(0) == Some(997) => Some(Event::ColorScheme { dark: number(1) != Some(2) }),
        (0, b'n') if number(0) == Some(0) => Some(Event::Status),
        (0, b't') => match number(0) {
            Some(6) => Some(Event::CellSize { height: number(1).unwrap_or(0), width: number(2).unwrap_or(0) }),
            Some(48) => Some(Event::Resize {
                rows: number(1).unwrap_or(0),
                cols: number(2).unwrap_or(0),
                height: number(3).unwrap_or(0),
                width: number(4).unwrap_or(0),
            }),
            _ => None,
        },
        (0, b'I') if params.is_empty() => Some(Event::Focus(true)),
        (0, b'O') if params.is_empty() => Some(Event::Focus(false)),
        (0, _) => key(params, last).map(Event::Key),
        _ => None,
    };
    match event {
        Some(event) => Found::Event(event, used),
        None => Found::Skip(used),
    }
}

fn key(params: &str, last: u8) -> Option<KeyEvent> {
    let mut fields = params.split(';');
    let first = fields.next().unwrap_or("");
    let second = fields.next().unwrap_or("");
    let third = fields.next().unwrap_or("");
    let mut second = second.split(':');
    let mods = Mods::from_param(second.next().and_then(|m| m.parse().ok()).unwrap_or(1));
    // Releases are only reported when asked for; one that comes anyway is not a key press.
    if second.next() == Some("3") {
        return None;
    }
    let plain = |key| Some(KeyEvent { key, mods, text: None });
    match last {
        b'A' => plain(Key::Up),
        b'B' => plain(Key::Down),
        b'C' => plain(Key::Right),
        b'D' => plain(Key::Left),
        b'E' => plain(Key::Other),
        b'H' => plain(Key::Home),
        b'F' => plain(Key::End),
        b'P' => plain(Key::F(1)),
        b'Q' => plain(Key::F(2)),
        b'R' => plain(Key::F(3)),
        b'S' => plain(Key::F(4)),
        b'Z' => Some(KeyEvent { key: Key::Tab, mods: Mods { shift: true, ..mods }, text: None }),
        b'~' => {
            let number: u32 = first.split(':').next()?.parse().ok()?;
            // xterm's modifyOtherKeys: CSI 27 ; mods ; code ~
            if number == 27 {
                let code: u32 = third.parse().ok()?;
                return from_code(code, None, mods, None);
            }
            plain(match number {
                1 | 7 => Key::Home,
                2 => Key::Insert,
                3 => Key::Delete,
                4 | 8 => Key::End,
                5 => Key::PageUp,
                6 => Key::PageDown,
                11..=15 => Key::F(number as u8 - 10),
                17..=21 => Key::F(number as u8 - 11),
                23 | 24 => Key::F(number as u8 - 12),
                29 => Key::Menu,
                _ => return None,
            })
        }
        b'u' => {
            let mut codes = first.split(':');
            let code: u32 = codes.next()?.parse().ok()?;
            let _shifted = codes.next();
            let base = codes.next().and_then(|b| b.parse().ok());
            let text: String = third.split(':').filter_map(|c| c.parse().ok().and_then(char::from_u32)).collect();
            from_code(code, base, mods, (!text.is_empty()).then_some(text))
        }
        _ => None,
    }
}

/// A key by its code point. `base` is the same key on a US layout, which shortcuts go by when the
/// layout in use writes another script.
fn from_code(code: u32, base: Option<u32>, mods: Mods, text: Option<String>) -> Option<KeyEvent> {
    let key = match code {
        13 | 57414 => Key::Enter,
        9 => Key::Tab,
        27 => Key::Escape,
        127 | 8 => Key::Backspace,
        57399..=57408 => Key::Char(char::from_digit(code - 57399, 10)?),
        57409 => Key::Char('.'),
        57410 => Key::Char('/'),
        57411 => Key::Char('*'),
        57412 => Key::Char('-'),
        57413 => Key::Char('+'),
        57415 => Key::Char('='),
        57417 => Key::Left,
        57418 => Key::Right,
        57419 => Key::Up,
        57420 => Key::Down,
        57421 => Key::PageUp,
        57422 => Key::PageDown,
        57423 => Key::Home,
        57424 => Key::End,
        57425 => Key::Insert,
        57426 => Key::Delete,
        57363 => Key::Menu,
        57376..=57398 => Key::F((code - 57376) as u8 + 13),
        57344..=63743 => return None,
        _ => {
            let own = char::from_u32(code)?;
            let base = base.and_then(char::from_u32);
            let c = match base {
                Some(base) if !own.is_ascii() && !mods.types_text() => base,
                _ => own,
            };
            Key::Char(c)
        }
    };
    let text = text.or_else(|| match key {
        Key::Char(c) if mods.types_text() => {
            Some(if mods.shift { c.to_uppercase().collect() } else { c.to_string() })
        }
        _ => None,
    });
    Some(KeyEvent { key, mods, text })
}

fn mouse(params: &str, press: bool) -> Option<Event> {
    let mut fields = params.split(';').map(|p| p.parse::<i32>().ok());
    let (code, x, y) = (fields.next()??, fields.next()??, fields.next()??);
    let mods = Mods { shift: code & 4 != 0, alt: code & 8 != 0, ctrl: code & 16 != 0, meta: false };
    let button = match code & 3 {
        0 => Some(Button::Left),
        1 => Some(Button::Middle),
        2 => Some(Button::Right),
        _ => None,
    };
    let kind = if code & 64 != 0 {
        match code & 3 {
            0 => MouseKind::Wheel(0, -1),
            1 => MouseKind::Wheel(0, 1),
            2 => MouseKind::Wheel(-1, 0),
            _ => MouseKind::Wheel(1, 0),
        }
    } else if code & 128 != 0 {
        return None;
    } else if code & 32 != 0 {
        button.map_or(MouseKind::Move, MouseKind::Drag)
    } else {
        let button = button?;
        if press { MouseKind::Press(button) } else { MouseKind::Release(button) }
    };
    Some(Event::Mouse(MouseEvent { kind, x: x - 1, y: y - 1, mods }))
}

impl fmt::Display for KeyEvent {
    /// The chord as a keybinding file writes it, such as `ctrl+shift+p`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (held, name) in [
            (self.mods.ctrl, "ctrl+"),
            (self.mods.shift, "shift+"),
            (self.mods.alt, "alt+"),
            (self.mods.meta, "meta+"),
        ] {
            if held {
                f.write_str(name)?;
            }
        }
        match self.key {
            Key::Char(' ') => f.write_str("space"),
            Key::Char(c) => write!(f, "{}", c.to_lowercase()),
            Key::Enter => f.write_str("enter"),
            Key::Tab => f.write_str("tab"),
            Key::Backspace => f.write_str("backspace"),
            Key::Escape => f.write_str("escape"),
            Key::Delete => f.write_str("delete"),
            Key::Insert => f.write_str("insert"),
            Key::Up => f.write_str("up"),
            Key::Down => f.write_str("down"),
            Key::Left => f.write_str("left"),
            Key::Right => f.write_str("right"),
            Key::Home => f.write_str("home"),
            Key::End => f.write_str("end"),
            Key::PageUp => f.write_str("pageup"),
            Key::PageDown => f.write_str("pagedown"),
            Key::F(n) => write!(f, "f{n}"),
            Key::Menu => f.write_str("contextmenu"),
            Key::Other => f.write_str("unknown"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(bytes: &[u8]) -> Vec<Event> {
        let mut out = Vec::new();
        Decoder::default().feed(bytes, &mut out);
        out
    }

    fn chord(bytes: &[u8]) -> String {
        match events(bytes).as_slice() {
            [Event::Key(key)] => key.to_string(),
            other => panic!("not one key: {other:?}"),
        }
    }

    #[test]
    fn kitty_and_legacy_keys_name_the_same_chords() {
        assert_eq!(chord(b"\x1b[112;5u"), "ctrl+p");
        assert_eq!(chord(b"\x10"), "ctrl+p");
        assert_eq!(chord(b"\x1b[112;6u"), "ctrl+shift+p");
        assert_eq!(chord(b"\x1b[27;6;112~"), "ctrl+shift+p");
        assert_eq!(chord(b"\x1b[1;2B"), "shift+down");
        assert_eq!(chord(b"\x1bOP"), "f1");
        assert_eq!(chord(b"\x1b[15;5~"), "ctrl+f5");
        assert_eq!(chord(b"\x1b[24~"), "f12");
        assert_eq!(chord(b"\x1bz"), "alt+z");
        assert_eq!(chord(b"\x1bZ"), "shift+alt+z");
        assert_eq!(chord(b"\x1b[Z"), "shift+tab");
        assert_eq!(chord(b"\r"), "enter");
        assert_eq!(chord(b"\x1b[13;5u"), "ctrl+enter");
    }

    #[test]
    fn typed_letters_carry_their_text() {
        let [Event::Key(key)] = &events("Ө".as_bytes())[..] else { panic!() };
        assert_eq!(key.text.as_deref(), Some("Ө"));
        let [Event::Key(key)] = &events(b"\x1b[97;2u")[..] else { panic!() };
        assert_eq!(key.text.as_deref(), Some("A"));
        let [Event::Key(key)] = &events(b"\x1b[97;5u")[..] else { panic!() };
        assert_eq!(key.text, None);
    }

    #[test]
    fn shortcuts_follow_the_us_layout_when_the_layout_writes_cyrillic() {
        // Ctrl+С on a Cyrillic layout, with `c` as the base key.
        assert_eq!(chord("\x1b[1089::99;5u".as_bytes()), "ctrl+c");
        // Typing it still types the Cyrillic letter.
        let [Event::Key(key)] = &events("\x1b[1089::99u".as_bytes())[..] else { panic!() };
        assert_eq!(key.text.as_deref(), Some("с"));
    }

    #[test]
    fn mouse_reports_decode() {
        let mouse = |bytes: &[u8]| match events(bytes)[..] {
            [Event::Mouse(m)] => m,
            _ => panic!(),
        };
        assert_eq!(mouse(b"\x1b[<0;11;21M").kind, MouseKind::Press(Button::Left));
        assert_eq!((mouse(b"\x1b[<0;11;21M").x, mouse(b"\x1b[<0;11;21M").y), (10, 20));
        assert_eq!(mouse(b"\x1b[<2;1;1m").kind, MouseKind::Release(Button::Right));
        assert_eq!(mouse(b"\x1b[<35;1;1M").kind, MouseKind::Move);
        assert_eq!(mouse(b"\x1b[<32;1;1M").kind, MouseKind::Drag(Button::Left));
        assert_eq!(mouse(b"\x1b[<65;1;1M").kind, MouseKind::Wheel(0, 1));
        assert!(mouse(b"\x1b[<16;1;1M").mods.ctrl);
        let outside = mouse(b"\x1b[<65;-2;-14M");
        assert_eq!((outside.kind, outside.x, outside.y), (MouseKind::Wheel(0, 1), -3, -15));
    }

    #[test]
    fn what_is_not_understood_is_not_typed() {
        for broken in ["\x1b[>1-2;3M", "\x1b[12 34;5~", "\x1b[?1;-2;7h", "\x1b[1-\x1b"] {
            let (mut decoder, mut events) = (Decoder::default(), Vec::new());
            decoder.feed(format!("{broken}x").as_bytes(), &mut events);
            decoder.flush(&mut events);
            let typed: String = events.iter().filter_map(|e| if let Event::Key(k) = e { k.text.clone() } else { None }).collect();
            assert!(typed.len() <= 1, "{broken:?} was typed as {typed:?}");
        }
    }

    #[test]
    fn a_paste_is_one_event_however_it_is_cut() {
        let whole = b"\x1b[200~one\r\ntwo \x1b[31m\x1b[201~x";
        for cut in 0..whole.len() {
            let mut decoder = Decoder::default();
            let mut out = Vec::new();
            decoder.feed(&whole[..cut], &mut out);
            decoder.feed(&whole[cut..], &mut out);
            assert_eq!(out[0], Event::Paste("one\ntwo \x1b[31m".into()), "cut at {cut}");
            assert_eq!(out.len(), 2);
        }
    }

    #[test]
    fn a_lone_escape_waits_until_nothing_follows() {
        let mut decoder = Decoder::default();
        let mut out = Vec::new();
        decoder.feed(b"\x1b", &mut out);
        assert!(out.is_empty() && decoder.pending());
        decoder.flush(&mut out);
        assert_eq!(out, [Event::Key(KeyEvent::plain(Key::Escape))]);
    }

    #[test]
    fn answers_are_told_apart_from_keys() {
        assert_eq!(events(b"\x1b_Gi=7;OK\x1b\\"), [Event::Graphics { id: 7, ok: true, message: "OK".into() }]);
        assert_eq!(events(b"\x1b[0n"), [Event::Status]);
        assert_eq!(events(b"\x1b[6;19;9t"), [Event::CellSize { width: 9, height: 19 }]);
        assert_eq!(events(b"\x1b[?1016;2$y"), [Event::Mode { mode: 1016, state: 2 }]);
        assert_eq!(events(b"\x1bP>|kitty(0.48.0)\x1b\\"), [Event::Version("kitty(0.48.0)".into())]);
        assert_eq!(events(b"\x1b]11;rgb:00/00/00\x07"), [Event::Osc { code: 11, body: "rgb:00/00/00".into() }]);
        assert_eq!(events(b"\x1b[I\x1b[O"), [Event::Focus(true), Event::Focus(false)]);
    }
}
