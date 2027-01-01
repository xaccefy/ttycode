//! What shells tell about their prompts and commands, with the scripts VS Code gives them for it.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const BASH: &str = include_str!("../../../assets/shell/bash.sh");
const FISH: &str = include_str!("../../../assets/shell/integration.fish");
const ZSH: [(&str, &str); 4] = [
    (".zshrc", include_str!("../../../assets/shell/rc.zsh")),
    (".zprofile", include_str!("../../../assets/shell/profile.zsh")),
    (".zshenv", include_str!("../../../assets/shell/env.zsh")),
    (".zlogin", include_str!("../../../assets/shell/login.zsh")),
];

/// Variables a shell inside another editor may have left behind.
pub const LEFT_BEHIND: &[&str] = &[
    "VSCODE_SHELL_INTEGRATION",
    "VSCODE_INJECTION",
    "VSCODE_NONCE",
    "VSCODE_STABLE",
    "VSCODE_LOGIN_INITIALIZED",
    "VSCODE_PROFILE_INITIALIZED",
    "VSCODE_ZDOTDIR",
    "VSCODE_SHELL_LOGIN",
    "USER_ZDOTDIR",
];

/// How a shell is to be started so that it tells about its commands: other arguments, and
/// variables. `None` for shells there is no script for.
pub fn inject(program: &str, args: &[String], folder: &Path, nonce: &str) -> Option<(Vec<String>, Vec<(String, String)>)> {
    let name = program.rsplit('/').next()?;
    let login = match args {
        [] => false,
        [one] if one == "-l" || one == "--login" => true,
        _ => return None,
    };
    let mut env = vec![("VSCODE_INJECTION".to_string(), "1".to_string()), ("VSCODE_NONCE".into(), nonce.into()), ("VSCODE_STABLE".into(), "1".into())];
    let write = |name: &str, text: &str| -> Option<String> {
        let path = folder.join(name);
        crate::paths::write_if_changed(&path, text).ok()?;
        Some(path.display().to_string())
    };
    let args = match name {
        "bash" => {
            if login {
                env.push(("VSCODE_SHELL_LOGIN".into(), "1".into()));
            }
            vec!["--init-file".into(), write("bash.sh", BASH)?]
        }
        "zsh" => {
            for (name, text) in ZSH {
                write(&format!("zsh/{name}"), text)?;
            }
            let own = std::env::var("ZDOTDIR").ok().filter(|z| !z.is_empty()).unwrap_or_else(|| crate::paths::home().display().to_string());
            env.push(("ZDOTDIR".into(), folder.join("zsh").display().to_string()));
            env.push(("USER_ZDOTDIR".into(), own));
            vec![if login { "-il".into() } else { "-i".into() }]
        }
        "fish" => {
            let source = format!("source {}", crate::files::quote(&write("integration.fish", FISH)?));
            let mut args = vec!["--init-command".into(), source];
            if login {
                args.insert(0, "-l".into());
            }
            args
        }
        _ => return None,
    };
    Some((args, env))
}

/// A command and where it is, in lines counted from the first the terminal ever had.
#[derive(Debug, Clone)]
pub struct Ran {
    /// Where its prompt begins, and the line it was typed at.
    pub prompt: usize,
    pub line: usize,
    /// Where what it wrote begins and ends.
    pub output: usize,
    pub end: Option<usize>,
    /// How it ended; `None` while it runs, and for a line that was left empty.
    pub code: Option<i32>,
    pub text: String,
    /// The shell itself said what the command was.
    pub trusted: bool,
    pub folder: Option<PathBuf>,
    pub began: Instant,
    /// When it ended, in milliseconds since 1970, and how long it took.
    pub at: u64,
    pub took: Option<Duration>,
}

impl Ran {
    /// How many lines the prompt and the command take.
    pub fn head(&self) -> usize {
        (self.output.max(self.line + 1) - self.prompt).max(1)
    }

    pub fn has_output(&self) -> bool {
        self.end.is_some_and(|end| end > self.output)
    }
}

/// A prompt that waits for a command.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Prompt {
    pub begins: usize,
    /// Where the command line begins, once the prompt is written.
    pub input: Option<(usize, usize)>,
}

/// What is known of the commands of one terminal.
#[derive(Default)]
pub struct Marks {
    /// Lines that are not kept any more, and those above the screen when it was last looked at.
    pub gone: usize,
    pub history: usize,
    pub waiting: Option<Prompt>,
    pub ran: Vec<Ran>,
    pub folder: Option<PathBuf>,
    /// A shell of ours tells about its commands.
    pub rich: bool,
    /// The command line that is about to run, and whether the shell itself said so.
    text: Option<(String, bool)>,
}

