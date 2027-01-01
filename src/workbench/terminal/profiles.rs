//! What terminals are started with: the shells there are and what the settings say of them, their
//! variables, and the folder they begin in.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use super::{Launch, Spot, Terminal};
use crate::workbench::quick::Item;
use crate::workbench::App;

const PLATFORM: &str = if cfg!(target_os = "macos") { "osx" } else { "linux" };

/// A shell with the way to start it.
#[derive(Debug, Clone, Default)]
pub struct Profile {
    pub name: String,
    pub path: String,
    pub args: Vec<String>,
    /// Variables to set, and those to take away.
    pub env: Vec<(String, Option<String>)>,
    pub sign: Option<&'static str>,
    pub tint: Option<String>,
}

pub fn in_path(program: &str) -> bool {
    if program.contains('/') {
        return Path::new(program).exists();
    }
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

/// The icon with a name, if there is one.
pub fn sign(name: &str) -> Option<&'static str> {
    crate::gfx::icons::names().find(|n| *n == name)
}

fn environment(value: &Value) -> Vec<(String, Option<String>)> {
    value.as_object().into_iter().flatten().map(|(name, value)| (name.clone(), value.as_str().map(str::to_string))).collect()
}

impl App {
    /// A shell of the settings, if it can be found.
    fn profile_of(&self, name: &str, value: &Value) -> Option<Profile> {
        let path = match &value["path"] {
            Value::String(one) => Some(one.clone()).filter(|p| in_path(&self.fill_terminal(p, None))),
            Value::Array(all) => all.iter().filter_map(Value::as_str).find(|p| in_path(p)).map(str::to_string),
            _ => None,
        }?;
        let args = match &value["args"] {
            Value::String(one) => one.split_whitespace().map(str::to_string).collect(),
            other => other.as_array().into_iter().flatten().filter_map(|a| a.as_str().map(str::to_string)).collect(),
        };
        let icon = value["icon"].as_str().or(value["icon"]["id"].as_str());
        Some(Profile { name: name.to_string(), path, args, env: environment(&value["env"]), sign: icon.and_then(sign), tint: value["color"].as_str().map(str::to_string) })
    }

    /// The shells the settings know, in the order they stand there.
    pub fn profiles(&self) -> Vec<Profile> {
        // What the user says of one is laid over what is known of it.
        let key = format!("terminal.integrated.profiles.{PLATFORM}");
        let mut all = self.config.default_value(&key).as_object().cloned().unwrap_or_default();
        for own in [self.config.user_value(&key), self.config.workspace_value(&key)].into_iter().flatten() {
            for (name, value) in own.as_object().into_iter().flatten() {
                all.insert(name.clone(), value.clone());
            }
        }
        all.iter().filter(|(_, value)| !value.is_null()).filter_map(|(name, value)| self.profile_of(name, value)).collect()
    }

