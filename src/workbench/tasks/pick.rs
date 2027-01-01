//! Choosing tasks: which one to run, what to look for in what it writes, which running one is
//! meant, and which one to configure.

use std::rc::Rc;

use serde_json::{Value, json};

use super::{Task, known_matcher};
use crate::workbench::App;
use crate::workbench::documents::Show;
use crate::workbench::quick::{Action, Item};

const RUN: &str = "Select the task to run";
const RECENT: &str = "recentTasks";

/// What tasks there can be without a file that defines them. The first three are looked for only
/// if somebody turns that on, which means running code of the project.
const TYPES: [&str; 5] = ["grunt", "gulp", "jake", "npm", "typescript"];

/// The matchers there are to choose from, by the names VS Code shows for them.
const MATCHERS: [(&str, &str); 13] = [
    ("Common Typescript transpile problems", "tsc"),
    ("CSC", "csc"),
    ("ESLint compact problems", "eslint-compact"),
    ("ESLint stylish problems", "eslint-stylish"),
    ("Go problems", "go"),
    ("Gulp TSC Problems", "gulp-tsc"),
    ("JSHint problems", "jshint"),
    ("JSHint stylish problems", "jshint-stylish"),
    ("Less problems", "lessCompile"),
    ("Microsoft compiler problems", "msCompile"),
    ("TypeScript problems", "tsc"),
    ("TypeScript problems (watch mode)", "tsc-watch"),
    ("rustc", "rustc"),
];

impl App {
    /// Tasks that ran, the last one first: their labels.
    pub(super) fn recent_tasks(&self) -> Vec<String> {
        self.store.get(RECENT).as_array().into_iter().flatten().rev().filter_map(|l| l.as_str().map(str::to_string)).collect()
    }

    pub(super) fn remember_task(&mut self, label: &str) {
        let most = self.config.number("task.quickOpen.history").clamp(0.0, 1000.0) as usize;
        let mut all: Vec<String> = self.recent_tasks().into_iter().rev().filter(|l| l != label).collect();
        all.push(label.to_string());
        let extra = all.len().saturating_sub(most);
        self.store.set(RECENT, json!(all[extra..]));
    }

    fn forget_task(&mut self, label: &str) {
        let left: Vec<String> = self.recent_tasks().into_iter().rev().filter(|l| l != label).collect();
        self.store.set(RECENT, json!(left));
    }

    /// One task to choose, with the button that leads to its definition.
    pub(super) fn item_of(&self, task: &Task) -> Item {
        let own = task.clone();
        let mut item = Item::new(task.label.clone(), move |app: &mut App| app.start_task(own.clone()));
        let icon = &task.definition["icon"];
        if icon.is_object() {
            item = item.icon(icon["id"].as_str().unwrap_or("tools"));
        }
        item.description = match task.source {
            "User" => "User".into(),
            _ if self.folders.len() > 1 => crate::workbench::editors::file_name(&task.folder),
            _ => String::new(),
        };
        if self.config.bool("task.quickOpen.detail") {
            item.detail = task.detail();
        }
        let own = task.clone();
        item.button("gear", "Configure Task", move |app: &mut App| app.configure_task(&own))
    }

    /// The tasks used last and those that are defined; then what else there may be, by type.
    pub(in crate::workbench) fn task_items(&self) -> Vec<Item> {
        let all: Vec<Task> = self.tasks().into_iter().filter(|t| t.definition["hide"] != true).collect();
        let recent = self.recent_tasks();
        let mut out: Vec<Item> = Vec::new();
        for task in recent.iter().filter_map(|l| all.iter().find(|t| t.label == *l)) {
            let label = task.label.clone();
            let item = self.item_of(task).button("close", "Remove Recently Used Task", move |app: &mut App| {
                app.forget_task(&label);
                app.pick_task(None);
            });
            out.push(if out.is_empty() { item.heading("recently used") } else { item });
        }
        let mut defined: Vec<&Task> = all.iter().filter(|t| t.is_defined() && !recent.contains(&t.label)).collect();
        defined.sort_by_key(|t| t.label.to_lowercase());
        for (at, task) in defined.iter().enumerate() {
            let item = self.item_of(task);
            out.push(if at == 0 { item.heading("configured") } else { item });
        }
        if !all.iter().any(Task::is_defined) {
            out.push(Item::new("Configure a Task", |app: &mut App| app.configure_tasks()).icon("add").heading("configured"));
        }
        let mut types: Vec<&str> = TYPES.to_vec();
        if all.iter().any(|t| t.kind() == "cargo") {
            types.insert(0, "cargo");
        }
        for (at, kind) in types.into_iter().enumerate() {
            let item = Item::new(kind, move |app: &mut App| app.pick_task(Some(kind))).icon("folder");
            out.push(if at == 0 { item.heading("contributed") } else { item });
        }
        out.push(Item { always: true, ..Item::new("Show All Tasks...", |app: &mut App| app.pick_task(Some(""))) });
        out
    }

