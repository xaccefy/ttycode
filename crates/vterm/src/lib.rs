//! A terminal that exists only in memory.
//!
//! It runs a program on a real pty, answers the queries programs send to find out what a terminal
//! can do, and keeps the images they draw with the [kitty graphics protocol], so a test can look at
//! what a person would see. Text cells are ignored: the programs it exists for draw pixels.
//!
//! [kitty graphics protocol]: https://sw.kovidgoyal.net/kitty/graphics-protocol/

mod graphics;
mod keys;
mod parser;
mod session;

pub use graphics::{Graphics, Picture};
pub use keys::{encode_key, encode_mouse, MouseAction};
pub use session::{Session, SessionOptions};

/// What the terminal claims to be, in its answer to `XTVERSION`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity(pub String);

impl Default for Identity {
    fn default() -> Self {
        Identity("kitty(0.48.0)".into())
    }
}

/// How the pretend terminal behaves.
#[derive(Debug, Clone)]
pub struct Config {
    pub cols: u32,
    pub rows: u32,
    /// Size of a cell in pixels.
    pub cell: (u32, u32),
    pub identity: Identity,
    /// Whether shared memory and temporary files can be read: false for a terminal across ssh.
    pub local: bool,
    /// Whether it draws images at all.
    pub graphics: bool,
    /// Whether it reports mouse positions in pixels.
    pub pixel_mouse: bool,
    /// Whether it speaks the kitty keyboard protocol.
    pub kitty_keyboard: bool,
    pub background: [u8; 3],
    pub foreground: [u8; 3],
    pub ansi: [[u8; 3]; 16],
}

impl Default for Config {
    fn default() -> Self {
        Config {
            cols: 150,
            rows: 45,
            cell: (9, 19),
            identity: Identity::default(),
            local: true,
            graphics: true,
            pixel_mouse: true,
            kitty_keyboard: true,
            background: [13, 15, 19],
            foreground: [230, 233, 239],
            ansi: [
                [26, 27, 30],
                [229, 72, 77],
                [48, 164, 108],
                [245, 165, 36],
                [93, 156, 255],
                [186, 148, 255],
                [94, 201, 227],
                [200, 205, 215],
                [90, 96, 106],
                [255, 108, 112],
                [76, 194, 138],
                [255, 196, 84],
                [124, 178, 255],
                [206, 176, 255],
                [126, 220, 240],
                [235, 238, 245],
            ],
        }
    }
}

/// The terminal: feed it what a program writes, read back what it would answer and show.
pub struct Term {
    pub config: Config,
    pub graphics: Graphics,
    parser: parser::Parser,
    /// Cursor position, zero based.
    pub cursor: (u32, u32),
    pub cursor_visible: bool,
    saved_cursor: (u32, u32),
    /// Private modes that are on.
    pub modes: std::collections::BTreeSet<u32>,
    /// The stack of kitty keyboard flags.
    pub keyboard: Vec<u32>,
    pub title: String,
    pub clipboard: String,
    replies: Vec<u8>,
    /// Bytes received in total, to compare how much programs send.
    pub received: u64,
    /// Frames finished with a synchronized update.
    pub frames: u64,
    /// Plain text written to the screen, for programs that print an error and leave.
    pub text: String,
}

impl Term {
    pub fn new(config: Config) -> Term {
        Term {
            graphics: Graphics::default(),
            parser: parser::Parser::default(),
            cursor: (0, 0),
            cursor_visible: true,
            saved_cursor: (0, 0),
            modes: Default::default(),
            keyboard: Vec::new(),
            title: String::new(),
            clipboard: String::new(),
            replies: Vec::new(),
            received: 0,
            frames: 0,
            text: String::new(),
            config,
        }
    }

    pub fn pixel_size(&self) -> (u32, u32) {
        (self.config.cols * self.config.cell.0, self.config.rows * self.config.cell.1)
    }

