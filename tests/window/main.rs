//! The whole program in a pretend terminal: keys go in, and files, git and the picture tell what
//! came of them.

mod chrome;
mod cli;
mod code;
mod files;
mod git;
mod lists;
mod pages;
mod scrolling;
mod server;
mod terminal;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use vterm::{Config, Session, SessionOptions};

/// A home directory and a project of its own for a test, gone when it is over.
pub struct Place {
    pub root: PathBuf,
    /// More for the environment of the program.
    pub more: Vec<(String, String)>,
    /// Without the programs of the person who runs the tests, but for those of the system.
    pub bare: bool,
}

impl Place {
    pub fn new(name: &str) -> Place {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!("ttycode-window-{name}-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&root);
        for folder in ["home", "run", "project"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        // The socket for other windows is only made where nobody else can get at it.
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(root.join("run"), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(root.join("gitconfig"), "[user]\n\tname = Test\n\temail = test@example.org\n[init]\n\tdefaultBranch = main\n[protocol \"file\"]\n\tallow = always\n").unwrap();
        Place { root, more: Vec::new(), bare: false }
    }

    pub fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    pub fn write(&self, name: &str, text: &str) {
        let path = self.project().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    pub fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.project().join(name)).unwrap_or_default()
    }

    /// Writes the settings of the user.
    pub fn settings(&self, text: &str) {
        self.user_file("settings.json", text);
    }

    /// Writes a file beside the settings of the user.
    pub fn user_file(&self, name: &str, text: &str) {
        let file = self.root.join("home/.local/share/ttycode/vscode/user-data/User").join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn environment(&self) -> Vec<(String, String)> {
        let at = |name: &str| self.root.join(name).display().to_string();
        let mut out: Vec<(String, String)> = ["LANG", "TMPDIR"].iter().filter_map(|n| Some((n.to_string(), std::env::var(n).ok()?))).collect();
        for (name, value) in [
            ("HOME", at("home")),
            ("XDG_CONFIG_HOME", at("home/.config")),
            ("XDG_DATA_HOME", at("home/.local/share")),
            ("XDG_STATE_HOME", at("home/.local/state")),
            ("XDG_CACHE_HOME", at("home/.cache")),
            ("XDG_RUNTIME_DIR", at("run")),
            ("GIT_CONFIG_GLOBAL", at("gitconfig")),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
            ("SHELL", "/bin/sh".into()),
            ("PATH", format!("{}:{}", at("bin"), if self.bare { "/usr/bin:/bin".into() } else { std::env::var("PATH").unwrap_or_default() })),
        ] {
            out.push((name.into(), value));
        }
        out.extend(self.more.iter().cloned());
        out
    }

    /// Runs a program with the same environment and returns what it wrote.
    pub fn command(&self, folder: &Path, program: &str, args: &[&str]) -> String {
        let out = Command::new(program).args(args).current_dir(folder).env_clear().envs(self.environment()).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim_end().to_string()
    }

    /// Runs the program without a window; what it wrote, and whether it was content.
    pub fn ttycode(&self, args: &[&str], more: &[(&str, &str)]) -> (bool, String) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ttycode"));
        command.args(args).current_dir(self.project()).env_clear().envs(self.environment()).envs(more.iter().copied());
        let out = command.stdin(std::process::Stdio::null()).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
        (out.status.success(), text)
    }

    /// Puts a script on the path, in front of the program of that name there may be.
    pub fn script(&self, name: &str, text: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = self.root.join("bin").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    pub fn git(&self, args: &[&str]) -> String {
        self.command(&self.project(), "git", args)
    }

    pub fn open(&self, args: &[&str]) -> Window<'_> {
        self.open_in(&self.project(), args)
    }

    /// Runs the program in a terminal of a certain kind, whether it opens a window there or not.
    pub fn terminal(&self, folder: &Path, args: &[&str], config: Config) -> Session {
        self.start(folder, args, config, &[])
    }

    /// The same with more in the environment.
    pub fn terminal_with(&self, args: &[&str], more: &[(&str, &str)]) -> Session {
        self.start(&self.project(), args, Config { cols: 160, rows: 48, ..Config::default() }, more)
    }

    fn start(&self, folder: &Path, args: &[&str], config: Config, more: &[(&str, &str)]) -> Session {
        let more = more.iter().map(|(n, v)| (n.to_string(), v.to_string()));
        let options = SessionOptions { config, cwd: Some(folder.to_path_buf()), env: self.environment().into_iter().chain(more).map(|(n, v)| (n.into(), v.into())).collect(), clear_env: true };
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        Session::spawn(env!("CARGO_BIN_EXE_ttycode"), &args, options).unwrap()
    }

    pub fn open_in(&self, folder: &Path, args: &[&str]) -> Window<'_> {
        let window = Window { session: self.terminal(folder, args, Config { cols: 160, rows: 48, ..Config::default() }), place: self };
        assert!(window.session.wait_until(Duration::from_secs(20), |t| t.graphics.image_count() > 0), "nothing was drawn");
        window.settle();
        window
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

pub struct Window<'a> {
    pub session: Session,
    pub place: &'a Place,
}

impl Window<'_> {
    pub fn settle(&self) {
        self.session.settle(Duration::from_millis(120), Duration::from_secs(15));
    }

    pub fn keys(&mut self, chords: &str) {
        for chord in chords.split_whitespace() {
            self.session.key(chord).unwrap();
            std::thread::sleep(Duration::from_millis(8));
        }
        self.settle();
    }

    pub fn text(&mut self, text: &str) {
        self.session.text(text).unwrap();
        self.settle();
    }

    /// Takes hold of what is at one place and lets it go at another, with keys held such as `ctrl`.
    pub fn drag(&mut self, from: (u32, u32), to: (u32, u32), held: &str) {
        use vterm::MouseAction::{Drag, Press, Release};
        self.session.mouse(Press, 0, "", from.0, from.1).unwrap();
        for step in 1..=4 {
            let between = |a: u32, b: u32| (a as i64 + (b as i64 - a as i64) * step / 4) as u32;
            self.session.mouse(Drag, 0, held, between(from.0, to.0), between(from.1, to.1)).unwrap();
            std::thread::sleep(Duration::from_millis(12));
        }
        self.settle();
        self.session.mouse(Release, 0, held, to.0, to.1).unwrap();
        self.settle();
    }

    /// Runs a command: the palette takes its id as well as its name.
    pub fn run(&mut self, id: &str) {
        self.keys("f1");
        self.text(id);
        self.keys("enter");
    }

    /// The socket other command lines reach this window by.
    pub fn socket(&self) -> String {
        self.place.root.join(format!("home/.local/state/ttycode/ipc/w{}.sock", self.session.pid())).display().to_string()
    }

    /// The color in the middle of the editor.
    pub fn background(&self) -> [u8; 3] {
        let [r, g, b, _] = self.session.screenshot().pixel(1000, 700);
        [r, g, b]
    }

    /// Waits until something has come true.
    pub fn until(&self, what: &str, done: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(15);
        while !done() {
            if Instant::now() > end {
                panic!("{what} did not happen; the window is in {}", self.shot().display());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        self.settle();
    }

    /// Waits until a file is the one that shows.
    pub fn shows(&self, name: &str) {
        self.until(name, || self.session.with(|t| t.title.starts_with(name)));
    }

    /// Writes the picture to a file, for looking at what went wrong.
    pub fn shot(&self) -> PathBuf {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let path = self.place.root.join(format!("window-{}.png", COUNT.fetch_add(1, Ordering::Relaxed)));
        std::fs::write(&path, self.session.screenshot().png()).unwrap();
        path
    }
}