    /// Asks for the task to run: among those defined, those of a type, or all with an empty type.
    pub(in crate::workbench) fn pick_task(&mut self, kind: Option<&'static str>) {
        let all = self.config.bool("task.quickOpen.showAll");
        let Some(kind) = kind.or(all.then_some("")) else {
            let mut defined = self.tasks().into_iter().filter(Task::is_defined);
            if self.config.bool("task.quickOpen.skip")
                && let (Some(only), None) = (defined.next(), defined.next())
            {
                return self.start_task(only);
            }
            let items = self.task_items();
            return self.pick(RUN, items);
        };
        let mut tasks: Vec<Task> = self.tasks().into_iter().filter(|t| t.definition["hide"] != true && (kind.is_empty() || t.kind() == kind)).collect();
        tasks.sort_by_key(|t| (!t.is_defined(), t.label.to_lowercase()));
        let mut items: Vec<Item> = tasks.iter().map(|t| self.item_of(t)).collect();
        if !kind.is_empty() {
            let back = |label: String| Item { always: true, ..Item::new(label, |app: &mut App| app.pick_task(None)) };
            items.push(if items.is_empty() { back(format!("No {kind} tasks found. Go back ↩")) } else { back("Go back ↩".into()).heading("") });
        }
        items.extend(TYPES[..3].iter().filter(|t| kind.is_empty() || **t == kind).map(|t| self.detection(t)));
        self.pick(RUN, items);
    }

    /// Says that tasks of a kind are not looked for.
    fn detection(&self, kind: &'static str) -> Item {
        let name = format!("{}{}", kind[..1].to_uppercase(), &kind[1..]);
        let explain = move |app: &mut App| {
            app.inform(&format!("{name} tasks are found by running the {kind} files of the project, which this version does not do. Define them in tasks.json instead."));
        };
        let label = format!("{}{} task detection is turned off. Enable {kind} task detection...", kind[..1].to_uppercase(), &kind[1..]);
        Item { always: true, ..Item::new(label, explain).icon("gear") }
    }

    /// The definition of a task: the place in the file, where one is made if there is none.
    fn configure_task(&mut self, task: &Task) {
        let path = if task.source == "User" { crate::paths::settings_file().with_file_name("tasks.json") } else { task.folder.join(".vscode/tasks.json") };
        if !task.is_defined() {
            let own = self.written(task, None);
            return self.add_to_tasks(&task.folder, own);
        }
        self.open(&path, Show::default());
        let quoted = Value::from(task.label.as_str()).to_string();
        let found = self.active().and_then(|(_, document)| document.buffer.text().find(&quoted));
        if let Some(at) = found
            && let Some((_, document)) = self.active()
        {
            let line = document.buffer.line_of(at);
            self.open(&path, Show { at: Some((line, 0)), ..Show::default() });
        }
    }

    /// Asks what to look for in what a task writes, if nobody has said so yet, and starts it.
    pub(super) fn ask_matcher(&mut self, task: Task, then: Rc<dyn Fn(&mut App, Task)>) {
        if !self.wants_matcher(&task) {
            return then(self, task);
        }
        let go = |extra: Option<Value>| {
            let (task, then) = (task.clone(), then.clone());
            move |app: &mut App| {
                let mut task = task.clone();
                if let Some(extra) = &extra {
                    super::lay_over(task.definition.as_object_mut().unwrap_or(&mut Default::default()), extra);
                    let own = app.written(&task, None);
                    app.save_task(&task.folder, own);
                }
                then(app, task);
            }
        };
        let kind = task.kind().to_string();
        let never = {
            let (task, then, kind) = (task.clone(), then.clone(), kind.clone());
            move |app: &mut App| {
                let mut now = app.config.get("task.problemMatchers.neverPrompt").as_object().cloned().unwrap_or_default();
                now.insert(kind.clone(), json!(true));
                app.write_setting("task.problemMatchers.neverPrompt", Value::Object(now));
                then(app, task.clone());
            }
        };
        let mut items = vec![
            Item::new("Continue without scanning the task output", go(None)),
            Item::new("Never scan the task output for this task", go(Some(json!({"problemMatcher": []})))),
            Item::new(format!("Never scan the task output for {kind} tasks"), never),
            Item::new("Learn more about scanning the task output", |app: &mut App| app.open_url("https://go.microsoft.com/fwlink/?LinkId=733558")),
        ];
        for (at, (label, name)) in MATCHERS.iter().filter(|(_, n)| known_matcher(n).is_some()).enumerate() {
            let mut extra = json!({"problemMatcher": [format!("${name}")]});
            if name.ends_with("watch") {
                extra["isBackground"] = json!(true);
            }
            let item = Item::new(*label, go(Some(extra))).describe(format!("${name}"));
            items.push(if at == 0 { item.heading("associate") } else { item });
        }
        self.pick("Select for which kind of errors and warnings to scan the task output", items);
        // Turning away runs the task as it is.
        let action: Action = Rc::new(go(None));
        if let Some(quick) = &mut self.quick {
            quick.on_cancel = Some(action);
        }
    }