    /// Those of the system besides, by the names of their files.
    fn detected_profiles(&self, known: &[Profile]) -> Vec<Profile> {
        let text = std::fs::read_to_string("/etc/shells").unwrap_or_default();
        let mut out: Vec<Profile> = Vec::new();
        for path in text.lines().map(str::trim).filter(|l| l.starts_with('/') && Path::new(l).exists()) {
            let base = path.rsplit('/').next().unwrap_or(path);
            let same = known.iter().chain(&out).filter(|p| p.name == base || p.name.strip_prefix(base).is_some_and(|r| r.starts_with(" ("))).count();
            if known.iter().chain(&out).any(|p| p.path == path) {
                continue;
            }
            let name = if same == 0 { base.to_string() } else { format!("{base} ({})", same + 1) };
            out.push(Profile { name, path: path.to_string(), ..Profile::default() });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    /// The shell of new terminals: that of the settings, or the user's.
    pub fn default_profile(&self) -> Profile {
        let named = self.config.str(&format!("terminal.integrated.defaultProfile.{PLATFORM}")).to_string();
        let profiles = self.profiles();
        if let Some(profile) = profiles.iter().find(|p| p.name == named).cloned().or_else(|| self.detected_profiles(&profiles).into_iter().find(|p| p.name == named)) {
            return profile;
        }
        let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
        let name = shell.rsplit('/').next().unwrap_or(&shell).to_string();
        // What the settings say of a shell of that name holds for it as well.
        match profiles.into_iter().find(|p| p.name == name && (p.path == name || p.path == shell)) {
            Some(profile) => Profile { path: shell, ..profile },
            None => Profile { name, path: shell, ..Profile::default() },
        }
    }

    /// The shell for commands that are run for the user.
    pub fn shell(&self) -> (String, Vec<String>) {
        let own = self.config.get(&format!("terminal.integrated.automationProfile.{PLATFORM}"));
        let profile = self.profile_of("", own).unwrap_or_else(|| self.default_profile());
        (profile.path, profile.args)
    }

    /// Fills in what `${...}` stands for in a setting.
    pub(super) fn fill_terminal(&self, text: &str, root: Option<&Path>) -> String {
        let folder = root.map_or_else(|| self.root(), Path::to_path_buf);
        crate::workbench::tasks::fill(text, &|name| self.variable(name, &folder, &[]).or_else(|| (!name.starts_with("input:") && !name.starts_with("command:")).then(String::new)))
    }

    /// Sets the variables programs in terminals look at.
    pub(super) fn terminal_environment(&self, command: &mut Command, root: Option<&Path>) {
        for name in ["KITTY_WINDOW_ID", "KITTY_PID", "KITTY_PUBLIC_KEY", "WINDOWID", "TMUX", "TMUX_PANE", "GHOSTTY_RESOURCES_DIR", "GHOSTTY_BIN_DIR", "GHOSTTY_SHELL_INTEGRATION_NO_SUDO", "WEZTERM_PANE", "ALACRITTY_WINDOW_ID", "VTE_VERSION", "TERMINFO"] {
            command.env_remove(name);
        }
        command.env("TERM", "xterm-256color").env("COLORTERM", "truecolor").env("TERM_PROGRAM", "vscode").env("TERM_PROGRAM_VERSION", crate::cli::VSCODE_VERSION);
        // Without a language that knows more than ASCII, programs show question marks.
        let detects = self.config.str("terminal.integrated.detectLocale");
        let utf8 = std::env::var("LANG").is_ok_and(|l| ["UTF-8", "utf8", "euc"].iter().any(|e| l.contains(e)));
        if detects == "on" || detects != "off" && !utf8 {
            command.env("LANG", "en_US.UTF-8");
        }
        if let Some(ipc) = &self.ipc {
            // `ttycode` in this terminal opens files in this window.
            command.env("TTYCODE_IPC", ipc);
        }
        for (name, value) in environment(self.config.get(&format!("terminal.integrated.env.{PLATFORM}"))) {
            match value {
                Some(value) => command.env(name, self.fill_terminal(&value, root)),
                None => command.env_remove(name),
            };
        }
    }

    /// Where a new terminal begins.
    pub(super) fn start_folder(&self, root: Option<&Path>) -> PathBuf {
        let set = self.config.str("terminal.integrated.cwd");
        let base = root.map_or_else(crate::paths::home, Path::to_path_buf);
        if set.is_empty() {
            return base;
        }
        let path = self.fill_terminal(set, root);
        let path = path.strip_prefix("~/").map(|rest| crate::paths::home().join(rest)).unwrap_or_else(|| PathBuf::from(path));
        crate::paths::absolute(&path, &base)
    }

    /// Opens a terminal with a shell, beside the active one or by itself.
    pub fn new_shell(&mut self, profile: &Profile, beside: bool) {
        let folder = self.terminals.active().filter(|_| beside).and_then(Terminal::folder);
        let spot = self.terminals.shown.filter(|_| beside).map_or(Spot::Panel, Spot::Beside);
        self.new_terminal(Launch { program: Some((profile.path.clone(), profile.args.clone())), folder, shell: true, sign: profile.sign, tint: profile.tint.clone(), env: profile.env.iter().filter_map(|(k, v)| Some((k.clone(), v.clone()?))).collect(), ..Launch::default() }, spot);
        self.show_terminal(true);
    }

    fn profile_items(&self, with_detected: bool, act: impl Fn(&mut App, &Profile) + Clone + 'static) -> Vec<Item> {
        let mut known = self.profiles();
        known.sort_by(|a, b| a.name.cmp(&b.name));
        let detected = if with_detected { self.detected_profiles(&known) } else { Vec::new() };
        let mut items = Vec::new();
        for (heading, profiles) in [("profiles", known), ("detected", detected)] {
            for (at, profile) in profiles.into_iter().enumerate() {
                let more = std::iter::once(profile.path.as_str()).chain(profile.args.iter().map(String::as_str)).collect::<Vec<_>>().join(" ");
                let icon = profile.sign.unwrap_or("terminal");
                let (act, own) = (act.clone(), profile.clone());
                let item = Item::new(profile.name.clone(), move |app: &mut App| act(app, &own)).describe(more).icon(icon);
                let configure = profile.clone();
                let item = item.button("gear", "Configure Terminal Profile", move |app: &mut App| app.configure_profile(&configure));
                items.push(if at == 0 { item.heading(heading) } else { item });
            }
        }
        items
    }

    /// Asks which shell new terminals are to have.
    pub(super) fn pick_default_profile(&mut self) {
        let items = self.profile_items(true, |app, profile| {
            let known = app.profiles().iter().any(|p| p.name == profile.name);
            if !known {
                app.add_profile(&profile.name, &profile.path);
            }
            app.write_setting(&format!("terminal.integrated.defaultProfile.{PLATFORM}"), serde_json::json!(profile.name));
        });
        self.pick("Select your default terminal profile", items);
    }

    /// Asks which shell a new terminal is to have.
    pub(super) fn pick_profile(&mut self) {
        let items = self.profile_items(false, |app, profile| app.new_shell(profile, false));
        self.pick("Select the terminal profile to create", items);
    }

    fn add_profile(&mut self, name: &str, path: &str) {
        let key = format!("terminal.integrated.profiles.{PLATFORM}");
        let mut own = self.config.user_value(&key).and_then(Value::as_object).cloned().unwrap_or_default();
        own.insert(name.to_string(), serde_json::json!({ "path": path }));
        self.write_setting(&key, Value::Object(own));
    }

    /// Copies a shell under a name of its own into the settings.
    fn configure_profile(&mut self, profile: &Profile) {
        let path = profile.path.clone();
        let taken: Vec<String> = self.profiles().into_iter().map(|p| p.name).collect();
        let check = move |_: &App, name: &str| taken.iter().any(|t| t == name).then(|| "A terminal profile already exists with that name".to_string());
        self.prompt("Enter terminal profile name", &profile.name, check, move |app, name| app.add_profile(name, &path));
    }

    /// Opens a new terminal, asking for the folder when several are open.
    pub(super) fn new_terminal_somewhere(&mut self, ask: bool) {
        if !ask || self.folders.len() < 2 {
            self.new_terminal(Launch::default(), Spot::Panel);
            return self.show_terminal(true);
        }
        let items = self.folders.iter().cloned().map(|folder| {
            let place = folder.parent().map(crate::paths::tildify).unwrap_or_default();
            Item::new(crate::workbench::editors::file_name(&folder), move |app: &mut App| {
                app.new_terminal(Launch { folder: Some(folder.clone()), ..Launch::default() }, Spot::Panel);
                app.show_terminal(true);
            })
            .describe(place)
            .icon("folder")
        });
        let items = items.collect();
        self.pick("Select current working directory for new terminal", items);
    }
}
