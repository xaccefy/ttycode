//! The command line, which is that of the original.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::extensions;
use crate::files::{Files, Host};
use crate::import;
use crate::ipc::{self, OpenFile, Request};
use crate::paths;
use crate::run::{self, Options};
use crate::shortcuts::Terminal;
use crate::split;
use crate::term::session::{self, PaletteSource};
use crate::term::tty::Tty;
use crate::theme::color::Rgb;

/// The VS Code whose workbench this is modelled on.
pub const VSCODE_VERSION: &str = "1.132.0";
use crate::theme::generate::{self, Palette};
use crate::workbench::Start;

const HELP: &str = "Usage: ttycode [path...] [options]
       ttycode --<command>

  ttycode               Open the folder in the current working directory
  ttycode <folder>      Open the specified folder
  ttycode <file>        Open the specified file


Options:
  -g, --goto <f:l:c>    Open a file at a line and column
  -a, --add <folder>    Add a folder to the active workspace
  -n, --new-window      Open a new pane even for a file
  -w, --wait            Wait until the file is closed again
  -d, --diff <a> <b>    Compare two files
  -r, --reuse-window    Open folder in this window rather than a new pane
  --install-extension   Install an extension by id or vsix path
  --uninstall-extension Remove an extension
  --list-extensions     List installed extensions
  --split <direction>   Open in a new pane: right, left, down, up
  --size <fraction>     The % a new split will take up (0.2 to 0.95)
  --timing              Report how long each stage of this open took
  --review              Open on the source control panel
  --ssh <user@host>     Run ttycode on an ssh server

Commands, each as the first argument:
  --shortcut-setup      Resolve shortcut conflicts between ttycode and the current terminal
  --timing              Profile ttycode launch
  --import [editor]     Bring settings, keybindings, snippets and extensions
                        over from vscode compatible editors
  --theme [file]        Set editor theme
  --enable-transparency Make the editor transparent
  --disable-transparency Make the editor opaque again
  --serve [path]        Show the editor in a browser and print its url
  --skill               An agent skill to assist with modifying ttycode
  --upgrade             Tell how to upgrade ttycode
  --shutdown            Stop all ttycode activities
  --uninstall [--yes]   Remove all ttycode data from this machine
";

const IGNORED: &[&str] = &["--verbose", "--disable-gpu", "--disable-telemetry", "--disable-updates", "--no-sandbox", "--skip-release-notes", "--skip-welcome", "--disable-workspace-trust"];
const IGNORED_WITH_VALUE: &[&str] = &["--log", "--locale", "--sync", "--profile", "--user-data-dir", "--extensions-dir"];

struct Args(Vec<String>);

impl Args {
    /// Takes a flag out; whether it was there.
    fn flag(&mut self, names: &[&str]) -> bool {
        let before = self.0.len();
        self.0.retain(|a| !names.contains(&a.as_str()));
        self.0.len() != before
    }

    /// Takes a flag and its value out, all of them.
    fn values(&mut self, names: &[&str]) -> Result<Vec<String>, String> {
        let mut found = Vec::new();
        let mut at = 0;
        while at < self.0.len() {
            let Some((name, value)) = names.iter().find_map(|n| (self.0[at] == *n).then_some((*n, None)).or_else(|| self.0[at].strip_prefix(&format!("{n}=")).map(|v| (*n, Some(v.to_string()))))) else {
                at += 1;
                continue;
            };
            self.0.remove(at);
            match value {
                Some(value) => found.push(value),
                None if at < self.0.len() => found.push(self.0.remove(at)),
                None => return Err(format!("{name} needs a value")),
            }
        }
        Ok(found)
    }

    fn value(&mut self, name: &str) -> Result<Option<String>, String> {
        Ok(self.values(&[name])?.pop())
    }

    /// Takes a flag out, with its value where there is one; whether it was there.
    fn optional(&mut self, name: &str) -> bool {
        let mut there = false;
        while let Some(at) = self.0.iter().position(|a| a == name) {
            there = true;
            let value = self.0.get(at + 1).is_some_and(|v| !v.starts_with('-'));
            self.0.drain(at..at + 1 + usize::from(value));
        }
        there
    }
}

fn say(text: &str) {
    // A reader that has seen enough is no reason to panic.
    let _ = writeln!(std::io::stdout(), "{text}");
}

pub fn main(args: Vec<String>, began: Instant) -> i32 {
    // Git and ssh ask for passwords through this program, and they ask in the window.
    if std::env::var_os("TTYCODE_ASKPASS").is_some()
        && let Some(window) = ipc::own_window()
    {
        let request = Request { ask: Some(args.join(" ")), ..Request::default() };
        return match ipc::send(&window, &request, None) {
            Ok(Some(answer)) => {
                say(&answer);
                0
            }
            _ => 1,
        };
    }
    match command(args, began) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("ttycode: {error}");
            1
        }
    }
}