const MOST: usize = 1000;

impl Marks {
    /// Takes in one sequence, written while the cursor was at a line and column.
    pub fn take(&mut self, sequence: &Sequence<'_>, (line, column): (usize, usize), nonce: &str) {
        let (first, rest) = sequence.text.split_once(';').unwrap_or((sequence.text, ""));
        match (sequence.code, first) {
            (633 | 133, "A") => {
                self.rich |= sequence.code == 633;
                self.waiting = Some(Prompt { begins: line, input: None });
                self.text = None;
            }
            (633 | 133, "B") => {
                let begins = self.waiting.map_or(line, |p| p.begins).min(line);
                self.waiting = Some(Prompt { begins, input: Some((line, column)) });
            }
            (633, "E") => {
                let mut parts = rest.split(';');
                // Whatever writes to the terminal could make up commands to be run again.
                self.text = Some((unescape(parts.next().unwrap_or("")), parts.next() == Some(nonce)));
            }
            (633 | 133, "C") => {
                let waited = self.waiting.take();
                let at = waited.and_then(|p| p.input).map_or(line.saturating_sub(1), |(line, _)| line);
                let (text, trusted) = self.text.take().unwrap_or_default();
                self.push(Ran {
                    prompt: waited.map_or(at, |p| p.begins),
                    line: at,
                    output: line,
                    end: None,
                    code: None,
                    text,
                    trusted,
                    folder: self.folder.clone(),
                    began: Instant::now(),
                    at: 0,
                    took: None,
                });
            }
            (633 | 133, "D") => {
                let code = rest.split(';').next().and_then(|c| c.trim().parse().ok());
                if let Some(last) = self.ran.last_mut().filter(|r| r.end.is_none()) {
                    last.end = Some(line);
                    last.code = code;
                    last.at = crate::workbench::now_ms();
                    last.took = Some(last.began.elapsed());
                } else if let Some((at, _)) = self.waiting.take().and_then(|p| p.input) {
                    // Return was pressed on an empty line.
                    self.push(Ran { prompt: at, line: at, output: line, end: Some(line), code, text: String::new(), trusted: true, folder: None, began: Instant::now(), at: crate::workbench::now_ms(), took: None });
                }
            }
            (633, "P") => {
                if let Some(folder) = rest.strip_prefix("Cwd=") {
                    self.folder = Some(PathBuf::from(unescape(folder.split(';').next().unwrap_or(folder))));
                }
            }
            (1337, _) => {
                if let Some(folder) = first.strip_prefix("CurrentDir=") {
                    self.folder = Some(PathBuf::from(folder));
                }
            }
            (9, "9") if !rest.is_empty() => self.folder = Some(PathBuf::from(rest)),
            (7, _) => {
                if let Some((_, path)) = sequence.text.strip_prefix("file://").and_then(|r| Some(r.split_at(r.find('/')?))) {
                    self.folder = Some(PathBuf::from(percent(path)));
                }
            }
            _ => {}
        }
    }

    /// The command line that is about to run, read from the screen when no shell says it.
    pub fn set_text(&mut self, text: String) {
        self.text.get_or_insert((text, false));
    }

    pub fn knows_text(&self) -> bool {
        self.text.is_some()
    }

    fn push(&mut self, ran: Ran) {
        self.ran.push(ran);
        if self.ran.len() > MOST {
            self.ran.remove(0);
        }
    }

    /// The command a line belongs to: its prompt, itself, or what it wrote.
    pub fn at(&self, line: usize) -> Option<&Ran> {
        if self.waiting.is_some_and(|p| line >= p.begins) {
            return None;
        }
        self.ran.iter().rev().find(|r| r.prompt <= line)
    }

    /// Forgets commands that scrolled out of what is kept.
    pub fn drop_gone(&mut self) {
        let gone = self.gone;
        self.ran.retain(|r| r.line >= gone);
        self.ran.iter_mut().for_each(|r| r.prompt = r.prompt.max(gone));
        self.waiting = self.waiting.filter(|p| p.input.map_or(p.begins, |(line, _)| line) >= gone).map(|p| Prompt { begins: p.begins.max(gone), ..p });
    }

