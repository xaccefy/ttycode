//! Opening another pane of the terminal, for `--split`. Every terminal is asked in its own way, by
//! its own program, as the original does it.

use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;

/// Said when nothing is known of the terminal.
pub const UNRECOGNIZED: &str = "unrecognized terminal";

const KITTY_SETUP: &str = "kitty has remote control switched off, which is required for this feature\nAdd these two lines to kitty.conf (usually ~/.config/kitty/kitty.conf), then fully quit and reopen kitty:\n  allow_remote_control socket-only\n  listen_on unix:/tmp/kitty";

/// Runs a program and returns what it wrote.
type Run<'a> = &'a mut dyn FnMut(&str, &[String]) -> Result<String, String>;

fn run(program: &str, args: &[String]) -> Result<String, String> {
    let output = Command::new(program).args(args).stdin(Stdio::null()).output().map_err(|e| format!("could not run {program}: {e}"))?;
    if output.status.success() { Ok(String::from_utf8_lossy(&output.stdout).into_owned()) } else { Err(String::from_utf8_lossy(&output.stderr).trim().to_string()) }
}

/// A terminal that can open panes, with what names the one this runs in.
#[derive(Debug, Clone, PartialEq)]
enum Terminal {
    Herdr(String),
    Tmux(String),
    Tty7(String),
    Rex(String),
    Tern(String),
    WezTerm,
    Kitty,
    Cmux(String),
    Supacode(String),
    /// One that cannot, by its name.
    Other(&'static str),
}

/// Terminals run inside each other: the innermost comes first.
fn detect(env: &dyn Fn(&str) -> Option<String>) -> Option<Terminal> {
    let program = env("TERM_PROGRAM").unwrap_or_default();
    let term = env("TERM").unwrap_or_default();
    if let Some(pane) = env("HERDR_PANE_ID") {
        Some(Terminal::Herdr(pane))
    } else if env("TMUX").is_some() {
        Some(Terminal::Tmux(env("TMUX_PANE").unwrap_or_default()))
    } else if env("TTY7_PANE").is_some() || program == "tty7" {
        Some(Terminal::Tty7(env("TTY7_PANE").unwrap_or_default().trim_start_matches('%').to_string()))
    } else if env("REX_BLOCK").is_some() || program == "rex" {
        Some(Terminal::Rex(env("REX_BLOCK").unwrap_or_default()))
    } else if let Some(pane) = env("TERN_PANE") {
        Some(Terminal::Tern(pane))
    } else if env("WEZTERM_PANE").is_some() || program == "WezTerm" {
        Some(Terminal::WezTerm)
    } else if env("KITTY_WINDOW_ID").is_some() || env("KITTY_PID").is_some() || term.contains("kitty") {
        Some(Terminal::Kitty)
    } else if let Some(surface) = env("CMUX_SURFACE_ID") {
        Some(Terminal::Cmux(surface))
    } else if env("SUPACODE_SURFACE_ID").is_some() || program == "supacode" {
        Some(Terminal::Supacode(env("SUPACODE_SURFACE_ID").unwrap_or_default()))
    } else if env("ITERM_SESSION_ID").is_some() {
        Some(Terminal::Other("iTerm2"))
    } else if term.contains("ghostty") || program == "ghostty" || env("GHOSTTY_RESOURCES_DIR").is_some() {
        Some(Terminal::Other("ghostty"))
    } else if program == "vscode" || env("VSCODE_INJECTION").is_some() {
        Some(Terminal::Other("vscode"))
    } else {
        None
    }
}

fn quoted(command: &[String]) -> String {
    command.iter().map(|w| crate::files::quote(w)).collect::<Vec<_>>().join(" ")
}

fn list(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| w.to_string()).collect()
}

/// The name of the new pane, out of an answer in JSON.
fn named(answer: &str, path: &str) -> Result<String, String> {
    let value: Value = serde_json::from_str(answer).unwrap_or_default();
    match value.pointer(path) {
        Some(Value::String(name)) => Ok(name.clone()),
        Some(Value::Number(number)) => Ok(number.to_string()),
        _ => Err("a pane was opened, but not said which one it is".into()),
    }
}