fn command(mut args: Vec<String>, began: Instant) -> Result<i32, String> {
    if let Some(at) = args.iter().position(|a| a == "--ssh") {
        let target = args.get(at + 1).cloned().filter(|t| !t.starts_with('-')).ok_or("--ssh needs a value (user@host or an ssh alias)")?;
        args.drain(at..at + 2);
        return ssh(&target, Args(args), began);
    }
    let first = args.first().cloned().unwrap_or_default();
    let mut rest = Args(args.iter().skip(1).cloned().collect());
    match first.as_str() {
        "--version" | "-v" => say(env!("CARGO_PKG_VERSION")),
        "--help" | "-h" => print!("{HELP}"),
        "--shortcut-setup" => return shortcut_setup(rest, began),
        "--import" => return import_command(&rest),
        "--theme" => return theme(rest.0.first().map(String::as_str)),
        "--enable-transparency" => return transparency(true),
        "--disable-transparency" => return transparency(false),
        "--timing" if args.len() == 1 => return Ok(timing()),
        "--skill" => print!("{}", skill()),
        "--upgrade" => {
            let own = std::env::current_exe().map_or_else(|_| "ttycode".into(), |p| p.display().to_string());
            let home = env!("CARGO_PKG_REPOSITORY");
            say(&format!("This is ttycode {} ({own}).\nNewer versions are at {home}/releases\nWhat cargo installed is replaced by: cargo install --locked --force --git {home} ttycode", env!("CARGO_PKG_VERSION")));
        }
        "--shutdown" => return Ok(shutdown()),
        "--uninstall" => return uninstall(rest.flag(&["--yes", "-y"])),
        "--serve" => return crate::serve::command(rest.0),
        crate::serve::HERE => return crate::serve::here(rest.0),
        _ => return open(Args(args), began),
    }
    Ok(0)
}

fn cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| paths::home())
}

// Opening.

fn open(mut args: Args, began: Instant) -> Result<i32, String> {
    args.values(IGNORED_WITH_VALUE)?;
    args.flag(IGNORED);
    for (flag, there) in [("--disable-extensions", args.flag(&["--disable-extensions"])), ("--disable-extension", args.optional("--disable-extension"))] {
        if there {
            eprintln!("ttycode: ignoring {flag}, extensions are for all windows, not per window");
        }
    }
    let adding = args.flag(&["-a", "--add"]);
    let going = args.flag(&["-g", "--goto"]);
    let diffing = args.flag(&["-d", "--diff"]);
    let install = args.values(&["--install-extension"])?;
    let remove = args.values(&["--uninstall-extension"])?;
    if !install.is_empty() || !remove.is_empty() {
        return Ok(manage_extensions(&install, &remove, args.flag(&["--force"])));
    }
    if args.flag(&["--list-extensions"]) {
        let versions = args.flag(&["--show-versions"]);
        let mut all = extensions::installed(&paths::extensions_dir());
        all.sort_by_key(|e| e.id.to_lowercase());
        for extension in all {
            say(&if versions { format!("{}@{}", extension.id, extension.version) } else { extension.id });
        }
        return Ok(0);
    }
    let new_window = args.flag(&["-n", "--new-window"]);
    let reuse = args.flag(&["-r", "--reuse-window"]);
    let wait = args.flag(&["-w", "--wait"]);
    let split = args.value("--split")?;
    let size = args.value("--size")?;
    let show_timing = args.flag(&["--timing"]);
    let review = args.flag(&["--review"]);
    // Everything after `--` is a path.
    let plain = args.0.iter().position(|a| a == "--").map(|at| args.0.split_off(at)).unwrap_or_default();
    if let Some(unknown) = args.0.iter().find(|a| a.starts_with('-')) {
        return Err(format!("unknown option {unknown}"));
    }
    args.0.extend(plain.into_iter().skip(1));
    if size.is_some() && split.is_none() {
        return Err("--size only applies with --split".into());
    }
    let cwd = cwd();
    let absolute = |path: &str| paths::absolute(Path::new(path), &cwd);
    if diffing && args.0.len() != 2 {
        return Err("--diff takes two files".into());
    }
    let mut start = Start { onboarding: true, ..Start::default() };
    if diffing {
        start.diff = Some((absolute(&args.0[0]), absolute(&args.0[1])));
    } else if going {
        start.files = args.0.iter().map(|a| ipc::parse_goto(a)).map(|f| OpenFile { path: paths::absolute(&f.path, &cwd), ..f }).collect();
    } else {
        for path in args.0.iter().map(|a| absolute(a)) {
            if path.is_dir() {
                if !start.folders.contains(&path) {
                    start.folders.push(path);
                }
            } else {
                start.files.push(OpenFile { path, ..OpenFile::default() });
            }
        }
    }
    if review {
        start.view = Some("scm".into());
    }

    let here = adding || reuse;
    let opens_a_pane = !start.folders.is_empty() && !here;
    let something = !start.files.is_empty() || here && !start.folders.is_empty() || start.diff.is_some() || review;
    if let Some(window) = ipc::own_window().filter(|_| !new_window && !opens_a_pane && something) {
        let request = Request {
            files: start.files,
            folders: if here { start.folders } else { Vec::new() },
            add: adding,
            wait,
            diff: start.diff.map(|(a, b)| vec![a, b]).unwrap_or_default(),
            view: start.view,
            ..Request::default()
        };
        ipc::send(&window, &request, (!wait).then_some(Duration::from_secs(4))).map_err(|e| format!("could not reach the ttycode window: {e}"))?;
        return Ok(0);
    }
    if start.folders.is_empty() && start.files.is_empty() && start.diff.is_none() {
        start.folders.push(cwd);
    }
    if let Some(direction) = split {
        let size = size.map(|s| s.parse::<f32>().ok().filter(|s| (0.05..=0.98).contains(s)).ok_or("--size takes a fraction from 0.2 to 0.95")).transpose()?;
        return split_open(&direction, size, &start).or_else(plainly);
    }
    window(start, Files::Local, began, show_timing)
}

