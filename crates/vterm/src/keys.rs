//! What a terminal sends for keys and the mouse.

/// Encodes a key chord such as `ctrl+shift+p`, `enter` or `a`, the way a terminal would with the
/// kitty keyboard protocol on, or the way terminals always have without it.
pub fn encode_key(chord: &str, kitty: bool) -> Vec<u8> {
    let mut mods = 0u32;
    let mut rest = chord;
    loop {
        let Some((head, tail)) = rest.split_once('+') else { break };
        if tail.is_empty() {
            break;
        }
        let bit = match head {
            "shift" => 1,
            "alt" | "option" => 2,
            "ctrl" => 4,
            "super" | "cmd" | "meta" | "win" => 8,
            _ => break,
        };
        mods |= bit;
        rest = tail;
    }
    let key = rest;
    let param = mods + 1;
    let letter = |last: char| {
        if mods == 0 { format!("\x1b[{last}") } else { format!("\x1b[1;{param}{last}") }
    };
    let tilde = |number: u32| {
        if mods == 0 { format!("\x1b[{number}~") } else { format!("\x1b[{number};{param}~") }
    };
    let named = match key {
        "up" => letter('A'),
        "down" => letter('B'),
        "right" => letter('C'),
        "left" => letter('D'),
        "home" => letter('H'),
        "end" => letter('F'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" => letter('P'),
        "f2" => letter('Q'),
        "f3" => tilde(13),
        "f4" => letter('S'),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        _ => String::new(),
    };
    if !named.is_empty() {
        return named.into_bytes();
    }
    let code = match key {
        "enter" => 13,
        "tab" => 9,
        "escape" | "esc" => 27,
        "backspace" => 127,
        "space" => 32,
        other => other.chars().next().map_or(0, u32::from),
    };
    if kitty {
        let text_key = matches!(key, "enter" | "tab" | "backspace");
        if mods == 0 && (text_key || (code >= 32 && code != 127)) {
            return char::from_u32(code).map(|c| c.to_string().into_bytes()).unwrap_or_default();
        }
        if mods == 1 && code >= 32 && !text_key {
            let upper: String = char::from_u32(code).into_iter().flat_map(char::to_uppercase).collect();
            return upper.into_bytes();
        }
        return if mods == 0 { format!("\x1b[{code}u") } else { format!("\x1b[{code};{param}u") }.into_bytes();
    }
    let mut out = Vec::new();
    if mods & 2 != 0 {
        out.push(0x1b);
    }
    if mods & 4 != 0 && (97..=122).contains(&code) {
        out.push(code as u8 - 96);
    } else if mods & 1 != 0 && key == "tab" {
        out.extend_from_slice(b"\x1b[Z");
    } else if let Some(c) = char::from_u32(code) {
        let mut buf = [0; 4];
        let c = if mods & 1 != 0 { c.to_ascii_uppercase() } else { c };
        out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    Move,
    Drag,
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
}

/// Encodes a mouse report in SGR form; `x` and `y` are zero based, cells or pixels.
pub fn encode_mouse(action: MouseAction, button: u8, mods: &str, x: u32, y: u32) -> Vec<u8> {
    let mut code = match action {
        MouseAction::Press | MouseAction::Release => u32::from(button),
        MouseAction::Move => 35,
        MouseAction::Drag => 32 + u32::from(button),
        MouseAction::WheelUp => 64,
        MouseAction::WheelDown => 65,
        MouseAction::WheelLeft => 66,
        MouseAction::WheelRight => 67,
    };
    for held in mods.split('+') {
        code += match held {
            "shift" => 4,
            "alt" => 8,
            "ctrl" => 16,
            _ => 0,
        };
    }
    let last = if action == MouseAction::Release { 'm' } else { 'M' };
    format!("\x1b[<{code};{};{}{last}", x + 1, y + 1).into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_encode_as_terminals_send_them() {
        assert_eq!(encode_key("a", true), b"a");
        assert_eq!(encode_key("shift+a", true), b"A");
        assert_eq!(encode_key("ctrl+p", true), b"\x1b[112;5u");
        assert_eq!(encode_key("ctrl+shift+p", true), b"\x1b[112;6u");
        assert_eq!(encode_key("ctrl+p", false), [16]);
        assert_eq!(encode_key("escape", true), b"\x1b[27u");
        assert_eq!(encode_key("enter", true), b"\r");
        assert_eq!(encode_key("ctrl+enter", true), b"\x1b[13;5u");
        assert_eq!(encode_key("shift+down", true), b"\x1b[1;2B");
        assert_eq!(encode_key("ctrl++", true), b"\x1b[43;5u");
    }
}
