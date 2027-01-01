//! What a terminal shows: the emulator, fed by a thread that reads what the program writes, and
//! the numbers its lines keep while others above them are let go of.

use std::fs::File;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Flags, Hyperlink};
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{Processor, Rgb};

use super::integration::{Lines, Marks, Part, Scanner, Sequence};
use crate::term::pty::PtySize;
use crate::workbench::{App, Finish, Message};

/// Hands on what the emulator wants done.
#[derive(Clone)]
pub struct Proxy {
    pub jobs: Sender<Message>,
    pub id: u32,
    pub writer: Sender<Vec<u8>>,
    pub size: Arc<Mutex<PtySize>>,
}

impl Proxy {
    pub fn tell(&self, finish: impl FnOnce(&mut App) + Send + 'static) {
        let _ = self.jobs.send(Message::Finish(Box::new(finish) as Finish));
    }
}

impl EventListener for Proxy {
    fn send_event(&self, event: Event) {
        let id = self.id;
        match event {
            Event::PtyWrite(text) => {
                let _ = self.writer.send(text.into_bytes());
            }
            Event::Title(title) => self.tell(move |app| app.terminal_titled(id, Some(title))),
            Event::ResetTitle => self.tell(move |app| app.terminal_titled(id, None)),
            Event::Bell => self.tell(move |app| app.terminal_rang(id)),
            Event::ClipboardStore(_, text) => self.tell(move |app| app.clipboard.write_text(&text)),
            Event::ClipboardLoad(_, format) => {
                let writer = self.writer.clone();
                self.tell(move |app| {
                    let _ = writer.send(format(&app.clipboard.read_text()).into_bytes());
                });
            }
            Event::ColorRequest(index, format) => {
                let writer = self.writer.clone();
                self.tell(move |app| {
                    let color = app.terminal_color(index);
                    let byte = |v: f32| (v * 255.0).round() as u8;
                    let _ = writer.send(format(Rgb { r: byte(color.r), g: byte(color.g), b: byte(color.b) }).into_bytes());
                });
            }
            Event::TextAreaSizeRequest(format) => {
                if let Ok(size) = self.size.lock() {
                    let size = WindowSize { num_lines: size.rows, num_cols: size.columns, cell_width: size.cell.0, cell_height: size.cell.1 };
                    let _ = self.writer.send(format(size).into_bytes());
                }
            }
            _ => {}
        }
    }
}

pub struct Shared {
    screen: Mutex<Screen>,
    /// How many are waiting for the screen, who go before what else the program has to say.
    waiting: AtomicU32,
    /// Something changed that was not painted yet.
    pub stale: AtomicBool,
}

impl Shared {
    pub fn new(screen: Screen) -> Shared {
        Shared { screen: Mutex::new(screen), waiting: AtomicU32::new(0), stale: AtomicBool::new(false) }
    }

    pub fn screen(&self) -> MutexGuard<'_, Screen> {
        self.waiting.fetch_add(1, Ordering::AcqRel);
        let screen = self.screen.lock().unwrap_or_else(|e| e.into_inner());
        self.waiting.fetch_sub(1, Ordering::AcqRel);
        screen
    }

    /// The same for the thread that writes to it, which lets others go first.
    fn screen_later(&self) -> MutexGuard<'_, Screen> {
        while self.waiting.load(Ordering::Acquire) > 0 {
            std::thread::yield_now();
        }
        self.screen.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// What a terminal shows, and what its shell says of it.
pub struct Screen {
    pub term: Term<Proxy>,
    pub marks: Marks,
    /// How many lines are kept above the screen.
    limit: usize,
}

/// Lines that may come at once on top of those that are kept: old ones are let go of here, not by
/// the emulator, so that it is known how many went.
pub const SPARE: usize = 256;

impl std::ops::Deref for Screen {
    type Target = Term<Proxy>;
    fn deref(&self) -> &Term<Proxy> {
        &self.term
    }
}

impl std::ops::DerefMut for Screen {
    fn deref_mut(&mut self) -> &mut Term<Proxy> {
        &mut self.term
    }
}

impl Screen {
    pub fn new(term: Term<Proxy>, limit: usize) -> Screen {
        Screen { term, marks: Marks::default(), limit }
    }