/// Opens a pane that runs the program with the same things to open.
fn split_open(direction: &str, size: Option<f32>, start: &Start) -> Result<i32, String> {
    let own = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut command = vec![own.display().to_string()];
    if start.view.is_some() {
        command.push("--review".into());
    }
    if let Some((a, b)) = &start.diff {
        command.extend(["--diff".into(), a.display().to_string(), b.display().to_string()]);
    } else {
        command.extend(start.folders.iter().map(|f| f.display().to_string()));
        // Places are given in the form `--goto` takes, which cannot be mixed with folders.
        let placed = start.files.iter().any(|f| f.line.is_some()) && start.folders.is_empty();
        if placed {
            command.push("--goto".into());
        }
        command.extend(start.files.iter().map(|f| if placed { format!("{}:{}:{}", f.path.display(), f.line.unwrap_or(1), f.column.unwrap_or(1)) } else { f.path.display().to_string() }));
    }
    split::open(direction, size, &command)?;
    Ok(0)
}

fn unsupported() -> String {
    let color = std::io::stderr().is_terminal();
    let look = |code: &str, text: &str| if color { format!("\x1b[{code}m{text}\x1b[0m") } else { text.to_string() };
    [
        String::new(),
        format!("  {}", look("1", "Unsupported terminal: this terminal cannot display graphics")),
        String::new(),
        format!("  {}", look("2", "We recommend Ghostty:")),
        format!("  {}", look("4", "https://ghostty.org/download")),
        String::new(),
        format!("  {}", look("2", "Note: any terminal that supports the kitty graphics protocol is supported")),
        String::new(),
    ]
    .join("\n")
}

/// Runs a window in this terminal until it is closed.
fn window(start: Start, files: Files, began: Instant, show_timing: bool) -> Result<i32, String> {
    let mut stages = vec![("arguments", began.elapsed())];
    crate::gfx::families::look_ahead(crate::config::FONT_STACK);
    let Ok(mut tty) = Tty::open() else { return plainly("ttycode needs a terminal to draw on".into()) };
    tty.raw().map_err(|e| format!("could not set up the terminal: {e}"))?;
    let found = session::probe(&tty, true);
    let found = match found {
        Ok(found) if found.medium.is_some() => found,
        Ok(_) => {
            tty.restore();
            eprint!("{}", unsupported());
            return Ok(1);
        }
        Err(error) => {
            tty.restore();
            return Err(format!("the terminal did not answer: {error}"));
        }
    };
    stages.push(("terminal", began.elapsed()));
    let (palette, source) = found.palette.resolve(load_palette());
    if source == PaletteSource::Terminal {
        save_palette(&palette);
    }
    let result = run::run(&mut tty, &found, Options { start, files, palette, stages, began });
    tty.restore();
    if show_timing {
        for (name, ms) in recorded().map(|(stages, _)| stages).unwrap_or_default() {
            eprintln!("  {name:<12} {ms:.0}ms");
        }
    }
    result
}

/// Says why nothing was opened where the original says it without its name in front.
fn plainly(error: String) -> Result<i32, String> {
    if [split::UNRECOGNIZED, "ttycode needs a terminal to draw on"].contains(&error.as_str()) {
        eprintln!("{error}");
        return Ok(1);
    }
    Err(error)
}

/// Notes the colors of this terminal, if it is one, for what has no terminal to ask.
pub fn refresh_palette() {
    let (palette, source) = session::read_palette().resolve(load_palette());
    if source == PaletteSource::Terminal {
        save_palette(&palette);
    }
}