    /// Every line that is remembered, for moving them along when the text is wrapped anew.
    pub fn places(&mut self) -> Vec<&mut usize> {
        let mut out: Vec<&mut usize> = Vec::new();
        if let Some(prompt) = &mut self.waiting {
            out.push(&mut prompt.begins);
            out.extend(prompt.input.as_mut().map(|(line, _)| line));
        }
        for ran in &mut self.ran {
            out.push(&mut ran.prompt);
            out.push(&mut ran.line);
            out.push(&mut ran.output);
            out.extend(ran.end.as_mut());
        }
        out
    }
}

/// Something a program says that concerns more than its terminal.
#[derive(Debug, Clone, PartialEq)]
pub enum Told {
    /// How far it is: a state, and a part of a hundred.
    Progress(u8, u8),
    /// Something to be shown in the corner, as kitty has it.
    Notice(String),
}

pub fn told(sequence: &Sequence<'_>) -> Option<Told> {
    match sequence.code {
        9 => {
            let mut parts = sequence.text.strip_prefix("4;")?.split(';').map(|p| p.trim().parse::<u8>().unwrap_or(0));
            let state = parts.next()?;
            Some(Told::Progress(state, parts.next().unwrap_or(0).min(100))).filter(|_| state <= 4)
        }
        99 => Some(Told::Notice(sequence.text.to_string())),
        _ => None,
    }
}