    fn wants_matcher(&self, task: &Task) -> bool {
        let never = self.config.get("task.problemMatchers.neverPrompt");
        let group = task.group().0;
        !(*never == true || never[task.kind()] == true)
            && !matches!(group, Some(other) if other != "build")
            && task.definition["problemMatcher"].is_null()
            && task.line("npm").is_some()
    }

    /// Asks which of the tasks that run is meant.
    pub(super) fn pick_running(&mut self, placeholder: &str, none: &str, act: impl Fn(&mut App, u32, &Task) + 'static) {
        let act = Rc::new(act);
        let mut items: Vec<Item> = Vec::new();
        for (terminal, task) in self.running_tasks() {
            let act = act.clone();
            let shown = self.item_of(&task);
            let mut item = Item::new(task.label.clone(), move |app| act(app, terminal, &task));
            (item.description, item.detail) = (shown.description, shown.detail);
            items.push(item);
        }
        if items.is_empty() {
            items.push(Item::new(none, |_: &mut App| {}));
        }
        self.pick(placeholder, items);
    }

    /// Asks which task to define, or for the file with all of them.
    pub(super) fn configure_tasks(&mut self) {
        let Some(folder) = self.folders.first().cloned() else { return self.inform("Tasks are only available on a workspace folder.") };
        let mut tasks = self.tasks();
        tasks.sort_by_key(|t| t.label.to_lowercase());
        let mut items: Vec<Item> = Vec::new();
        for task in &tasks {
            let (own, shown) = (task.clone(), self.item_of(task));
            let mut item = Item::new(task.label.clone(), move |app: &mut App| app.configure_task(&own));
            (item.icon, item.description, item.detail) = (shown.icon, shown.description, shown.detail);
            items.push(item);
        }
        if !tasks.iter().any(|t| t.is_defined() && t.source != "User") {
            let there = self.files.exists(&folder.join(".vscode/tasks.json"));
            let label = if there { "Open tasks.json file" } else { "Create tasks.json file from template" };
            let item = Item::new(label, |app: &mut App| app.open_tasks_file());
            items.push(if items.is_empty() { item } else { item.heading("") });
        }
        items.extend(TYPES[..3].iter().map(|t| self.detection(t)));
        self.pick("Select a task to configure", items);
    }

    /// Opens the file with the tasks of the workspace, made from a template if it is not there.
    pub(super) fn open_tasks_file(&mut self) {
        let Some(folder) = self.folders.first().cloned() else { return self.inform("Tasks are only available on a workspace folder.") };
        let path = folder.join(".vscode/tasks.json");
        if self.files.exists(&path) {
            return self.open(&path, Show::default());
        }
        let templates = [
            (".NET Core", "Executes .NET Core build command", json!({"label": "build", "command": "dotnet", "type": "shell", "args": ["build", "/property:GenerateFullPaths=true", "/consoleloggerparameters:NoSummary"], "group": "build", "presentation": {"reveal": "silent"}, "problemMatcher": "$msCompile"})),
            ("maven", "Executes common maven commands", json!([{"label": "verify", "type": "shell", "command": "mvn -B verify", "group": "build"}, {"label": "test", "type": "shell", "command": "mvn -B test", "group": "test"}])),
            ("MSBuild", "Executes the build target", json!({"label": "build", "type": "shell", "command": "msbuild", "args": ["/property:GenerateFullPaths=true", "/t:build", "/consoleloggerparameters:NoSummary"], "group": "build", "presentation": {"reveal": "silent"}, "problemMatcher": "$msCompile"})),
            ("Others", "Example to run an arbitrary external command", json!({"label": "echo", "type": "shell", "command": "echo Hello"})),
        ];
        let items = templates
            .into_iter()
            .map(|(name, says, tasks)| {
                let path = path.clone();
                let tasks = if let Value::Array(all) = tasks { all } else { vec![tasks] };
                Item::new(name, move |app: &mut App| app.write_tasks(&path, &tasks)).describe(says)
            })
            .collect();
        self.pick("Select a Task Template", items);
    }
}