fn load_palette() -> Option<Palette> {
    std::fs::read_to_string(paths::palette_cache()).ok().and_then(|t| serde_json::from_str(&t).ok())
}

pub fn save_palette(palette: &Palette) {
    if let Ok(text) = serde_json::to_string(palette) {
        let _ = paths::write_if_changed(&paths::palette_cache(), &text);
    }
}

// Other machines.

fn ssh(target: &str, mut args: Args, began: Instant) -> Result<i32, String> {
    for flag in ["--install-extension", "--uninstall-extension", "--list-extensions", "--shutdown", "--upgrade"] {
        if args.0.iter().any(|a| a == flag) {
            return Err(format!("{flag} does not apply with --ssh: nothing is installed on the other machine"));
        }
    }
    let split = args.value("--split")?;
    let size = args.value("--size")?.and_then(|s| s.parse().ok());
    if let Some(unknown) = args.0.iter().find(|a| a.starts_with('-')) {
        return Err(format!("{unknown} is not supported with --ssh yet"));
    }
    if args.0.len() > 1 {
        return Err("--ssh opens one folder or file".into());
    }
    let path = args.0.first().cloned();
    if let Some(direction) = split {
        let own = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut command = vec![own.display().to_string(), "--ssh".into(), target.to_string()];
        command.extend(path);
        crate::split::open(&direction, size, &command)?;
        return Ok(0);
    }
    let found = crate::ssh::resolve(target)?;
    let destination = found.destination;
    if let Some(alias) = found.alias {
        eprintln!("ssh: {target} is an alias for ssh {alias}");
    }
    let folder = paths::state_dir().join("ssh");
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    // Paths of sockets have to be short.
    let socket = folder.join(format!("{}", std::process::id()));
    let host = Host { destination: destination.clone(), options: found.options, socket, lost: false.into() };
    eprintln!("ssh: connecting to {destination}");
    // The first connection may ask for a password, here in the terminal; the others share it.
    let connected = host.connect().status().map_err(|e| format!("could not run ssh: {e}"))?;
    if !connected.success() {
        return Err(format!("ssh to {destination} failed"));
    }
    eprintln!("ssh: connected {destination}");
    let close = |host: &Host| {
        let _ = host.ssh().args(["-O", "exit"]).arg(&destination).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
    };
    let wanted = path.unwrap_or_else(|| ".".into());
    let quoted = if let Some(rest) = wanted.strip_prefix("~/") { format!("\"$HOME\"/{}", crate::files::quote(rest)) } else { crate::files::quote(&wanted) };
    let script = format!("p={quoted}; if [ -d \"$p\" ]; then cd \"$p\" && echo \"d$(pwd)\"; else d=$(dirname -- \"$p\"); cd \"$d\" && echo \"f$(pwd)/$(basename -- \"$p\")\"; fi");
    let output = host.script(&script).output().map_err(|e| e.to_string())?;
    let answer = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let mut start = Start::default();
    match (answer.chars().next(), answer.get(1..)) {
        (Some('d'), Some(folder)) => start.folders.push(folder.into()),
        (Some('f'), Some(file)) => start.files.push(OpenFile { path: file.into(), ..OpenFile::default() }),
        _ => {
            close(&host);
            return Err(format!("{destination} has no {wanted}: {}", String::from_utf8_lossy(&output.stderr).trim()));
        }
    }
    let host = Arc::new(host);
    let result = window(start, Files::Remote(host.clone()), began, false);
    close(&host);
    result
}

// Extensions.

const USE_ID: &str = "Make sure you use the full extension ID, including the publisher, e.g.: ms-dotnettools.csharp";

/// Installs and removes extensions, in the words of VS Code. The first that fails is the last.
fn manage_extensions(install: &[String], remove: &[String], force: bool) -> i32 {
    let root = paths::extensions_dir();
    let there = |id: &str| extensions::installed(&root).into_iter().find(|e| e.id.eq_ignore_ascii_case(id));
    for id in remove {
        if there(id).is_none() {
            eprintln!("Extension '{id}' is not installed.\n{USE_ID}");
            return 1;
        }
        say(&format!("Uninstalling {id}..."));
        if let Err(error) = extensions::uninstall(id, &root) {
            eprintln!("{error}");
            return 1;
        }
        say(&format!("Extension '{id}' was successfully uninstalled!"));
    }
    for id in install {
        say("Installing extensions...");
        let done = if id.to_lowercase().ends_with(".vsix") { install_file(id, &root, force) } else { install_named(id, there(extensions::split_version(id).0), &root, force) };
        if let Err(error) = done {
            eprintln!("{error}\nFailed Installing Extensions: {id}");
            return 1;
        }
    }
    if !install.is_empty() {
        say("open ttycode again to pick it up");
    }
    0
}

