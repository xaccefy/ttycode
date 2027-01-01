//! Runs a window: reads the terminal, lets the application react, and shows what changed.

use std::io::Read;
use std::os::fd::AsRawFd;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use crate::files::Files;
use crate::gfx::Screen;
use crate::ipc::Request;
use crate::term::input::{Decoder, Event, MouseKind};
use crate::term::kitty::Presenter;
use crate::term::session::{self, Capabilities, PartialPalette};
use crate::term::tmux;
use crate::term::tty::{self, Size, Tty};
use crate::theme::generate::Palette;
use crate::workbench::documents::Show;
use crate::workbench::{App, Hit, Message, Start};

pub struct Options {
    pub start: Start,
    pub files: Files,
    pub palette: Palette,
    /// When each stage of starting was done, for `--timing`.
    pub stages: Vec<(&'static str, Duration)>,
    pub began: Instant,
}

/// Restores the terminal however the program ends.
struct Guard<'a> {
    tty: &'a Tty,
    found: &'a Capabilities,
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        let _ = session::leave(self.tty, self.found);
    }
}

/// New colors of the terminal, while it is being asked about them.
#[derive(Default)]
struct Colors {
    wanted: bool,
    told: Option<PartialPalette>,
}

/// When the next frame may be drawn.
struct Pace {
    /// A frame that was sent and not yet answered for.
    sent: Option<Instant>,
    /// When the last one was begun, and how long the display shows each.
    begun: Instant,
    beat: Duration,
}

impl Pace {
    /// A terminal that does not answer is not waited for longer than this.
    const PATIENCE: Duration = Duration::from_millis(250);

    /// How long to wait, if at all. What moves by itself is drawn as often as the display shows it.
    fn wait(&self, gliding: bool) -> Option<Duration> {
        let answer = self.sent.map(|at| (at + Self::PATIENCE).saturating_duration_since(Instant::now()));
        let beat = gliding.then(|| (self.begun + self.beat).saturating_duration_since(Instant::now()));
        answer.max(beat).filter(|wait| !wait.is_zero())
    }

    /// A frame is begun. While things move, frames keep the time of the display.
    fn begin(&mut self, gliding: bool) {
        let (now, next) = (Instant::now(), self.begun + self.beat);
        self.begun = if gliding && now < next + self.beat { next.min(now) } else { now };
    }
}