    pub fn alternate(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    /// The number of the first line there still is.
    fn first(&self) -> usize {
        self.marks.gone
    }

    /// The number of a line, counted from the first there ever was.
    pub fn number(&self, line: Line) -> usize {
        (self.marks.gone + self.term.grid().history_size()).saturating_add_signed(line.0 as isize)
    }

    /// The line with such a number, if it is still there.
    pub fn line_numbered(&self, number: usize) -> Option<Line> {
        let line = number.checked_sub(self.marks.gone)? as i64 - self.term.grid().history_size() as i64;
        (line <= i64::from(self.term.grid().bottommost_line().0)).then_some(Line(line as i32))
    }

    /// The number of the line at the top of what shows.
    pub fn top(&self) -> usize {
        self.number(Line(-(self.term.grid().display_offset() as i32)))
    }

    pub fn write(&mut self, parser: &mut Processor, bytes: &[u8]) {
        // Not so much at once that lines could go without being counted.
        for piece in bytes.chunks(SPARE / 2) {
            parser.advance(&mut self.term, piece);
            self.count_lines();
        }
    }

    /// Writes something of the program itself, which may hold marks like those of a shell.
    pub fn say(&mut self, text: &str) {
        let mut parser = Processor::new();
        Scanner::default().feed(text.as_bytes(), |part| match part {
            Part::Bytes(bytes) => self.write(&mut parser, bytes),
            Part::Sequence(sequence) => self.take(&sequence, ""),
        });
    }

    /// Whether nothing stands before the cursor on its line.
    pub fn at_line_start(&self) -> bool {
        self.term.grid().cursor.point.column.0 == 0
    }

    /// Goes on below what another terminal showed, whose place this one takes.
    pub fn carry_on(&mut self, before: &mut Screen) {
        let blank = alacritty_terminal::term::cell::Cell::default();
        *self.term.grid_mut() = std::mem::replace(before.term.grid_mut(), alacritty_terminal::grid::Grid::new(1, 1, 0));
        self.term.grid_mut().cursor.template = blank;
        self.term.scroll_display(alacritty_terminal::grid::Scroll::Bottom);
        self.marks = std::mem::take(&mut before.marks);
        self.count_lines();
    }

    pub fn count_lines(&mut self) {
        if self.alternate() {
            return;
        }
        let now = self.term.grid().history_size();
        if now < self.marks.history {
            // It was cleared.
            self.marks.gone += self.marks.history - now;
            self.marks.drop_gone();
        }
        if now > self.limit {
            self.term.grid_mut().update_history(self.limit);
            self.term.grid_mut().update_history(self.limit + SPARE);
            self.marks.gone += now - self.limit;
            self.marks.drop_gone();
        }
        self.marks.history = now.min(self.limit);
    }

    /// Behaves by other settings from now on.
    pub fn set_options(&mut self, config: alacritty_terminal::term::Config, limit: usize) {
        self.limit = limit;
        self.term.set_options(config);
        self.count_lines();
    }

    /// Takes in something a shell or another program says about itself.
    fn take(&mut self, sequence: &Sequence<'_>, nonce: &str) {
        let cursor = self.term.grid().cursor.point;
        let line = self.number(cursor.line);
        if sequence.code == 633
            && sequence.text == "C"
            && !self.marks.knows_text()
            && let Some(from) = self.marks.waiting.and_then(|w| w.input)
        {
            // The shell did not say what is run: it is what stands behind the prompt.
            let text = self.text_from(from, (line, cursor.column.0));
            self.marks.set_text(text);
        }
        self.marks.take(sequence, (line, cursor.column.0), nonce);
    }

    /// The text from one place up to another, rows and columns counted from the first there were.
    pub fn text_from(&self, from: (usize, usize), to: (usize, usize)) -> String {
        let mut out = String::new();
        for number in from.0..=to.0 {
            let Some(line) = self.line_numbered(number) else { continue };
            let row = &self.term.grid()[line];
            let first = if number == from.0 { from.1 } else { 0 };
            let last = if number == to.0 { to.1 } else { self.term.grid().columns() };
            let text: String = (first..last).map(|c| &row[Column(c)]).filter(|c| !c.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)).map(|c| c.c).collect();
            if row[self.term.grid().last_column()].flags.contains(Flags::WRAPLINE) {
                out.push_str(&text);
            } else {
                out.push_str(text.trim_end());
                out.push('\n');
            }
        }
        out.trim().to_string()
    }

    /// Lets go of everything above the line of the cursor, which becomes the first.
    pub fn clear(&mut self) {
        let cursor = self.term.grid().cursor.point;
        let first = self.number(cursor.line);
        let up = cursor.line.0.max(0) as usize;
        let region = Line(0)..Line(self.term.grid().screen_lines() as i32);
        self.term.grid_mut().scroll_up(&region, up);
        self.term.grid_mut().cursor.point.line = Line(0);
        let blank = self.term.grid().cursor.template.clone();
        for row in 1..self.term.grid().screen_lines() as i32 {
            for column in 0..self.term.grid().columns() {
                self.term.grid_mut()[Line(row)][Column(column)] = blank.clone();
            }
        }
        self.term.selection = None;
        self.term.grid_mut().clear_history();
        self.marks.gone = first;
        self.marks.history = 0;
        self.marks.drop_gone();
    }