fn install_file(name: &str, root: &Path, force: bool) -> Result<(), String> {
    let file = paths::absolute(Path::new(name), &cwd());
    let new = extensions::of_file(&file).map_err(|error| if file.exists() { error } else { format!("Error: ENOENT: no such file or directory, open '{}'", file.display()) })?;
    let old = extensions::installed(root).into_iter().find(|e| e.id.eq_ignore_ascii_case(&new.id));
    if let Some(old) = old.filter(|old| !force && extensions::compare_versions(&old.version, &new.version).is_gt()) {
        say(&format!("A newer version of extension '{}' v{} is already installed. Use '--force' option to downgrade to older version.", old.id, old.version));
        return Ok(());
    }
    extensions::install_file(&file, root)?;
    say(&format!("Extension '{}' was successfully installed.", file.file_name().unwrap_or_default().to_string_lossy()));
    Ok(())
}

fn install_named(name: &str, old: Option<extensions::Extension>, root: &Path, force: bool) -> Result<(), String> {
    let (id, version) = extensions::split_version(name);
    if let Some(old) = &old {
        if version.is_none() && !force {
            say(&format!("Extension '{id}' v{} is already installed. Use '--force' option to update to latest version or provide '@<version>' to install a specific version, for example: '{id}@1.2.3'.", old.version));
            return Ok(());
        }
        let latest = if version.is_none() { extensions::newest(id, old.noted.prerelease).ok().map(|e| e.version) } else { None };
        let wanted = version.map(str::to_string).or(latest).unwrap_or_default();
        if wanted == old.version {
            say(&format!("Extension '{name}' is already installed."));
            return Ok(());
        }
        say(&format!("Updating the extension '{id}' to the version {wanted}"));
    }
    extensions::install(name, root, &say).map(|_| ()).map_err(|error| if error.ends_with("not found.") { format!("Extension '{name}' not found.\n{USE_ID}") } else { format!("Error while installing extension {id}: {error}") })
}

fn import_command(args: &Args) -> Result<i32, String> {
    let editors = import::editors();
    if editors.is_empty() {
        say("no vscode-family editors found on this machine");
        return Ok(0);
    }
    let wanted = args.0.iter().find(|a| !a.starts_with('-'));
    let list = || editors.iter().map(|e| e.name.as_str()).collect::<Vec<_>>().join(", ");
    let editor = if let Some(wanted) = wanted {
        editors.iter().find(|e| e.name.eq_ignore_ascii_case(wanted)).ok_or_else(|| format!("no editor called {wanted}. Found: {}", list()))?
    } else if std::io::stdin().is_terminal() {
        let items: Vec<_> = editors.iter().map(|e| (e.name.clone(), import::icon(&e.name))).collect();
        let Some(index) = crate::term::select::select("Import from which editor?", &items) else {
            say("cancelled");
            return Ok(0);
        };
        &editors[index]
    } else {
        for editor in &editors {
            say(&format!("  {}  \x1b[2m{}\x1b[0m", editor.name, import::contents(editor).describe()));
        }
        say("\nrun ttycode --import <name>, or run this command inside a terminal");
        return Ok(0);
    };
    let tty = std::io::stdout().is_terminal();
    say(&format!("\nimporting from \x1b[1m{}\x1b[0m", editor.name));
    let report = import::run(editor, &|done, total, id| {
        if tty {
            print!("\r  extensions {done}/{total} {:<42}", id.chars().take(40).collect::<String>());
            let _ = std::io::stdout().flush();
        }
    });
    if tty && import::contents(editor).extensions > 0 {
        print!("\r{:60}\r", "");
    }
    for (good, what, value) in report {
        let mark = if good { "\x1b[32m✓\x1b[0m" } else { "\x1b[33m!\x1b[0m" };
        say(&format!("  {mark} {what:<13} {value}"));
    }
    Ok(0)
}