pub fn run(tty: &mut Tty, found: &Capabilities, options: Options) -> Result<i32, String> {
    let medium = found.medium.ok_or("this terminal cannot display graphics")?;
    let remote = session::is_remote();
    let (displays, rate) = if remote { Default::default() } else { crate::term::display::displays() };
    let mut size = found.size;
    let mut cell_known = size.cell;
    let (jobs, messages) = channel::<Message>();
    let mut app = App::new(jobs.clone(), options.palette, options.files, options.start.folders.clone(), remote);
    let base_scale = session::scale_for(size.cell, &displays);
    let scale = |app: &App| (base_scale * 1.2f32.powf(app.config.number("window.zoomLevel") as f32)).clamp(0.4, 8.0);
    let mut now_scale = scale(&app);
    let mut screen = Screen::new(size.pixels(), now_scale, &app.fonts(), app.color("editor.background").alpha(1.0)).map_err(|e| format!("could not set up drawing: {e}"))?;
    let mut fonts = app.fonts();
    let mut presenter = Presenter::new(medium, size);
    if found.exact() {
        presenter = presenter.exact();
    }
    presenter.tmux = tmux::inside();

    // Signals and other threads wake the loop through the same channel.
    let mut pipe = [0i32; 2];
    // SAFETY: pipe fills two descriptors, which stay open for the rest of the run.
    if unsafe { libc::pipe(pipe.as_mut_ptr()) } < 0 {
        return Err("could not make a pipe".into());
    }
    Tty::watch_signals(pipe[1]);
    let tell = jobs.clone();
    spawn_reader("signals", pipe[0], move |_| tell.send(Message::Signal).is_ok());
    let tell = jobs.clone();
    spawn_reader("input", tty.fd(), move |bytes| tell.send(Message::Input(bytes.to_vec())).is_ok());
    let tell = jobs.clone();
    let listener = crate::ipc::listen(move |request, reply| {
        let _ = tell.send(Message::Finish(Box::new(move |app| app.request(request, reply))));
    });
    if let Ok(listener) = &listener {
        app.ipc = Some(listener.path.clone());
    }
    app.start_automatic_tasks();

    crash::watch();
    session::enter(tty, found).map_err(|e| e.to_string())?;
    let guard = Guard { tty, found };
    app.start(options.start);
    let mut decoder = Decoder::default();
    let mut events = Vec::new();
    let mut pace = Pace { sent: None, begun: Instant::now(), beat: Duration::from_secs_f32(1.0 / rate.unwrap_or(60.0).clamp(30.0, 240.0)) };
    let mut colors = Colors::default();
    let mut dirty = true;
    let mut pointer = "default";
    let mut title = String::new();
    let mut first = true;
    let mut out = Vec::new();
    // For finding out what takes long: a line for every frame, and one when the wheel is told of.
    let mut times = std::env::var_os("TTYCODE_FRAMES").and_then(|path| std::fs::File::create(path).ok());
    let mut window = || loop {
        if dirty && pace.wait(app.gliding()).is_none() {
            pace.begin(app.gliding());
            let begun = Instant::now();
            let wanted = scale(&app);
            if wanted != now_scale {
                now_scale = wanted;
                screen.resize(size.pixels(), now_scale);
            }
            let wanted = app.fonts();
            if wanted != fonts {
                screen.set_fonts(&wanted);
                fonts = wanted;
            }
            let transparent = app.transparent();
            presenter.transparent = transparent;
            screen.set_background(app.color("editor.background").alpha(if transparent { 0.0 } else { 1.0 }), transparent);
            let mut painter = screen.painter::<Hit>();
            app.measure = Some(screen.painter());
            let cell = (size.cell.0 as f32 / now_scale, size.cell.1 as f32 / now_scale);
            app.wheel = found.wheel(cell, &|name| std::env::var(name).ok());
            app.paint(&mut painter);
            dirty = app.gliding();
            let painted = begun.elapsed();
            let drawn = screen.finish(painter);
            let finished = begun.elapsed();
            app.regions = drawn.regions;
            out.clear();
            if !drawn.changed.is_empty() {
                presenter.present(&screen.pixels(), &drawn.changed, drawn.scrolling, &mut out).map_err(|e| e.to_string())?;
                // The answer to this tells that the terminal has shown the frame.
                out.extend_from_slice(b"\x1b[5n");
                pace.sent = Some(Instant::now());
            }
            if let Some(caret) = drawn.caret {
                // Input methods open their windows where the cursor of the terminal is.
                let column = (caret.x * now_scale / size.cell.0 as f32).floor() as u32 + 1;
                let row = ((caret.y + caret.h / 2.0) * now_scale / size.cell.1 as f32).floor() as u32 + 1;
                out.extend_from_slice(format!("\x1b[{row};{column}H").as_bytes());
            }
            let shape = app.regions.iter().rev().find(|r| r.rect.contains(app.mouse.0, app.mouse.1)).map_or("default", |r| r.pointer.name());
            if shape != pointer {
                pointer = shape;
                out.extend_from_slice(format!("\x1b]22;{shape}\x1b\\").as_bytes());
            }
            let wanted = app.terminal_title();
            if wanted != title {
                out.extend_from_slice(format!("\x1b]2;{}\x1b\\", wanted.replace(|c: char| c.is_control(), " ")).as_bytes());
                title = wanted;
            }
            for text in std::mem::take(&mut app.clipboard.outgoing) {
                use base64::Engine;
                let data = base64::engine::general_purpose::STANDARD.encode(text);
                let copy = format!("\x1b]52;c;{data}\x1b\\");
                // tmux keeps this to itself unless told otherwise.
                if presenter.tmux { tmux::wrap(copy.as_bytes(), &mut out) } else { out.extend_from_slice(copy.as_bytes()) }
            }
            if !out.is_empty() {
                guard.tty.write_all(&out).map_err(|e| e.to_string())?;
            }
            if let Some(times) = &mut times {
                let area: f32 = drawn.changed.iter().map(|r| (r.w * r.h) as f32).sum();
                let _ = std::io::Write::write_fmt(times, format_args!("{:.4} paint {:.1} draw {:.1} send {:.1} ms, {:.0} kpx\n", app.started.elapsed().as_secs_f64(), painted.as_secs_f64() * 1e3, (finished - painted).as_secs_f64() * 1e3, (begun.elapsed() - finished).as_secs_f64() * 1e3, area / 1e3));
            }
            if std::mem::take(&mut first) {
                app.first_frame(options.began.elapsed(), &options.stages);
            }
        }
        let message = next(&messages, &app, &pace, dirty, decoder.pending());
        match message {
            Ok(message) => {
                let mut message = Some(message);
                // Take everything that waits before drawing again.
                while let Some(one) = message.take().or_else(|| messages.try_recv().ok()) {
                    match one {
                        Message::Input(bytes) => {
                            decoder.feed(&bytes, &mut events);
                            let steps = events.iter().filter(|e| matches!(e, Event::Mouse(m) if matches!(m.kind, MouseKind::Wheel(..)))).count();
                            if let Some(times) = times.as_mut().filter(|_| steps > 0) {
                                let _ = std::io::Write::write_fmt(times, format_args!("{:.4} wheel {steps}\n", app.started.elapsed().as_secs_f64()));
                            }
                            handle(&mut app, &mut events, &mut pace, &mut dirty, now_scale, size, found, &mut cell_known, &mut colors);
                            if std::mem::take(&mut colors.wanted) {
                                // The answer to the last question tells that there are no more.
                                guard.tty.write_all((session::colors_query() + "\x1b[5n").as_bytes()).map_err(|e| e.to_string())?;
                            }
                        }
                        Message::Signal => {
                            if tty::take_resized() {
                                let mut new = guard.tty.size().map_err(|e| e.to_string())?;
                                if new.cell.0 == 0 || new.cell.1 == 0 {
                                    new.cell = cell_known;
                                }
                                out.clear();
                                presenter.resize(new, &mut out);
                                guard.tty.write_all(&out).map_err(|e| e.to_string())?;
                                if new != size {
                                    size = new;
                                    screen.resize(size.pixels(), now_scale);
                                }
                                // Of the same size it may be another window, which has no pictures yet.
                                screen.redraw();
                                dirty = true;
                            }
                            if tty::quit_signal().is_some() {
                                app.quit = Some(130);
                            }
                        }
                        Message::Finish(finish) => {
                            finish(&mut app);
                            dirty = true;
                        }
                    }
                    if app.quit.is_some() {
                        break;
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if decoder.pending() {
                    decoder.flush(&mut events);
                    handle(&mut app, &mut events, &mut pace, &mut dirty, now_scale, size, found, &mut cell_known, &mut colors);
                } else if app.idle() && !dirty {
                    dirty = app.color_rest();
                    continue;
                }
                app.tick();
                dirty = true;
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(0),
        }
        if let Some(code) = app.quit {
            out.clear();
            presenter.clear(&mut out);
            let _ = guard.tty.write_all(&out);
            return Ok(code);
        }
    };
    // What is not saved is kept however it ends, also when the terminal is gone.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(&mut window));
    drop(guard);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app.shut_down()));
    match result {
        Ok(result) => result,
        Err(_) => Err(format!("something went wrong: {}\nDetails are in {}. What was not saved comes back the next time you open this folder.", crash::message(), crash::file().display())),
    }
}

/// Keeps what is said when something fails away from the screen, and in a file.
pub mod crash {
    use std::path::PathBuf;
    use std::sync::Mutex;

    static LAST: Mutex<String> = Mutex::new(String::new());

    pub fn file() -> PathBuf {
        crate::paths::logs_dir().join("crash.log")
    }

    pub fn message() -> String {
        LAST.lock().map(|m| m.clone()).unwrap_or_default()
    }

    pub fn watch() {
        std::panic::set_hook(Box::new(|info| {
            let text = info.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| info.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
            let place = info.location().map(|l| format!(" ({}:{})", l.file(), l.line())).unwrap_or_default();
            if let Ok(mut last) = LAST.lock() {
                *last = format!("{text}{place}");
            }
            let trace = std::backtrace::Backtrace::force_capture();
            let thread = std::thread::current().name().unwrap_or("?").to_string();
            let file = file();
            let _ = file.parent().map(std::fs::create_dir_all);
            if let Ok(mut out) = std::fs::OpenOptions::new().append(true).create(true).open(file) {
                let _ = std::io::Write::write_fmt(&mut out, format_args!("ttycode {} in {thread}: {text}{place}\n{trace}\n", env!("CARGO_PKG_VERSION")));
            }
        }));
    }
}

/// Waits for something to happen: a message, a time the application asked for, or the terminal
/// being done with the last frame.
fn next(messages: &Receiver<Message>, app: &App, pace: &Pace, dirty: bool, escape: bool) -> Result<Message, RecvTimeoutError> {
    let mut wait = app.wake.map(|at| at.saturating_duration_since(Instant::now()));
    let mut sooner = |other: Duration| wait = Some(wait.map_or(other, |w| w.min(other)));
    if dirty {
        sooner(pace.wait(app.gliding()).unwrap_or_default());
    }
    if escape {
        // An escape that nothing follows is the key.
        sooner(Duration::from_millis(25));
    } else if app.coloring {
        sooner(Duration::ZERO);
    }
    match wait {
        Some(wait) => messages.recv_timeout(wait.max(Duration::from_millis(1))),
        None => messages.recv().map_err(|_| RecvTimeoutError::Disconnected),
    }
}

#[allow(clippy::too_many_arguments)]
fn handle(app: &mut App, events: &mut Vec<Event>, pace: &mut Pace, dirty: &mut bool, scale: f32, size: Size, found: &Capabilities, cell: &mut (u32, u32), colors: &mut Colors) {
    for event in events.drain(..) {
        match event {
            Event::Status => {
                pace.sent = None;
                if let Some(palette) = colors.told.take_if(|t| t.background.is_some()) {
                    app.palette = palette.resolve(Some(app.palette.clone())).0;
                    crate::cli::save_palette(&app.palette);
                    app.load_theme();
                    *dirty = true;
                }
                continue;
            }
            // The terminal went from dark to light, or back.
            Event::ColorScheme { .. } => {
                *colors = Colors { wanted: true, told: Some(PartialPalette::default()) };
                continue;
            }
            Event::Osc { code, body } => {
                if let Some(told) = &mut colors.told {
                    told.take(code, &body);
                }
                continue;
            }
            Event::CellSize { width, height } if width > 0 && height > 0 => *cell = (width, height),
            Event::Mouse(mut mouse) => {
                if !found.pixel_mouse {
                    // The middle of the cell.
                    mouse.x = mouse.x * size.cell.0 as i32 + size.cell.0 as i32 / 2;
                    mouse.y = mouse.y * size.cell.1 as i32 + size.cell.1 as i32 / 2;
                }
                mouse.x = (mouse.x as f32 / scale) as i32;
                mouse.y = (mouse.y as f32 / scale) as i32;
                // Some terminals tell of the pointer with every step of the wheel: that is no news.
                if mouse.kind == MouseKind::Move && app.mouse == (mouse.x as f32, mouse.y as f32) && app.mods == mouse.mods {
                    continue;
                }
                app.event(Event::Mouse(mouse));
            }
            other => app.event(other),
        }
        *dirty = true;
    }
}

/// Reads a descriptor on a thread of its own until `each` has had enough.
fn spawn_reader(name: &str, fd: i32, each: impl Fn(&[u8]) -> bool + Send + 'static) {
    // SAFETY: the copy is owned by the thread alone, which closes it when it ends.
    let mut file = unsafe {
        use std::os::fd::FromRawFd;
        std::fs::File::from_raw_fd(libc::dup(fd))
    };
    let _ = std::thread::Builder::new().name(name.into()).stack_size(256 << 10).spawn(move || {
        let mut buf = vec![0u8; 16 << 10];
        loop {
            match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if !each(&buf[..n]) {
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    let _ = tty::readable(file.as_raw_fd(), Duration::from_secs(1));
                }
                Err(_) => break,
            }
        }
    });
}

