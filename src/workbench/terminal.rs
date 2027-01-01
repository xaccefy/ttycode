//! The integrated terminal: what there is of terminals, how they start and how they end.

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use alacritty_terminal::term::{Config, Osc52, Term, TermMode};
use alacritty_terminal::vte::ansi::{CursorShape, CursorStyle};

mod boxes;
mod commands;
mod contrast;
mod editor;
mod find;
mod history;
mod integration;
mod links;
mod mouse;
mod paint;
pub mod profiles;
mod screen;
mod tabs;

use commands::Went;
use find::{Finding, Place};
use integration::Told;
pub use links::Link;
pub use profiles::in_path;
use screen::{Grid, Proxy, SPARE, Screen, Shared, read_output};

use super::panel::PanelView;
use super::quick::Action;
use super::{App, Focus};
use crate::gfx::Rect;
use crate::term::pty::{self, PtySize};

/// Something about a terminal that its name in the list shows with an icon.
#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    pub id: &'static str,
    pub severity: &'static str,
    pub icon: &'static str,
    pub said: String,
    /// When it goes away by itself.
    pub until: Option<Instant>,
}

pub struct Terminal {
    pub id: u32,
    shared: Arc<Shared>,
    master: File,
    writer: Sender<Vec<u8>>,
    size: PtySize,
    told: Arc<Mutex<PtySize>>,
    pid: i32,
    /// The name of what was started, and its command line for saying how it ended.
    program: String,
    line: String,
    /// The name it was given by hand or by who started it, and the one its program gives it.
    pub name: Option<String>,
    sequence: Option<String>,
    /// The program in the foreground, asked for now and then.
    process: String,
    /// The folder it began in, and that of the workspace it belongs to.
    since: Instant,
    began: PathBuf,
    root: Option<PathBuf>,
    /// How it ended, once it did.
    pub ended: Option<i32>,
    /// Where it was painted, and the size of a cell there.
    place: Rect,
    cell: (f32, f32),
    /// Kept open when what ran in it ends, as for tasks.
    keep: bool,
    /// Said below everything else when it ended.
    outro: String,
    pub task: bool,
    /// How much room it takes beside others.
    share: f32,
    /// Called with the exit code.
    then: Option<Box<dyn FnOnce(&mut App, i32)>>,
    /// The command that was gone to last, and where selecting from one to another began.
    went: Cell<Went>,
    selecting: Cell<Option<Went>>,
    /// The icon it has instead of that of its program, and the color of the theme for it.
    pub sign: Option<&'static str>,
    pub tint: Option<String>,
    /// Columns and rows that do not follow the window, and how far it is moved sideways then.
    fixed: (Option<u16>, Option<u16>),
    sideways: f32,
    pub statuses: Vec<Status>,
    /// How far what runs says it is: a kind, and a part of a hundred.
    progress: (u8, u8),
    /// Where the wheel has scrolled to, in pixels.
    scrolled: Cell<f32>,
    /// What the program was told of the mouse last.
    reported: RefCell<Vec<u8>>,
    typed_last: Vec<u8>,
    /// How to start the same once more.
    again: Again,
}

/// What a terminal was started with.
#[derive(Clone, Default)]
struct Again {
    program: Option<(String, Vec<String>)>,
    env: Vec<(String, String)>,
    shell: bool,
}

impl Terminal {
    /// Whether a task runs in it.
    pub fn runs_task(&self) -> bool {
        self.task && self.ended.is_none()
    }

    /// The shell it was started with, by its name.
    pub fn shell_name(&self) -> &str {
        &self.program
    }

    /// Whether it keeps its width whatever room there is.
    pub fn has_fixed_width(&self) -> bool {
        self.fixed.0.is_some()
    }

