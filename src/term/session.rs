//! Finding out what the terminal can do, taking over its screen, and giving it back.

use std::io;
use std::time::Duration;

use super::input::{Decoder, Event};
use super::kitty::{Medium, write_shared};
use super::tmux;
use super::tty::{Size, Tty};
use crate::theme::color::Rgb;
use crate::theme::generate::Palette;
use crate::workbench::glide::Wheel;

/// What a terminal answered at startup.
#[derive(Debug, Clone)]
pub struct Capabilities {
    pub size: Size,
    /// Its name and version, such as `kitty(0.48.0)`.
    pub identity: String,
    /// How it can take pictures; `None` when it shows none.
    pub medium: Option<Medium>,
    pub keyboard: bool,
    pub pixel_mouse: bool,
    pub palette: PartialPalette,
    /// Whether it answered anything at all.
    pub answered: bool,
}

impl Capabilities {
    /// Whether it shows any part of a picture at any pixel, as the protocol has it. Those that take
    /// pictures without that are left alone.
    pub fn exact(&self) -> bool {
        let known = ["kitty(", "ghostty"].iter().any(|name| self.identity.starts_with(name));
        known && std::env::var("TTYCODE_SCROLL").as_deref() != Ok("send")
    }

    /// What one step of the wheel stands for, for a terminal with cells of `cell` of our pixels.
    pub fn wheel(&self, cell: (f32, f32), env: &dyn Fn(&str) -> Option<String>) -> Wheel {
        let program = env("TERM_PROGRAM").unwrap_or_default();
        // Tern calls itself kitty, and keeps what goes sideways to itself.
        let tern = program == "tern" || env("TERN_PANE").is_some();
        // These send a step for each row of text that two fingers go, and several for a notch.
        let rows = tern || self.identity.starts_with("ghostty");
        let notch = Wheel::default().step;
        let step = match () {
            () if rows => cell,
            // A notch is one step for kitty, and sideways a step is a column that two fingers went.
            () if self.identity.starts_with("kitty(") => (cell.0, notch.1),
            () => notch,
        };
        Wheel { step, rows, sideways: !tern, glides: true }
    }
}

/// The colors a terminal told, some of which may be missing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PartialPalette {
    pub background: Option<Rgb>,
    pub foreground: Option<Rgb>,
    pub ansi: [Option<Rgb>; 16],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteSource {
    Terminal,
    Cache,
    Default,
}

impl PartialPalette {
    pub fn is_complete(&self) -> bool {
        self.background.is_some() && self.foreground.is_some() && self.ansi.iter().all(Option::is_some)
    }

    pub fn take(&mut self, code: u32, body: &str) {
        match code {
            10 => self.foreground = parse_color(body).or(self.foreground),
            11 => self.background = parse_color(body).or(self.background),
            4 => {
                if let Some((slot, color)) = body.split_once(';')
                    && let Some(slot) = slot.parse::<usize>().ok().filter(|s| *s < 16)
                {
                    self.ansi[slot] = parse_color(color).or(self.ansi[slot]);
                }
            }
            _ => {}
        }
    }

    /// Fills in what is missing from the palette used last time, or from the built-in one.
    pub fn resolve(&self, cached: Option<Palette>) -> (Palette, PaletteSource) {
        let source = if self.is_complete() {
            PaletteSource::Terminal
        } else if cached.is_some() {
            PaletteSource::Cache
        } else {
            PaletteSource::Default
        };
        let base = cached.unwrap_or_default();
        // A terminal that says nothing about its background looks like last time.
        let Some(background) = self.background else { return (base, source) };
        let palette = Palette {
            background,
            foreground: self.foreground.unwrap_or(base.foreground),
            ansi: std::array::from_fn(|i| self.ansi[i].unwrap_or(base.ansi[i])),
        };
        (palette, source)
    }
}

/// Terminals answer as `rgb:RRRR/GGGG/BBBB`, at whatever width they like, so each part is scaled
/// by its own number of digits.
pub fn parse_color(reply: &str) -> Option<Rgb> {
    let at = reply.find("rgb:")? + 4;
    let mut parts = reply[at..].split('/').map(|part| {
        let digits: String = part.chars().take_while(char::is_ascii_hexdigit).collect();
        let value = u32::from_str_radix(&digits, 16).ok()?;
        let most = 16f64.powi(digits.len() as i32) - 1.0;
        Some((f64::from(value) / most * 255.0 + 0.5) as u8)
    });
    Some([parts.next()??, parts.next()??, parts.next()??])
}

const DIRECT_PROBE: u32 = 31;
const SHARED_PROBE: u32 = 32;
const FILE_PROBE: u32 = 33;

pub fn colors_query() -> String {
    let mut out = String::from("\x1b]11;?\x1b\\\x1b]10;?\x1b\\");
    for slot in 0..16 {
        out.push_str(&format!("\x1b]4;{slot};?\x1b\\"));
    }
    out
}