fn ask(question: &str) -> String {
    print!("{question}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    line
}

fn confirm(question: &str) -> bool {
    matches!(ask(question).trim().to_lowercase().as_str(), "y" | "yes")
}

// Shortcuts.

fn shortcut_setup(mut args: Args, began: Instant) -> Result<i32, String> {
    let Some(terminal) = Terminal::here() else {
        say("shortcut setup not yet available in this terminal (ghostty and kitty are supported)");
        return Ok(0);
    };
    if args.flag(&["--undo"]) {
        let had = crate::shortcuts::decided();
        let changed = terminal.undo().map_err(|e| e.to_string())?;
        if !changed && !had {
            say("nothing to undo");
            return Ok(0);
        }
        say(&format!("removed ttycode's {} overrides", terminal.name()));
        if !(changed && terminal.reload()) {
            say(terminal.reload_hint());
        }
        return Ok(0);
    }
    let conflicts = match terminal.conflicts(&crate::keys::Keymap::builtin()) {
        Ok(conflicts) => conflicts,
        Err(error) => {
            say(&error);
            return Ok(1);
        }
    };
    if conflicts.is_empty() {
        say("no shortcut conflicts detected!");
        return Ok(0);
    }
    // Everything at once, for scripts.
    if args.flag(&["--all", "--yes"]) {
        let mut conflicts = conflicts;
        conflicts.iter_mut().for_each(|c| c.freed = true);
        let file = terminal.apply(&conflicts).map_err(|e| e.to_string())?;
        for conflict in &conflicts {
            say(&format!("  {:<20} {} (was: {})", conflict.chord, crate::shortcuts::words(&conflict.command), conflict.doing));
        }
        say(&format!("{} shortcuts freed in {}", conflicts.len(), paths::tildify(&file)));
        if !terminal.reload() {
            say(terminal.reload_hint());
        }
        return Ok(0);
    }
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        say("run ttycode --shortcut-setup in a terminal to continue");
        return Ok(0);
    }
    window(Start { folders: vec![cwd()], view: Some("shortcuts".into()), ..Start::default() }, Files::Local, began, false)
}

// Themes.

fn hex(color: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", color[0], color[1], color[2])
}

fn swatch(color: Rgb) -> String {
    format!("\x1b[48;2;{};{};{}m   \x1b[0m", color[0], color[1], color[2])
}

fn tell_windows(request: &Request) {
    for window in ipc::windows() {
        let _ = ipc::send(&window, request, Some(Duration::from_millis(1500)));
    }
}

fn theme(file: Option<&str>) -> Result<i32, String> {
    if let Some(file) = file {
        let text = std::fs::read_to_string(file).map_err(|_| format!("could not read {file}"))?;
        let theme = crate::jsonc::parse(&text).filter(|t| t["colors"].is_object() || !t["tokenColors"].is_null());
        let mut theme = theme.ok_or_else(|| format!("{file} is not a vscode theme (expected a json document with colors or tokenColors)"))?;
        // Themes that build on another are put together first, as the other file may go away.
        if theme["include"].is_string()
            && let Ok(document) = crate::theme::Document::load(&crate::theme::Disk, file)
        {
            theme = document.to_value();
        }
        if theme["name"].is_null() || theme["name"] == crate::theme::generate::THEME_NAME {
            theme["name"] = serde_json::json!(Path::new(file).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "custom".into()));
        }
        paths::write_atomic(&paths::live_theme_file(), theme.to_string().as_bytes()).map_err(|e| e.to_string())?;
        tell_windows(&Request { theme: true, ..Request::default() });
        say(&format!("theme set from {file} — open windows follow without a reload"));
        return Ok(0);
    }
    let before = load_palette();
    let (palette, source) = session::read_palette().resolve(before.clone());
    if source == PaletteSource::Terminal {
        save_palette(&palette);
    }
    let whence = match source {
        PaletteSource::Terminal => "read from this terminal",
        PaletteSource::Cache => "from the cache, this terminal did not answer",
        PaletteSource::Default => "built in default, no terminal answered and nothing cached",
    };
    say(&format!("palette {whence}"));
    for (name, color) in [("background", palette.background), ("foreground", palette.foreground)] {
        say(&format!("  {} {}  {name}", swatch(color), hex(color)));
    }
    say(&format!("  {}  ansi 0-15", palette.ansi.iter().map(|c| swatch(*c)).collect::<String>()));
    let accents = generate::semantic_colors(&palette);
    for (name, color) in [("red", accents.red), ("green", accents.green), ("yellow", accents.yellow), ("blue", accents.blue), ("magenta", accents.magenta), ("cyan", accents.cyan)] {
        say(&format!("  {} {}  {name}", swatch(color), hex(color)));
    }
    // One from a file gives way to the terminal's colors again.
    let had = std::fs::remove_file(paths::live_theme_file()).is_ok();
    tell_windows(&Request { theme: true, ..Request::default() });
    let clear = if transparent() { "-clear" } else { "" };
    let state = if had || before != Some(palette.clone()) { "written" } else { "already current" };
    say(&format!("\ntheme {}{clear} {state}\nfont present", generate::palette_fingerprint(&palette)));
    Ok(0)
}

fn transparent() -> bool {
    crate::config::load_user().ok().and_then(|v| v[crate::config::TRANSPARENT].as_bool()).unwrap_or(false)
}

fn transparency(on: bool) -> Result<i32, String> {
    let state = if on { "on" } else { "off" };
    let now = transparent();
    crate::config::write_user(crate::config::TRANSPARENT, Some(&serde_json::json!(on))).map_err(|e| e.to_string())?;
    tell_windows(&Request { transparency: Some(on), ..Request::default() });
    say(&if now == on { format!("transparency already {state}") } else { format!("transparency {state}") });
    Ok(0)
}