    /// Takes in what the program wrote and returns what the terminal answers.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.received += bytes.len() as u64;
        let mut parser = std::mem::take(&mut self.parser);
        parser.feed(bytes, |event| self.handle(event));
        self.parser = parser;
        std::mem::take(&mut self.replies)
    }

    /// Whether a synchronized update is in progress: the screen is about to change.
    pub fn updating(&self) -> bool {
        self.modes.contains(&2026)
    }

    /// The screen as RGBA pixels.
    pub fn screenshot(&self) -> Picture {
        let (width, height) = self.pixel_size();
        self.graphics.compose(width, height, self.config.background)
    }

    fn reply(&mut self, bytes: impl AsRef<[u8]>) {
        self.replies.extend_from_slice(bytes.as_ref());
    }

    fn handle(&mut self, event: parser::Event<'_>) {
        use parser::Event;
        match event {
            Event::Print(c) => {
                if self.text.len() < 1 << 20 {
                    self.text.push(c);
                }
                self.cursor.0 = (self.cursor.0 + 1).min(self.config.cols.saturating_sub(1));
            }
            Event::Control(b) => match b {
                b'\n' => {
                    self.text.push('\n');
                    self.cursor.1 = (self.cursor.1 + 1).min(self.config.rows.saturating_sub(1));
                }
                b'\r' => self.cursor.0 = 0,
                8 => self.cursor.0 = self.cursor.0.saturating_sub(1),
                _ => {}
            },
            Event::Esc(b) => match b {
                b'7' => self.saved_cursor = self.cursor,
                b'8' => self.cursor = self.saved_cursor,
                _ => {}
            },
            Event::Csi { prefix, params, middle, last } => self.csi(prefix, params, middle, last),
            Event::Osc(body) => self.osc(body),
            Event::Dcs => {}
            Event::Apc(body) => {
                if let Some(command) = body.strip_prefix(b"G") {
                    self.graphics_command(command);
                }
            }
        }
    }

    fn graphics_command(&mut self, command: &[u8]) {
        if !self.config.graphics {
            return;
        }
        let cell = self.config.cell;
        let reply = self.graphics.command(command, self.cursor, cell, self.config.local);
        if let Some(moved) = self.graphics.cursor_move.take() {
            self.cursor.0 = (self.cursor.0 + moved.0).min(self.config.cols.saturating_sub(1));
            self.cursor.1 = (self.cursor.1 + moved.1).min(self.config.rows.saturating_sub(1));
        }
        if let Some(reply) = reply {
            self.reply(reply);
        }
    }

    fn csi(&mut self, prefix: u8, params: &str, middle: &str, last: u8) {
        let number = |index: usize, default: u32| -> u32 {
            params
                .split(';')
                .nth(index)
                .and_then(|p| p.split(':').next())
                .and_then(|p| p.parse().ok())
                .unwrap_or(default)
        };
        let (cols, rows) = (self.config.cols, self.config.rows);
        match (prefix, middle, last) {
            (0, "", b'H' | b'f') => {
                self.cursor = (
                    number(1, 1).max(1).min(cols) - 1,
                    number(0, 1).max(1).min(rows) - 1,
                );
            }
            (0, "", b'G') => self.cursor.0 = number(0, 1).max(1).min(cols) - 1,
            (0, "", b'd') => self.cursor.1 = number(0, 1).max(1).min(rows) - 1,
            (0, "", b'A') => self.cursor.1 = self.cursor.1.saturating_sub(number(0, 1).max(1)),
            (0, "", b'B') => self.cursor.1 = (self.cursor.1 + number(0, 1).max(1)).min(rows - 1),
            (0, "", b'C') => self.cursor.0 = (self.cursor.0 + number(0, 1).max(1)).min(cols - 1),
            (0, "", b'D') => self.cursor.0 = self.cursor.0.saturating_sub(number(0, 1).max(1)),
            (0, "", b's') => self.saved_cursor = self.cursor,
            (0, "", b'u') => self.cursor = self.saved_cursor,
            (0, "", b'J') if number(0, 0) >= 2 => self.graphics.clear_placements(),
            (b'?', "", b'h' | b'l') => {
                for mode in params.split(';').filter_map(|p| p.parse::<u32>().ok()) {
                    let on = last == b'h';
                    if mode == 2026 && !on && self.modes.contains(&2026) {
                        self.frames += 1;
                    }
                    if mode == 25 {
                        self.cursor_visible = on;
                    }
                    if mode == 1049 {
                        self.graphics.clear_placements();
                        self.cursor = (0, 0);
                    }
                    if on {
                        self.modes.insert(mode);
                    } else {
                        self.modes.remove(&mode);
                    }
                }
            }
            (b'?', "$", b'p') => {
                let mode = number(0, 0);
                let state = match mode {
                    1016 if !self.config.pixel_mouse => 0,
                    1000 | 1002 | 1003 | 1004 | 1006 | 1016 | 2004 | 2026 | 2027 | 2031 | 2048 | 1049 | 25 => {
                        if self.modes.contains(&mode) { 1 } else { 2 }
                    }
                    _ => 0,
                };
                self.reply(format!("\x1b[?{mode};{state}$y"));
            }
            (0, "", b'c') => self.reply("\x1b[?62;22;52c"),
            (b'>', "", b'c') => self.reply("\x1b[>1;4800;48c"),
            (b'>', "", b'q') => {
                let name = self.config.identity.0.clone();
                self.reply(format!("\x1bP>|{name}\x1b\\"));
            }
            (0, "", b'n') if number(0, 0) == 6 => {
                let (x, y) = self.cursor;
                self.reply(format!("\x1b[{};{}R", y + 1, x + 1));
            }
            (0, "", b'n') if number(0, 0) == 5 => self.reply("\x1b[0n"),
            (b'?', "", b'n') if number(0, 0) == 996 => self.reply("\x1b[?997;1n"),
            (0, "", b't') => {
                let (cw, ch) = self.config.cell;
                match number(0, 0) {
                    14 => self.reply(format!("\x1b[4;{};{}t", rows * ch, cols * cw)),
                    16 => self.reply(format!("\x1b[6;{ch};{cw}t")),
                    18 => self.reply(format!("\x1b[8;{rows};{cols}t")),
                    _ => {}
                }
            }
            (b'?', "", b'u') if self.config.kitty_keyboard => {
                let flags = self.keyboard.last().copied().unwrap_or(0);
                self.reply(format!("\x1b[?{flags}u"));
            }
            (b'>', "", b'u') => self.keyboard.push(number(0, 0)),
            (b'<', "", b'u') => {
                for _ in 0..number(0, 1).max(1) {
                    self.keyboard.pop();
                }
            }
            (b'=', "", b'u') => {
                if self.keyboard.is_empty() {
                    self.keyboard.push(0);
                }
                let flags = number(0, 0);
                if let Some(top) = self.keyboard.last_mut() {
                    match number(1, 1) {
                        2 => *top |= flags,
                        3 => *top &= !flags,
                        _ => *top = flags,
                    }
                }
            }
            _ => {}
        }
    }

    fn osc(&mut self, body: &[u8]) {
        let text = String::from_utf8_lossy(body).into_owned();
        let (code, rest) = text.split_once(';').unwrap_or((&text, ""));
        let rgb = |c: [u8; 3]| format!("rgb:{0:02x}{0:02x}/{1:02x}{1:02x}/{2:02x}{2:02x}", c[0], c[1], c[2]);
        match code {
            "0" | "2" => self.title = rest.to_string(),
            "4" => {
                let parts: Vec<&str> = rest.split(';').collect();
                for pair in parts.chunks(2) {
                    if let [slot, "?"] = pair
                        && let Some(color) = slot.parse::<usize>().ok().and_then(|s| self.config.ansi.get(s).copied())
                    {
                        self.reply(format!("\x1b]4;{slot};{}\x1b\\", rgb(color)));
                    }
                }
            }
            "10" if rest == "?" => {
                let color = rgb(self.config.foreground);
                self.reply(format!("\x1b]10;{color}\x1b\\"));
            }
            "11" if rest == "?" => {
                let color = rgb(self.config.background);
                self.reply(format!("\x1b]11;{color}\x1b\\"));
            }
            "52" => {
                use base64::Engine;
                let (which, data) = rest.split_once(';').unwrap_or(("c", rest));
                if data == "?" {
                    let held = base64::engine::general_purpose::STANDARD.encode(&self.clipboard);
                    self.reply(format!("\x1b]52;{which};{held}\x1b\\"));
                } else if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) {
                    self.clipboard = String::from_utf8_lossy(&bytes).into_owned();
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_what_programs_ask_at_startup() {
        let mut term = Term::new(Config::default());
        assert_eq!(term.feed(b"\x1b[16t"), b"\x1b[6;19;9t");
        assert_eq!(term.feed(b"\x1b[?u"), b"\x1b[?0u");
        assert_eq!(term.feed(b"\x1b[>1u\x1b[?u"), b"\x1b[?1u");
        assert_eq!(term.feed(b"\x1b]11;?\x07"), b"\x1b]11;rgb:0d0d/0f0f/1313\x1b\\");
        assert_eq!(term.feed(b"\x1b[?1016$p"), b"\x1b[?1016;2$y");
        assert!(String::from_utf8(term.feed(b"\x1b[>0q")).unwrap().contains("kitty"));
    }

    #[test]
    fn sequences_split_between_reads_are_put_back_together() {
        let mut term = Term::new(Config::default());
        assert_eq!(term.feed(b"\x1b[1"), b"");
        assert_eq!(term.feed(b"6t"), b"\x1b[6;19;9t");
        assert_eq!(term.feed(b"\x1b]11;"), b"");
        assert!(!term.feed(b"?\x1b\\").is_empty());
    }

    #[test]
    fn an_image_lands_where_the_cursor_was() {
        use base64::Engine;
        let mut term = Term::new(Config { cols: 4, rows: 2, cell: (2, 2), ..Config::default() });
        let red = base64::engine::general_purpose::STANDARD.encode([255u8, 0, 0, 255].repeat(4));
        term.feed(format!("\x1b[2;3H\x1b_Ga=T,f=32,s=2,v=2,i=7,q=2;{red}\x1b\\").as_bytes());
        let shot = term.screenshot();
        assert_eq!(shot.pixel(4, 2), [255, 0, 0, 255]);
        assert_eq!(shot.pixel(3, 2), [13, 15, 19, 255]);
        term.feed(b"\x1b_Ga=d,d=I,i=7\x1b\\");
        assert_eq!(term.screenshot().pixel(4, 2), [13, 15, 19, 255]);
    }
}