/// Has the terminal open the pane. `run` is how its program is called.
fn split(terminal: &Terminal, direction: &str, size: Option<f32>, command: &[String], env: &dyn Fn(&str) -> Option<String>, run: Run<'_>) -> Result<(), String> {
    let sideways = matches!(direction, "left" | "right");
    let before = matches!(direction, "left" | "up");
    let percent = size.map(|s| (s * 100.0).round() as u32);
    match terminal {
        Terminal::Tmux(pane) => {
            let mut args = list(&["split-window", if sideways { "-h" } else { "-v" }]);
            if before {
                args.push("-b".into());
            }
            if let Some(percent) = percent {
                args.extend(["-l".into(), format!("{percent}%")]);
            }
            args.extend(["-t".into(), pane.clone(), quoted(command)]);
            run("tmux", &args)?;
        }
        Terminal::Tern(pane) => {
            if before {
                return Err("tern only splits right and down".into());
            }
            let mut args = list(&["split", pane, direction, "--"]);
            args.extend(command.iter().cloned());
            run(&env("TERN_EXE").unwrap_or_else(|| "tern".into()), &args)?;
        }
        Terminal::WezTerm => {
            let side = match direction {
                "left" => "--left",
                "right" => "--right",
                "up" => "--top",
                _ => "--bottom",
            };
            let mut args = list(&["cli", "split-pane", side]);
            if let Some(percent) = percent {
                args.extend(["--percent".into(), percent.to_string()]);
            }
            args.push("--".into());
            args.extend(command.iter().cloned());
            run("wezterm", &args)?;
        }
        Terminal::Kitty => split_kitty(direction, percent, command, env, run)?,
        Terminal::Herdr(pane) => {
            let program = env("HERDR_BIN_PATH").unwrap_or_else(|| "herdr".into());
            let mut args = list(&["pane", "split", "--pane", pane, "--direction", if sideways { "right" } else { "down" }, "--focus"]);
            if let Some(size) = size {
                args.extend(["--ratio".into(), size.to_string()]);
            }
            args.extend(list(&["--right-click", "pane"]));
            let new = named(&run(&program, &args)?, "/result/pane/pane_id")?;
            if before {
                run(&program, &list(&["pane", "swap", "--pane", &new, "--direction", direction]))?;
            }
            run(&program, &list(&["pane", "run", &new, &quoted(command)]))?;
        }
        Terminal::Tty7(pane) => {
            if before {
                return Err("tty7 only splits right and down".into());
            }
            let mut args = list(&["split", &format!("%{pane}"), if sideways { "--horizontal" } else { "--vertical" }]);
            if let Some(size) = size {
                args.extend(["--ratio".into(), (1.0 - size).to_string()]);
            }
            args.push("--json".into());
            let new = named(&run("tty7", &args)?, "/pane")?;
            run("tty7", &list(&["send", &format!("%{new}"), &quoted(command), "--enter"]))?;
        }
        Terminal::Rex(block) => {
            let program = env("REX_BIN_DIR").map_or_else(|| "rex".into(), |dir| Path::new(&dir).join("rex").display().to_string());
            let side = match direction {
                "down" => "below",
                "up" => "above",
                side => side,
            };
            let mut args = list(&["split", "--block", block, "--split", side, "--"]);
            args.extend(command.iter().cloned());
            let new = run(&program, &args)?.trim().to_string();
            if let (Some(size), Some(session)) = (size.filter(|_| !new.is_empty()), env("REX_SESSION")) {
                let (first, second) = if before { (&new, block) } else { (block, &new) };
                let place = serde_json::json!({
                    "session_id": session,
                    "direction": if sideways { "horizontal" } else { "vertical" },
                    "before_block_id": first,
                    "after_block_id": second,
                    "ratio": if before { size } else { 1.0 - size },
                });
                run(&program, &list(&["api", "call", "session.resize_pane", &place.to_string()]))?;
            }
        }
        Terminal::Cmux(surface) => {
            let program = env("CMUX_BUNDLED_CLI_PATH").unwrap_or_else(|| "cmux".into());
            let answer = run(&program, &list(&["new-split", direction, "--surface", surface, "--focus", "true", "--json", "--id-format", "both"]))?;
            let new = named(&answer, "/surface_id").or_else(|_| named(&answer, "/surface_ref"))?;
            run(&program, &list(&["send", "--surface", &new, "--", &format!("{}\\n", quoted(command))]))?;
        }
        Terminal::Supacode(surface) => {
            if before {
                return Err("supacode only splits right and down".into());
            }
            run("supacode", &list(&["surface", "split", "--surface", surface, "--direction", if sideways { "horizontal" } else { "vertical" }, "--input", &quoted(command)]))?;
        }
        Terminal::Other(name) => return Err(format!("--split is not supported inside {name} on this platform")),
    }
    Ok(())
}

