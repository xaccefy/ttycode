//! A program running in the pretend terminal.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::keys::{encode_key, encode_mouse, MouseAction};
use crate::{Config, Picture, Term};

#[derive(Default, Clone)]
pub struct SessionOptions {
    pub config: Config,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(OsString, OsString)>,
    /// Starts from an empty environment instead of this process's.
    pub clear_env: bool,
}

struct Shared {
    term: Mutex<State>,
    changed: Condvar,
}

struct State {
    term: Term,
    /// When the program last wrote something.
    last_output: Instant,
    /// When each finished frame had arrived.
    frames: Vec<Instant>,
    closed: bool,
}

pub struct Session {
    shared: Arc<Shared>,
    writer: std::fs::File,
    child: Child,
    reader: Option<std::thread::JoinHandle<()>>,
    /// When the program was started.
    pub started: Instant,
}

impl Session {
    pub fn spawn(program: &str, args: &[String], options: SessionOptions) -> io::Result<Session> {
        let (master, slave) = open_pty(&options.config)?;
        let mut command = Command::new(program);
        command.args(args);
        if options.clear_env {
            command.env_clear();
        }
        command.env("TERM", "xterm-kitty").env("COLORTERM", "truecolor");
        for name in ["TERM_PROGRAM", "TERM_PROGRAM_VERSION", "TMUX", "KITTY_WINDOW_ID", "KITTY_PID", "TTYCODE_IPC"] {
            command.env_remove(name);
        }
        for (name, value) in &options.env {
            command.env(name, value);
        }
        if let Some(cwd) = &options.cwd {
            command.current_dir(cwd);
        }
        command.stdin(Stdio::from(slave.try_clone()?));
        command.stdout(Stdio::from(slave.try_clone()?));
        command.stderr(Stdio::from(slave));
        // SAFETY: only async-signal-safe calls run between fork and exec.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let started = Instant::now();
        let child = command.spawn()?;
        drop(command);
        let writer = std::fs::File::from(master);
        let mut from = writer.try_clone()?;
        let mut back = writer.try_clone()?;
        let shared = Arc::new(Shared {
            term: Mutex::new(State { term: Term::new(options.config), last_output: Instant::now(), frames: Vec::new(), closed: false }),
            changed: Condvar::new(),
        });
        let seen = shared.clone();
        // Everything the program writes, for looking at what went wrong.
        let mut record = std::env::var_os("VTERM_RECORD").and_then(|path| std::fs::File::create(path).ok());
        let reader = std::thread::Builder::new().name("vterm-reader".into()).spawn(move || {
            let mut buf = vec![0u8; 1 << 16];
            loop {
                let read = match from.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    // Linux reports the end of a pty as an I/O error.
                    Err(_) => break,
                };
                if let Some(record) = &mut record {
                    let _ = record.write_all(&buf[..read]);
                }
                let answer = {
                    let mut state = seen.term.lock().unwrap();
                    let now = Instant::now();
                    state.last_output = now;
                    let before = state.term.frames;
                    let answer = state.term.feed(&buf[..read]);
                    if state.term.frames != before {
                        state.frames.push(now);
                    }
                    answer
                };
                seen.changed.notify_all();
                if !answer.is_empty() && back.write_all(&answer).is_err() {
                    break;
                }
            }
            seen.term.lock().unwrap().closed = true;
            seen.changed.notify_all();
        })?;
        Ok(Session { shared, writer, child, reader: Some(reader), started })
    }

    /// When the frames shown so far had arrived.
    pub fn frames(&self) -> Vec<Instant> {
        self.shared.term.lock().unwrap().frames.clone()
    }

    /// Runs `act` and returns how long it took until the picture changed.
    pub fn time_to_frame(&mut self, act: impl FnOnce(&mut Session) -> io::Result<()>) -> io::Result<Option<Duration>> {
        let count = self.frames().len();
        let begun = Instant::now();
        act(self)?;
        let deadline = begun + Duration::from_secs(5);
        let mut state = self.shared.term.lock().unwrap();
        while state.frames.len() <= count && Instant::now() < deadline && !state.closed {
            state = self.shared.changed.wait_timeout(state, Duration::from_millis(50)).unwrap().0;
        }
        Ok(state.frames.get(count).map(|at| at.duration_since(begun)))
    }

    /// The processor time the program has used, and that of what it started.
    pub fn processor_time(&self) -> (Duration, Duration) {
        let own = self.pid();
        let of = |pid: u32| -> Duration {
            let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/schedstat")) else { return Duration::ZERO };
            // Only of the first thread: the others are listed on their own.
            let first = stat.split_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(0);
            let threads = std::fs::read_dir(format!("/proc/{pid}/task")).into_iter().flatten().flatten().filter(|t| t.file_name().to_string_lossy() != pid.to_string());
            let others: u64 = threads.filter_map(|t| std::fs::read_to_string(t.path().join("schedstat")).ok()?.split_whitespace().next()?.parse::<u64>().ok()).sum();
            Duration::from_nanos(first + others)
        };
        let rest = tree_of(own).into_iter().filter(|pid| *pid != own).map(of).sum();
        (of(own), rest)
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Runs `look` on the terminal as it is now.
    pub fn with<R>(&self, look: impl FnOnce(&Term) -> R) -> R {
        look(&self.shared.term.lock().unwrap().term)
    }

    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.writer.write_all(bytes)
    }

    pub fn key(&mut self, chord: &str) -> io::Result<()> {
        let kitty = self.with(|t| t.keyboard.last().copied().unwrap_or(0) != 0);
        self.write(&encode_key(chord, kitty))
    }

    pub fn text(&mut self, text: &str) -> io::Result<()> {
        self.write(text.as_bytes())
    }

    pub fn paste(&mut self, text: &str) -> io::Result<()> {
        self.write(format!("\x1b[200~{text}\x1b[201~").as_bytes())
    }

    /// Sends a mouse report at a position in pixels.
    pub fn mouse(&mut self, action: MouseAction, button: u8, mods: &str, x: u32, y: u32) -> io::Result<()> {
        let (pixels, cell) = self.with(|t| (t.modes.contains(&1016), t.config.cell));
        let (x, y) = if pixels { (x, y) } else { (x / cell.0, y / cell.1) };
        self.write(&encode_mouse(action, button, mods, x, y))
    }

    pub fn click(&mut self, x: u32, y: u32) -> io::Result<()> {
        self.mouse(MouseAction::Move, 0, "", x, y)?;
        self.mouse(MouseAction::Press, 0, "", x, y)?;
        self.mouse(MouseAction::Release, 0, "", x, y)
    }

    pub fn resize(&mut self, cols: u32, rows: u32) -> io::Result<()> {
        let config = {
            let mut state = self.shared.term.lock().unwrap();
            state.term.config.cols = cols;
            state.term.config.rows = rows;
            state.term.config.clone()
        };
        set_size(self.writer.as_raw_fd(), &config)
    }

    /// Changes the colors of the terminal, and tells the program if it asked to hear of that.
    pub fn set_colors(&mut self, background: [u8; 3], foreground: [u8; 3]) -> io::Result<()> {
        let told = {
            let mut state = self.shared.term.lock().unwrap();
            state.term.config.background = background;
            state.term.config.foreground = foreground;
            state.term.modes.contains(&2031)
        };
        let light = u32::from(background[0]) + u32::from(background[1]) + u32::from(background[2]) > 382;
        if told { self.write(format!("\x1b[?997;{}n", if light { 2 } else { 1 }).as_bytes()) } else { Ok(()) }
    }

    /// Waits until `done` holds, or fails after `timeout`.
    pub fn wait_until(&self, timeout: Duration, mut done: impl FnMut(&Term) -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self.shared.term.lock().unwrap();
        loop {
            if done(&state.term) {
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || state.closed {
                return done(&state.term);
            }
            state = self.shared.changed.wait_timeout(state, left.min(Duration::from_millis(50))).unwrap().0;
        }
    }

    /// Waits until the program has written nothing for `quiet`, from now on; false when it never
    /// stops.
    pub fn settle(&self, quiet: Duration, timeout: Duration) -> bool {
        let begun = Instant::now();
        let deadline = begun + timeout;
        loop {
            let (idle, updating, closed) = {
                let state = self.shared.term.lock().unwrap();
                (state.last_output.elapsed(), state.term.updating(), state.closed)
            };
            if closed || (idle >= quiet && begun.elapsed() >= quiet && !updating) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn screenshot(&self) -> Picture {
        self.with(Term::screenshot)
    }

    pub fn exited(&mut self) -> Option<ExitStatus> {
        self.child.try_wait().ok().flatten()
    }

    /// Waits for the program to end by itself.
    pub fn wait_exit(&mut self, timeout: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Some(status) = self.exited() {
                return Some(status);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    /// Memory of the program and everything it started, in bytes: resident, and proportional.
    pub fn memory(&self) -> Memory {
        memory_of_tree(self.pid())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.exited().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Some(reader) = self.reader.take()
            && reader.is_finished()
        {
            let _ = reader.join();
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Memory {
    pub resident: u64,
    /// Shared pages divided among the processes sharing them, which adds up honestly.
    pub proportional: u64,
    /// `(pid, name, proportional bytes)` of each process.
    pub processes: Vec<(u32, String, u64)>,
}

/// A process and everything it started.
fn tree_of(root: u32) -> Vec<u32> {
    let mut parents: Vec<(u32, u32)> = Vec::new();
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { continue };
        let Some(after) = stat.rfind(')') else { continue };
        if let Some(parent) = stat[after + 1..].split_whitespace().nth(1).and_then(|p| p.parse().ok()) {
            parents.push((pid, parent));
        }
    }
    let mut tree = vec![root];
    let mut at = 0;
    while at < tree.len() {
        let parent = tree[at];
        tree.extend(parents.iter().filter(|(_, p)| *p == parent).map(|(pid, _)| *pid));
        at += 1;
    }
    tree
}

pub fn memory_of_tree(root: u32) -> Memory {
    let mut memory = Memory::default();
    for pid in tree_of(root) {
        let Ok(rollup) = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")) else { continue };
        let field = |name: &str| -> u64 {
            rollup
                .lines()
                .find_map(|l| l.strip_prefix(name))
                .and_then(|l| l.trim().trim_end_matches(" kB").parse::<u64>().ok())
                .unwrap_or(0)
                * 1024
        };
        let command = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        let command = String::from_utf8_lossy(&command).replace('\0', " ").trim().to_string();
        let (resident, proportional) = (field("Rss:"), field("Pss:"));
        memory.resident += resident;
        memory.proportional += proportional;
        memory.processes.push((pid, command, proportional));
    }
    memory
}

fn window_size(config: &Config) -> libc::winsize {
    libc::winsize {
        ws_row: config.rows as u16,
        ws_col: config.cols as u16,
        ws_xpixel: (config.cols * config.cell.0) as u16,
        ws_ypixel: (config.rows * config.cell.1) as u16,
    }
}

fn set_size(fd: i32, config: &Config) -> io::Result<()> {
    let size = window_size(config);
    // SAFETY: `fd` is the open master side, and `size` outlives the call.
    if unsafe { libc::ioctl(fd, libc::TIOCSWINSZ as _, &size) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn open_pty(config: &Config) -> io::Result<(OwnedFd, OwnedFd)> {
    let (mut master, mut slave) = (0, 0);
    let mut size = window_size(config);
    // SAFETY: openpty writes two descriptors that this function then owns.
    unsafe {
        if libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), &mut size) < 0 {
            return Err(io::Error::last_os_error());
        }
        for fd in [master, slave] {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        Ok((OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)))
    }
}