impl App {
    /// Whether it is time for what is only done when there is nothing else to do.
    pub fn idle(&self) -> bool {
        self.coloring && self.wake.is_none_or(|at| at > Instant::now())
    }

    /// Does what the command line asked for.
    pub fn start(&mut self, start: Start) {
        self.hold_connection();
        self.refresh_explorer();
        self.reopen_tabs();
        self.restore_backups();
        for file in start.files {
            self.open_file(&file);
        }
        if let Some((left, right)) = start.diff {
            self.compare(&left, &right);
        }
        if let Some(view) = start.view {
            self.show_view(&view);
        }
        if start.onboarding {
            self.onboard();
        }
        if self.group().tab().is_none() && self.focus == crate::workbench::Focus::Editor {
            self.focus = crate::workbench::Focus::Nowhere;
        }
    }

    pub fn open_file(&mut self, file: &crate::ipc::OpenFile) {
        let at = file.line.map(|line| (line.max(1) - 1, file.column.unwrap_or(1).max(1) - 1));
        self.open(&file.path, Show { at, ..Show::default() });
    }

    fn show_view(&mut self, view: &str) {
        if view == "shortcuts" {
            return self.pick_shortcuts();
        }
        let command = match view {
            // For trying what is left after a crash.
            "crash" if cfg!(debug_assertions) => panic!("asked to crash"),
            "scm" => "workbench.view.scm",
            "search" => "workbench.view.search",
            "extensions" => "workbench.view.extensions",
            _ => "workbench.view.explorer",
        };
        self.run(command);
    }

    /// Does what another `ttycode` asked this window for.
    pub fn request(&mut self, request: Request, reply: crate::ipc::Reply) {
        if request.shutdown {
            reply.done();
            self.quit = Some(0);
            return;
        }
        if let Some(question) = &request.ask {
            return self.ask_for(question, reply);
        }
        if let Some(on) = request.transparency {
            self.write_setting(crate::config::TRANSPARENT, serde_json::json!(on));
            return reply.done();
        }
        if request.theme {
            self.load_theme();
            return reply.done();
        }
        if let Some(view) = &request.view {
            self.show_view(view);
        }
        if let [left, right] = request.diff.as_slice() {
            self.compare(left, right);
        }
        for file in &request.files {
            self.open_file(file);
        }
        for folder in request.folders {
            if request.add { self.add_folder(folder) } else { self.open_folder(folder) }
        }
        let paths: Vec<_> = request.files.into_iter().map(|f| f.path).filter(|p| self.is_open(p)).collect();
        if request.wait && !paths.is_empty() {
            self.waiting.push((paths, reply));
        } else {
            reply.done();
        }
    }
}