    /// Changes the size. The marks go with their lines, which are wrapped anew.
    pub fn resize(&mut self, size: PtySize) {
        let wraps = self.term.grid().columns() != size.columns as usize && !self.alternate();
        let name = |index: usize| Hyperlink::new(Some(format!("ttycode-mark-{index}")), String::new());
        if wraps {
            let numbers: Vec<usize> = self.marks.places().into_iter().map(|p| *p).collect();
            for (index, number) in numbers.into_iter().enumerate() {
                if let Some(line) = self.line_numbered(number) {
                    let cell = &mut self.term.grid_mut()[line][Column(0)];
                    if cell.hyperlink().is_none() {
                        cell.set_hyperlink(Some(name(index)));
                    }
                }
            }
        }
        self.term.resize(Grid(size));
        self.marks.history = if self.alternate() { self.marks.history } else { self.term.grid().history_size() };
        if wraps {
            let mut moved: Vec<(usize, usize)> = Vec::new();
            let first = self.first() + self.term.grid().history_size();
            let (top, bottom, columns) = (self.term.grid().topmost_line().0, self.term.grid().bottommost_line().0, self.term.grid().columns());
            for line in top..=bottom {
                for column in 0..columns {
                    let cell = &mut self.term.grid_mut()[Line(line)][Column(column)];
                    let Some(index) = cell.hyperlink().and_then(|l| l.id().strip_prefix("ttycode-mark-")?.parse().ok()) else { continue };
                    cell.set_hyperlink(None);
                    moved.push((index, first.saturating_add_signed(line as isize)));
                }
            }
            let mut places = self.marks.places();
            for (index, number) in moved {
                if let Some(place) = places.get_mut(index) {
                    **place = number;
                }
            }
        }
    }
}

pub struct Grid(pub PtySize);

impl Dimensions for Grid {
    fn total_lines(&self) -> usize {
        self.0.rows as usize
    }
    fn screen_lines(&self) -> usize {
        self.0.rows as usize
    }
    fn columns(&self) -> usize {
        self.0.columns as usize
    }
}

/// Frames that follow each other faster than this are not seen.
const FRAME: Duration = Duration::from_millis(16);

/// Reads what the program writes until it ends.
pub fn read_output(mut from: File, shared: &Shared, proxy: &Proxy, nonce: &str, mut lines: Option<Box<dyn FnMut(Option<&str>) + Send>>) {
    let mut parser: Processor = Processor::new();
    let mut scanner = Scanner::default();
    let mut splitter = Lines::default();
    let mut buf = vec![0u8; 64 << 10];
    let id = proxy.id;
    let mut last = Instant::now() - FRAME;
    // Something was written that nobody was woken for yet.
    let mut owed = false;
    loop {
        // An update that was announced and never finished is shown after a while.
        let unfinished = parser.sync_timeout().sync_timeout().map(|until| until.saturating_duration_since(Instant::now()));
        let soon = owed.then(|| FRAME.saturating_sub(last.elapsed()));
        if let Some(left) = unfinished.into_iter().chain(soon).min()
            && !crate::term::tty::readable(from.as_raw_fd(), left).unwrap_or(true)
        {
            if unfinished.is_some_and(|u| u <= left) {
                let mut screen = shared.screen_later();
                parser.stop_sync(&mut screen.term);
                screen.count_lines();
                owed = true;
            }
            if owed && last.elapsed() >= FRAME {
                (owed, last) = (false, Instant::now());
                if !shared.stale.swap(true, Ordering::AcqRel) {
                    proxy.tell(move |app| app.terminal_wrote(id));
                }
            }
            continue;
        }
        match from.read(&mut buf) {
            Ok(0) => break,
            Ok(count) => {
                if let Some(lines) = &mut lines {
                    splitter.feed(&buf[..count], |line| lines(Some(line)));
                }
                {
                    let mut screen = shared.screen_later();
                    scanner.feed(&buf[..count], |part| match part {
                        Part::Bytes(bytes) => screen.write(&mut parser, bytes),
                        Part::Sequence(sequence) => {
                            if let Some(told) = super::integration::told(&sequence) {
                                proxy.tell(move |app| app.terminal_told(id, told));
                            }
                            if !screen.alternate() {
                                screen.take(&sequence, nonce);
                                if matches!(sequence.code, 633 | 133) && sequence.text.starts_with('D') {
                                    proxy.tell(move |app| app.terminal_ran(id));
                                }
                            }
                        }
                    });
                }
                if parser.sync_bytes_count() == 0 {
                    owed = true;
                    if last.elapsed() >= FRAME {
                        (owed, last) = (false, Instant::now());
                        if !shared.stale.swap(true, Ordering::AcqRel) {
                            proxy.tell(move |app| app.terminal_wrote(id));
                        }
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            // This is how Linux says that nobody has the other side open any more.
            Err(_) => break,
        }
    }
    if let Some(lines) = &mut lines {
        splitter.finish(|line| lines(Some(line)));
        lines(None);
    }
}