/// `%20` is a space.
fn percent(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let code = (bytes[at] == b'%').then(|| text.get(at + 1..at + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(code.unwrap_or(bytes[at]));
        at += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `\x3b` is a semicolon, `\\` a backslash: what would end a sequence is written like that.
fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'\\' {
            if bytes.get(at + 1) == Some(&b'\\') {
                out.push(b'\\');
                at += 2;
                continue;
            }
            let code = (bytes.get(at + 1) == Some(&b'x')).then(|| text.get(at + 2..at + 4)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
            if let Some(code) = code {
                out.push(code);
                at += 4;
                continue;
            }
        }
        out.push(bytes[at]);
        at += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What a program says to the terminal about itself, without what surrounds it: `633` and `A`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sequence<'a> {
    pub code: u32,
    pub text: &'a str,
}

/// A piece of what a program wrote.
#[derive(Debug, PartialEq)]
pub enum Part<'a> {
    Bytes(&'a [u8]),
    Sequence(Sequence<'a>),
}

/// Finds the sequences of shells between everything else, also when one comes in two reads. What
/// clears the screen or what is above it comes as a piece of its own, so that lines can be counted
/// before and after.
#[derive(Default)]
pub struct Scanner {
    held: Vec<u8>,
}

const CODES: [u32; 6] = [633, 133, 1337, 7, 9, 99];
const CLEARS: [&[u8]; 3] = [b"\x1b[2J", b"\x1b[3J", b"\x1bc"];
/// What is longer than this is no sequence of a shell.
const LONGEST: usize = 256 << 10;

/// What begins with an escape character.
enum Begin {
    /// A sequence for us: its number, and where its text begins.
    Ours(u32, usize),
    Clear(usize),
    Other,
    /// There is not enough of it to tell.
    Unknown,
}

fn begin(rest: &[u8]) -> Begin {
    if let Some(clear) = CLEARS.iter().find(|c| rest.starts_with(c)) {
        return Begin::Clear(clear.len());
    }
    if CLEARS.iter().any(|c| c.starts_with(rest)) {
        return Begin::Unknown;
    }
    let Some(own) = rest.strip_prefix(b"\x1b]") else { return Begin::Other };
    let digits = own.iter().take_while(|b| b.is_ascii_digit()).count();
    match own.get(digits) {
        None if digits <= 4 => Begin::Unknown,
        Some(b';') => {
            let code = std::str::from_utf8(&own[..digits]).ok().and_then(|d| d.parse().ok()).filter(|c| CODES.contains(c));
            code.map_or(Begin::Other, |code| Begin::Ours(code, digits + 3))
        }
        _ => Begin::Other,
    }
}

impl Scanner {
    pub fn feed(&mut self, chunk: &[u8], mut each: impl FnMut(Part<'_>)) {
        let joined;
        let bytes = if self.held.is_empty() {
            chunk
        } else {
            let mut all = std::mem::take(&mut self.held);
            all.extend_from_slice(chunk);
            joined = all;
            &joined
        };
        let (mut from, mut at) = (0, 0);
        let pass = |from: usize, to: usize, each: &mut dyn FnMut(Part<'_>)| {
            if from < to {
                each(Part::Bytes(&bytes[from..to]));
            }
        };
        while let Some(next) = bytes[at..].iter().position(|b| *b == 0x1b) {
            let start = at + next;
            let rest = &bytes[start..];
            let (code, body) = match begin(rest) {
                Begin::Ours(code, body) => (code, body),
                Begin::Clear(length) => {
                    pass(from, start, &mut each);
                    pass(start, start + length, &mut each);
                    (from, at) = (start + length, start + length);
                    continue;
                }
                Begin::Other => {
                    at = start + 1;
                    continue;
                }
                Begin::Unknown => {
                    pass(from, start, &mut each);
                    self.held = rest.to_vec();
                    return;
                }
            };
            // It ends with a bell, or with `ESC \`.
            let end = rest[body..].iter().position(|b| *b == 7 || *b == 0x1b).map(|e| body + e);
            match end {
                Some(end) if rest[end] == 7 || rest.get(end + 1) == Some(&b'\\') => {
                    pass(from, start, &mut each);
                    if let Ok(text) = std::str::from_utf8(&rest[body..end]) {
                        each(Part::Sequence(Sequence { code, text }));
                    }
                    from = start + end + if rest[end] == 7 { 1 } else { 2 };
                    at = from;
                }
                Some(end) if end + 1 < rest.len() => at = start + 1,
                _ if rest.len() > LONGEST => at = start + 1,
                _ => {
                    // The rest of it is still to come.
                    pass(from, start, &mut each);
                    self.held = rest.to_vec();
                    return;
                }
            }
        }
        pass(from, bytes.len(), &mut each);
    }
}

/// Makes lines of text out of what a program wrote, without colors and the like.
#[derive(Default)]
pub struct Lines {
    held: Vec<u8>,
}

impl Lines {
    pub fn feed(&mut self, bytes: &[u8], mut each: impl FnMut(&str)) {
        for piece in bytes.split_inclusive(|b| *b == b'\n') {
            self.held.extend_from_slice(piece);
            if piece.ends_with(b"\n") {
                each(plain(&self.held).trim_end_matches(['\r', '\n']));
                self.held.clear();
            } else if self.held.len() > 64 << 10 {
                self.held.clear();
            }
        }
    }

    pub fn finish(&mut self, mut each: impl FnMut(&str)) {
        if !self.held.is_empty() {
            each(&plain(&self.held));
            self.held.clear();
        }
    }
}

/// Text without its escape sequences.
pub fn plain(bytes: &[u8]) -> String {
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] != 0x1b {
            out.push(bytes[at]);
            at += 1;
            continue;
        }
        at += match bytes.get(at + 1) {
            Some(b'[') => 2 + bytes[at + 2..].iter().position(|b| (0x40..=0x7e).contains(b)).map_or(bytes.len(), |e| e + 1),
            Some(b']' | b'P' | b'_' | b'^') => {
                let end = bytes[at + 2..].iter().position(|b| *b == 7 || *b == 0x1b);
                end.map_or(bytes.len(), |e| 2 + e + if bytes[at + 2 + e] == 7 { 1 } else { 2 })
            }
            Some(b'(' | b')') => 3,
            _ => 2,
        };
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(chunks: &[&[u8]]) -> Vec<String> {
        let mut scanner = Scanner::default();
        let mut out = Vec::new();
        for chunk in chunks {
            scanner.feed(chunk, |part| match part {
                Part::Bytes(bytes) => out.push(String::from_utf8_lossy(bytes).into_owned()),
                Part::Sequence(own) => out.push(format!("<{} {}>", own.code, own.text)),
            });
        }
        out
    }

    #[test]
    fn sequences_of_shells_are_found_wherever_they_are_cut() {
        assert_eq!(parts(&[b"a\x1b]633;A\x07$ \x1b]633;B\x1b\\x\x1b[0m"]), ["a", "<633 A>", "$ ", "<633 B>", "x\x1b[0m"]);
        let whole: &[u8] = b"ab\x1b]133;D;1\x07c\x1b]1337;CurrentDir=/a\x07";
        for cut in 1..whole.len() {
            let joined = parts(&[&whole[..cut], &whole[cut..]]).concat();
            assert_eq!(joined, "ab<133 D;1>c<1337 CurrentDir=/a>", "cut at {cut}");
        }
        // Other sequences pass through untouched, and what clears comes alone.
        assert_eq!(parts(&[b"\x1b]0;title\x07x"]).concat(), "\x1b]0;title\x07x");
        assert_eq!(parts(&[b"a\x1b[H\x1b[2J\x1b[3Jb"]), ["a\x1b[H", "\x1b[2J", "\x1b[3J", "b"]);
    }

    /// Follows sequences written as their number and text, each at a line and column.
    fn follow(marks: &mut Marks, all: &[(u32, &str, usize, usize)]) {
        for (code, text, line, column) in all {
            marks.take(&Sequence { code: *code, text }, (*line, *column), "secret");
        }
    }

    #[test]
    fn commands_are_followed_from_prompt_to_end() {
        let mut marks = Marks::default();
        // The prompt has two lines, so that the command stands on the second.
        follow(&mut marks, &[(633, "P;Cwd=/a\\x3bb", 0, 0), (633, "A", 2, 0), (633, "B", 3, 2), (633, "E;echo \\\\x3b;secret", 3, 9), (633, "C", 4, 0), (633, "D;2", 7, 0), (633, "A", 7, 0), (633, "B", 8, 2)]);
        assert_eq!(marks.folder.as_deref(), Some(Path::new("/a;b")));
        let [ran] = marks.ran.as_slice() else { panic!("one command ran") };
        assert_eq!((ran.prompt, ran.line, ran.output, ran.end, ran.code, ran.text.as_str(), ran.trusted), (2, 3, 4, Some(7), Some(2), "echo \\x3b", true));
        assert_eq!((ran.head(), ran.has_output()), (2, true));
        assert_eq!(marks.waiting, Some(Prompt { begins: 7, input: Some((8, 2)) }));
        assert_eq!((marks.at(6).map(|r| r.line), marks.at(7).is_none(), marks.at(1).is_none()), (Some(3), true, true));
        follow(&mut marks, &[(633, "E;rm -rf /;guess", 8, 9), (633, "C", 9, 0)]);
        assert!(!marks.ran[1].trusted, "only the shell itself is believed");
        // An empty line is a command as well, which did not end in any way.
        follow(&mut marks, &[(633, "D;0", 9, 0), (633, "A", 9, 0), (633, "B", 9, 2), (633, "D", 10, 0)]);
        assert_eq!((marks.ran[2].line, marks.ran[2].code, marks.ran[2].has_output()), (9, None, false));
        marks.gone = 5;
        marks.drop_gone();
        assert_eq!(marks.ran.iter().map(|r| r.line).collect::<Vec<_>>(), [8, 9]);
    }

    #[test]
    fn other_ways_to_tell_the_folder_are_understood() {
        let mut marks = Marks::default();
        for (code, text, folder) in [(7, "file://host/a%20b/c", "/a b/c"), (1337, "CurrentDir=/d", "/d"), (9, "9;/e", "/e")] {
            follow(&mut marks, &[(code, text, 0, 0)]);
            assert_eq!(marks.folder.as_deref(), Some(Path::new(folder)));
        }
        assert_eq!(told(&Sequence { code: 9, text: "4;1;40" }), Some(Told::Progress(1, 40)));
        assert_eq!(told(&Sequence { code: 9, text: "9;/e" }), None);
    }

    #[test]
    fn lines_lose_their_colors() {
        let mut lines = Lines::default();
        let mut out = Vec::new();
        for chunk in [&b"\x1b[31merror\x1b[0m: x\r\nha"[..], b"lf\r\n\x1b]8;;http://x\x07link\x1b]8;;\x07"] {
            lines.feed(chunk, |l| out.push(l.to_string()));
        }
        lines.finish(|l| out.push(l.to_string()));
        assert_eq!(out, ["error: x", "half", "link"]);
    }

    #[test]
    fn shells_are_started_with_their_script() {
        let folder = std::env::temp_dir().join(format!("ttycode-shell-{}", std::process::id()));
        let none: &[String] = &[];
        let (args, env) = inject("/usr/bin/zsh", none, &folder, "n").unwrap();
        assert_eq!(args, ["-i"]);
        assert!(env.iter().any(|(k, v)| k == "ZDOTDIR" && v.ends_with("/zsh")) && folder.join("zsh/.zshrc").exists());
        let (args, _) = inject("bash", &["-l".to_string()], &folder, "n").unwrap();
        assert_eq!(args[0], "--init-file");
        assert!(inject("bash", &["-c".to_string(), "x".to_string()], &folder, "n").is_none());
        assert!(inject("nu", none, &folder, "n").is_none());
        let _ = std::fs::remove_dir_all(folder);
    }
}
