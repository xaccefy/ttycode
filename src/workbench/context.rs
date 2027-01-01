//! What `when` clauses can ask about.

use serde_json::Value;

use super::groups::Content;
use super::panel::PanelView;
use super::parts::{Container, Part};
use super::terminal::Terminal;
use super::{App, FieldId, Focus, Viewlet};
use crate::editor::document::Origin;
use crate::keys::when::Context;

impl Context for App {
    fn value(&self, key: &str) -> Value {
        if let Some(setting) = key.strip_prefix("config.") {
            return self.config.get(setting).clone();
        }
        let editor = matches!(self.focus, Focus::Editor | Focus::Output);
        let field = self.focus_is_field();
        let active = self.active();
        let find = self.find.open;
        let list = matches!(self.focus, Focus::TerminalTabs | Focus::Explorer | Focus::Extensions | Focus::Settings | Focus::Keybindings | Focus::Notifications | Focus::List(_));
        let row = || self.tree_in_focus().and_then(|area| self.row_open(area, self.list(area)?.focus?));
        let chosen = || self.tree_in_focus().and_then(|a| self.list(a)).map_or(0, |l| l.chosen.len());
        let shows = |viewlet: Viewlet| self.shows(viewlet);
        let search = matches!(self.focus, Focus::List(super::Area::Search) | Focus::Field(FieldId::Search | FieldId::SearchReplace | FieldId::SearchInclude | FieldId::SearchExclude));
        let terminal = self.focus == Focus::Terminal;
        let node = || self.explorer.focused();
        let on = match key {
            "isLinux" => cfg!(target_os = "linux"),
            "isMac" => cfg!(target_os = "macos"),
            "isWindows" | "isIOS" => false,
            "isWeb" => true,
            // Views of VS Code that could be missing are not.
            "workbench.panel.output.active" | "workbench.panel.markers.view.active" | "workbench.scm.active" | "workbench.view.search.active" | "workbench.explorer.openEditorsView.active" | "terminal.active" => true,
            "openFolderWorkspaceSupport" | "emptyWorkspaceSupport" | "enterMultiRootWorkspaceSupport" | "workspacePlatform" => true,
            _ if key.starts_with("viewContainer.") && key.ends_with(".enabled") => true,
            "canNavigateBack" => self.history.can_go(true),
            "canNavigateForward" => self.history.can_go(false),
            "activeEditorGroupEmpty" => self.group().tabs.is_empty(),
            "historyNavigationWidgetFocus" | "historyNavigationForwardsEnabled" | "historyNavigationBackwardsEnabled" => {
                match self.focus {
                    Focus::Find | Focus::Field(FieldId::Message(_)) => true,
                    // In several lines the arrows move the cursor first.
                    Focus::Field(FieldId::Search) => self.search.field.at_edge(key.contains("Forwards")),
                    Focus::Field(FieldId::SearchReplace) => self.search.replacement.at_edge(key.contains("Forwards")),
                    Focus::Field(FieldId::SearchInclude | FieldId::SearchExclude) => true,
                    _ => false,
                }
            }
            "cursorAtEndOfQuickInputBox" => self.quick.as_ref().is_some_and(|q| q.field.head == q.field.text().len()),
            "editorColumnSelection" => self.config.bool("editor.columnSelection"),
            "focusedView" => {
                return match self.focus {
                    Focus::List(super::Area::Problems) => Value::from("workbench.panel.markers.view"),
                    Focus::List(super::Area::Scm) => Value::from("workbench.scm"),
                    Focus::List(super::Area::Search) => Value::from("workbench.view.search"),
                    Focus::Explorer => Value::from("workbench.explorer.fileView"),
                    _ => Value::Null,
                };
            }
            "textInputFocus" | "inputFocus" => editor && active.is_some() || field,
            "editorTextFocus" => editor && active.is_some(),
            "editorFocus" => (editor || matches!(self.focus, Focus::Find | Focus::Replace)) && active.is_some(),
            "editorReadonly" => self.cannot_edit(),
            "editorHasSelection" => active.is_some_and(|(v, _)| !v.selections.all_empty()),
            "editorHasMultipleSelections" => active.is_some_and(|(v, _)| v.selections.len() > 1),
            "editorTabMovesFocus" => false,
            "editorIsOpen" => self.group().tab().is_some(),
            "activeEditorIsDirty" => self.group().tab().is_some_and(|t| self.tab_dirty(t)),
            "activeEditorIsPinned" => self.group().tab().is_some_and(|t| t.pinned),
            "activeEditorIsNotPreview" => self.group().tab().is_some_and(|t| !t.preview),
            "dirtyWorkingCopies" => self.documents.values().any(|d| d.is_dirty()),
            "groupEditorsCount" => return Value::from(self.group().tabs.len()),
            "multipleEditorGroups" => self.groups.len() > 1,
            "editorPartMultipleEditorGroups" => self.groups.len() > 1,
            "editorLangId" => return active.map_or(Value::Null, |(_, d)| Value::from(d.language.as_str())),
            "resourceLangId" => return active.map_or(Value::Null, |(_, d)| Value::from(d.language.as_str())),
            "resourceScheme" => {
                return active.map_or(Value::Null, |(_, d)| {
                    Value::from(match d.origin {
                        Origin::File(_) => "file",
                        Origin::Virtual { .. } => "git",
                        _ => "untitled",
                    })
                });
            }
            "resourceExtname" => return self.active_path().and_then(|p| p.extension().map(|e| Value::from(format!(".{}", e.to_string_lossy())))).unwrap_or(Value::Null),
            "resourceFilename" => return self.active_path().and_then(|p| p.file_name().map(|e| Value::from(e.to_string_lossy()))).unwrap_or(Value::Null),
            "activeEditor" => {
                return self.group().tab().map_or(Value::Null, |t| {
                    Value::from(match &t.content {
                        Content::Code(_) => "workbench.editors.files.textFileEditor",
                        Content::Diff(_) => "workbench.editors.textDiffEditor",
                        Content::Multi(_) => "multiDiffEditor",
                        Content::Settings(_) => "workbench.editor.settings2",
                        Content::Keybindings(_) => "workbench.editor.keybindings",
                        _ => "other",
                    })
                });
            }
            "isInDiffEditor" | "textCompareEditorActive" | "textCompareEditorVisible" => matches!(self.group().tab().map(|t| &t.content), Some(Content::Diff(_))),
            // Comparisons have none: their changes are not those beside the text of a file.
            "quickDiffDecorationCount" => {
                let plain = matches!(self.group().tab().map(|t| &t.content), Some(Content::Code(_)));
                return Value::from(active.filter(|_| plain).map_or(0, |(_, d)| d.known_changes().len()));
            }
            "mergeConflictsCount" => return Value::from(self.conflict_count()),
            "inMultiDiffEditor" => self.multi().is_some(),
            "multiDiffEditorAllCollapsed" => self.multi().is_some_and(|m| m.all_collapsed()),
            "isInDiffLeftEditor" | "isInDiffRightEditor" => match self.group().tab().map(|t| &t.content) {
                Some(Content::Diff(diff)) => diff.on_old == key.contains("Left"),
                _ => false,
            },
            "inSettingsEditor" => self.modal.is_some() || matches!(self.group().tab().map(|t| &t.content), Some(Content::Settings(_))),
            "editorPartModal" => self.modal.is_some(),
            "inKeybindings" => matches!(self.group().tab().map(|t| &t.content), Some(Content::Keybindings(_))) && matches!(self.focus, Focus::Keybindings | Focus::KeybindingsField | Focus::KeybindingsWhen),
            "whenFocus" => self.focus == Focus::KeybindingsWhen,
            "inKeybindingsSearch" => self.focus == Focus::KeybindingsField,
            "keybindingFocus" => self.focus == Focus::Keybindings,
            "inSettingsSearch" => self.focus == Focus::SettingsField,
            "settingsTocRowFocus" => self.settings_level().0,
            "settingRowFocus" => self.settings_level().1,
            "settingFirstRowFocus" => self.settings_level().2,
            "findWidgetVisible" => find,
            "findInputFocussed" => self.focus == Focus::Find,
            "replaceInputFocussed" => self.focus == Focus::Replace,
            "inSnippetMode" => active.is_some_and(|(v, _)| v.snippet.is_some()),
            "hasNextTabstop" => active.is_some_and(|(v, _)| v.snippet.as_ref().is_some_and(|s| !s.is_last())),
            "hasPrevTabstop" => active.is_some_and(|(v, _)| v.snippet.as_ref().is_some_and(|s| !s.is_first())),
            "selectionAnchorSet" => active.is_some_and(|(v, _)| v.mark.is_some()),
            "suggestWidgetVisible" => self.suggesting(),
            "hasSnippetCompletions" => self.snippet_before().is_some(),
            "hasOtherSuggestions" => self.has_others(),
            "atEndOfWord" => active.is_some_and(|(v, d)| {
                let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
                word(d.buffer.char_before(v.head())) && !word(d.buffer.char_at(v.head()))
            }),
            "suggestWidgetMultipleSuggestions" => self.suggest.now.as_ref().is_some_and(|s| s.shown.len() > 1),
            "suggestWidgetHasFocusedSuggestion" => self.focused_suggestion().is_some(),
            "suggestionMakesTextEdit" => self.enter_takes(),
            "suggestionHasInsertAndReplaceRange" => self.focused_suggestion().is_some_and(|s| s.replaces_more()),
            "suggestionCanResolve" => self.focused_suggestion().is_some_and(|s| s.has_details()),
            "suggestWidgetDetailsVisible" => self.details_shown(),
            "suggestWidgetDetailsFocused" => self.suggest.now.as_ref().is_some_and(|s| s.look.focused),
            "suggestionInsertMode" => return Value::from(self.config.str_for("editor.suggest.insertMode", active.map_or("", |(_, d)| &d.language))),
            "acceptSuggestionOnEnter" => return Value::Bool(self.config.str("editor.acceptSuggestionOnEnter") != "off"),
            "parameterHintsVisible" => self.signature.is_some(),
            "parameterHintsMultipleSignatures" => self.has_signatures() > 1,
            "messageVisible" => self.saying(),
            "renameInputVisible" => self.rename.is_some(),
            "referenceSearchVisible" | "inReferenceSearchEditor" => self.references.hierarchy.is_none() && matches!(&self.zone, Some(z) if matches!(z.what, super::zone::What::Peek { .. })),
            "callHierarchyVisible" => self.hierarchy_shown(false).is_some(),
            "typeHierarchyVisible" => self.hierarchy_shown(true).is_some(),
            "callHierarchyDirection" => return self.hierarchy_shown(false).map_or(Value::Null, |up| Value::from(if up { "incomingCalls" } else { "outgoingCalls" })),
            "typeHierarchyDirection" => return self.hierarchy_shown(true).map_or(Value::Null, |up| Value::from(if up { "supertypes" } else { "subtypes" })),
            "editorHasCallHierarchyProvider" => self.active_can("callHierarchyProvider"),
            "editorHasTypeHierarchyProvider" => self.active_can("typeHierarchyProvider"),
            "markersNavigationVisible" => matches!(&self.zone, Some(z) if matches!(z.what, super::zone::What::Problem(_))),
            "dirtyDiffVisible" => matches!(&self.zone, Some(z) if matches!(z.what, super::zone::What::Change { .. })),
            "editorHoverVisible" => self.hover.now.is_some(),
            "editorHasCompletionItemProvider" => true,
            "editorHasDefinitionProvider" => self.active_can("definitionProvider"),
            "editorHasDeclarationProvider" => self.active_can("declarationProvider"),
            "editorHasImplementationProvider" => self.active_can("implementationProvider"),
            "editorHasTypeDefinitionProvider" => self.active_can("typeDefinitionProvider"),
            "editorHasReferenceProvider" => self.active_can("referencesProvider"),
            "editorHasRenameProvider" => self.active_can("renameProvider"),
            "editorHasHoverProvider" => self.active_can("hoverProvider"),
            "editorHasSignatureHelpProvider" => self.active_can("signatureHelpProvider"),
            "editorHasCodeActionsProvider" => self.active_can("codeActionProvider"),
            "editorHasDocumentFormattingProvider" => self.active_can("documentFormattingProvider"),
            "editorHasDocumentSelectionFormattingProvider" => self.active_can("documentRangeFormattingProvider"),
            "editorHasMultipleDocumentFormattingProvider" => self.several_formatters(false),
            "editorHasMultipleDocumentSelectionFormattingProvider" => self.several_formatters(true),
            "editorHasDocumentSymbolProvider" => self.active_can("documentSymbolProvider"),
            "breadcrumbsActive" => self.focus == Focus::Crumbs,
            "breadcrumbsVisible" => self.config.bool("breadcrumbs.enabled"),
            "breadcrumbsPossible" => matches!(self.group().tab().map(|t| &t.content), Some(Content::Code(_) | Content::Diff(_))),
            "foldingEnabled" => self.config.bool("editor.folding"),
            "inQuickOpen" | "inQuickInput" => self.quick.is_some(),
            "inFilesPicker" => self.quick.as_ref().is_some_and(|q| matches!(q.kind, super::quick::Kind::Anything) && !q.field.text().starts_with(['>', '@', ':', '#', '?'])),
            "inCommandsPicker" => self.quick.as_ref().is_some_and(|q| q.field.text().starts_with('>')),
            "quickInputType" => return if self.quick.is_some() { Value::from("quickPick") } else { Value::Null },
            "listFocus" => list,
            "treeElementCanCollapse" => row() == Some(true),
            "treeElementHasParent" | "treeElementHasChild" => list,
            "treeElementCanExpand" => row() == Some(false),
            "treestickyScrollFocused" => self.tree_in_focus().and_then(|a| self.list(a)).is_some_and(|l| l.stuck.is_some()),
            "listScrollAtBoundary" => {
                return Value::from(match self.tree_in_focus().and_then(|a| self.list(a)).map(|l| (l.at_top(), l.at_bottom())) {
                    Some((true, true)) => "both",
                    Some((true, _)) => "top",
                    Some((_, true)) => "bottom",
                    _ => "none",
                });
            }
            "listMultiSelection" => chosen() > 1,
            "listDoubleSelection" => chosen() == 2,
            "listSupportsMultiselect" => self.many_in_focus(),
            "listSupportsFind" => self.can_find(),
            "treeFindOpen" => self.finding().is_some(),
            "editorHoverFocused" => self.focus == Focus::Hover,
            "stickyScrollFocused" => active.is_some_and(|(v, _)| v.stuck.is_some()),
            "stickyScrollVisible" => self.config.bool("editor.stickyScroll.enabled"),
            "statusBarFocused" => self.focus == Focus::StatusBar,
            "explorerViewletCompressedFocus" => self.focus == Focus::Explorer && self.explorer.focused().is_some_and(|n| n.is_dir && n.label.contains('/')),
            "explorerViewletCompressedLastFocus" => self.explorer.part() == 0,
            "explorerViewletCompressedFirstFocus" => self.explorer.focused().is_some_and(|n| self.explorer.part() + 1 >= n.label.split('/').count()),
            "inSearchEditor" => self.search_page().is_some() && matches!(self.focus, Focus::Editor | Focus::Field(FieldId::Results(_))),
            "listHasSelectionOrFocus" => match self.tree_in_focus().and_then(|a| self.list(a)) {
                Some(own) => own.focus.is_some() || !own.chosen.is_empty(),
                None => list,
            },
            "explorerViewletVisible" => self.shows(Viewlet::Explorer),
            "explorerViewletFocus" | "filesExplorerFocus" => self.focus == Focus::Explorer,
            "foldersViewVisible" => self.shows(Viewlet::Explorer),
            "explorerResourceIsFolder" => node().is_none_or(|n| n.is_dir),
            "explorerResourceIsRoot" => node().is_none_or(|n| self.folders.contains(&n.path)),
            "explorerResourceReadonly" => false,
            "explorerResourceMoveableToTrash" => !self.files.is_remote(),
            "explorerResourceCut" => self.explorer.clipboard.as_ref().is_some_and(|(_, cut)| *cut),
            "fileCopied" => self.explorer.clipboard.is_some(),
            "resourceSelectedForCompare" => self.for_compare.is_some(),
            "scmActiveResourceHasChanges" => self.active_path().is_some_and(|p| self.changed_in_git(&p)),
            "sideBarVisible" => self.sidebar.visible,
            "sideBarFocus" => self.in_sidebar(),
            "searchViewletVisible" | "view.workbench.view.search.visible" => shows(Viewlet::Search),
            "searchViewletFocus" => search,
            "searchInputBoxFocus" => matches!(self.focus, Focus::Field(FieldId::Search | FieldId::Results(0))),
            "replaceInputBoxFocus" => self.focus == Focus::Field(FieldId::SearchReplace),
            "inputBoxFocus" => search && field,
            "patternIncludesInputBoxFocus" => self.focus == Focus::Field(FieldId::SearchInclude),
            "patternExcludesInputBoxFocus" => self.focus == Focus::Field(FieldId::SearchExclude),
            "replaceActive" => self.replaces(),
            "hasSearchResult" => !self.search.found.is_empty(),
            "fileMatchOrMatchFocus" | "fileMatchOrFolderMatchFocus" => self.focus == Focus::List(super::Area::Search),
            "firstMatchFocus" => self.focus == Focus::List(super::Area::Search) && self.list(super::Area::Search).is_some_and(|l| l.focus == Some(0)),
            "matchFocus" => self.search_focus() == Some(super::results::Kind::Match),
            "fileMatchFocus" => self.search_focus() == Some(super::results::Kind::File),
            "folderMatchFocus" | "folderMatchWithResourceFocus" => self.search_focus() == Some(super::results::Kind::Folder),
            "fileMatchOrFolderMatchWithResourceFocus" => matches!(self.search_focus(), Some(super::results::Kind::File | super::results::Kind::Folder)),
            "isEditableItem" => self.search_focus().is_some(),
            "searchState" => return Value::from(if self.search.running.is_some() { "1" } else { "0" }),
            "scmRepository" => matches!(self.focus, Focus::Field(FieldId::Message(_))),
            // The lines of the message are gone through before the messages of other commits.
            "scmInputIsInFirstPosition" | "scmInputIsInLastPosition" => {
                let Focus::Field(FieldId::Message(at)) = self.focus else { return Value::Bool(false) };
                self.scm.repositories.get(at).is_some_and(|r| {
                    let (before, after) = r.message.text().split_at(r.message.head);
                    if key.contains("First") { !before.contains('\n') } else { !after.contains('\n') }
                })
            }
            "gitOpenRepositoryCount" => return Value::from(self.scm.repositories.len()),
            "scmProvider" => return if self.scm.repositories.is_empty() { Value::Null } else { Value::from("git") },
            "terminalFocus" => terminal,
            "terminalFocusInAny" => terminal || self.focus == Focus::Field(FieldId::Terminal),
            "terminalEditorFocus" => terminal && self.terminals.active.is_some_and(|id| self.terminals.in_editor(id)),
            "terminalEditorActive" => matches!(self.group().tab().map(|t| &t.content), Some(Content::Terminal(_))),
            "terminalTabsFocus" => self.focus == Focus::TerminalTabs,
            "terminalTabsSingularSelection" => self.terminals.tabs.chosen.len() < 2,
            "terminalTabsNarrow" => false,
            "terminalCount" => return Value::from(self.terminals.listed().len()),
            "terminalGroupCount" => return Value::from(self.terminals.groups.len()),
            "terminalShellType" => return self.terminals.active().map_or(Value::Null, |t| Value::from(t.shell_name())),
            "terminalHasFixedWidth" => self.terminals.active().is_some_and(Terminal::has_fixed_width),
            "terminalFindFocused" | "terminalFindInputFocused" => self.focus == Focus::Field(FieldId::Terminal),
            "terminalFindVisible" => self.terminals.find.open,
            "outputFilterFocus" => self.focus == Focus::Field(FieldId::Output),
            "problemsFilterFocus" => self.focus == Focus::Field(FieldId::Problems),
            "terminalShellIntegrationEnabled" => self.config.bool("terminal.integrated.shellIntegration.enabled"),
            "taskCommandsRegistered" => true,
            "taskTerminalActive" => self.terminals.active().is_some_and(|t| t.task),
            "inEditorsPicker" => self.quick.as_ref().is_some_and(|q| q.field.text().starts_with("edt ")),
            "editorPartMaximizedEditorGroup" => self.maximized.is_some(),
            "hasWordHighlights" => self.services.occurrences.as_ref().is_some_and(|(of, _, places)| !places.is_empty() && active.is_some_and(|(_, d)| d.id == *of)),
            "supportedCodeAction" => return Value::from(self.supported_fixes()),
            "terminalIsOpen" => !self.terminals.all.is_empty(),
            "terminalProcessSupported" | "terminalHasBeenCreated" => true,
            "terminalAltBufferActive" => self.terminals.alternate(),
            "terminalSplitPaneActive" => self.terminals.is_split(),
            "terminalTextSelected" => self.terminal_selects(),
            "terminalTextSelectedInFocused" => terminal && self.terminal_selects(),
            "panelVisible" => self.panel.visible,
            "panelFocus" => self.in_panel(),
            "activePanel" => {
                return Value::from(match self.view_now(Part::Panel) {
                    Some(Container::Panel(PanelView::Problems)) => "workbench.panel.markers",
                    Some(Container::Panel(PanelView::Output)) => "workbench.panel.output",
                    Some(Container::Panel(PanelView::Terminal)) => "terminal",
                    Some(view) => view.command(),
                    None => "",
                });
            }
            "activeViewlet" => return self.view_now(Part::Side).filter(|_| self.sidebar.visible).map_or(Value::Null, |v| Value::from(v.command())),
            "activeAuxiliary" => return self.view_now(Part::Second).filter(|_| self.parts.second.visible).map_or(Value::Null, |v| Value::from(v.command())),
            "auxiliaryBarVisible" => self.parts.second.visible,
            "auxiliaryBarFocus" => self.focused_part() == Some(Part::Second),
            "auxiliaryBarMaximized" => self.parts.second.maximized && self.parts.second.visible,
            "panelAlignment" => return Value::from(self.parts.alignment),
            "panelMaximized" => self.panel.maximized && self.panel.visible,
            "problemsVisibility" => self.shows(PanelView::Problems),
            "problemFocus" => self.focus == Focus::List(super::Area::Problems),
            "inOutput" => self.focus == Focus::Output,
            "inZenMode" => self.in_zen(),
            "isFullscreen" => self.full,
            "isCenteredLayout" => self.centered,
            "ttycode.transparent" => self.transparent(),
            "workbenchState" => return Value::from(match self.folders.len() { 0 => "empty", 1 => "folder", _ => "workspace" }),
            "workspaceFolderCount" => return Value::from(self.folders.len()),
            "remoteName" => return if self.files.is_remote() { Value::from("ssh-remote") } else { Value::Null },
            "notificationToastsVisible" => self.notifications.in_corner(),
            "notificationCenterVisible" => self.notifications.center,
            "notificationFocus" => self.focus == Focus::Notifications,
            _ => return self.extensions.context(key).unwrap_or(Value::Null),
        };
        Value::Bool(on)
    }
}

impl App {
    pub fn focus_is_field(&self) -> bool {
        matches!(
            self.focus,
            Focus::Quick | Focus::Naming | Focus::Find | Focus::Replace | Focus::ExtensionsField | Focus::SettingsField | Focus::KeybindingsField | Focus::KeybindingsWhen | Focus::Field(_)
        ) || self.focus == Focus::Settings && self.editing_setting()
    }

    pub fn in_sidebar(&self) -> bool {
        self.focused_part() == Some(Part::Side)
    }

    pub fn in_panel(&self) -> bool {
        self.focused_part() == Some(Part::Panel)
    }
}