    pub(super) fn screen(&self) -> MutexGuard<'_, Screen> {
        self.shared.screen()
    }

    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        let _ = self.writer.send(bytes.into());
    }

    /// The name of what runs in it.
    fn process(&self) -> &str {
        if self.process.is_empty() { &self.program } else { &self.process }
    }

    /// The folder what runs in it is in.
    pub fn folder(&self) -> Option<PathBuf> {
        let told = self.screen().marks.folder.clone();
        told.or_else(|| self.process_folder())
    }

    fn process_folder(&self) -> Option<PathBuf> {
        pty::process_folder(self.pid)
    }

    /// Whether something runs in it that would be lost with it.
    fn is_busy(&self) -> bool {
        self.ended.is_none() && (self.task || pty::foreground(&self.master).is_some_and(|g| g != self.pid) || pty::has_children(self.pid))
    }

    fn resize(&mut self, size: PtySize) {
        if size == self.size || size.columns < 2 || size.rows < 1 {
            return;
        }
        let rows = size.rows != self.size.rows;
        self.size = size;
        if let Ok(mut told) = self.told.lock() {
            *told = size;
        }
        {
            let mut screen = self.screen();
            screen.resize(size);
            if rows {
                screen.selection = None;
            }
        }
        pty::resize(&self.master, size);
    }

    pub(super) fn set_status(&mut self, status: Status) {
        self.statuses.retain(|s| s.id != status.id);
        self.statuses.push(status);
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // As when a window of a terminal is closed.
        // SAFETY: sends a signal to the group that was started here.
        unsafe { libc::kill(-self.pid, libc::SIGHUP) };
    }
}

#[derive(Default)]
pub struct Terminals {
    pub all: Vec<Terminal>,
    /// Those of the panel, side by side, by id.
    pub groups: Vec<Vec<u32>>,
    /// The one commands are about, and the one the panel shows.
    pub active: Option<u32>,
    pub shown: Option<u32>,
    /// The link under the mouse, by terminal: where it is and where it leads.
    link: Option<(u32, Place, Link)>,
    /// The link the button went down on.
    followed: Option<Link>,
    hovered: RefCell<links::Hovered>,
    pub find: Finding,
    contrast: RefCell<contrast::Contrast>,
    dragging: Option<mouse::Dragging>,
    /// What was selected last, for the middle button.
    primary: String,
    /// Where one was brought to: a terminal, a line, how many of them, and when.
    flash: Option<(u32, usize, usize, Instant)>,
    /// When to look again what runs in the terminals.
    look: Option<Instant>,
    pub tabs: tabs::Tabs,
    notices: Vec<editor::Notice>,
    /// The terminals in the order they were last used, the current one last.
    recent: Vec<u32>,
}

impl Terminals {
    pub fn get(&self, id: u32) -> Option<&Terminal> {
        self.all.iter().find(|t| t.id == id)
    }

    pub fn get_mut(&mut self, id: u32) -> Option<&mut Terminal> {
        self.all.iter_mut().find(|t| t.id == id)
    }

    pub fn active(&self) -> Option<&Terminal> {
        self.get(self.active?)
    }

    pub fn group_of(&self, id: u32) -> Option<usize> {
        self.groups.iter().position(|g| g.contains(&id))
    }

    /// Whether it is a tab among the editors, and not in the panel.
    pub fn in_editor(&self, id: u32) -> bool {
        self.group_of(id).is_none()
    }

    /// Makes one the one commands are about.
    pub fn activate(&mut self, id: u32) {
        self.active = Some(id);
        self.recent.retain(|r| *r != id && self.all.iter().any(|t| t.id == *r));
        self.recent.push(id);
        if self.group_of(id).is_some() {
            self.shown = Some(id);
        }
    }

    /// The one of a group that was used last.
    fn last_of(&self, group: &[u32]) -> Option<u32> {
        self.recent.iter().rev().find(|id| group.contains(id)).or(group.first()).copied()
    }

    /// Whether what runs in the active one fills the screen.
    pub fn alternate(&self) -> bool {
        self.active().is_some_and(|t| t.screen().mode().contains(TermMode::ALT_SCREEN))
    }

    pub fn is_split(&self) -> bool {
        self.active.and_then(|a| self.group_of(a)).is_some_and(|g| self.groups[g].len() > 1)
    }

    /// The terminals of the panel in the order they are listed.
    pub fn listed(&self) -> Vec<u32> {
        self.groups.iter().flatten().copied().collect()
    }

    /// Puts a terminal beside another one.
    pub fn join(&mut self, to: u32, id: u32) {
        if to == id || self.group_of(to).is_none() {
            return;
        }
        self.groups.iter_mut().for_each(|g| g.retain(|i| *i != id));
        self.groups.retain(|g| !g.is_empty());
        if let Some(group) = self.group_of(to) {
            self.groups[group].push(id);
        }
    }