// The rest.

/// How long each stage of the last start took, from its beginning, and how long ago that was.
fn recorded() -> Option<(Vec<(String, f64)>, u64)> {
    let told: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(paths::data_dir().join("timing.json")).ok()?).ok()?;
    let mut rows: Vec<(String, f64)> = told["stages"].as_array()?.iter().filter_map(|s| Some((s[0].as_str()?.to_string(), s[1].as_f64()?))).collect();
    rows.push(("window shown".into(), told["shown"].as_f64()?));
    Some((rows, crate::workbench::now_ms().saturating_sub(told["at"].as_u64()?) / 1000))
}

fn timing() -> i32 {
    let Some((rows, seconds)) = recorded() else {
        say("no timing recorded yet, open ttycode once");
        return 0;
    };
    let whole = rows.last().map_or(1.0, |r| r.1).max(1.0);
    say(&format!("started, {seconds}s ago\n"));
    for (name, ms) in rows {
        let bar = "\u{2588}".repeat(((ms / whole) * 34.0).round().max(1.0) as usize);
        say(&format!("  {name:<24} {ms:>5.1}ms  {bar}"));
    }
    0
}

/// Closes every window and stops what serves browsers; how many of each there were.
fn close_all() -> (usize, usize) {
    let close = Request { shutdown: true, ..Request::default() };
    let end = |sockets: Vec<PathBuf>| sockets.iter().filter(|w| ipc::send(w, &close, Some(Duration::from_secs(3))).is_ok()).count();
    (end(ipc::windows()), end(ipc::sockets('s')))
}

fn shutdown() -> i32 {
    match close_all() {
        (0, 0) => say("nothing was running"),
        (0, _) => say("ttycode stopped"),
        (n, _) => say(&format!("ttycode stopped, closed {n} window{}", if n == 1 { "" } else { "s" })),
    }
    0
}

fn uninstall(yes: bool) -> Result<i32, String> {
    if !yes {
        if !std::io::stdin().is_terminal() {
            eprintln!("pass --yes to uninstall without a prompt");
            return Ok(1);
        }
        if !confirm("Uninstall ttycode? [y/N] ") {
            return Ok(0);
        }
    }
    close_all();
    for terminal in [Terminal::Ghostty, Terminal::Kitty] {
        if terminal.undo().unwrap_or(false) {
            terminal.reload();
        }
    }
    for folder in [paths::data_dir(), paths::state_dir(), paths::cache_dir()] {
        if folder.exists() {
            std::fs::remove_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        }
    }
    match std::env::current_exe() {
        Ok(own) if own.parent().is_some_and(|p| p.ends_with(".local/bin") || p.ends_with(".cargo/bin")) => {
            std::fs::remove_file(&own).map_err(|e| e.to_string())?;
        }
        Ok(own) => say(&format!("{} is left where it is", own.display())),
        Err(_) => {}
    }
    say("done");
    Ok(0)
}

