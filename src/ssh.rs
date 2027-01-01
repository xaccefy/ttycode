//! What is given to `--ssh`: `user@host`, `host:port`, words as they would follow `ssh`, or the
//! name of an alias of the shell that runs `ssh`. Also gets a lost connection back.

use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use crate::files::{Files, Host};
use crate::workbench::App;

/// Where to, and with which options of `ssh`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub destination: String,
    pub options: Vec<String>,
    /// What the alias stands for, if it was one.
    pub alias: Option<String>,
}

/// Options that are followed by a value.
const WITH_VALUE: &str = "BbcDEeFIiJLlmOopPRSWw";

fn takes_value(option: &str) -> bool {
    option.len() == 2 && WITH_VALUE.contains(&option[1..])
}

/// `user@host:port` in its parts.
fn place(text: &str) -> Option<(String, Option<String>)> {
    let plain = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    let (user, rest) = match text.split_once('@') {
        Some((user, rest)) if plain(user) => (Some(user), rest),
        Some(_) => return None,
        None => (None, text),
    };
    let (host, port) = match rest.split_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => (host, Some(port.to_string())),
        Some(_) => return None,
        None => (rest, None),
    };
    plain(host).then(|| (user.map_or_else(|| host.to_string(), |u| format!("{u}@{host}")), port))
}

fn port(port: Option<String>) -> Vec<String> {
    port.map(|p| vec!["-p".into(), p]).unwrap_or_default()
}

fn read(words: &[&str], target: &str) -> Result<Target, String> {
    let words = if words.first() == Some(&"ssh") { &words[1..] } else { words };
    let mut options = Vec::new();
    let mut found: Option<&str> = None;
    let mut at = 0;
    while at < words.len() {
        let word = words[at];
        at += 1;
        if word.starts_with('-') {
            options.push(word.to_string());
            if takes_value(word) && at < words.len() {
                options.push(words[at].to_string());
                at += 1;
            }
            continue;
        }
        if let Some(found) = found {
            return Err(format!("invalid ssh target {target} (both {found} and {word} look like destinations)"));
        }
        found = Some(word);
    }
    let found = found.ok_or_else(|| format!("invalid ssh target {target} (no destination)"))?;
    let (destination, number) = place(found).ok_or_else(|| wrong(found))?;
    options.extend(port(number));
    Ok(Target { destination, options, alias: None })
}

fn wrong(target: &str) -> String {
    format!("invalid ssh target {target} (user@host, host, user@host:port, or a shell alias for ssh)")
}

/// Reads what an alias says: `alias far='ssh -p 2200 me@far'`.
fn read_alias(line: &str) -> Option<Target> {
    let value = line.split_once('=')?.1.trim();
    let quoted = |mark: char| value.strip_prefix(mark).and_then(|v| v.strip_suffix(mark));
    let value = quoted('\'').map(|v| v.replace("'\\''", "'")).or_else(|| quoted('"').map(str::to_string)).unwrap_or_else(|| value.replace("\\ ", " "));
    let mut words = value.split_whitespace();
    if words.next()?.rsplit('/').next() != Some("ssh") {
        return None;
    }
    let words: Vec<&str> = words.collect();
    // Whatever follows the destination would be a command, for which there is no use here.
    let mut at = 0;
    let mut options = Vec::new();
    while at < words.len() {
        if !words[at].starts_with('-') {
            return Some(Target { destination: words[at].to_string(), options, alias: Some(words.join(" ")) });
        }
        options.push(words[at].to_string());
        if takes_value(words[at]) && at + 1 < words.len() {
            at += 1;
            options.push(words[at].to_string());
        }
        at += 1;
    }
    None
}