    /// The command the mouse is on in a terminal, for the line beside it: from which row to which.
    fn guide(&self, id: u32, mouse: (f32, f32), rect: Rect) -> Option<(usize, usize)> {
        let terminal = self.get(id).filter(|_| rect.contains(mouse.0, mouse.1))?;
        let screen = terminal.screen();
        if screen.alternate() || mouse.1 < terminal.place.y {
            return None;
        }
        let row = ((mouse.1 - terminal.place.y) / terminal.cell.1) as usize;
        let ran = screen.marks.at(screen.top() + row)?;
        let end = ran.end?;
        (end > ran.prompt && end - ran.prompt <= 200).then_some((ran.prompt, end))
    }
}

/// What to start in a terminal.
#[derive(Default)]
pub struct Launch {
    pub program: Option<(String, Vec<String>)>,
    pub folder: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    /// The program is a shell to work in.
    pub shell: bool,
    pub name: Option<String>,
    pub keep: bool,
    /// Shown before what the program writes, and after it ended.
    pub intro: String,
    pub outro: String,
    pub task: bool,
    pub sign: Option<&'static str>,
    pub tint: Option<String>,
    /// Gets every line that is written, and nothing once there are no more.
    pub lines: Option<Box<dyn FnMut(Option<&str>) + Send>>,
    pub then: Option<Box<dyn FnOnce(&mut App, i32)>>,
}

/// Where a new terminal goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    /// A place of its own in the panel.
    Panel,
    /// Beside another one.
    Beside(u32),
    /// In the place of one that has ended, going on below what it wrote.
    Instead(u32),
    /// Nowhere yet: a tab among the editors is made for it.
    Editor,
}

/// A line of ours among those of a program, looking as in VS Code.
pub fn note(message: &str) -> String {
    format!("\r\n\x1b[0m\x1b[7m * \x1b[0m {message} \x1b[0m\r\n")
}

/// How long ago something was, as short as the original says it.
fn elapsed(ms: u64) -> String {
    let seconds = (ms + 500) / 1000;
    let around = |unit: u64| (seconds + unit / 2) / unit;
    let (count, one, many) = match seconds {
        0..30 => return "now".into(),
        30..60 => (seconds, "sec", "secs"),
        60..3600 => (around(60), "min", "mins"),
        3600..86_400 => (around(3600), "hr", "hrs"),
        86_400..604_800 => (around(86_400), "day", "days"),
        _ => (around(604_800), "wk", "wks"),
    };
    format!("{count} {} ago", if count == 1 { one } else { many })
}

/// How long something took.
fn lasted(took: Duration) -> String {
    let ms = took.as_millis() as u64;
    let around = |unit: u64| (ms + unit / 2) / unit;
    match ms {
        0..1000 => format!("{ms}ms"),
        1000..60_000 => format!("{}s", ms as f64 / 1000.0),
        60_000..3_600_000 => format!("{} mins", around(60_000)),
        3_600_000..86_400_000 => format!("{} hrs", around(3_600_000)),
        _ => format!("{} days", around(86_400_000)),
    }
}

/// Commands that work while the terminal has the keyboard; all other keys go to the shell.
const SKIP_SHELL: &str = include_str!("terminal/skip-shell.txt");

pub fn skips_shell(id: &str) -> bool {
    SKIP_SHELL.lines().any(|own| own == id) || id == "ttycode.quit"
}

impl App {
    /// The same, with what the settings add or take away.
    pub fn skips_shell(&self, id: &str) -> bool {
        if self.config.bool("terminal.integrated.sendKeybindingsToShell") && id != "ttycode.quit" {
            return false;
        }
        let set = self.config.get("terminal.integrated.commandsToSkipShell").as_array();
        let named = |name: &str| set.into_iter().flatten().any(|s| s.as_str() == Some(name));
        named(id) || skips_shell(id) && !named(&format!("-{id}"))
    }

    pub fn activate_terminal(&mut self, id: u32) {
        self.terminals.activate(id);
        if let Some(terminal) = self.terminals.get_mut(id) {
            terminal.statuses.retain(|s| s.id != "bell");
        }
    }

    /// Ends a terminal because someone wants it gone, asking first if the settings say so.
    pub fn close_terminal(&mut self, id: u32) {
        self.close_terminals(vec![id]);
    }