/// A document that tells an agent how this program is set up here.
fn skill() -> String {
    let user = paths::user_dir();
    let windows = ipc::windows();
    let extensions: Vec<String> = extensions::installed(&paths::extensions_dir()).iter().map(|e| format!("{} {}", e.id, e.version)).collect();
    let terminal = Terminal::here().map_or("none (ghostty and kitty are supported)".to_string(), |t| format!("{}, config in {}", t.name(), t.config_dir().display()));
    let own = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    let show = |p: PathBuf| p.display().to_string();
    format!(
        "---
name: ttycode
description: Working knowledge of this machine's ttycode install (the terminal code editor, native build). Where its settings, extensions, keybindings, themes, terminal shortcut overrides and window sockets live, and how to reach running windows. Regenerate with `ttycode --skill` — every path is resolved live and the state section reflects the moment it ran.
---

# ttycode

ttycode is a code editor that runs in the terminal: VS Code's workbench as one native
process per window, drawn with the kitty graphics protocol. There is no server, no
browser and no daemon behind it. Everything below was resolved on this machine when
`ttycode --skill` ran.

## State right now

- version {version}, program {own}
- open windows: {count} socket(s) in {ipc}
- this shell {inside}
- terminal detected for shortcut overrides: {terminal}
- installed extensions ({extension_count}): {extension_list}

## The editor profile — settings, keybindings, snippets, extensions

There is one profile. Flags like --profile and --user-data-dir are swallowed.

- {settings} — settings, JSON with comments, by the names VS Code has for them. Open
  windows apply it when it is saved in them; others on `Developer: Reload Window`.
- {keybindings} — shortcuts, in VS Code's format.
- {snippets} — snippets, one file per language, or `.code-snippets`.
- {extensions_dir} — extensions, in VS Code's layout. Manage them with
  `ttycode --install-extension <id|vsix>`, `--uninstall-extension`, `--list-extensions`.
  What extensions declare is used (themes, grammars, languages, snippets, keybindings,
  settings, programs they bring along); their JavaScript does not run.
- Language servers are found on PATH, in node_modules/.bin and in .venv/bin. Others are
  named in the setting `ttycode.languageServers`:
  {{\"name\": {{\"command\": [\"program\", \"--stdio\"], \"languages\": [\"id\"]}}}}, or `false`.

## Theme

- The default theme is made from the terminal's colors on every start.
- `ttycode --theme <file.json>` sets a VS Code theme document instead; it is copied to
  {live}. `ttycode --theme` goes back to the terminal's colors.
- {palette} — the terminal's colors as last read.

## Terminal shortcut overrides

`ttycode --shortcut-setup` frees contested chords by writing one file into the terminal's
config dir and a single include line into its own config; `--undo` takes both back,
`--all` frees everything without asking.

- decisions: {decisions}
- ghostty: <config>/ttycode/keybinds.ghostty, kitty: <config>/ttycode/keybinds.kitty.conf

## Reaching a running window

Each window listens on a unix socket in {ipc} and exports it as TTYCODE_IPC into its
integrated terminals. Connect, send one JSON line, read one JSON line:

  {{\"files\":[{{\"path\":\"/abs\",\"line\":1,\"column\":1}}],\"folders\":[\"/abs\"],\"add\":false,\"wait\":false,\"diff\":[\"/a\",\"/b\"],\"view\":\"scm\"}}

The CLI does this for you: inside a window `ttycode <file>` opens there, `ttycode -r <folder>`
replaces the workspace, `--review` focuses source control.

## Environment variables

- TTYCODE_IPC — set inside ttycode windows; the window's socket
- TTYCODE_SCALE — how large the interface is drawn, when the guess is wrong (1, 1.5, 2...)
- TTYCODE_LOG — a file that gets what the Output panel shows
- TTYCODE_TRACE — a file that gets every message to and from language servers
- EXTENSIONS_GALLERY — another gallery, as VS Code's product.json names it
- XDG_CONFIG_HOME / XDG_DATA_HOME / XDG_STATE_HOME / XDG_CACHE_HOME
",
        version = env!("CARGO_PKG_VERSION"),
        count = windows.len(),
        ipc = show(paths::ipc_dir()),
        inside = std::env::var("TTYCODE_IPC").map_or("is not inside a ttycode window (no TTYCODE_IPC)".into(), |p| format!("is inside a ttycode window (TTYCODE_IPC={p})")),
        extension_count = extensions.len(),
        extension_list = if extensions.is_empty() { "none".into() } else { extensions.join(", ") },
        settings = show(user.join("settings.json")),
        keybindings = show(user.join("keybindings.json")),
        snippets = show(user.join("snippets")),
        extensions_dir = show(paths::extensions_dir()),
        live = show(paths::live_theme_file()),
        palette = show(paths::palette_cache()),
        decisions = show(paths::data_dir().join("shortcuts.json")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(text: &str) -> Args {
        Args(text.split_whitespace().map(str::to_string).collect())
    }

    #[test]
    fn flags_are_taken_out_wherever_they_stand() {
        let mut found = args("a.rs -w --split right b.rs --wait --size=0.3");
        assert!(found.flag(&["-w", "--wait"]) && !found.flag(&["-w", "--wait"]));
        assert_eq!(found.value("--split").unwrap().as_deref(), Some("right"));
        assert_eq!(found.value("--size").unwrap().as_deref(), Some("0.3"));
        assert_eq!(found.0, ["a.rs", "b.rs"]);
        assert_eq!(args("--split").value("--split"), Err("--split needs a value".into()));
    }

    #[test]
    fn mistakes_are_told() {
        let fails = |text: &str| open(args(text), Instant::now()).unwrap_err();
        assert_eq!(fails("--nonsense"), "unknown option --nonsense");
        assert_eq!(fails("--size 0.5"), "--size only applies with --split");
        assert_eq!(fails("--diff a"), "--diff takes two files");
    }

    #[test]
    fn the_help_names_every_option_of_the_original() {
        for option in ["--goto", "--add", "--new-window", "--wait", "--diff", "--reuse-window", "--install-extension", "--uninstall-extension", "--list-extensions", "--split", "--size", "--timing", "--review", "--ssh", "--shortcut-setup", "--import", "--theme", "--enable-transparency", "--disable-transparency", "--serve", "--skill", "--upgrade", "--shutdown", "--uninstall"] {
            assert!(HELP.contains(option), "{option}");
        }
    }
}