/// Asks the shell of the user, which reads its configuration first, for an alias.
fn alias(name: &str) -> Option<Target> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) {
        return None;
    }
    let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
    let mut child = Command::new(shell).args(["-ic", &format!("alias {name}")]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    // Some configurations wait for something that never comes.
    let end = Instant::now() + Duration::from_secs(5);
    while child.try_wait().ok()?.is_none() {
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let output = child.wait_with_output().ok().filter(|o| o.status.success())?;
    read_alias(String::from_utf8_lossy(&output.stdout).trim().lines().next_back()?)
}

/// Finds out where `target` is.
pub fn resolve(target: &str) -> Result<Target, String> {
    let words: Vec<&str> = target.split_whitespace().collect();
    match words.as_slice() {
        [one] => {
            if !one.contains(['@', ':'])
                && let Some(found) = alias(one)
            {
                return Ok(found);
            }
            let (destination, number) = place(one).ok_or_else(|| wrong(target))?;
            Ok(Target { destination, options: port(number), alias: None })
        }
        _ => read(&words, target),
    }
}

/// Seconds between attempts to connect again; the last goes on for ever.
const PAUSES: [u64; 5] = [1, 5, 10, 20, 30];

/// Tries until there is a connection. What fails for a reason that stays is given up, with the
/// reason. Each `now` cuts a pause short.
fn reconnect(host: &Host, ask: &[(&'static str, String)], now: &Receiver<()>) -> Result<(), String> {
    for attempt in 0.. {
        let _ = std::fs::remove_file(&host.socket);
        let said = host.socket.with_extension("said");
        // Not through a pipe: the connection stays in the background and would keep it open.
        let file = std::fs::File::create(&said).map_err(|e| e.to_string())?;
        let status = host.connect().envs(ask.iter().map(|(n, v)| (n, v))).stdin(Stdio::null()).stdout(Stdio::null()).stderr(file).status();
        let text = std::fs::read_to_string(&said).unwrap_or_default();
        let _ = std::fs::remove_file(&said);
        if status.map_err(|e| e.to_string())?.success() {
            return Ok(());
        }
        if ["Permission denied", "verification failed", "Too many authentication failures"].iter().any(|w| text.contains(w)) {
            return Err(text.trim().lines().next_back().unwrap_or_default().to_string());
        }
        let _ = now.recv_timeout(Duration::from_secs(PAUSES[attempt.min(PAUSES.len() - 1)]));
    }
    Ok(())
}

impl App {
    /// Finds out when the connection to the other machine is lost.
    pub fn hold_connection(&mut self) {
        let Files::Remote(host) = &self.files else { return };
        let host = host.clone();
        self.spawn(
            {
                let host = host.clone();
                move || host.hold()
            },
            move |app, ()| app.connection_lost(host),
        );
    }

    fn connection_lost(&mut self, host: Arc<Host>) {
        if self.quit.is_some() {
            return;
        }
        host.lost.store(true, Ordering::Relaxed);
        let own = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
        let socket = self.ipc.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
        // Questions about passwords come back to this window.
        let ask = vec![("SSH_ASKPASS", own), ("SSH_ASKPASS_REQUIRE", "force".into()), ("TTYCODE_ASKPASS", "1".into()), ("TTYCODE_IPC", socket)];
        let (hurry, now) = channel();
        let id = self.notify("warning", "Disconnected. Attempting to reconnect...", vec![("Reconnect Now", Rc::new(move |_: &mut App| _ = hurry.send(())))]);
        self.spawn(
            {
                let host = host.clone();
                move || reconnect(&host, &ask, &now)
            },
            move |app, done| {
                app.dismiss(id);
                if let Err(error) = done {
                    let again = move |app: &mut App| app.connection_lost(host.clone());
                    app.notify("error", &format!("Cannot reconnect. {error}"), vec![("Reconnect Now", Rc::new(again))]);
                    return;
                }
                host.lost.store(false, Ordering::Relaxed);
                app.hold_connection();
                app.index = Default::default();
                app.refresh_explorer();
                app.refresh_git();
                app.look_for_changes();
                app.restart_servers();
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(destination: &str, options: &[&str]) -> Target {
        Target { destination: destination.into(), options: options.iter().map(|o| o.to_string()).collect(), alias: None }
    }

    #[test]
    fn destinations_are_read_as_ssh_reads_them() {
        assert_eq!(resolve("me@far"), Ok(target("me@far", &[])));
        assert_eq!(resolve("me@far:2200"), Ok(target("me@far", &["-p", "2200"])));
        assert_eq!(resolve("-p 2200 -i key me@far -A"), Ok(target("me@far", &["-p", "2200", "-i", "key", "-A"])));
        assert_eq!(resolve("ssh me@far:22 -v"), Ok(target("me@far", &["-v", "-p", "22"])));
        assert!(resolve("me@far you@near").unwrap_err().contains("both me@far and you@near look like destinations"));
        assert!(resolve("-p 22").unwrap_err().ends_with("(no destination)"));
        assert_eq!(resolve("a;b@c").unwrap_err(), "invalid ssh target a;b@c (user@host, host, user@host:port, or a shell alias for ssh)");
    }

    #[test]
    fn aliases_are_looked_into() {
        let far = |line: &str| read_alias(line).map(|t| (t.destination, t.options, t.alias.unwrap()));
        let expected = Some(("me@far".to_string(), vec!["-p".to_string(), "2200".to_string()], "-p 2200 me@far".to_string()));
        assert_eq!(far("alias far='ssh -p 2200 me@far'"), expected);
        assert_eq!(far("far='/usr/bin/ssh -p 2200 me@far'"), expected);
        assert_eq!(far("alias ll='ls -l'"), None);
        assert_eq!(far("nothing"), None);
    }
}
