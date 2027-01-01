//! Showing pictures through tmux, which knows nothing of them. It hands sequences on to the terminal
//! it runs in when they are wrapped for that, and keeps characters that stand for parts of a
//! picture like any other text: so pictures follow when panes are moved, hidden or split.

use std::process::{Command, Stdio};

pub fn inside() -> bool {
    std::env::var_os("TMUX").is_some_and(|v| !v.is_empty())
}

/// Lets sequences through, and has tmux tell keys apart: what the original sets.
pub fn prepare() {
    let tmux = |args: &[&str]| {
        let output = Command::new("tmux").args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
        output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
    };
    tmux(&["set", "-p", "allow-passthrough", "on", ";", "set", "-s", "focus-events", "on", ";", "set", "-s", "extended-keys", "on"]);
    tmux(&["set", "-s", "extended-keys-format", "csi-u"]);
    if let Some(name) = tmux(&["display", "-p", "#{client_termname}"]).filter(|n| !n.is_empty()) {
        let feature = format!("{name}:extkeys");
        let known = tmux(&["show", "-s", "terminal-features"]).unwrap_or_default();
        if !known.contains(&feature) {
            tmux(&["set", "-as", "terminal-features", &feature]);
        }
    }
}

/// Appends a sequence so that tmux hands it on.
pub fn wrap(sequence: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(b"\x1bPtmux;");
    for byte in sequence {
        if *byte == 0x1b {
            out.push(0x1b);
        }
        out.push(*byte);
    }
    out.extend_from_slice(b"\x1b\\");
}

/// The marks that count rows and columns, as the protocol lists them; its first ones.
const MARKS: [u16; 128] = [
    0x0305, 0x030D, 0x030E, 0x0310, 0x0312, 0x033D, 0x033E, 0x033F, 0x0346, 0x034A, 0x034B, 0x034C, 0x0350, 0x0351, 0x0352, 0x0357, //
    0x035B, 0x0363, 0x0364, 0x0365, 0x0366, 0x0367, 0x0368, 0x0369, 0x036A, 0x036B, 0x036C, 0x036D, 0x036E, 0x036F, 0x0483, 0x0484, //
    0x0485, 0x0486, 0x0487, 0x0592, 0x0593, 0x0594, 0x0595, 0x0597, 0x0598, 0x0599, 0x059C, 0x059D, 0x059E, 0x059F, 0x05A0, 0x05A1, //
    0x05A8, 0x05A9, 0x05AB, 0x05AC, 0x05AF, 0x05C4, 0x0610, 0x0611, 0x0612, 0x0613, 0x0614, 0x0615, 0x0616, 0x0617, 0x0657, 0x0658, //
    0x0659, 0x065A, 0x065B, 0x065D, 0x065E, 0x06D6, 0x06D7, 0x06D8, 0x06D9, 0x06DA, 0x06DB, 0x06DC, 0x06DF, 0x06E0, 0x06E1, 0x06E2, //
    0x06E4, 0x06E7, 0x06E8, 0x06EB, 0x06EC, 0x0730, 0x0732, 0x0733, 0x0735, 0x0736, 0x073A, 0x073D, 0x073F, 0x0740, 0x0741, 0x0743, //
    0x0745, 0x0747, 0x0749, 0x074A, 0x07EB, 0x07EC, 0x07ED, 0x07EE, 0x07EF, 0x07F0, 0x07F1, 0x07F3, 0x0816, 0x0817, 0x0818, 0x0819, //
    0x081B, 0x081C, 0x081D, 0x081E, 0x081F, 0x0820, 0x0821, 0x0822, 0x0823, 0x0825, 0x0826, 0x0827, 0x0829, 0x082A, 0x082B, 0x082C, //
];

/// The most columns or rows one picture may take.
pub const MOST: u32 = MARKS.len() as u32;

/// The number of the picture for the `index`th tile. The cells tell its lowest byte by one of 256
/// colors, which get through where more colors do not, and its highest by a mark.
pub fn picture_id(own: u32, index: u32) -> u32 {
    let high = 1 + (own + index / 255) % (MOST - 1);
    high << 24 | (index % 255 + 1)
}

/// Appends the cells that stand for a picture `columns` by `rows` large.
pub fn cells(id: u32, (column, row): (u32, u32), (columns, rows): (u32, u32), out: &mut Vec<u8>) {
    let mark = |n: u32| char::from_u32(u32::from(MARKS[(n.min(MOST - 1)) as usize])).unwrap_or(' ');
    let mut text = format!("\x1b[38;5;{}m", id & 0xff);
    for y in 0..rows {
        text.push_str(&format!("\x1b[{};{}H", row + y + 1, column + 1));
        for x in 0..columns {
            text.extend(['\u{10EEEE}', mark(y), mark(x), mark(id >> 24)]);
        }
    }
    text.push_str("\x1b[39m");
    out.extend_from_slice(text.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequences_are_wrapped_for_the_way_through() {
        let mut out = Vec::new();
        wrap(b"\x1b_Ga=q;AAAA\x1b\\", &mut out);
        assert_eq!(out, b"\x1bPtmux;\x1b\x1b_Ga=q;AAAA\x1b\x1b\\\x1b\\");
    }

    #[test]
    fn cells_tell_picture_row_and_column() {
        let id = picture_id(5, 256);
        assert_eq!((id >> 24, id & 0xff), (7, 2));
        let mut out = Vec::new();
        cells(id, (3, 1), (2, 2), &mut out);
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("\x1b[38;5;2m\x1b[2;4H\u{10EEEE}\u{305}\u{305}\u{33f}\u{10EEEE}\u{305}\u{30d}\u{33f}\x1b[3;4H\u{10EEEE}\u{30d}\u{305}"), "{text:?}");
        let ids: std::collections::BTreeSet<u32> = (0..3000).map(|n| picture_id(99, n)).collect();
        assert_eq!(ids.len(), 3000);
    }
}
