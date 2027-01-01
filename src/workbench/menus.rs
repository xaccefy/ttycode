//! What is in the menus of the window, in the order VS Code has it.

use serde_json::json;

use super::groups::{Content, GroupId, Side};
use super::parts::{Container, Part};
use super::popups::{Entry, Menu};
use super::{App, Hit, Viewlet};
use crate::keys::when::{Context, When};

/// A line of a menu: what it says and the command it runs.
enum Line {
    Cut,
    Do(&'static str, &'static str),
    /// Only there when a condition holds.
    If(&'static str, &'static str, &'static str),
    /// Grey unless it can be done.
    On(&'static str, &'static str, bool),
    Tick(&'static str, &'static str, bool),
    Sub(&'static str, Vec<Entry>),
    Own(Entry),
}
use Line::{Cut, Do, If, On, Own, Sub, Tick};

impl App {
    fn lines(&self, lines: Vec<Line>) -> Vec<Entry> {
        let mut out: Vec<Entry> = Vec::new();
        for line in lines {
            match line {
                Cut => {
                    if !matches!(out.last(), None | Some(Entry::Separator)) {
                        out.push(Entry::Separator);
                    }
                }
                Do(label, command) => out.push(Entry::command(self, label, command)),
                If(label, command, when) => {
                    if When::parse(when).holds(self as &dyn Context) {
                        out.push(Entry::command(self, label, command));
                    }
                }
                On(label, command, can) => out.push(Entry::command(self, label, command).enabled(can)),
                Tick(label, command, on) => out.push(Entry::command(self, label, command).checked(on)),
                Sub(label, entries) => {
                    if !entries.is_empty() {
                        out.push(Entry::submenu(label, entries));
                    }
                }
                Own(entry) => out.push(entry),
            }
        }
        while matches!(out.last(), Some(Entry::Separator)) {
            out.pop();
        }
        out
    }

    /// Opens a menu where the mouse was pressed.
    fn menu_here(&mut self, lines: Vec<Line>) {
        let entries = self.lines(lines);
        self.open_menu(Menu::at_mouse(self.mouse, entries));
    }

    fn on(&self, setting: &str) -> bool {
        self.config.bool(setting)
    }

    // The explorer.

    pub fn explorer_menu(&mut self) {
        let copied = self.explorer.clipboard.is_some();
        let chosen = self.explorer.list.focus.filter(|f| self.explorer.list.chosen.contains(f)).map_or(1, |_| self.explorer.list.chosen.len());
        let folder = self.explorer.focused().is_none_or(|n| n.is_dir);
        let root = self.explorer.focused().is_none_or(|n| self.folders.contains(&n.path));
        let mut lines = if folder {
            vec![Do("New File...", "explorer.newFile"), Do("New Folder...", "explorer.newFolder"), Do("Open in Integrated Terminal", "openInIntegratedTerminal"), Cut]
        } else {
            vec![Do("Open to the Side", "explorer.openToSide"), Do("Open With...", "explorer.openWith"), Do("Open in Integrated Terminal", "openInIntegratedTerminal"), Cut]
        };
        if root {
            lines.extend([
                Do("Add Folder to Workspace...", "workbench.action.addRootFolder"),
                Do("Open Folder Settings", "workbench.action.openFolderSettings"),
                Do("Remove Folder from Workspace", "workbench.action.removeRootFolder"),
                Cut,
            ]);
        }
        if folder {
            lines.extend([Do("Find in Folder...", "filesExplorer.findInFolder"), Cut]);
        } else {
            lines.extend([
                If("Select for Compare", "selectForCompare", if chosen > 1 { "false" } else { "" }),
                If("Compare with Selected", "compareFiles", if chosen > 1 { "false" } else { "resourceSelectedForCompare" }),
                If("Compare Selected", "compareSelected", if chosen == 2 { "" } else { "false" }),
                Cut,
                Do("Open Timeline", "files.openTimeline"),
                Cut,
            ]);
        }
        if !root {
            lines.extend([Do("Cut", "filesExplorer.cut"), Do("Copy", "filesExplorer.copy")]);
        }
        if folder {
            lines.push(On("Paste", "filesExplorer.paste", copied));
        }
        lines.extend([Cut, Do("Copy Path", "copyFilePath"), Do("Copy Relative Path", "copyRelativeFilePath"), Cut]);
        if !root {
            lines.extend([
                Do("Rename...", "renameFile"),
                If("Delete", "moveFileToTrash", "explorerResourceMoveableToTrash"),
                If("Delete Permanently", "deleteFile", "!explorerResourceMoveableToTrash"),
            ]);
        }
        self.menu_here(lines);
    }

    /// The parts of a view, which can be put away.
    fn section_lines(&self, part: Option<Part>) -> Vec<Line> {
        let shown = |name: &str| !self.sidebar.hidden.iter().any(|h| h == name);
        match part.and_then(|part| self.view_now(part)) {
            Some(Container::View(Viewlet::Explorer)) => vec![
                Tick("Open Editors", "workbench.explorer.openEditorsView.toggleVisibility", shown(super::openeditors::NAME)),
                Own(Entry::command(self, "Folders", "").enabled(false).checked(true)),
                Tick("Outline", "outline.toggleVisibility", shown("outline")),
                Tick("Timeline", "timeline.toggleVisibility", shown("timeline")),
            ],
            Some(Container::View(Viewlet::Scm)) => vec![
                Tick("Repositories", "workbench.scm.repositories.toggleVisibility", shown("repositories") && self.scm.repositories.len() > 1),
                Tick("Changes", "workbench.scm.toggleVisibility", shown("changes")),
                Tick("Graph", "workbench.scm.history.toggleVisibility", shown("graph")),
            ],
            _ => Vec::new(),
        }
    }

    /// The menu behind the `...` of a view.
    pub fn viewlet_menu(&mut self, part: Part) {
        let lines = match self.view_now(part) {
            Some(Container::View(Viewlet::Extensions)) => return self.extensions_more(),
            _ => self.section_lines(Some(part)),
        };
        self.menu_here(lines);
    }

    /// The menu of the heading of a part of the side bar.
    pub fn section_menu(&mut self, name: &'static str) {
        let (label, command) = match name {
            super::openeditors::NAME => ("Hide 'Open Editors'", "workbench.explorer.openEditorsView.toggleVisibility"),
            "outline" => ("Hide 'Outline'", "outline.toggleVisibility"),
            "timeline" => ("Hide 'Timeline'", "timeline.toggleVisibility"),
            "changes" => ("Hide 'Changes'", "workbench.scm.toggleVisibility"),
            "graph" => ("Hide 'Graph'", "workbench.scm.history.toggleVisibility"),
            _ => ("Hide 'Folders'", ""),
        };
        let mut lines = vec![On(label, command, !command.is_empty()), Cut];
        if let Some(view) = self.view_of_hit(&Hit::Pane(name)) {
            lines.extend([Sub("Move To", self.move_to_entries(view)), Cut]);
        }
        let view = if matches!(name, "changes" | "graph" | "repositories") { Viewlet::Scm } else { Viewlet::Explorer };
        lines.extend(self.section_lines(self.parts.part_of(view.into())));
        self.menu_here(lines);
    }

    fn activity_places(&self) -> Vec<Entry> {
        let now = self.config.str("workbench.activityBar.location");
        self.lines(vec![
            Tick("Default", "workbench.action.activityBarLocation.default", now == "default"),
            Tick("Top", "workbench.action.activityBarLocation.top", now == "top"),
            Tick("Bottom", "workbench.action.activityBarLocation.bottom", now == "bottom"),
            Tick("Hidden", "workbench.action.activityBarLocation.hide", now == "hidden"),
        ])
    }

    fn side_label(&self) -> &'static str {
        if self.config.str("workbench.sideBar.location") == "right" { "Move Primary Side Bar Left" } else { "Move Primary Side Bar Right" }
    }

    fn panel_alignments(&self) -> Vec<Entry> {
        let now = self.parts.alignment;
        self.lines(vec![
            Tick("Center", "workbench.action.alignPanelCenter", now == "center"),
            Tick("Justify", "workbench.action.alignPanelJustify", now == "justify"),
            Tick("Left", "workbench.action.alignPanelLeft", now == "left"),
            Tick("Right", "workbench.action.alignPanelRight", now == "right"),
        ])
    }

    /// The menu of the icons or names that switch between the views of a part.
    pub fn activity_menu(&mut self, part: Part, view: Option<Container>) {
        let mut lines = Vec::new();
        let last = self.views_in(part).len() < 2;
        if let Some(view) = view {
            lines.extend([
                Own(Entry::action("Configure Keybinding", move |app: &mut App| app.open_keybindings(&format!("@command:{}", view.command())))),
                Own(Entry::action(&format!("Hide '{}'", view.title()), move |app: &mut App| app.toggle_view_icon(view)).enabled(!last)),
                Cut,
                Sub("Move To", self.move_to_entries(view)),
                Cut,
            ]);
        }
        for view in self.parts.all_in(part) {
            let shown = !self.view_hidden(view);
            let keys = self.keymap.label(view.command()).filter(|_| part != Part::Panel).unwrap_or_default();
            lines.push(Own(Entry::action(&view.title(), move |app: &mut App| app.toggle_view_icon(view)).checked(shown).keys(&keys).enabled(!(shown && last))));
        }
        lines.push(Cut);
        lines.extend(match part {
            Part::Side => vec![
                Sub("Activity Bar Position", self.activity_places()),
                Do(self.side_label(), "workbench.action.toggleSidebarPosition"),
                Do("Hide Primary Side Bar", "workbench.action.toggleSidebarVisibility"),
            ],
            Part::Panel => {
                let labels = self.config.bool("workbench.panel.showLabels");
                let icons = Entry::action(if labels { "Show Icons" } else { "Show Labels" }, move |app: &mut App| app.write_setting("workbench.panel.showLabels", serde_json::json!(!labels)));
                vec![Sub("Panel Position", self.panel_places()), Sub("Align Panel", self.panel_alignments()), Own(icons), Do("Hide Panel", "workbench.action.togglePanel")]
            }
            Part::Second => vec![
                Sub("Activity Bar Position", self.activity_places()),
                Do(if self.config.str("workbench.sideBar.location") == "right" { "Move Secondary Side Bar Right" } else { "Move Secondary Side Bar Left" }, "workbench.action.toggleSidebarPosition"),
                Do("Hide Secondary Side Bar", "workbench.action.toggleAuxiliaryBar"),
            ],
        });
        // Below the icon it is about, or beside it.
        let icon = self.regions.iter().rev().find(|r| view.is_some_and(|v| r.hit == Hit::View(v))).map(|r| r.rect);
        match icon {
            Some(icon) => {
                let entries = self.lines(lines);
                let at = if part == Part::Side && self.layout.activity.w > 0.0 { (icon.right(), icon.y) } else { (icon.x + icon.w / 2.0, icon.bottom() + 2.0) };
                self.open_menu(Menu::new(at, entries));
            }
            None => self.menu_here(lines),
        }
    }

    // The text.

    pub fn code_menu(&mut self) {
        if self.focus == super::Focus::Output {
            let entries = self.lines(vec![Do("Copy", "editor.action.clipboardCopyAction"), Cut, Do("Command Palette...", "workbench.action.showCommands"), Cut, Do("Clear Output", "workbench.output.action.clearOutput")]);
            return self.open_menu(Menu::new(self.mouse, entries));
        }
        let peek = self.lines(vec![
            If("Peek Definition", "editor.action.peekDefinition", "editorHasDefinitionProvider"),
            If("Peek Declaration", "editor.action.peekDeclaration", "editorHasDeclarationProvider"),
            If("Peek Type Definition", "editor.action.peekTypeDefinition", "editorHasTypeDefinitionProvider"),
            If("Peek Implementations", "editor.action.peekImplementation", "editorHasImplementationProvider"),
            If("Peek References", "editor.action.referenceSearch.trigger", "editorHasReferenceProvider"),
            If("Peek Call Hierarchy", "editor.showCallHierarchy", "editorHasCallHierarchyProvider"),
            If("Peek Type Hierarchy", "editor.showTypeHierarchy", "editorHasTypeHierarchyProvider"),
        ]);
        let entries = self.lines(vec![
            If("Go to Definition", "editor.action.revealDefinition", "editorHasDefinitionProvider"),
            If("Go to Declaration", "editor.action.revealDeclaration", "editorHasDeclarationProvider"),
            If("Go to Type Definition", "editor.action.goToTypeDefinition", "editorHasTypeDefinitionProvider"),
            If("Go to Implementations", "editor.action.goToImplementation", "editorHasImplementationProvider"),
            If("Go to References", "editor.action.goToReferences", "editorHasReferenceProvider"),
            Sub("Peek", peek),
            Cut,
            If("Find All References", "references-view.findReferences", "editorHasReferenceProvider"),
            If("Find All Implementations", "references-view.findImplementations", "editorHasImplementationProvider"),
            If("Show Call Hierarchy", "references-view.showCallHierarchy", "editorHasCallHierarchyProvider"),
            Cut,
            If("Rename Symbol", "editor.action.rename", "editorHasRenameProvider && !editorReadonly"),
            If("Change All Occurrences", "editor.action.changeAll", "!editorReadonly"),
            If("Format Document", "editor.action.formatDocument", "editorHasDocumentFormattingProvider && !editorReadonly"),
            If("Format Document With...", "editor.action.formatDocument.multiple", "editorHasMultipleDocumentFormattingProvider && !editorReadonly"),
            If("Format Selection With...", "editor.action.formatSelection.multiple", "editorHasMultipleDocumentSelectionFormattingProvider && editorHasSelection && !editorReadonly"),
            If("Format Selection", "editor.action.formatSelection", "editorHasDocumentSelectionFormattingProvider && editorHasSelection && !editorReadonly"),
            If("Refactor...", "editor.action.refactor", "editorHasCodeActionsProvider && !editorReadonly"),
            If("Source Action...", "editor.action.sourceAction", "editorHasCodeActionsProvider && !editorReadonly"),
            Cut,
            If("Cut", "editor.action.clipboardCutAction", "!editorReadonly"),
            Do("Copy", "editor.action.clipboardCopyAction"),
            If("Paste", "editor.action.clipboardPasteAction", "!editorReadonly"),
            Cut,
            Do("Command Palette...", "workbench.action.showCommands"),
        ]);
        // The original leaves the font of this one to the system.
        self.open_menu(Menu::at_mouse(self.mouse, entries).plain());
    }

    // Tabs.

    fn tab_bar_choices(&self) -> Vec<Entry> {
        let now = self.config.str("workbench.editor.showTabs");
        self.lines(vec![
            Tick("Multiple Tabs", "workbench.action.showMultipleEditorTabs", !matches!(now, "single" | "none")),
            Tick("Single Tab", "workbench.action.showEditorTab", now == "single"),
            Tick("Hidden", "workbench.action.hideEditorTabs", now == "none"),
        ])
    }

    fn editor_action_places(&self) -> Vec<Entry> {
        let now = self.config.str("workbench.editor.editorActionsLocation");
        self.lines(vec![
            Tick("Tab Bar", "workbench.action.editorActionsDefault", !matches!(now, "titleBar" | "hidden")),
            Tick("Title Bar", "workbench.action.editorActionsTitleBar", now == "titleBar"),
            Tick("Hidden", "workbench.action.hideEditorActions", now == "hidden"),
        ])
    }

    pub fn tab_menu(&mut self, id: GroupId, index: usize) {
        let Some(group) = self.group_by_id(id) else { return };
        group.activate(index);
        let (count, preview, pinned) = (group.tabs.len(), group.tabs.get(index).is_some_and(|t| t.preview), group.tabs.get(index).is_some_and(|t| t.pinned));
        self.active_group = id;
        self.focus_editor();
        let path = self.active_path();
        let split = self.lines(vec![
            Do("Split Up", "workbench.action.splitEditorUp"),
            Do("Split Down", "workbench.action.splitEditorDown"),
            Do("Split Left", "workbench.action.splitEditorLeft"),
            Do("Split Right", "workbench.action.splitEditorRight"),
            Cut,
            Do("Move Above", "workbench.action.moveEditorToAboveGroup"),
            Do("Move Below", "workbench.action.moveEditorToBelowGroup"),
            Do("Move Left", "workbench.action.moveEditorToLeftGroup"),
            Do("Move Right", "workbench.action.moveEditorToRightGroup"),
        ]);
        let mut lines = vec![
            Do("Close", "workbench.action.closeActiveEditor"),
            On("Close Others", "workbench.action.closeOtherEditors", count > 1),
            On("Close to the Right", "workbench.action.closeEditorsToTheRight", index + 1 < count),
            Do("Close Saved", "workbench.action.closeUnmodifiedEditors"),
            Do("Close All", "workbench.action.closeEditorsInGroup"),
            Cut,
        ];
        if path.is_some() {
            let keys = |id: &str| self.keymap.bindings.iter().rev().find(|b| b.command == id && b.when_text.contains("!editorFocus")).map(|b| crate::keys::chord_label(&b.chord)).unwrap_or_default();
            lines.extend([
                Own(Entry::command(self, "Copy Path", "workbench.action.files.copyPathOfActiveFile").keys(&keys("copyFilePath"))),
                Own(Entry::command(self, "Copy Relative Path", "copyRelativeFilePath").keys(&keys("copyRelativeFilePath"))),
            ]);
            // Only a file whose symbols are known has a path to copy from the breadcrumbs.
            if !self.outline.symbols.is_empty() {
                lines.push(Do("Copy Breadcrumbs Path", "breadcrumbs.copyPath"));
            }
            lines.extend([
                Cut,
                Do("Reopen Editor With...", "workbench.action.reopenWithEditor"),
                Cut,
                Do("Reveal in Explorer View", "workbench.files.action.showActiveFileInExplorer"),
                Cut,
            ]);
        }
        lines.extend([
            On("Keep Open", "workbench.action.keepEditor", preview),
            if pinned { Do("Unpin", "workbench.action.unpinEditor") } else { Do("Pin", "workbench.action.pinEditor") },
            Cut,
            Own(Entry::command(self, "Split Right", "workbench.action.splitEditor")),
            Sub("Split & Move", split),
        ]);
        self.menu_here(lines);
    }

    /// The menu of the room beside the tabs.
    pub fn tabs_menu(&mut self, id: GroupId) {
        self.activate_group(id);
        self.focus_editor();
        let lines = vec![
            Do("New Text File", "workbench.action.files.newUntitledFile"),
            Own(Entry::command(self, "Open File...", "workbench.action.quickOpen")),
            Cut,
            Do("Split Up", "workbench.action.splitEditorUp"),
            Do("Split Down", "workbench.action.splitEditorDown"),
            Do("Split Left", "workbench.action.splitEditorLeft"),
            Do("Split Right", "workbench.action.splitEditorRight"),
            Cut,
            Sub("Tab Bar", self.tab_bar_choices()),
            Sub("Editor Actions Position", self.editor_action_places()),
            Cut,
            Own(Entry::action("Configure Tabs", |app: &mut App| app.open_settings("workbench.editor.showTabs"))),
        ];
        self.menu_here(lines);
    }

    /// The menu behind the `...` beside the tabs.
    pub fn editor_menu(&mut self) {
        let changed = self.active_path().is_some_and(|p| self.changed_in_git(&p));
        let locked = self.group().locked;
        let mut lines = vec![If("Stage Changes", "git.stage", if changed { "" } else { "false" }), Cut];
        if matches!(self.group().tab().map(|t| &t.content), Some(Content::Diff(_))) {
            lines.push(Tick("Inline View", "toggle.diff.renderSideBySide", !self.on("diffEditor.renderSideBySide")));
            if self.group().rect.w <= self.config.number("diffEditor.renderSideBySideInlineBreakpoint") as f32 && self.on("diffEditor.renderSideBySide") {
                lines.push(Tick("Use Inline View When Space Is Limited", "diffEditor.toggleUseInlineViewWhenSpaceIsLimited", self.on("diffEditor.useInlineViewWhenSpaceIsLimited")));
            }
            lines.push(Cut);
        }
        lines.extend([
            Do("Show Opened Editors", "workbench.action.showEditorsInActiveGroup"),
            Cut,
            Do("Close All", "workbench.action.closeEditorsInGroup"),
            Do("Close Saved", "workbench.action.closeUnmodifiedEditors"),
            Cut,
            Tick("Enable Preview Editors", "workbench.action.toggleKeepEditors", self.on("workbench.editor.enablePreview")),
            Cut,
            If("Maximize Group", "workbench.action.toggleMaximizeEditorGroup", "multipleEditorGroups"),
            Tick("Lock Group", "workbench.action.toggleEditorGroupLock", locked),
            Cut,
            Own(Entry::action("Configure Editors", |app: &mut App| app.open_settings("workbench.editor"))),
        ]);
        let entries = self.lines(lines);
        // Below the button, and never wider than what is left of it.
        let rect = self.group().rect;
        self.open_menu(Menu::new((rect.right() - 12.0, rect.y + 28.5), entries).to_the_left());
    }

    // The window.

    fn theme_choices(&self) -> Vec<Entry> {
        self.lines(vec![Do("Color Theme", "workbench.action.selectTheme"), Do("File Icon Theme", "workbench.action.selectIconTheme")])
    }

    fn preference_choices(&self) -> Vec<Entry> {
        self.lines(vec![
            Do("Settings", "workbench.action.openSettings"),
            Do("Extensions", "workbench.view.extensions"),
            Do("Keyboard Shortcuts", "workbench.action.openGlobalKeybindings"),
            Do("Snippets", "workbench.action.openSnippets"),
            Do("Tasks", "workbench.action.tasks.openUserTasks"),
            Cut,
            Sub("Themes", self.theme_choices()),
        ])
    }

    pub fn manage_menu(&mut self) {
        let entries = self.lines(vec![
            Do("Command Palette...", "workbench.action.showCommands"),
            Cut,
            Do("Settings", "workbench.action.openSettings"),
            Do("Extensions", "workbench.view.extensions"),
            Do("Keyboard Shortcuts", "workbench.action.openGlobalKeybindings"),
            Do("Snippets", "workbench.action.openSnippets"),
            Do("Tasks", "workbench.action.tasks.openUserTasks"),
            Sub("Themes", self.theme_choices()),
        ]);
        let side = self.layout.activity;
        let menu = if side.w > 0.0 {
            Menu::new((side.right(), side.bottom()), entries).above()
        } else {
            Menu::new((self.size.0 - 4.0, 25.5), entries).to_the_left()
        };
        self.open_menu(menu);
    }

    fn panel_places(&self) -> Vec<Entry> {
        let now = self.panel_side();
        self.lines(vec![
            Tick("Top", "workbench.action.positionPanelTop", now == Side::Up),
            Tick("Left", "workbench.action.positionPanelLeft", now == Side::Left),
            Tick("Right", "workbench.action.positionPanelRight", now == Side::Right),
            Tick("Bottom", "workbench.action.positionPanelBottom", now == Side::Down),
        ])
    }

    /// The menus behind the button at the top left.
    pub fn main_menu(&mut self) {
        let code = self.active().is_some();
        let several = self.groups.len() > 1;
        let recent = {
            let mut lines = vec![On("Reopen Closed Editor", "workbench.action.reopenClosedEditor", !self.closed.is_empty()), Cut];
            for path in self.recent_folders().iter().filter(|f| !self.folders.contains(f)).take(10) {
                let folder = path.clone();
                lines.push(Own(Entry::action(&crate::paths::tildify(path), move |app: &mut App| app.open_folder(folder.clone()))));
            }
            lines.extend([Cut, Do("More...", "workbench.action.openRecent"), Cut, Do("Clear Recently Opened...", "workbench.action.clearRecentFiles")]);
            self.lines(lines)
        };
        let file = self.lines(vec![
            Do("New Text File", "workbench.action.files.newUntitledFile"),
            Do("New File...", "explorer.newFile"),
            Cut,
            Do("Open File...", "workbench.action.files.openFile"),
            Do("Open Folder...", "workbench.action.files.openFolder"),
            Sub("Open Recent", recent),
            Cut,
            Do("Add Folder to Workspace...", "workbench.action.addRootFolder"),
            Cut,
            On("Save", "workbench.action.files.save", code),
            On("Save As...", "workbench.action.files.saveAs", code),
            On("Save All", "workbench.action.files.saveAll", self.documents.values().any(|d| d.is_dirty())),
            Cut,
            Tick("Auto Save", "workbench.action.toggleAutoSave", self.config.str("files.autoSave") != "off"),
            Sub("Preferences", self.preference_choices()),
            Cut,
            On("Revert File", "workbench.action.files.revert", code),
            On("Close Editor", "workbench.action.closeActiveEditor", self.group().tab().is_some()),
            On("Close Folder", "workbench.action.closeFolder", !self.folders.is_empty()),
            Cut,
            Do("Quit", "ttycode.quit"),
        ]);
        let edit = self.lines(vec![
            Do("Undo", "undo"),
            Do("Redo", "redo"),
            Cut,
            Do("Cut", "editor.action.clipboardCutAction"),
            Do("Copy", "editor.action.clipboardCopyAction"),
            Do("Paste", "editor.action.clipboardPasteAction"),
            Cut,
            Do("Find", "actions.find"),
            Do("Replace", "editor.action.startFindReplaceAction"),
            Cut,
            Do("Find in Files", "workbench.action.findInFiles"),
            Do("Replace in Files", "workbench.action.replaceInFiles"),
            Cut,
            Do("Toggle Line Comment", "editor.action.commentLine"),
            Do("Toggle Block Comment", "editor.action.blockComment"),
            Do("Emmet: Expand Abbreviation", "editor.emmet.action.expandAbbreviation"),
        ]);
        let by_ctrl = self.config.str("editor.multiCursorModifier") == "ctrlCmd";
        let selection = self.lines(vec![
            Do("Select All", "editor.action.selectAll"),
            Do("Expand Selection", "editor.action.smartSelect.expand"),
            Do("Shrink Selection", "editor.action.smartSelect.shrink"),
            Cut,
            Do("Copy Line Up", "editor.action.copyLinesUpAction"),
            Do("Copy Line Down", "editor.action.copyLinesDownAction"),
            Do("Move Line Up", "editor.action.moveLinesUpAction"),
            Do("Move Line Down", "editor.action.moveLinesDownAction"),
            Do("Duplicate Selection", "editor.action.duplicateSelection"),
            Cut,
            Do("Add Cursor Above", "editor.action.insertCursorAbove"),
            Do("Add Cursor Below", "editor.action.insertCursorBelow"),
            Do("Add Cursors to Line Ends", "editor.action.insertCursorAtEndOfEachLineSelected"),
            Do("Add Next Occurrence", "editor.action.addSelectionToNextFindMatch"),
            Do("Add Previous Occurrence", "editor.action.addSelectionToPreviousFindMatch"),
            Do("Select All Occurrences", "editor.action.selectHighlights"),
            Cut,
            Do(if by_ctrl { "Switch to Alt+Click for Multi-Cursor" } else { "Switch to Ctrl+Click for Multi-Cursor" }, "workbench.action.toggleMultiCursorModifier"),
            Tick("Column Selection Mode", "editor.action.toggleColumnSelection", self.on("editor.columnSelection")),
        ]);
        let appearance = self.lines(vec![
            Tick("Full Screen", "workbench.action.toggleFullScreen", self.full),
            Tick("Zen Mode", "workbench.action.toggleZenMode", self.in_zen()),
            Tick("Centered Layout", "workbench.action.toggleCenteredLayout", self.centered),
            Cut,
            Tick("Primary Side Bar", "workbench.action.toggleSidebarVisibility", self.sidebar.visible),
            Tick("Secondary Side Bar", "workbench.action.toggleAuxiliaryBar", self.parts.second.visible),
            Tick("Status Bar", "workbench.action.toggleStatusbarVisibility", self.on("workbench.statusBar.visible")),
            Tick("Panel", "workbench.action.togglePanel", self.panel.visible),
            Cut,
            Do(self.side_label(), "workbench.action.toggleSidebarPosition"),
            Sub("Activity Bar Position", self.activity_places()),
            Sub("Panel Position", self.panel_places()),
            Sub("Align Panel", self.panel_alignments()),
            Sub("Tab Bar", self.tab_bar_choices()),
            Sub("Editor Actions Position", self.editor_action_places()),
            Cut,
            Tick("Minimap", "editor.action.toggleMinimap", self.on("editor.minimap.enabled")),
            Tick("Breadcrumbs", "breadcrumbs.toggle", self.on("breadcrumbs.enabled")),
            Tick("Sticky Scroll", "editor.action.toggleStickyScroll", self.on("editor.stickyScroll.enabled")),
            Tick("Render Whitespace", "editor.action.toggleRenderWhitespace", self.config.str("editor.renderWhitespace") != "none"),
            Tick("Render Control Characters", "editor.action.toggleRenderControlCharacter", self.on("editor.renderControlCharacters")),
        ]);
        let editor_layout = self.lines(vec![
            Do("Split Up", "workbench.action.splitEditorUp"),
            Do("Split Down", "workbench.action.splitEditorDown"),
            Do("Split Left", "workbench.action.splitEditorLeft"),
            Do("Split Right", "workbench.action.splitEditorRight"),
            Cut,
            Do("Single", "workbench.action.editorLayoutSingle"),
            Do("Two Columns", "workbench.action.editorLayoutTwoColumns"),
            Do("Three Columns", "workbench.action.editorLayoutThreeColumns"),
            Do("Two Rows", "workbench.action.editorLayoutTwoRows"),
            Do("Three Rows", "workbench.action.editorLayoutThreeRows"),
            Do("Grid (2x2)", "workbench.action.editorLayoutTwoByTwoGrid"),
            Do("Two Rows Right", "workbench.action.editorLayoutTwoRowsRight"),
            Do("Two Columns Bottom", "workbench.action.editorLayoutTwoColumnsBottom"),
            Cut,
            Do("Flip Layout", "workbench.action.toggleEditorGroupLayout"),
        ]);
        let view = self.lines(vec![
            Do("Command Palette...", "workbench.action.showCommands"),
            Do("Open View...", "workbench.action.quickOpenView"),
            Cut,
            Sub("Appearance", appearance),
            Sub("Editor Layout", editor_layout),
            Cut,
            Do("Explorer", "workbench.view.explorer"),
            Do("Search", "workbench.view.search"),
            Do("Source Control", "workbench.view.scm"),
            Do("Extensions", "workbench.view.extensions"),
            Cut,
            Do("Problems", "workbench.actions.view.problems"),
            Do("Output", "workbench.action.output.toggleOutput"),
            Do("Terminal", "workbench.action.terminal.toggleTerminal"),
            Cut,
            Tick("Word Wrap", "editor.action.toggleWordWrap", self.active().is_some_and(|(v, _)| v.wrap.unwrap_or(self.config.str("editor.wordWrap") != "off"))),
        ]);
        let switch_editor = self.lines(vec![
            Do("Next Editor", "workbench.action.nextEditor"),
            Do("Previous Editor", "workbench.action.previousEditor"),
            Cut,
            Do("Next Used Editor", "workbench.action.openNextRecentlyUsedEditor"),
            Do("Previous Used Editor", "workbench.action.openPreviousRecentlyUsedEditor"),
            Cut,
            Do("Next Editor in Group", "workbench.action.nextEditorInGroup"),
            Do("Previous Editor in Group", "workbench.action.previousEditorInGroup"),
            Cut,
            Do("Next Used Editor in Group", "workbench.action.openNextRecentlyUsedEditorInGroup"),
            Do("Previous Used Editor in Group", "workbench.action.openPreviousRecentlyUsedEditorInGroup"),
        ]);
        let count = self.groups.len();
        let switch_group = self.lines(vec![
            Do("Group 1", "workbench.action.focusFirstEditorGroup"),
            Do("Group 2", "workbench.action.focusSecondEditorGroup"),
            On("Group 3", "workbench.action.focusThirdEditorGroup", count > 1),
            On("Group 4", "workbench.action.focusFourthEditorGroup", count > 2),
            On("Group 5", "workbench.action.focusFifthEditorGroup", count > 3),
            Cut,
            On("Next Group", "workbench.action.focusNextGroup", several),
            On("Previous Group", "workbench.action.focusPreviousGroup", several),
            Cut,
            On("Group Left", "workbench.action.focusLeftGroup", several),
            On("Group Right", "workbench.action.focusRightGroup", several),
            On("Group Above", "workbench.action.focusAboveGroup", several),
            On("Group Below", "workbench.action.focusBelowGroup", several),
        ]);
        let go = self.lines(vec![
            On("Back", "workbench.action.navigateBack", self.history.can_go(true)),
            On("Forward", "workbench.action.navigateForward", self.history.can_go(false)),
            Do("Last Edit Location", "workbench.action.navigateToLastEditLocation"),
            Cut,
            Sub("Switch Editor", switch_editor),
            Sub("Switch Group", switch_group),
            Cut,
            Do("Go to File...", "workbench.action.quickOpen"),
            Do("Go to Symbol in Workspace...", "workbench.action.showAllSymbols"),
            Cut,
            Do("Go to Symbol in Editor...", "workbench.action.gotoSymbol"),
            Do("Go to Definition", "editor.action.revealDefinition"),
            Do("Go to Declaration", "editor.action.revealDeclaration"),
            Do("Go to Type Definition", "editor.action.goToTypeDefinition"),
            Do("Go to Implementations", "editor.action.goToImplementation"),
            Do("Go to References", "editor.action.goToReferences"),
            Cut,
            Do("Go to Line/Column...", "workbench.action.gotoLine"),
            Do("Go to Bracket", "editor.action.jumpToBracket"),
            Cut,
            Do("Next Problem", "editor.action.marker.nextInFiles"),
            Do("Previous Problem", "editor.action.marker.prevInFiles"),
            Cut,
            Do("Next Change", "editor.action.dirtydiff.next"),
            Do("Previous Change", "editor.action.dirtydiff.previous"),
        ]);
        let running = self.terminals.all.iter().any(|t| t.runs_task());
        let terminal = self.lines(vec![
            Do("New Terminal", "workbench.action.terminal.new"),
            On("Split Terminal", "workbench.action.terminal.split", !self.terminals.all.is_empty()),
            Cut,
            Do("Run Task...", "workbench.action.tasks.runTask"),
            Do("Run Build Task...", "workbench.action.tasks.build"),
            Do("Run Active File", "workbench.action.terminal.runActiveFile"),
            Do("Run Selected Text", "workbench.action.terminal.runSelectedText"),
            Cut,
            On("Show Running Tasks...", "workbench.action.tasks.showTasks", running),
            On("Restart Running Task...", "workbench.action.tasks.restartTask", running),
            On("Terminate Task...", "workbench.action.tasks.terminate", running),
            Cut,
            Do("Configure Tasks...", "workbench.action.tasks.configureTaskRunner"),
            Do("Configure Default Build Task...", "workbench.action.tasks.configureDefaultBuildTask"),
        ]);
        let help = self.lines(vec![
            Do("Welcome", "workbench.action.openWalkthrough"),
            Do("Show All Commands", "workbench.action.showCommands"),
            Cut,
            Do("Keyboard Shortcuts Reference", "workbench.action.keybindingsReference"),
            Cut,
            Do("About", "workbench.action.showAboutDialog"),
        ]);
        let entries = self.lines(vec![
            Sub("File", file),
            Sub("Edit", edit),
            Sub("Selection", selection),
            Sub("View", view),
            Sub("Go", go),
            Sub("Terminal", terminal),
            Sub("Help", help),
        ]);
        let at = if self.layout.activity.w > 0.0 { (self.layout.activity.right() - 6.0, self.layout.title.bottom() + 6.0) } else { (self.layout.sidebar.x + 42.0, self.layout.title.bottom() + 6.0) };
        self.open_menu(Menu::new(at, entries).main());
    }

    // The status bar.

    pub fn status_menu(&mut self) {
        let mut lines = vec![Do("Hide Status Bar", "workbench.action.toggleStatusbarVisibility"), Cut];
        let names: Vec<(&'static str, bool)> = self.status_names();
        for (name, shown) in names {
            lines.push(Own(Entry::action(name, move |app: &mut App| app.toggle_status_item(name)).checked(shown)));
        }
        if let Some(name) = self.status_item_at(self.mouse.0) {
            lines.extend([Cut, Own(Entry::action(&format!("Hide '{name}'"), move |app: &mut App| app.toggle_status_item(name)))]);
        }
        self.menu_here(lines);
    }

    // The panel.

    pub fn terminal_more(&mut self) {
        self.menu_here(vec![
            Do("Scroll to Previous Command", "workbench.action.terminal.scrollToPreviousCommand"),
            Do("Scroll to Next Command", "workbench.action.terminal.scrollToNextCommand"),
            Cut,
            Do("Clear Terminal", "workbench.action.terminal.clear"),
            Do("Run Active File", "workbench.action.terminal.runActiveFile"),
            Do("Run Selected Text", "workbench.action.terminal.runSelectedText"),
            Cut,
            Do("Go to Recent Directory...", "workbench.action.terminal.goToRecentDirectory"),
            Do("Run Recent Command...", "workbench.action.terminal.runRecentCommand"),
        ]);
    }

    /// The menu beside the button for a new terminal: the shells there are.
    pub fn terminal_profiles(&mut self) {
        let mut lines = vec![
            Do("New Terminal", "workbench.action.terminal.new"),
            Do("New Terminal Window", "workbench.action.terminal.newInNewWindow"),
            Do("Split Terminal", "workbench.action.terminal.split"),
            Cut,
        ];
        let named = self.config.get(if cfg!(target_os = "macos") { "terminal.integrated.defaultProfile.osx" } else { "terminal.integrated.defaultProfile.linux" }).as_str().map(str::to_string);
        let mut beside = Vec::new();
        for profile in self.profiles() {
            let label = if named.as_ref() == Some(&profile.name) { format!("{} (Default)", profile.name) } else { profile.name.clone() };
            let (own, other) = (profile.clone(), profile);
            lines.push(Own(Entry::action(&label, move |app: &mut App| app.new_shell(&own, false))));
            beside.push(Entry::action(&label, move |app: &mut App| app.new_shell(&other, true)));
        }
        lines.extend([
            Sub("Split Terminal with Profile", beside),
            Cut,
            Do("Configure Terminal Settings", "workbench.action.terminal.openSettings"),
            Do("Select Default Profile", "workbench.action.terminal.selectDefaultShell"),
            Cut,
            Do("Run Task...", "workbench.action.tasks.runTask"),
            Do("Configure Tasks...", "workbench.action.tasks.configureTaskRunner"),
        ]);
        self.menu_here(lines);
    }

    /// The menu of a terminal's text.
    pub fn terminal_menu(&mut self, id: u32) {
        self.press_terminal(id);
        let lines = vec![
            Do("Copy", "workbench.action.terminal.copySelection"),
            Do("Copy as HTML", "workbench.action.terminal.copySelectionAsHtml"),
            Do("Paste", "workbench.action.terminal.paste"),
            Do("Select All", "workbench.action.terminal.selectAll"),
            Cut,
            Do("Clear", "workbench.action.terminal.clear"),
            Cut,
            Do("Kill Terminal", "workbench.action.terminal.killViewOrEditor"),
            Cut,
            Do("Toggle Size to Content Width", "workbench.action.terminal.sizeToContentWidth"),
        ];
        self.menu_here(lines);
    }

    /// The menu of the line that stays at the top of a terminal.
    pub fn stuck_menu(&mut self, id: u32) {
        self.press_terminal(id);
        self.menu_here(vec![Tick("Sticky Scroll", "workbench.action.terminal.toggleStickyScroll", true)]);
    }

    /// The menu of a terminal's name.
    pub fn terminal_tab_menu(&mut self, id: u32) {
        let several = self.terminals.choose_for_menu(id);
        let split = self.terminals.group_of(id).is_some_and(|g| self.terminals.groups[g].len() > 1);
        let mut lines = vec![
            Do("Split Terminal", "workbench.action.terminal.splitActiveTab"),
            Do("Move Terminal into Editor Area", "workbench.action.terminal.moveToEditorActiveTab"),
            Cut,
            Do("Change Color...", "workbench.action.terminal.changeColorActiveTab"),
            Do("Change Icon...", "workbench.action.terminal.changeIconActiveTab"),
            Do("Rename...", "workbench.action.terminal.renameActiveTab"),
            Do("Toggle Size to Content Width", "workbench.action.terminal.sizeToContentWidthActiveTab"),
            Cut,
            Do("Kill Terminal", "workbench.action.terminal.killActiveTab"),
            Cut,
        ];
        if several {
            lines.push(Do("Join Terminals", "workbench.action.terminal.joinActiveTab"));
        } else if split {
            lines.push(Do("Unsplit Terminal", "workbench.action.terminal.unsplitActiveTab"));
        }
        self.menu_here(lines);
    }

    // Source control.

    /// The menu behind the `...` of the changes.
    pub fn scm_more(&mut self) {
        let tree = self.scm_tree();
        let sort = self.scm_sort();
        let unfinished = self.repository().and_then(|r| self.scm.repositories.get(r)).is_some_and(|r| r.state.unfinished.is_some());
        let view = self.lines(vec![
            Tick("View as List", "workbench.scm.action.setListViewMode", !tree),
            Tick("View as Tree", "workbench.scm.action.setTreeViewMode", tree),
            Cut,
            Tick("Sort by Name", "workbench.scm.action.setSortKey.name", sort == "name"),
            Tick("Sort by Path", "workbench.scm.action.setSortKey.path", sort == "path"),
            Tick("Sort by Status", "workbench.scm.action.setSortKey.status", sort == "status"),
        ]);
        let commit = self.lines(vec![
            Do("Commit", "git.commit"),
            Do("Commit Staged", "git.commitStaged"),
            Do("Commit All", "git.commitAll"),
            Do("Undo Last Commit", "git.undoCommit"),
            On("Abort Rebase", "git.rebaseAbort", unfinished),
            Cut,
            Do("Commit (Amend)", "git.commitAmend"),
            Do("Commit Staged (Amend)", "git.commitStagedAmend"),
            Do("Commit All (Amend)", "git.commitAllAmend"),
            Cut,
            Do("Commit (Signed Off)", "git.commitSigned"),
            Do("Commit Staged (Signed Off)", "git.commitStagedSigned"),
            Do("Commit All (Signed Off)", "git.commitAllSigned"),
        ]);
        let changes = self.lines(vec![Do("Stage All Changes", "git.stageAll"), Do("Unstage All Changes", "git.unstageAll"), Do("Discard All Changes", "git.cleanAll")]);
        let sync = self.lines(vec![
            Do("Sync", "git.sync"),
            Cut,
            Do("Pull", "git.pull"),
            Do("Pull (Rebase)", "git.pullRebase"),
            Do("Pull from...", "git.pullFrom"),
            Cut,
            Do("Push", "git.push"),
            Do("Push to...", "git.pushTo"),
            Cut,
            Do("Fetch", "git.fetch"),
            Do("Fetch (Prune)", "git.fetchPrune"),
            Do("Fetch From All Remotes", "git.fetchAll"),
        ]);
        let branch = self.lines(vec![
            Do("Merge...", "git.merge"),
            Do("Rebase Branch...", "git.rebase"),
            Cut,
            Do("Create Branch...", "git.branch"),
            Do("Create Branch From...", "git.branchFrom"),
            Cut,
            Do("Rename Branch...", "git.renameBranch"),
            Do("Delete Branch...", "git.deleteBranch"),
            Do("Delete Remote Branch...", "git.deleteRemoteBranch"),
            Cut,
            Do("Publish Branch...", "git.publish"),
        ]);
        let remote = self.lines(vec![Do("Add Remote...", "git.addRemote"), Do("Remove Remote", "git.removeRemote")]);
        let stash = self.lines(vec![
            Do("Stash", "git.stash"),
            Do("Stash (Include Untracked)", "git.stashIncludeUntracked"),
            Do("Stash Staged", "git.stashStaged"),
            Cut,
            Do("Apply Latest Stash", "git.stashApplyLatest"),
            Do("Apply Stash...", "git.stashApply"),
            Cut,
            Do("Pop Latest Stash", "git.stashPopLatest"),
            Do("Pop Stash...", "git.stashPop"),
            Cut,
            Do("Drop Stash...", "git.stashDrop"),
            Do("Drop All Stashes...", "git.stashDropAll"),
            Cut,
            Do("View Stash...", "git.stashView"),
        ]);
        let tags = self.lines(vec![Do("Create Tag...", "git.createTag"), Do("Delete Tag...", "git.deleteTag"), Do("Delete Remote Tag...", "git.deleteRemoteTag"), Cut, Do("Push Tags", "git.pushTags")]);
        self.menu_here(vec![
            if tree { Do("View as List", "workbench.scm.action.setListViewMode") } else { Do("View as Tree", "workbench.scm.action.setTreeViewMode") },
            Cut,
            Sub("View & Sort", view),
            Cut,
            Do("Pull", "git.pull"),
            Do("Push", "git.push"),
            Do("Clone", "git.clone"),
            Do("Checkout to...", "git.checkout"),
            Do("Fetch", "git.fetch"),
            Cut,
            Sub("Commit", commit),
            Sub("Changes", changes),
            Sub("Pull, Push", sync),
            Sub("Branch", branch),
            Sub("Remote", remote),
            Sub("Stash", stash),
            Sub("Tags", tags),
            Cut,
            Do("Show Git Output", "git.showOutput"),
        ]);
    }

    pub fn commit_actions(&mut self) {
        self.menu_here(vec![
            Do("Commit", "git.commit"),
            Do("Commit (Amend)", "git.commitAmend"),
            Cut,
            Do("Commit & Push", "git.commitPush"),
            Do("Commit & Sync", "git.commitSync"),
        ]);
    }

    /// Runs a command that only menus lead to. False when `id` is not one.
    pub fn menu_command(&mut self, id: &str) -> bool {
        let write = |app: &mut App, key: &str, value: &str| app.write_setting(key, json!(value));
        match id {
            "workbench.action.activityBarLocation.default" => write(self, "workbench.activityBar.location", "default"),
            "workbench.action.activityBarLocation.top" => write(self, "workbench.activityBar.location", "top"),
            "workbench.action.activityBarLocation.bottom" => write(self, "workbench.activityBar.location", "bottom"),
            "workbench.action.activityBarLocation.hide" => write(self, "workbench.activityBar.location", "hidden"),
            "workbench.action.showMultipleEditorTabs" => write(self, "workbench.editor.showTabs", "multiple"),
            "workbench.action.showEditorTab" => write(self, "workbench.editor.showTabs", "single"),
            "workbench.action.hideEditorTabs" => write(self, "workbench.editor.showTabs", "none"),
            "workbench.action.editorActionsDefault" => write(self, "workbench.editor.editorActionsLocation", "default"),
            "workbench.action.editorActionsTitleBar" => write(self, "workbench.editor.editorActionsLocation", "titleBar"),
            "workbench.action.hideEditorActions" => write(self, "workbench.editor.editorActionsLocation", "hidden"),
            "workbench.action.toggleKeepEditors" => {
                let on = self.on("workbench.editor.enablePreview");
                self.write_setting("workbench.editor.enablePreview", json!(!on));
            }
            "editor.action.toggleRenderControlCharacter" => {
                let on = self.on("editor.renderControlCharacters");
                self.write_setting("editor.renderControlCharacters", json!(!on));
            }
            "workbench.action.toggleMultiCursorModifier" => {
                let other = if self.config.str("editor.multiCursorModifier") == "ctrlCmd" { "alt" } else { "ctrlCmd" };
                write(self, "editor.multiCursorModifier", other);
            }
            "leaveEditorMessage" => self.said = None,
            "ttycode.hideEmptyHint" => write(self, "workbench.editor.empty.hint", "hidden"),
            "git.blameStatusBarItem.viewCommit" => self.show_blamed(),
            "workbench.action.toggleEditorGroupLock" => self.group_mut().locked ^= true,
            "workbench.action.lockEditorGroup" => self.group_mut().locked = true,
            "workbench.action.unlockEditorGroup" => self.group_mut().locked = false,
            "workbench.explorer.openEditorsView.toggleVisibility" => self.toggle_hidden(super::openeditors::NAME),
            "outline.toggleVisibility" => self.toggle_hidden("outline"),
            "timeline.toggleVisibility" => self.toggle_hidden("timeline"),
            "workbench.scm.repositories.toggleVisibility" => self.toggle_hidden("repositories"),
            "workbench.scm.toggleVisibility" => self.toggle_hidden("changes"),
            "workbench.scm.history.toggleVisibility" => self.toggle_hidden("graph"),
            "ttycode.terminal.profiles" => self.terminal_profiles(),
            "workbench.action.showAboutDialog" => {
                let detail = format!("Version: {}\nVS Code: {}\nOS: {} {}", env!("CARGO_PKG_VERSION"), crate::cli::VSCODE_VERSION, std::env::consts::OS, std::env::consts::ARCH);
                let copied = format!("ttycode\n\n{detail}");
                self.ask("info", "ttycode", &detail, vec![("OK", std::rc::Rc::new(|_: &mut App| {})), ("Copy", std::rc::Rc::new(move |app: &mut App| app.clipboard.write_text(&copied)))]);
            }
            _ => return false,
        }
        true
    }

    pub fn toggle_hidden(&mut self, name: &str) {
        match self.sidebar.hidden.iter().position(|h| h == name) {
            Some(at) => drop(self.sidebar.hidden.remove(at)),
            None => self.sidebar.hidden.push(name.to_string()),
        }
    }

    fn toggle_status_item(&mut self, name: &'static str) {
        match self.hidden_status.iter().position(|h| h == name) {
            Some(at) => drop(self.hidden_status.remove(at)),
            None => self.hidden_status.push(name.to_string()),
        }
    }
}