    pub fn close_terminals(&mut self, ids: Vec<u32>) {
        let set = self.config.str("terminal.integrated.confirmOnKill");
        let asks = |id: u32| set == "always" || set == if self.terminals.in_editor(id) { "editor" } else { "panel" };
        let busy = ids.iter().filter(|id| asks(**id) && self.terminals.get(**id).is_some_and(Terminal::is_busy)).count();
        if busy == 0 {
            return ids.into_iter().for_each(|id| self.kill_terminal(id));
        }
        let message = if ids.len() == 1 { "Do you want to terminate the active terminal session?" } else { "Do you want to terminate the active terminal sessions?" };
        let count = ids.len();
        let terminate: Action = std::rc::Rc::new(move |app: &mut App| {
            app.focus = Focus::Terminal;
            ids.iter().for_each(|id| app.kill_terminal(*id));
        });
        let message = if count == 1 { message } else { "Do you want to terminate the active terminal sessions?" };
        self.ask("warning", message, "", vec![("Terminate", terminate), ("Cancel", std::rc::Rc::new(|app: &mut App| app.focus = Focus::Terminal))]);
    }

    pub fn new_terminal(&mut self, launch: Launch, spot: Spot) -> Option<u32> {
        let id = self.next_id();
        let root = launch.folder.as_ref().and_then(|f| self.folders.iter().find(|r| f.starts_with(r))).or(self.folders.first()).cloned();
        let folder = launch.folder.clone().unwrap_or_else(|| self.start_folder(root.as_deref()));
        let own = launch.program.is_some() && !launch.shell;
        let again = Again { program: launch.program.clone(), env: launch.env.clone(), shell: launch.shell };
        let (mut sign, mut tint) = (launch.sign, launch.tint);
        let (program, args, mut env) = match launch.program {
            Some((program, args)) => (program, args, Vec::new()),
            None => {
                let profile = self.default_profile();
                (sign, tint) = (sign.or(profile.sign), tint.or(profile.tint));
                (profile.path, profile.args, profile.env)
            }
        };
        env.extend(launch.env.into_iter().map(|(k, v)| (k, Some(v))));
        // Shells tell about their prompts and commands if they are given a script for it.
        let nonce = format!("{:x}-{:x}", crate::workbench::now_ms(), std::process::id() ^ id.rotate_left(16));
        let local = !self.files.is_remote();
        let told = (local && !own && self.config.bool("terminal.integrated.shellIntegration.enabled")).then(|| integration::inject(&program, &args, &crate::paths::cache_dir().join("shell"), &nonce)).flatten();
        let mut command = match &self.files {
            crate::files::Files::Local => {
                let mut command = Command::new(&program);
                integration::LEFT_BEHIND.iter().for_each(|name| {
                    command.env_remove(name);
                });
                match &told {
                    Some((args, env)) => command.args(args).envs(env.iter().map(|(k, v)| (k, v))),
                    None => command.args(&args),
                };
                command.current_dir(if folder.is_dir() { folder.clone() } else { crate::paths::home() });
                command
            }
            crate::files::Files::Remote(host) => {
                let mut command = host.ssh();
                command.arg("-t").arg(&host.destination);
                let words = std::iter::once(&program).chain(&args).map(|a| crate::files::quote(a)).collect::<Vec<_>>().join(" ");
                let what = if own { words } else { "exec \"${SHELL:-sh}\" -l".to_string() };
                command.arg(format!("cd {} 2>/dev/null; {what}", crate::files::quote(&folder.display().to_string())));
                command
            }
        };
        self.terminal_environment(&mut command, root.as_deref());
        for (name, value) in env {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        // A guess; the size is set once it is painted.
        let model = if let Spot::Instead(old) = spot { Some(old) } else { self.terminals.shown };
        let size = model.and_then(|id| self.terminals.get(id)).map_or(PtySize { columns: 80, rows: 30, cell: (8, 19) }, |t| t.size);
        let (master, mut child) = match pty::spawn(command, size) {
            Ok(both) => both,
            Err(error) => {
                self.error(&format!("The terminal process failed to launch: {error}. (\"{program}\")"));
                return None;
            }
        };
        let (writer, bytes) = channel::<Vec<u8>>();
        let told = Arc::new(Mutex::new(size));
        let proxy = Proxy { jobs: self.jobs.clone(), id, writer: writer.clone(), size: told.clone() };
        let (config, limit) = self.emulator();
        let mut screen = Screen::new(Term::new(config, &Grid(size), proxy.clone()), limit);
        if let Spot::Instead(old) = spot
            && let Some(old) = self.terminals.get(old)
        {
            screen.carry_on(&mut old.screen());
        }
        screen.say(&launch.intro);
        let shared = Arc::new(Shared::new(screen));
        let (Ok(mut to), Ok(from)) = (master.try_clone(), master.try_clone()) else { return None };
        let _ = std::thread::Builder::new().name("terminal input".into()).stack_size(128 << 10).spawn(move || {
            while let Ok(bytes) = bytes.recv() {
                if to.write_all(&bytes).is_err() {
                    break;
                }
            }
        });
        let pid = child.id() as i32;
        let seen = shared.clone();
        let _ = std::thread::Builder::new().name("terminal output".into()).stack_size(512 << 10).spawn(move || {
            read_output(from, &seen, &proxy, &nonce, launch.lines);
            let code = child.wait().ok().map_or(-1, |s| s.code().unwrap_or_else(|| 128 + std::os::unix::process::ExitStatusExt::signal(&s).unwrap_or(1)));
            proxy.tell(move |app| app.terminal_ended(id, code));
        });
        let line = std::iter::once(program.clone()).chain(args.iter().map(|a| format!(" '{a}'"))).collect::<Vec<_>>();
        let line = line[0].clone() + &line[1..].join(",");
        let program = program.rsplit('/').next().unwrap_or(&program).to_string();
        self.terminals.all.push(Terminal {
            id,
            shared,
            master,
            writer,
            size,
            told,
            pid,
            program,
            line,
            name: launch.name,
            sequence: None,
            process: String::new(),
            since: Instant::now(),
            began: folder,
            root,
            ended: None,
            place: Rect::default(),
            cell: (8.0, 19.0),
            keep: launch.keep,
            outro: launch.outro,
            task: launch.task,
            share: 1.0,
            then: launch.then,
            went: Cell::default(),
            selecting: Cell::new(None),
            sign,
            tint,
            fixed: (None, None),
            sideways: 0.0,
            statuses: Vec::new(),
            progress: (0, 0),
            scrolled: Cell::new(0.0),
            reported: RefCell::default(),
            typed_last: Vec::new(),
            again,
        });
        match spot {
            Spot::Beside(other) if self.terminals.group_of(other).is_some() => {
                let group = self.terminals.group_of(other).unwrap_or(0);
                let at = self.terminals.groups[group].iter().position(|i| *i == other).map_or(0, |i| i + 1);
                self.terminals.groups[group].insert(at, id);
                self.terminals.groups[group].clone().into_iter().for_each(|id| self.terminals.get_mut(id).into_iter().for_each(|t| t.share = 1.0));
            }
            Spot::Instead(old) if self.terminals.group_of(old).is_some() => {
                let share = self.terminals.get(old).map_or(1.0, |t| t.share);
                self.terminals.get_mut(id).into_iter().for_each(|t| t.share = share);
                self.terminals.groups.iter_mut().flatten().filter(|i| **i == old).for_each(|i| *i = id);
                self.terminals.tabs.forget(old);
                self.terminals.all.retain(|t| t.id != old);
            }
            Spot::Editor => {}
            _ => self.terminals.groups.push(vec![id]),
        }
        self.terminals.activate(id);
        self.look_at_terminals(Duration::from_millis(100));
        Some(id)
    }

    /// How the emulator is to behave, and how many lines it keeps.
    fn emulator(&self) -> (Config, usize) {
        let shape = match self.config.str("terminal.integrated.cursorStyle") {
            "line" => CursorShape::Beam,
            "underline" => CursorShape::Underline,
            _ => CursorShape::Block,
        };
        let limit = self.config.number("terminal.integrated.scrollback").clamp(0.0, 1e6) as usize;
        let config = Config {
            scrolling_history: limit + SPARE,
            default_cursor_style: CursorStyle { shape, blinking: self.config.bool("terminal.integrated.cursorBlinking") },
            semantic_escape_chars: self.config.str("terminal.integrated.wordSeparators").to_string(),
            kitty_keyboard: self.config.bool("terminal.integrated.enableKittyKeyboardProtocol"),
            osc52: Osc52::CopyPaste,
            ..Config::default()
        };
        (config, limit)
    }

    /// The settings changed: terminals that are open follow.
    pub fn terminals_follow_settings(&mut self) {
        let (config, limit) = self.emulator();
        for terminal in &self.terminals.all {
            terminal.screen().set_options(config.clone(), limit);
        }
    }

    pub fn terminal_titled(&mut self, id: u32, title: Option<String>) {
        if let Some(terminal) = self.terminals.get_mut(id) {
            terminal.sequence = title;
        }
    }

    /// A program rang the bell.
    pub fn terminal_rang(&mut self, id: u32) {
        let lasts = Duration::from_millis(self.config.number("terminal.integrated.bellDuration").clamp(0.0, 60_000.0) as u64);
        let shows = self.config.bool("terminal.integrated.enableVisualBell");
        if let Some(terminal) = self.terminals.get_mut(id).filter(|_| shows) {
            terminal.set_status(Status { id: "bell", severity: "warning", icon: "bell", said: "Bell".into(), until: Some(Instant::now() + lasts) });
        }
    }

    /// Something was written that is to be seen now.
    pub fn terminal_wrote(&mut self, _id: u32) {
        // Whoever wrote may be another program than before, or have ended.
        self.look_at_terminals(Duration::from_millis(200));
    }

    pub fn terminal_told(&mut self, id: u32, told: Told) {
        match told {
            Told::Progress(kind, part) => {
                if let Some(terminal) = self.terminals.get_mut(id) {
                    terminal.progress = (kind, part);
                }
            }
            Told::Notice(text) => self.terminal_notice(id, &text),
        }
    }

    fn look_at_terminals(&mut self, delay: Duration) {
        let at = Instant::now() + delay;
        self.terminals.look = Some(self.terminals.look.map_or(at, |l| l.min(at)));
    }

    /// When something here is due next.
    pub fn terminals_due(&self) -> Option<Instant> {
        let bells = self.terminals.all.iter().flat_map(|t| &t.statuses).filter_map(|s| s.until);
        let dragging = self.terminals.dragging.filter(|d| d.next > Instant::now() - Duration::from_millis(60)).map(|d| d.next);
        let flash = self.terminals.flash.map(|(.., since)| since + Duration::from_millis(350)).filter(|at| *at > Instant::now());
        bells.chain(self.terminals.look).chain(dragging).chain(flash).min()
    }

    /// Does what is due.
    pub fn terminals_tick(&mut self) {
        let now = Instant::now();
        self.drag_on();
        for terminal in &mut self.terminals.all {
            terminal.statuses.retain(|s| s.until.is_none_or(|until| until > now));
        }
        if self.terminals.look.is_some_and(|at| at <= now) {
            self.terminals.look = None;
            for terminal in &mut self.terminals.all {
                let name = pty::foreground(&terminal.master).and_then(pty::process_name).unwrap_or_default();
                if !name.is_empty() && name != terminal.process {
                    terminal.process = name;
                }
            }
        }
    }

    fn terminal_ended(&mut self, id: u32, code: i32) {
        let Some(terminal) = self.terminals.get_mut(id) else { return };
        terminal.ended = Some(code);
        let (then, keep, task) = (terminal.then.take(), terminal.keep, terminal.task);
        // What ends at once has hardly begun.
        let how = if terminal.since.elapsed() < Duration::from_millis(500) { format!("failed to launch (exit code: {code})") } else { format!("terminated with exit code: {code}") };
        let said = format!("The terminal process \"{}\" {how}.", terminal.line);
        if keep {
            let mut text = if task { format!("\x1b]633;D;{code}\x07") } else { String::new() };
            if code != 0 {
                text += &note(&said);
            }
            text += &if terminal.outro.is_empty() && !task { note("Press any key to close the terminal.") } else { terminal.outro.clone() };
            let mut screen = terminal.screen();
            let mut text = text.replace("\r\n\r\n", "\r\n");
            // A message right below what was written needs no line of its own before it.
            if code == 0 && screen.at_line_start() {
                text = text.replacen("\r\n", "", 1);
            }
            // Nothing is typed here any more.
            screen.say(&(text + "\x1b[?25l"));
        } else {
            // One that is left with Ctrl+D ends as its last command did, which is no news.
            let left = terminal.typed_last == b"\x04";
            if code != 0 && !left && !task && self.config.bool("terminal.integrated.showExitAlert") {
                let help: Action = std::rc::Rc::new(|app: &mut App| app.open_url("https://aka.ms/vscode-troubleshoot-terminal-launch"));
                self.notify("error", &said, vec![("Open help", help)]);
            }
            self.kill_terminal(id);
        }
        if let Some(then) = then {
            then(self, code);
        }
    }

    pub fn kill_terminal(&mut self, id: u32) {
        let listed = self.terminals.listed();
        let at = listed.iter().position(|i| *i == id);
        if let Some(group) = self.terminals.group_of(id) {
            let place = self.terminals.groups[group].iter().position(|i| *i == id).unwrap_or(0);
            self.terminals.groups[group].retain(|i| *i != id);
            if self.terminals.groups[group].is_empty() {
                self.terminals.groups.remove(group);
            } else if self.terminals.shown == Some(id) {
                // The one beside it, rather than another group.
                let group = &self.terminals.groups[group];
                self.terminals.shown = Some(group[place.min(group.len() - 1)]);
            }
        }
        self.terminals.all.retain(|t| t.id != id);
        if at.is_none() {
            self.close_terminal_tab(id);
        }
        self.terminals.tabs.forget(id);
        if self.terminals.shown == Some(id) {
            let listed = self.terminals.listed();
            self.terminals.shown = at.map(|at| at.min(listed.len().saturating_sub(1))).and_then(|at| listed.get(at)).copied();
        }
        if self.terminals.active == Some(id) {
            self.terminals.active = self.terminals.shown;
        }
        if at.is_some() && self.terminals.groups.is_empty() && self.shows(PanelView::Terminal) {
            if self.config.bool("terminal.integrated.hideOnLastClosed") {
                self.hide_terminal();
            }
            if self.focus == Focus::Terminal {
                self.focus_editor();
            }
        }
    }

    /// Puts away the part of the window the terminal is in.
    pub fn hide_terminal(&mut self) {
        if let Some(part) = self.parts.part_of(PanelView::Terminal.into()) {
            self.hide_part(part);
        }
    }

    /// Shows the terminal, starting one if there is none.
    pub fn show_terminal(&mut self, focus: bool) {
        if let Some(id) = self.terminals.active.filter(|id| self.terminals.in_editor(*id)) {
            return self.show_terminal_tab(id, focus);
        }
        if self.terminals.groups.is_empty() {
            self.new_terminal(Launch::default(), Spot::Panel);
        }
        self.reveal_view(PanelView::Terminal);
        if let Some(id) = self.terminals.shown {
            self.terminals.active = Some(id);
        }
        if focus {
            self.focus = Focus::Terminal;
        }
    }

    /// Shows the terminals of the panel, whichever was used last.
    pub fn show_terminal_panel(&mut self, focus: bool) {
        self.terminals.active = self.terminals.shown;
        self.show_terminal(focus);
    }

    /// Types into the active terminal, or a new one.
    pub fn send_to_terminal(&mut self, text: &str) {
        self.show_terminal(true);
        if let Some(id) = self.terminals.active {
            self.type_bytes(id, text.as_bytes().to_vec());
        }
    }

    /// How many terminals have programs that would end with the window.
    pub fn busy_terminals(&self) -> usize {
        self.terminals.all.iter().filter(|t| t.is_busy()).count()
    }
}

pub fn quit_anyway() -> Action {
    std::rc::Rc::new(|app: &mut App| app.quit = Some(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shell_gets_the_keys_it_should() {
        for id in ["workbench.action.quickOpen", "workbench.action.terminal.kill", "workbench.action.focusFirstEditorGroup", "workbench.action.terminal.focusAtIndex3", "workbench.action.tasks.build"] {
            assert!(skips_shell(id), "{id}");
        }
        for id in ["workbench.action.files.save", "actions.find", "workbench.action.closeActiveEditor", "workbench.action.focusSideBar", "workbench.action.terminal.focusTabs", ""] {
            assert!(!skips_shell(id), "{id}");
        }
    }

    #[test]
    fn times_are_said_as_in_the_original() {
        let said = [0, 29_000, 31_000, 59_000, 61_000, 150_000, 3_600_000, 90_000_000].map(elapsed);
        assert_eq!(said, ["now", "now", "31 secs ago", "59 secs ago", "1 min ago", "3 mins ago", "1 hr ago", "1 day ago"]);
        let said = [5, 1000, 2345, 90_000, 7_200_000].map(|ms| lasted(Duration::from_millis(ms)));
        assert_eq!(said, ["5ms", "1s", "2.345s", "2 mins", "2 hrs"]);
    }
}
