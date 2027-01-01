//! Language servers that nobody installed: offers to fetch them with npm, into a folder of ttycode's
//! own. The original brings them along; here they are only there for those who want them.

use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;

use serde_json::{Value, json};

use super::App;
use super::quick::{Action, Item};
use crate::editor::DocumentId;

/// Something that can be fetched.
struct Offer {
    /// The name of its folder, and of the answer when nobody wants it.
    name: &'static str,
    languages: &'static [&'static str],
    /// Packages of the npm registry with the versions that are known to work.
    packages: &'static [&'static str],
    /// What it is for, and what speaks for it.
    title: &'static str,
    detail: &'static str,
    /// It is offered without being asked for.
    first: bool,
}

const SCRIPT: &[&str] = &["typescript", "typescriptreact", "javascript", "javascriptreact"];

static OFFERS: &[Offer] = &[
    Offer { name: "typescript", languages: SCRIPT, packages: &["typescript@7"], title: "TypeScript 7", detail: "Fast, and takes little memory", first: true },
    Offer { name: "typescript-6", languages: SCRIPT, packages: &["typescript-language-server@6", "typescript@6"], title: "TypeScript 6", detail: "Can also refactor code and has more fixes, but takes several times the memory", first: false },
    Offer { name: "web", languages: &["html", "css", "scss", "less", "json", "jsonc"], packages: &["vscode-langservers-extracted@4"], title: "the servers of VS Code for HTML, CSS and JSON", detail: "They know more than what is built in, and take 50 MB of memory each", first: true },
];

/// Where they are put. Each has a folder of its own there, so that versions can differ.
fn folder() -> PathBuf {
    crate::paths::data_dir().join("servers")
}

/// The folders with the programs of all that was fetched.
pub fn programs() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder()).into_iter().flatten().flatten().map(|e| e.path().join("node_modules/.bin")).filter(|p| p.is_dir()).collect();
    found.sort_unstable_by_key(|p| std::cmp::Reverse(p.clone()));
    found
}

const DECLINED: &str = "serversDeclined";

impl App {
    /// Asks whether to fetch a server for a language that has none: once, and only when there is
    /// something to fetch it with.
    pub fn offer_server(&mut self, language: &str) {
        let Some(offer) = OFFERS.iter().find(|o| o.first && o.languages.contains(&language)) else { return };
        let declined = self.store.get(DECLINED).as_array().is_some_and(|all| all.iter().any(|n| n == offer.name));
        if declined || self.files.is_remote() || !self.services.offered.insert(offer.name) || self.find_program("npm").is_none() {
            return;
        }
        let language = self.languages.name(language);
        let install: Action = Rc::new(move |app: &mut App| app.fetch_server(offer.name));
        let never: Action = Rc::new(move |app: &mut App| {
            let mut all = app.store.get(DECLINED).as_array().cloned().unwrap_or_default();
            all.push(json!(offer.name));
            app.store.set(DECLINED, Value::Array(all));
        });
        let text = format!("There is no language server for {language}. Do you want to install one from npm: '{}'?", offer.packages.join("' and '"));
        self.notify("info", &text, vec![("Install", install), ("Don't Ask Again", never)]);
    }

    /// What can be fetched for a language, to choose from.
    pub fn server_offers(&mut self, language: &str) -> Vec<Item> {
        if self.files.is_remote() || self.find_program("npm").is_none() {
            return Vec::new();
        }
        let here = |offer: &&Offer| folder().join(offer.name).join("node_modules").is_dir();
        OFFERS
            .iter()
            .filter(|o| o.languages.contains(&language) && !here(o))
            .map(|o| Item::new(format!("Install {}", o.title), |app: &mut App| app.fetch_server(o.name)).describe(o.packages.join(" ")).detail(o.detail).icon("cloud-download"))
            .collect()
    }

    fn fetch_server(&mut self, name: &str) {
        const CHANNEL: &str = "Language Servers";
        let Some(offer) = OFFERS.iter().find(|o| o.name == name) else { return };
        let Some(npm) = self.find_program("npm") else { return };
        let target = folder().join(offer.name);
        let what = offer.packages.join(" ");
        self.output.append(CHANNEL, &format!("[info] npm install {what} in {}", target.display()));
        let notice = self.notify("info", &format!("Installing {what}..."), Vec::new());
        self.set_progress(notice, Some(None));
        let work = move || -> Result<String, String> {
            std::fs::create_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()))?;
            let mut command = Command::new(&npm);
            // Nothing that comes along gets to run a script of its own.
            command.args(["install", "--ignore-scripts", "--no-audit", "--no-fund", "--loglevel", "error", "--prefix"]).arg(&target).args(offer.packages);
            // Node is where npm is, more often than not.
            let beside = std::path::Path::new(&npm).parent().map(PathBuf::from).unwrap_or_default();
            let path = std::env::join_paths(std::env::var_os("PATH").iter().flat_map(std::env::split_paths).chain([beside])).unwrap_or_default();
            let out = command.env("PATH", path).current_dir(&target).stdin(std::process::Stdio::null()).output().map_err(|e| e.to_string())?;
            let said = [out.stdout, out.stderr].map(|b| String::from_utf8_lossy(&b).trim().to_string()).join("\n").trim().to_string();
            if out.status.success() {
                return Ok(said);
            }
            // What is there by half is no use to anyone.
            let _ = std::fs::remove_dir_all(target.join("node_modules"));
            Err(said)
        };
        self.spawn(work, move |app, result| {
            app.dismiss(notice);
            match result {
                Ok(said) => {
                    app.output.append(CHANNEL, &said);
                    app.services.forget_programs();
                    let waiting: Vec<DocumentId> = app.documents.keys().copied().collect();
                    waiting.into_iter().for_each(|id| app.serve_better(id));
                }
                Err(said) => {
                    app.output.append(CHANNEL, &format!("[error] {said}"));
                    let show: Action = Rc::new(|app: &mut App| app.show_output(CHANNEL));
                    app.notify("error", &format!("Unable to install {}. See the output for more information.", offer.packages.join(" ")), vec![("Go to output", show)]);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_has_one_server_that_is_offered_first() {
        for language in OFFERS.iter().flat_map(|o| o.languages) {
            assert_eq!(OFFERS.iter().filter(|o| o.first && o.languages.contains(language)).count(), 1, "{language}");
        }
    }
}