/// Asks for everything at once and reads until the answer to the last question, which every
/// terminal gives.
pub fn probe(tty: &Tty, graphics: bool) -> io::Result<Capabilities> {
    use base64::Engine;
    let encode = |data: &[u8]| base64::engine::general_purpose::STANDARD.encode(data);
    let mut query = colors_query();
    query.push_str("\x1b[>0q\x1b[?u\x1b[?1016$p\x1b[16t");
    let shared = format!("/ttycode-probe-{}", std::process::id());
    let file = std::env::temp_dir().join(format!("tty-graphics-protocol-ttycode-probe-{}", std::process::id()));
    let inside = graphics && tmux::inside();
    if inside {
        tmux::prepare();
    }
    if graphics {
        let mut ask = |sequence: String| {
            if inside {
                let mut wrapped = Vec::new();
                tmux::wrap(sequence.as_bytes(), &mut wrapped);
                query.push_str(&String::from_utf8_lossy(&wrapped));
            } else {
                query.push_str(&sequence);
            }
        };
        if inside {
            // It may not know how large a cell is.
            ask("\x1b[16t".into());
        }
        ask(format!("\x1b_Gi={DIRECT_PROBE},s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\"));
        if write_shared(&shared, 4, |out| out.fill(0)).is_ok() {
            ask(format!("\x1b_Gi={SHARED_PROBE},s=1,v=1,a=q,t=s,f=32;{}\x1b\\", encode(shared.as_bytes())));
        }
        if std::fs::write(&file, [0u8; 4]).is_ok() {
            ask(format!("\x1b_Gi={FILE_PROBE},s=1,v=1,a=q,t=t,f=32;{}\x1b\\", encode(file.to_string_lossy().as_bytes())));
        }
    }
    query.push_str("\x1b[c");
    let mut decoder = Decoder::default();
    let mut events = Vec::new();
    let mut read = 0;
    // tmux answers the last question itself, before the terminal around it has answered the others.
    let idle = if inside { 300 } else { 600 };
    tty.ask(query.as_bytes(), Duration::from_millis(idle), Duration::from_millis(2500), |heard| {
        decoder.feed(&heard[read..], &mut events);
        read = heard.len();
        let last = if inside { events.iter().any(|e| matches!(e, Event::Graphics { id: FILE_PROBE, .. })) } else { events.contains(&Event::DeviceAttributes) };
        last.then_some(())
    })?;
    if graphics {
        let _ = std::fs::remove_file(&file);
        if let Ok(name) = std::ffi::CString::new(shared) {
            // SAFETY: the name is a valid C string for the call.
            unsafe { libc::shm_unlink(name.as_ptr()) };
        }
    }
    let mut found = Capabilities {
        size: tty.size()?,
        identity: String::new(),
        medium: None,
        keyboard: false,
        pixel_mouse: false,
        palette: PartialPalette::default(),
        answered: !events.is_empty(),
    };
    let mut reported = None;
    let mut works = [false; 3];
    for event in events {
        match event {
            Event::Osc { code, body } => found.palette.take(code, &body),
            Event::Version(name) => found.identity = name,
            Event::KeyboardFlags(_) => found.keyboard = true,
            Event::Mode { mode: 1016, state } => found.pixel_mouse = state != 0 && state != 4,
            Event::CellSize { width, height } => reported = Some((width, height)),
            Event::Graphics { id, ok: true, .. } if (DIRECT_PROBE..=FILE_PROBE).contains(&id) => works[(id - DIRECT_PROBE) as usize] = true,
            _ => {}
        }
    }
    found.medium = match std::env::var("TTYCODE_GRAPHICS").as_deref() {
        Ok("shared") => Some(Medium::Shared),
        Ok("file") => Some(Medium::File),
        Ok("inline") => Some(Medium::Inline),
        _ if works[1] => Some(Medium::Shared),
        _ if works[2] => Some(Medium::File),
        _ if works[0] => Some(Medium::Inline),
        // Its answers may not find their way back through tmux.
        _ if inside => Some(Medium::Inline),
        _ => None,
    };
    if found.size.cell.0 == 0 || found.size.cell.1 == 0 {
        found.size.cell = reported.filter(|(w, h)| *w > 0 && *h > 0).unwrap_or((9, 18));
    }
    Ok(found)
}

/// Reads only the terminal's colors, for `ttycode --theme`.
pub fn read_palette() -> PartialPalette {
    let Ok(mut tty) = Tty::open() else { return PartialPalette::default() };
    if tty.raw().is_err() {
        return PartialPalette::default();
    }
    let found = probe(&tty, false).map(|c| c.palette).unwrap_or_default();
    tty.restore();
    found
}

/// Takes over the screen: the alternate one, no cursor, all keys and the mouse.
pub fn enter(tty: &Tty, found: &Capabilities) -> io::Result<()> {
    let mut out = String::from("\x1b[?1049h\x1b[2J\x1b[H\x1b[?25l\x1b[?1003h\x1b[?1006h");
    if found.pixel_mouse {
        out.push_str("\x1b[?1016h");
    }
    // Focus, pastes in one piece, and news of a change between dark and light.
    out.push_str("\x1b[?1004h\x1b[?2004h\x1b[?2031h");
    if found.keyboard {
        // Tell keys apart, and give the key of the US layout for shortcuts.
        out.push_str("\x1b[>5u");
    } else {
        out.push_str("\x1b[>4;2m");
    }
    tty.write_all(out.as_bytes())
}

/// Gives the screen back as it was.
pub fn leave(tty: &Tty, found: &Capabilities) -> io::Result<()> {
    let mut out = String::new();
    out.push_str(if found.keyboard { "\x1b[<u" } else { "\x1b[>4;0m" });
    out.push_str("\x1b[?2031l\x1b[?2004l\x1b[?1004l");
    if found.pixel_mouse {
        out.push_str("\x1b[?1016l");
    }
    out.push_str("\x1b[?1006l\x1b[?1003l\x1b]22;default\x1b\\\x1b[?25h\x1b[?1049l");
    tty.write_all(out.as_bytes())
}

/// How many pixels of the terminal one pixel of the interface takes.
///
/// `TTYCODE_SCALE` decides when set. Displays know their scale; a terminal on another machine is
/// judged by how large its text is.
pub fn scale_for(cell: (u32, u32), displays: &[f32]) -> f32 {
    if let Some(scale) = std::env::var("TTYCODE_SCALE").ok().and_then(|s| s.parse::<f32>().ok()).filter(|s| (0.5..=8.0).contains(s)) {
        return scale;
    }
    let choices: &[f32] = if displays.is_empty() { &[1.0, 1.25, 1.5, 2.0, 3.0] } else { displays };
    // A line of text is about 1.3 times as tall as its font, which is 14 pixels most of the time.
    let text = cell.1 as f32 / 1.3 / 14.0;
    let distance = |scale: f32| (text / scale).ln().abs();
    choices.iter().copied().min_by(|a, b| distance(*a).total_cmp(&distance(*b))).unwrap_or(1.0)
}

/// Whether this runs on another machine than the terminal it is shown in.
pub fn is_remote() -> bool {
    ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"].iter().any(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_are_scaled_by_their_width() {
        assert_eq!(parse_color("rgb:0d0d/0f0f/1313"), Some([13, 15, 19]));
        assert_eq!(parse_color("rgb:ff/80/00"), Some([255, 128, 0]));
        assert_eq!(parse_color("rgb:f/0/8"), Some([255, 0, 136]));
        assert_eq!(parse_color("nothing"), None);
    }

    #[test]
    fn missing_colors_come_from_last_time() {
        let mut partial = PartialPalette::default();
        let cached = Palette { background: [1, 1, 1], ..Palette::default() };
        assert_eq!(partial.resolve(Some(cached.clone())), (cached.clone(), PaletteSource::Cache));
        partial.take(11, "rgb:ff/ff/ff");
        let (palette, source) = partial.resolve(None);
        assert_eq!((palette.background, source), ([255; 3], PaletteSource::Default));
        for slot in 0..16 {
            partial.take(4, &format!("{slot};rgb:01/02/03"));
        }
        partial.take(10, "rgb:00/00/00");
        assert_eq!(partial.resolve(Some(cached)).1, PaletteSource::Terminal);
    }

    #[test]
    fn a_step_of_the_wheel_is_what_the_terminal_means_by_it() {
        let named = |identity: &str| Capabilities {
            size: Size { cols: 80, rows: 24, cell: (9, 19) },
            identity: identity.into(),
            medium: None,
            keyboard: true,
            pixel_mouse: true,
            palette: PartialPalette::default(),
            answered: true,
        };
        let (cell, plain, tern) = ((9.0, 19.0), |_: &str| None, |name: &str| (name == "TERM_PROGRAM").then(|| "tern".to_string()));
        assert_eq!(named("kitty(0.48.0)").wheel(cell, &plain).step, (9.0, 50.0));
        assert_eq!(named("ghostty 1.3.0").wheel(cell, &plain).step, cell);
        assert_eq!(named("WezTerm 2026").wheel(cell, &plain).step, (50.0, 50.0));
        let wheel = named("kitty(0.48.2)").wheel(cell, &tern);
        assert!(wheel.step == cell && wheel.rows && !wheel.sideways, "tern calls itself kitty");
        assert!(named("kitty(0.48.0)").exact() && !named("WezTerm 2026").exact());
    }

    #[test]
    fn the_scale_follows_the_size_of_the_text() {
        assert_eq!(scale_for((9, 19), &[]), 1.0);
        assert_eq!(scale_for((8, 17), &[]), 1.0);
        assert_eq!(scale_for((16, 36), &[]), 2.0);
        assert_eq!(scale_for((9, 19), &[2.0]), 2.0);
        assert_eq!(scale_for((18, 38), &[1.0, 2.0]), 2.0);
    }
}