fn split_kitty(direction: &str, percent: Option<u32>, command: &[String], env: &dyn Fn(&str) -> Option<String>, run: Run<'_>) -> Result<(), String> {
    let to: Vec<String> = env("KITTY_LISTEN_ON").filter(|l| !l.starts_with("fd:")).map(|l| vec!["--to".into(), l]).unwrap_or_default();
    let mut kitten = |args: Vec<String>| {
        let args: Vec<String> = ["@".to_string()].into_iter().chain(to.clone()).chain(args).collect();
        let missing = |error: &str| error.starts_with("could not run");
        // Either of kitty's two programs will do.
        let answer = match run("kitten", &args) {
            Err(error) if missing(&error) => run("kitty", &args),
            other => other,
        };
        answer.map_err(|error| {
            if error.contains("Remote control is disabled") {
                KITTY_SETUP.to_string()
            } else if missing(&error) {
                "kitty's `kitten` command was not found — install kitty, or add kitten to PATH".into()
            } else {
                error
            }
        })
    };
    // Only one of kitty's layouts has splits, and it may be switched off.
    if let Err(error) = kitten(list(&["goto-layout", "splits"]))
        && error == KITTY_SETUP
    {
        return Err(error);
    }
    let mut launch = list(&["launch", if matches!(direction, "left" | "right") { "--location=vsplit" } else { "--location=hsplit" }, "--cwd=current"]);
    if let Some(percent) = percent {
        launch.push(format!("--bias={percent}"));
    }
    launch.push("--".into());
    launch.extend(command.iter().cloned());
    kitten(launch)?;
    if matches!(direction, "left" | "up") {
        kitten(list(&["action", "move_window", direction]))?;
    }
    Ok(())
}

/// Opens a pane that runs `command`.
pub fn open(direction: &str, size: Option<f32>, command: &[String]) -> Result<(), String> {
    let env = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let terminal = detect(&env).ok_or(UNRECOGNIZED)?;
    if !matches!(direction, "right" | "left" | "down" | "up") {
        return Err(format!("--split takes right, left, down or up, not {direction}"));
    }
    split(&terminal, direction, size, command, &env, &mut run)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The calls a terminal gets to hear, with `answer` to each.
    fn ask(direction: &str, size: Option<f32>, answer: &str, pairs: &[(&str, &str)]) -> Result<Vec<String>, String> {
        let env = |name: &str| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string());
        let command = ["ttycode".to_string(), "a b".to_string()];
        let mut calls = Vec::new();
        let mut run = |program: &str, args: &[String]| {
            calls.push(format!("{program} {}", args.join(" ")));
            Ok(answer.to_string())
        };
        split(&detect(&env).ok_or("unknown")?, direction, size, &command, &env, &mut run)?;
        Ok(calls)
    }

    #[test]
    fn every_terminal_is_asked_in_its_own_way() {
        assert_eq!(ask("left", Some(0.3), "", &[("TMUX", "x"), ("TMUX_PANE", "%1")]).unwrap(), ["tmux split-window -h -b -l 30% -t %1 ttycode 'a b'"]);
        assert_eq!(ask("right", None, "", &[("TERN_PANE", "b7"), ("KITTY_WINDOW_ID", "1")]).unwrap(), ["tern split b7 right -- ttycode a b"]);
        assert_eq!(ask("down", Some(0.5), "", &[("WEZTERM_PANE", "1")]).unwrap(), ["wezterm cli split-pane --bottom --percent 50 -- ttycode a b"]);
        assert_eq!(
            ask("up", Some(0.4), "", &[("KITTY_WINDOW_ID", "1")]).unwrap(),
            ["kitten @ goto-layout splits", "kitten @ launch --location=hsplit --cwd=current --bias=40 -- ttycode a b", "kitten @ action move_window up"]
        );
        assert_eq!(
            ask("left", Some(0.5), r#"{"result": {"pane": {"pane_id": "w:2"}}}"#, &[("HERDR_PANE_ID", "w:1"), ("TMUX", "x")]).unwrap(),
            ["herdr pane split --pane w:1 --direction right --focus --ratio 0.5 --right-click pane", "herdr pane swap --pane w:2 --direction left", "herdr pane run w:2 ttycode 'a b'"]
        );
        assert_eq!(ask("down", None, r#"{"pane": 9}"#, &[("TTY7_PANE", "%4")]).unwrap(), ["tty7 split %4 --vertical --json", "tty7 send %9 ttycode 'a b' --enter"]);
        assert_eq!(ask("up", None, "b2\n", &[("REX_BLOCK", "b1"), ("REX_BIN_DIR", "/x")]).unwrap(), ["/x/rex split --block b1 --split above -- ttycode a b"]);
        assert!(ask("right", Some(0.5), "b2\n", &[("REX_BLOCK", "b1"), ("REX_SESSION", "s")]).unwrap()[1].contains("session.resize_pane"));
        assert_eq!(ask("right", None, r#"{"surface_id": "s2"}"#, &[("CMUX_SURFACE_ID", "s1")]).unwrap()[1], "cmux send --surface s2 -- ttycode 'a b'\\n");
    }

    #[test]
    fn those_that_cannot_say_so() {
        assert!(ask("up", None, "", &[("TERN_PANE", "b7")]).unwrap_err().contains("right and down"));
        assert_eq!(ask("right", None, "", &[("TERM", "xterm-ghostty")]).unwrap_err(), "--split is not supported inside ghostty on this platform");
        assert_eq!(ask("right", None, "", &[("TERM", "foot")]).unwrap_err(), "unknown");
        assert!(ask("right", None, "nonsense", &[("HERDR_PANE_ID", "1")]).is_err());
    }
}
