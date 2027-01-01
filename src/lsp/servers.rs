//! The language servers that are known, by the languages they serve. VS Code gets them from
//! extensions; here whichever of them is installed is used, and the settings can name others.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// How a language server is started.
#[derive(Debug, Clone, PartialEq)]
pub struct Server {
    pub name: String,
    pub languages: Vec<String>,
    pub command: Vec<String>,
    /// Files that mark the root of a project.
    pub roots: Vec<String>,
    /// `initializationOptions`.
    pub options: Value,
    /// Settings it gets that the user did not make.
    pub settings: Value,
    /// Runs beside another server for the same language rather than instead of it.
    pub extra: bool,
}

struct Known {
    name: &'static str,
    languages: &'static [&'static str],
    /// Command lines to try, the first one that exists is used.
    commands: &'static [&'static str],
    roots: &'static [&'static str],
    extra: bool,
}

const fn known(name: &'static str, languages: &'static [&'static str], commands: &'static [&'static str], roots: &'static [&'static str]) -> Known {
    Known { name, languages, commands, roots, extra: false }
}

const SCRIPT: &[&str] = &["typescript", "typescriptreact", "javascript", "javascriptreact"];

static KNOWN: &[Known] = &[
    known("rust-analyzer", &["rust"], &["rust-analyzer"], &["Cargo.toml", "rust-project.json"]),
    known("deno", SCRIPT, &["deno lsp"], &["deno.json", "deno.jsonc"]),
    known("typescript", SCRIPT, &["typescript-language-server --stdio", "vtsls --stdio", "tsgo --lsp --stdio", "tsc --lsp --stdio"], &["tsconfig.json", "jsconfig.json", "package.json"]),
    Known { extra: true, ..known("eslint", SCRIPT, &["vscode-eslint-language-server --stdio"], &["eslint.config.js", "eslint.config.mjs", "eslint.config.ts", ".eslintrc", ".eslintrc.js", ".eslintrc.json", ".eslintrc.cjs", ".eslintrc.yml"]) },
    Known { extra: true, ..known("biome", &["typescript", "typescriptreact", "javascript", "javascriptreact", "json", "jsonc", "css"], &["biome lsp-proxy"], &["biome.json", "biome.jsonc"]) },
    Known { extra: true, ..known("tailwindcss", &["html", "css", "typescriptreact", "javascriptreact", "vue", "svelte"], &["tailwindcss-language-server --stdio"], &["tailwind.config.js", "tailwind.config.ts", "tailwind.config.mjs"]) },
    known("python", &["python"], &["basedpyright-langserver --stdio", "pyright-langserver --stdio", "ty server", "pyrefly lsp", "pylsp", "jedi-language-server"], &["pyproject.toml", "pyrightconfig.json", "setup.py", "setup.cfg", "requirements.txt"]),
    Known { extra: true, ..known("ruff", &["python"], &["ruff server"], &["pyproject.toml", "ruff.toml", ".ruff.toml"]) },
    known("gopls", &["go", "go.mod", "go.sum", "go.work"], &["gopls"], &["go.work", "go.mod"]),
    known("clangd", &["c", "cpp", "objective-c", "objective-cpp", "cuda-cpp"], &["clangd --background-index"], &["compile_commands.json", "compile_flags.txt", ".clangd", "CMakeLists.txt", "Makefile"]),
    known("json", &["json", "jsonc"], &["vscode-json-language-server --stdio", "vscode-json-languageserver --stdio"], &[]),
    known("html", &["html", "handlebars", "razor"], &["vscode-html-language-server --stdio", "html-languageserver --stdio"], &[]),
    known("css", &["css", "scss", "less"], &["vscode-css-language-server --stdio", "css-languageserver --stdio"], &[]),
    known("markdown", &["markdown"], &["marksman server", "vscode-markdown-language-server --stdio", "markdown-oxide"], &[".marksman.toml"]),
    known("yaml", &["yaml", "dockercompose"], &["yaml-language-server --stdio"], &[]),
    known("toml", &["toml"], &["taplo lsp stdio", "tombi lsp"], &[]),
    known("bash", &["shellscript"], &["bash-language-server start"], &[]),
    known("fish", &["fish"], &["fish-lsp start"], &[]),
    known("lua", &["lua"], &["lua-language-server", "emmylua_ls"], &[".luarc.json", ".luarc.jsonc", ".emmyrc.json"]),
    known("zig", &["zig"], &["zls"], &["build.zig"]),
    known("java", &["java"], &["jdtls"], &["pom.xml", "build.gradle", "build.gradle.kts", "settings.gradle", "gradlew", "mvnw"]),
    known("kotlin", &["kotlin"], &["kotlin-lsp --stdio", "kotlin-language-server"], &["settings.gradle", "settings.gradle.kts", "build.gradle.kts", "pom.xml"]),
    known("scala", &["scala"], &["metals"], &["build.sbt", "build.sc", "build.mill"]),
    known("csharp", &["csharp"], &["csharp-ls", "OmniSharp -lsp", "omnisharp -lsp"], &["*.sln", "*.slnx", "*.csproj"]),
    known("fsharp", &["fsharp"], &["fsautocomplete"], &["*.sln", "*.fsproj"]),
    known("php", &["php"], &["intelephense --stdio", "phpactor language-server"], &["composer.json"]),
    known("ruby", &["ruby", "erb"], &["ruby-lsp", "solargraph stdio"], &["Gemfile"]),
    known("elixir", &["elixir", "eex", "html-eex"], &["expert --stdio", "elixir-ls", "nextls --stdio"], &["mix.exs"]),
    known("erlang", &["erlang"], &["elp server", "erlang_ls"], &["rebar.config"]),
    known("gleam", &["gleam"], &["gleam lsp"], &["gleam.toml"]),
    known("haskell", &["haskell"], &["haskell-language-server-wrapper --lsp"], &["stack.yaml", "cabal.project", "hie.yaml", "package.yaml", "*.cabal"]),
    known("ocaml", &["ocaml", "ocaml.interface"], &["ocamllsp"], &["dune-project", "*.opam"]),
    known("swift", &["swift"], &["sourcekit-lsp"], &["Package.swift"]),
    known("dart", &["dart"], &["dart language-server --protocol=lsp"], &["pubspec.yaml"]),
    known("julia", &["julia"], &["julia --startup-file=no -e using\u{a0}LanguageServer;runserver()"], &["Project.toml"]),
    known("r", &["r"], &["R --slave -e languageserver::run()"], &["DESCRIPTION"]),
    known("perl", &["perl"], &["perlnavigator --stdio", "pls"], &[]),
    known("clojure", &["clojure"], &["clojure-lsp"], &["deps.edn", "project.clj", "shadow-cljs.edn"]),
    known("nix", &["nix"], &["nixd", "nil"], &["flake.nix"]),
    known("terraform", &["terraform", "terraform-vars", "opentofu"], &["terraform-ls serve", "tofu-ls serve"], &[".terraform"]),
    known("docker", &["dockerfile"], &["docker-langserver --stdio", "docker-language-server start --stdio"], &[]),
    known("vue", &["vue"], &["vue-language-server --stdio"], &["package.json"]),
    known("svelte", &["svelte"], &["svelteserver --stdio"], &["package.json"]),
    known("astro", &["astro"], &["astro-ls --stdio"], &["package.json"]),
    known("graphql", &["graphql"], &["graphql-lsp server -m stream"], &[".graphqlrc", "graphql.config.js"]),
    known("prisma", &["prisma"], &["prisma-language-server --stdio"], &["package.json"]),
    known("proto", &["proto", "proto3"], &["buf lsp serve", "protols"], &["buf.yaml"]),
    known("cmake", &["cmake"], &["neocmakelsp stdio", "cmake-language-server"], &["CMakeLists.txt"]),
    known("latex", &["latex", "tex", "bibtex"], &["texlab"], &[".latexmkrc"]),
    known("typst", &["typst"], &["tinymist"], &["typst.toml"]),
    known("sql", &["sql"], &["sqls", "postgres-language-server lsp-proxy"], &[]),
    known("solidity", &["solidity"], &["nomicfoundation-solidity-language-server --stdio", "solc --lsp"], &["foundry.toml", "hardhat.config.ts", "hardhat.config.js"]),
    known("odin", &["odin"], &["ols"], &["ols.json"]),
    known("nim", &["nim"], &["nimlangserver"], &["*.nimble"]),
    known("glsl", &["glsl"], &["glsl_analyzer"], &[]),
    known("wgsl", &["wgsl"], &["wgsl-analyzer"], &[]),
    known("nu", &["nushell"], &["nu --lsp"], &[]),
    known("powershell", &["powershell"], &["pwsh-lsp"], &[]),
    known("just", &["just"], &["just-lsp"], &[]),
];

/// What some servers need to be told to be as they are in VS Code.
fn defaults(name: &str) -> (Value, Value) {
    match name {
        "deno" => (json!({"enable": true, "lint": true, "unstable": []}), json!({"deno": {"enable": true}})),
        "typescript" => (
            json!({"hostInfo": "ttycode", "preferences": {"includeCompletionsForModuleExports": true, "includeCompletionsWithInsertText": true, "includeCompletionsWithSnippetText": true, "includeAutomaticOptionalChainCompletions": true, "allowIncompleteCompletions": true, "provideRefactorNotApplicableReason": true}}),
            Value::Null,
        ),
        "html" => (json!({"provideFormatter": true, "embeddedLanguages": {"css": true, "javascript": true}, "configurationSection": ["html", "css", "javascript"]}), json!({"html": {"format": {"enable": true}}})),
        "css" => (json!({"provideFormatter": true}), json!({"css": {"validate": true}, "scss": {"validate": true}, "less": {"validate": true}})),
        "json" => (
            json!({"provideFormatter": true, "handledSchemaProtocols": ["file", "https", "http"]}),
            json!({"json": {"validate": {"enable": true}, "format": {"enable": true}, "schemas": [
                {"fileMatch": ["package.json"], "url": "https://www.schemastore.org/package.json"},
                {"fileMatch": ["tsconfig.json", "tsconfig.*.json"], "url": "https://www.schemastore.org/tsconfig.json"},
                {"fileMatch": ["jsconfig.json"], "url": "https://www.schemastore.org/jsconfig.json"},
                {"fileMatch": [".eslintrc", ".eslintrc.json"], "url": "https://www.schemastore.org/eslintrc.json"},
                {"fileMatch": [".prettierrc", ".prettierrc.json"], "url": "https://www.schemastore.org/prettierrc.json"},
                {"fileMatch": ["composer.json"], "url": "https://getcomposer.org/schema.json"}
            ]}}),
        ),
        "gopls" => (Value::Null, json!({"gopls": {"semanticTokens": true, "hints": {"parameterNames": true, "assignVariableTypes": true}}})),
        "python" => (Value::Null, json!({"python": {"analysis": {"autoSearchPaths": true, "useLibraryCodeForTypes": true, "diagnosticMode": "openFilesOnly"}}, "basedpyright": {"analysis": {"diagnosticMode": "openFilesOnly", "typeCheckingMode": "standard"}}})),
        "yaml" => (Value::Null, json!({"yaml": {"validate": true, "schemaStore": {"enable": true, "url": "https://www.schemastore.org/api/json/catalog.json"}}, "redhat": {"telemetry": {"enabled": false}}})),
        "eslint" => (Value::Null, json!({"validate": "on", "useESLintClass": true, "experimental": {}, "codeActionOnSave": {"enable": false, "mode": "all"}, "format": false, "quiet": false, "onIgnoredFiles": "off", "options": {}, "rulesCustomizations": [], "run": "onType", "problems": {"shortenToSingleLine": false}, "nodePath": null, "workingDirectory": {"mode": "auto"}, "codeAction": {"disableRuleComment": {"enable": true, "location": "separateLine"}, "showDocumentation": {"enable": true}}})),
        "lua" => (Value::Null, json!({"Lua": {"telemetry": {"enable": false}, "workspace": {"checkThirdParty": false}}})),
        _ => (Value::Null, Value::Null),
    }
}

/// Splits a command line at spaces; a no-break space stands for one within a word.
fn words(line: &str) -> Vec<String> {
    line.split(' ').filter(|w| !w.is_empty()).map(|w| w.replace('\u{a0}', " ")).collect()
}

/// Whether a folder holds one of the files that mark a root.
fn has_root(folder: &Path, roots: &[String], exists: &dyn Fn(&Path) -> bool) -> bool {
    roots.iter().any(|root| match root.strip_prefix('*') {
        Some(ending) => std::fs::read_dir(folder).into_iter().flatten().flatten().any(|e| e.file_name().to_string_lossy().ends_with(ending)),
        None => exists(&folder.join(root)),
    })
}

/// The root of the project a file belongs to: the outermost folder with a marker within the
/// workspace, else the innermost above, else the workspace itself.
pub fn root_of(file: &Path, workspace: Option<&Path>, roots: &[String], exists: &dyn Fn(&Path) -> bool) -> PathBuf {
    let folder = file.parent().unwrap_or(Path::new("/"));
    match workspace {
        Some(top) => {
            let found = folder.ancestors().take_while(|f| f.starts_with(top)).filter(|f| has_root(f, roots, exists)).last();
            found.unwrap_or(top).to_path_buf()
        }
        None => folder.ancestors().find(|f| has_root(f, roots, exists)).unwrap_or(folder).to_path_buf(),
    }
}

/// The servers for a language: those of the settings, then those known that are installed. `find`
/// tells where a program is.
pub fn servers_for(language: &str, custom: &Value, near_root: &dyn Fn(&[String]) -> bool, find: &dyn Fn(&str) -> Option<String>) -> Vec<Server> {
    let mut out: Vec<Server> = Vec::new();
    let mut off: Vec<&str> = Vec::new();
    for (name, value) in custom.as_object().into_iter().flatten() {
        if value == &Value::Bool(false) {
            off.push(name);
            continue;
        }
        let list = |key: &str| -> Vec<String> {
            match &value[key] {
                Value::Array(all) => all.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
                Value::String(one) if key == "command" => words(one),
                Value::String(one) => vec![one.clone()],
                _ => Vec::new(),
            }
        };
        let base = KNOWN.iter().find(|k| k.name == name);
        let mut languages = list("languages");
        if languages.is_empty() {
            languages = base.map_or_else(|| vec![name.clone()], |b| b.languages.iter().map(|l| l.to_string()).collect());
        }
        let mut command = list("command");
        command.extend(list("args"));
        let Some(program) = command.first().filter(|_| languages.iter().any(|l| l == language)) else { continue };
        let Some(program) = find(program) else { continue };
        off.push(name);
        command[0] = program;
        let (options, settings) = defaults(name);
        let or = |key: &str, default: Value| if value[key].is_null() { default } else { value[key].clone() };
        let mut roots = list("roots");
        if roots.is_empty() {
            roots = base.map_or_else(Vec::new, |b| b.roots.iter().map(|r| r.to_string()).collect());
        }
        out.push(Server {
            name: name.clone(),
            languages,
            command,
            roots,
            options: or("initializationOptions", options),
            settings: or("settings", settings),
            extra: value["extra"].as_bool().unwrap_or(base.is_some_and(|b| b.extra)),
        });
    }
    for known in KNOWN.iter().filter(|k| k.languages.contains(&language) && !off.contains(&k.name)) {
        // One server does the work for a language; others only add to it.
        if !known.extra && out.iter().any(|s| !s.extra) {
            continue;
        }
        let roots: Vec<String> = known.roots.iter().map(|r| r.to_string()).collect();
        if (known.extra || known.name == "deno") && !near_root(&roots) {
            continue;
        }
        let command = known.commands.iter().find_map(|line| {
            let mut words = words(line);
            words[0] = find(&words[0])?;
            Some(words)
        });
        let Some(command) = command else { continue };
        let (options, settings) = defaults(known.name);
        out.push(Server { name: known.name.into(), languages: known.languages.iter().map(|l| l.to_string()).collect(), command, roots, options, settings, extra: known.extra });
    }
    // Where there is none, the help that is built in is better than nothing.
    let inside = super::inside::SERVERS.iter().find(|(name, languages)| languages.contains(&language) && custom[name] != false);
    if let Some((name, languages)) = inside.filter(|_| !out.iter().any(|s| !s.extra)) {
        out.push(Server { name: name.to_string(), languages: languages.iter().map(|l| l.to_string()).collect(), command: vec![super::inside::PROGRAM.into()], roots: Vec::new(), options: Value::Null, settings: Value::Null, extra: false });
    }
    out
}

/// The programs that would serve a language, for telling what could be installed.
pub fn suggestions(language: &str) -> Vec<String> {
    KNOWN.iter().filter(|k| k.languages.contains(&language) && !k.extra).flat_map(|k| k.commands).map(|c| c.split(' ').next().unwrap_or(c).to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_installed_server_is_used() {
        let find = |name: &str| ["pyright-langserver", "pylsp", "ruff", "mine"].contains(&name).then(|| format!("/bin/{name}"));
        let names = |custom: Value, near: bool| servers_for("python", &custom, &|_| near, &find).into_iter().map(|s| s.command.join(" ")).collect::<Vec<_>>();
        assert_eq!(names(Value::Null, false), ["/bin/pyright-langserver --stdio"]);
        assert_eq!(names(Value::Null, true), ["/bin/pyright-langserver --stdio", "/bin/ruff server"]);
        assert_eq!(names(json!({"python": false}), true), ["/bin/ruff server"]);
        assert_eq!(names(json!({"python": {"command": ["mine", "-x"]}}), false), ["/bin/mine -x"]);
        assert_eq!(names(json!({"other": {"command": "mine lsp", "languages": ["python"]}, "python": false}), false), ["/bin/mine lsp"]);
        assert!(names(json!({"python": {"command": ["missing"]}}), false).len() == 1, "falls back to what is there");
    }

    #[test]
    fn projects_begin_at_their_outermost_marker() {
        let exists = |p: &Path| ["/w/Cargo.toml", "/w/crates/a/Cargo.toml", "/x/y/Cargo.toml"].iter().any(|e| Path::new(e) == p);
        let roots = vec!["Cargo.toml".to_string()];
        let root = |file: &str, workspace: Option<&str>| root_of(Path::new(file), workspace.map(Path::new), &roots, &exists).display().to_string();
        assert_eq!(root("/w/crates/a/src/lib.rs", Some("/w")), "/w");
        assert_eq!(root("/w/crates/a/src/lib.rs", Some("/w/crates")), "/w/crates/a");
        assert_eq!(root("/v/a.rs", Some("/v")), "/v");
        assert_eq!(root("/x/y/z/a.rs", None), "/x/y");
        assert_eq!(root("/q/a.rs", None), "/q");
    }
}
