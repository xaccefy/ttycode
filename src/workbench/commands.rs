//! Every command by the name VS Code gives it, for shortcuts, menus and the palette.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::{Value, json};

use super::documents::Show;
use super::groups::{Content, Side};
use super::parts::{Container, Part};
use super::quick::Item;
use super::{App, Focus, Viewlet, fuzzy};
use crate::editor::edit::Editor;
use crate::keys::when::{Context, When};
use crate::text::buffer::Eol;
use crate::text::encoding;

/// A command as the palette lists it: id, title, and when it can be used.
pub struct Command {
    pub id: &'static str,
    pub title: &'static str,
    pub when: &'static str,
}

pub const fn command(id: &'static str, title: &'static str) -> Command {
    Command { id, title, when: "" }
}

pub const fn when(id: &'static str, title: &'static str, when: &'static str) -> Command {
    Command { id, title, when }
}

/// All of them.
pub fn all() -> impl Iterator<Item = &'static Command> {
    COMMANDS.iter().chain(super::gitcommands::COMMANDS)
}

const TEXT: &str = "editorIsOpen && !editorReadonly";
const OPEN: &str = "editorIsOpen";

/// The commands of the palette, by the titles VS Code has for them.
pub static COMMANDS: &[Command] = &[
    command("workbench.action.quickOpen", "Go to File..."),
    command("workbench.action.showCommands", "Show All Commands"),
    command("workbench.action.gotoLine", "Go to Line/Column..."),
    command("workbench.action.files.newUntitledFile", "File: New Untitled Text File"),
    command("explorer.newFile", "File: New File..."),
    command("explorer.newFolder", "File: New Folder..."),
    command("workbench.action.files.openFile", "File: Open File..."),
    command("workbench.action.files.openFolder", "File: Open Folder..."),
    command("workbench.action.addRootFolder", "Workspaces: Add Folder to Workspace..."),
    when("workbench.action.closeFolder", "Workspaces: Close Workspace", "workspaceFolderCount != 0"),
    when("workbench.action.files.save", "File: Save", OPEN),
    when("workbench.action.files.saveAs", "File: Save As...", OPEN),
    command("workbench.action.files.saveAll", "Save All"),
    when("workbench.action.files.saveWithoutFormatting", "File: Save without Formatting", OPEN),
    when("workbench.action.files.revert", "File: Revert File", OPEN),
    when("workbench.files.action.compareWithSaved", "File: Compare Active File with Saved", OPEN),
    when("workbench.files.action.compareWithClipboard", "File: Compare Active File with Clipboard", OPEN),
    command("workbench.files.action.compareFileWith", "File: Compare Active File With..."),
    when("workbench.action.files.copyPathOfActiveFile", "File: Copy Path of Active File", OPEN),
    when("copyRelativeFilePath", "File: Copy Relative Path of Active File", OPEN),
    when("workbench.files.action.showActiveFileInExplorer", "File: Reveal Active File in Explorer View", OPEN),
    command("workbench.action.openRecent", "File: Open Recent..."),
    command("workbench.action.toggleAutoSave", "File: Toggle Auto Save"),
    when("workbench.action.closeActiveEditor", "View: Close Editor", OPEN),
    when("workbench.action.closeOtherEditors", "View: Close Other Editors in Group", OPEN),
    when("workbench.action.closeEditorsToTheRight", "View: Close Editors to the Right in Group", OPEN),
    when("workbench.action.closeEditorsToTheLeft", "View: Close Editors to the Left in Group", OPEN),
    when("workbench.action.closeEditorsInOtherGroups", "View: Close Editors in Other Groups", OPEN),
    command("workbench.action.closeAllGroups", "View: Close All Editor Groups"),
    when("workbench.action.closeUnmodifiedEditors", "View: Close Saved Editors in Group", OPEN),
    when("workbench.action.closeEditorsInGroup", "View: Close All Editors in Group", OPEN),
    command("workbench.action.closeAllEditors", "View: Close All Editors"),
    command("workbench.action.reopenClosedEditor", "View: Reopen Closed Editor"),
    when("workbench.action.keepEditor", "View: Keep Editor", OPEN),
    when("workbench.action.pinEditor", "View: Pin Editor", OPEN),
    when("workbench.action.unpinEditor", "View: Unpin Editor", OPEN),
    command("workbench.action.nextEditor", "View: Open Next Editor"),
    command("workbench.action.previousEditor", "View: Open Previous Editor"),
    command("workbench.action.navigateBack", "Go Back"),
    command("workbench.action.navigateForward", "Go Forward"),
    command("workbench.action.splitEditor", "View: Split Editor"),
    command("workbench.action.splitEditorRight", "View: Split Editor Right"),
    command("workbench.action.splitEditorLeft", "View: Split Editor Left"),
    command("workbench.action.splitEditorUp", "View: Split Editor Up"),
    command("workbench.action.splitEditorDown", "View: Split Editor Down"),
    command("workbench.action.focusNextGroup", "View: Focus Next Editor Group"),
    command("workbench.action.focusPreviousGroup", "View: Focus Previous Editor Group"),
    command("workbench.action.focusFirstEditorGroup", "View: Focus First Editor Group"),
    command("workbench.action.focusLastEditorGroup", "View: Focus Last Editor Group"),
    command("workbench.action.focusLeftGroup", "View: Focus Left Editor Group"),
    command("workbench.action.focusRightGroup", "View: Focus Right Editor Group"),
    command("workbench.action.focusAboveGroup", "View: Focus Editor Group Above"),
    command("workbench.action.focusBelowGroup", "View: Focus Editor Group Below"),
    command("workbench.action.moveEditorToNextGroup", "View: Move Editor into Next Group"),
    command("workbench.action.moveEditorToPreviousGroup", "View: Move Editor into Previous Group"),
    command("workbench.action.moveEditorToFirstGroup", "View: Move Editor into First Group"),
    command("workbench.action.moveEditorToLastGroup", "View: Move Editor into Last Group"),
    command("workbench.action.moveEditorToLeftGroup", "View: Move Editor into Left Group"),
    command("workbench.action.moveEditorToRightGroup", "View: Move Editor into Right Group"),
    command("workbench.action.moveEditorToAboveGroup", "View: Move Editor into Group Above"),
    command("workbench.action.moveEditorToBelowGroup", "View: Move Editor into Group Below"),
    command("workbench.action.splitEditorToNextGroup", "View: Split Editor into Next Group"),
    command("workbench.action.splitEditorToPreviousGroup", "View: Split Editor into Previous Group"),
    command("workbench.action.splitEditorToFirstGroup", "View: Split Editor into First Group"),
    command("workbench.action.splitEditorToLastGroup", "View: Split Editor into Last Group"),
    command("workbench.action.splitEditorToLeftGroup", "View: Split Editor into Left Group"),
    command("workbench.action.splitEditorToRightGroup", "View: Split Editor into Right Group"),
    command("workbench.action.splitEditorToAboveGroup", "View: Split Editor into Group Above"),
    command("workbench.action.splitEditorToBelowGroup", "View: Split Editor into Group Below"),
    command("workbench.action.moveActiveEditorGroupLeft", "View: Move Editor Group Left"),
    command("workbench.action.moveActiveEditorGroupRight", "View: Move Editor Group Right"),
    command("workbench.action.moveActiveEditorGroupUp", "View: Move Editor Group Up"),
    command("workbench.action.moveActiveEditorGroupDown", "View: Move Editor Group Down"),
    command("workbench.action.joinTwoGroups", "View: Join Editor Group with Next Group"),
    command("workbench.action.joinAllGroups", "View: Join All Editor Groups"),
    command("workbench.action.toggleEditorGroupLayout", "Toggle Vertical/Horizontal Editor Layout"),
    when("workbench.action.toggleMaximizeEditorGroup", "View: Toggle Maximize Editor Group", "multipleEditorGroups"),
    when("workbench.action.minimizeOtherEditors", "View: Expand Editor Group", "multipleEditorGroups"),
    when("workbench.action.minimizeOtherEditorsHideSidebar", "View: Expand Editor Group and Hide Side Bars", "multipleEditorGroups"),
    when("workbench.action.toggleEditorWidths", "View: Toggle Editor Group Sizes", "multipleEditorGroups"),
    command("workbench.action.editorLayoutSingle", "View: Single Column Editor Layout"),
    command("workbench.action.editorLayoutTwoColumns", "View: Two Columns Editor Layout"),
    command("workbench.action.editorLayoutThreeColumns", "View: Three Columns Editor Layout"),
    command("workbench.action.editorLayoutTwoRows", "View: Two Rows Editor Layout"),
    command("workbench.action.editorLayoutThreeRows", "View: Three Rows Editor Layout"),
    command("workbench.action.editorLayoutTwoByTwoGrid", "View: Grid Editor Layout (2x2)"),
    command("workbench.action.editorLayoutTwoRowsRight", "View: Two Rows Right Editor Layout"),
    command("workbench.action.editorLayoutTwoColumnsBottom", "View: Two Columns Bottom Editor Layout"),
    command("workbench.action.showAllEditors", "File: Show All Editors By Appearance"),
    command("workbench.action.showAllEditorsByMostRecentlyUsed", "View: Show All Editors By Most Recently Used"),
    command("workbench.action.showEditorsInActiveGroup", "View: Show Editors in Active Group By Most Recently Used"),
    command("workbench.action.navigateToLastEditLocation", "Go to Last Edit Location"),
    command("workbench.action.focusNextPart", "View: Focus Next Part"),
    command("workbench.action.focusPreviousPart", "View: Focus Previous Part"),
    command("workbench.action.quickOpenView", "View: Open View"),
    command("workbench.action.evenEditorWidths", "View: Reset Editor Group Sizes"),
    command("workbench.view.explorer", "View: Show Explorer"),
    command("workbench.view.extensions", "View: Show Extensions"),
    command("workbench.action.toggleSidebarVisibility", "View: Toggle Primary Side Bar Visibility"),
    command("workbench.action.toggleSidebarPosition", "View: Toggle Primary Side Bar Position"),
    command("workbench.action.toggleStatusbarVisibility", "View: Toggle Status Bar Visibility"),
    command("workbench.action.toggleZenMode", "View: Toggle Zen Mode"),
    command("workbench.action.customizeLayout", "View: Customize Layout..."),
    command("workbench.action.zoomIn", "View: Zoom In"),
    command("workbench.action.zoomOut", "View: Zoom Out"),
    command("workbench.action.zoomReset", "View: Reset Zoom"),
    command("editor.action.fontZoomIn", "Increase Editor Font Size"),
    command("editor.action.fontZoomOut", "Decrease Editor Font Size"),
    command("editor.action.fontZoomReset", "Reset Editor Font Size"),
    command("workbench.action.openSettings", "Preferences: Open Settings (UI)"),
    command("workbench.action.openSettingsJson", "Preferences: Open User Settings (JSON)"),
    command("workbench.action.openGlobalKeybindings", "Preferences: Open Keyboard Shortcuts"),
    command("workbench.action.openGlobalKeybindingsFile", "Preferences: Open Keyboard Shortcuts (JSON)"),
    command("workbench.action.selectTheme", "Preferences: Color Theme"),
    command("workbench.action.selectProductIconTheme", "Preferences: Product Icon Theme"),
    command("workbench.action.toggleLightDarkThemes", "Preferences: Toggle between Light/Dark Themes"),
    command("workbench.action.browseColorThemesInMarketplace", "Preferences: Browse Color Themes in Marketplace"),
    command("workbench.action.generateColorTheme", "Developer: Generate Color Theme From Current Settings"),
    command("workbench.action.reloadWindow", "Developer: Reload Window"),
    when("editor.action.inspectTMScopes", "Developer: Inspect Editor Tokens and Scopes", OPEN),
    when("workbench.action.editor.changeLanguageMode", "Change Language Mode", OPEN),
    when("workbench.action.editor.changeEOL", "Change End of Line Sequence", OPEN),
    when("workbench.action.editor.changeEncoding", "Change File Encoding", OPEN),
    when("editor.action.indentUsingSpaces", "Indent Using Spaces", TEXT),
    when("editor.action.indentUsingTabs", "Indent Using Tabs", TEXT),
    when("editor.action.detectIndentation", "Detect Indentation from Content", OPEN),
    when("editor.action.indentationToSpaces", "Convert Indentation to Spaces", TEXT),
    when("editor.action.indentationToTabs", "Convert Indentation to Tabs", TEXT),
    when("editor.action.reindentlines", "Reindent Lines", TEXT),
    when("editor.action.reindentselectedlines", "Reindent Selected Lines", TEXT),
    when("actions.find", "Find", OPEN),
    when("editor.action.startFindReplaceAction", "Replace", TEXT),
    when("editor.action.nextMatchFindAction", "Find Next", OPEN),
    when("editor.action.previousMatchFindAction", "Find Previous", OPEN),
    when("undo", "Undo", TEXT),
    when("redo", "Redo", TEXT),
    when("cursorUndo", "Cursor Undo", OPEN),
    when("editor.action.selectAll", "Select All", OPEN),
    when("editor.action.clipboardCutAction", "Cut", TEXT),
    when("editor.action.clipboardCopyAction", "Copy", OPEN),
    when("editor.action.clipboardPasteAction", "Paste", TEXT),
    when("editor.action.commentLine", "Toggle Line Comment", TEXT),
    when("editor.action.addCommentLine", "Add Line Comment", TEXT),
    when("editor.action.removeCommentLine", "Remove Line Comment", TEXT),
    when("editor.action.blockComment", "Toggle Block Comment", TEXT),
    when("editor.action.indentLines", "Indent Line", TEXT),
    when("editor.action.outdentLines", "Outdent Line", TEXT),
    when("editor.action.moveLinesUpAction", "Move Line Up", TEXT),
    when("editor.action.moveLinesDownAction", "Move Line Down", TEXT),
    when("editor.action.copyLinesUpAction", "Copy Line Up", TEXT),
    when("editor.action.copyLinesDownAction", "Copy Line Down", TEXT),
    when("editor.action.duplicateSelection", "Duplicate Selection", TEXT),
    when("editor.action.deleteLines", "Delete Line", TEXT),
    when("editor.action.insertLineAfter", "Insert Line Below", TEXT),
    when("editor.action.insertLineBefore", "Insert Line Above", TEXT),
    when("editor.action.joinLines", "Join Lines", TEXT),
    when("editor.action.transposeLetters", "Transpose Letters", TEXT),
    when("editor.action.sortLinesAscending", "Sort Lines Ascending", TEXT),
    when("editor.action.sortLinesDescending", "Sort Lines Descending", TEXT),
    when("editor.action.reverseLines", "Reverse lines", TEXT),
    when("editor.action.removeDuplicateLines", "Delete Duplicate Lines", TEXT),
    when("editor.action.trimTrailingWhitespace", "Trim Trailing Whitespace", TEXT),
    when("editor.action.transformToUppercase", "Transform to Uppercase", TEXT),
    when("editor.action.transformToLowercase", "Transform to Lowercase", TEXT),
    when("editor.action.transformToTitlecase", "Transform to Title Case", TEXT),
    when("editor.action.transformToSnakecase", "Transform to Snake Case", TEXT),
    when("editor.action.transformToCamelcase", "Transform to Camel Case", TEXT),
    when("editor.action.transformToPascalcase", "Transform to Pascal Case", TEXT),
    when("editor.action.transformToKebabcase", "Transform to Kebab Case", TEXT),
    when("editor.action.insertCursorAbove", "Add Cursor Above", OPEN),
    when("editor.action.insertCursorBelow", "Add Cursor Below", OPEN),
    when("editor.action.insertCursorAtEndOfEachLineSelected", "Add Cursors to Line Ends", OPEN),
    when("editor.action.addSelectionToNextFindMatch", "Add Selection to Next Find Match", OPEN),
    when("editor.action.addSelectionToPreviousFindMatch", "Add Selection to Previous Find Match", OPEN),
    when("editor.action.moveSelectionToNextFindMatch", "Move Last Selection to Next Find Match", OPEN),
    when("editor.action.selectHighlights", "Select All Occurrences of Find Match", OPEN),
    when("editor.action.changeAll", "Change All Occurrences", TEXT),
    when("editor.action.smartSelect.expand", "Expand Selection", OPEN),
    when("editor.action.smartSelect.shrink", "Shrink Selection", OPEN),
    when("editor.action.jumpToBracket", "Go to Bracket", OPEN),
    when("editor.action.selectToBracket", "Select to Bracket", OPEN),
    when("editor.action.setSelectionAnchor", "Set Selection Anchor", OPEN),
    when("editor.action.selectFromAnchorToCursor", "Select from Anchor to Cursor", OPEN),
    when("editor.fold", "Fold", OPEN),
    when("editor.unfold", "Unfold", OPEN),
    when("editor.toggleFold", "Toggle Fold", OPEN),
    when("editor.foldRecursively", "Fold Recursively", OPEN),
    when("editor.unfoldRecursively", "Unfold Recursively", OPEN),
    when("editor.foldAll", "Fold All", OPEN),
    when("editor.unfoldAll", "Unfold All", OPEN),
    when("editor.foldAllBlockComments", "Fold All Block Comments", OPEN),
    when("editor.foldAllMarkerRegions", "Fold All Regions", OPEN),
    when("editor.unfoldAllMarkerRegions", "Unfold All Regions", OPEN),
    when("editor.foldAllExcept", "Fold All Except Selected", OPEN),
    when("editor.foldLevel1", "Fold Level 1", OPEN),
    when("editor.foldLevel2", "Fold Level 2", OPEN),
    when("editor.foldLevel3", "Fold Level 3", OPEN),
    when("editor.foldLevel4", "Fold Level 4", OPEN),
    when("editor.foldLevel5", "Fold Level 5", OPEN),
    when("editor.foldLevel6", "Fold Level 6", OPEN),
    when("editor.foldLevel7", "Fold Level 7", OPEN),
    when("editor.unfoldAllExcept", "Unfold All Except Selected", OPEN),
    when("editor.createFoldingRangeFromSelection", "Create Folding Range from Selection", OPEN),
    when("editor.removeManualFoldingRanges", "Remove Manual Folding Ranges", OPEN),
    when("editor.action.removeBrackets", "Remove Brackets", TEXT),
    command("editor.action.toggleOvertypeInsertMode", "View: Toggle Overtype/Insert Mode"),
    command("editor.action.toggleColumnSelection", "Toggle Column Selection Mode"),
    when("editor.action.wordHighlight.next", "Go to Next Symbol Highlight", "hasWordHighlights"),
    when("editor.action.wordHighlight.prev", "Go to Previous Symbol Highlight", "hasWordHighlights"),
    when("editor.action.showContextMenu", "Show Editor Context Menu", OPEN),
    when("editor.action.toggleWordWrap", "View: Toggle Word Wrap", OPEN),
    command("editor.action.toggleMinimap", "View: Toggle Minimap"),
    command("editor.action.toggleRenderWhitespace", "View: Toggle Render Whitespace"),
    command("editor.action.toggleStickyScroll", "View: Toggle Editor Sticky Scroll"),
    command("breadcrumbs.toggle", "View: Toggle Breadcrumbs"),
    when("breadcrumbs.focus", "Focus Breadcrumbs", "breadcrumbsPossible"),
    when("breadcrumbs.focusAndSelect", "Focus and Select Breadcrumbs", "breadcrumbsPossible"),
    command("workbench.files.action.collapseExplorerFolders", "Collapse Folders in Explorer"),
    command("workbench.files.action.refreshFilesExplorer", "Refresh Explorer"),
    command("workbench.extensions.action.focusExtensionsView", "Extensions: Focus on Extensions View"),
    command("workbench.extensions.action.installExtensions", "Extensions: Install Extensions"),
    command("workbench.extensions.action.installVSIX", "Extensions: Install from VSIX..."),
    command("workbench.extensions.action.install.specificVersion", "Extensions: Install Specific Version of Extension..."),
    command("workbench.extensions.action.installedExtensions", "Extensions: Show Installed Extensions"),
    command("workbench.extensions.action.showPopularExtensions", "Extensions: Show Popular Extensions"),
    command("workbench.extensions.action.recentlyPublishedExtensions", "Extensions: Show Recently Published Extensions"),
    command("workbench.extensions.action.showRecommendedExtensions", "Extensions: Show Recommended Extensions"),
    command("workbench.extensions.action.listBuiltInExtensions", "Extensions: Show Built-in Extensions"),
    command("workbench.extensions.action.extensionUpdates", "Extensions: Show Extension Updates"),
    command("workbench.extensions.action.showEnabledExtensions", "Extensions: Show Enabled Extensions"),
    command("workbench.extensions.action.showDisabledExtensions", "Extensions: Show Disabled Extensions"),
    command("workbench.extensions.action.listWorkspaceUnsupportedExtensions", "Extensions: Show Extensions Unsupported By Workspace"),
    command("workbench.extensions.action.clearExtensionsSearchResults", "Extensions: Clear Extensions Search Results"),
    command("workbench.extensions.action.refreshExtension", "Extensions: Refresh"),
    command("workbench.extensions.action.checkForUpdates", "Extensions: Check for Extension Updates"),
    command("workbench.extensions.action.updateAllExtensions", "Extensions: Update All Extensions"),
    when("workbench.extensions.action.enableAutoUpdate", "Extensions: Enable Auto Update for Extensions", "config.extensions.autoUpdate == off"),
    when("workbench.extensions.action.disableAutoUpdate", "Extensions: Disable Auto Update for Extensions", "config.extensions.autoUpdate != off"),
    command("workbench.extensions.action.enableAll", "Extensions: Enable All Extensions"),
    when("workbench.extensions.action.enableAllWorkspace", "Extensions: Enable All Extensions for this Workspace", "workspaceFolderCount != 0"),
    command("workbench.extensions.action.disableAll", "Extensions: Disable All Installed Extensions"),
    when("workbench.extensions.action.disableAllWorkspace", "Extensions: Disable All Installed Extensions for this Workspace", "workspaceFolderCount != 0"),
    when("workbench.extensions.action.configureWorkspaceFolderRecommendedExtensions", "Extensions: Configure Recommended Extensions (Workspace Folder)", "workspaceFolderCount != 0"),
    command("workbench.extensions.action.showRecommendedKeymapExtensions", "Preferences: Keymaps"),
    command("workbench.extensions.action.showLanguageExtensions", "Preferences: Language Extensions"),
    command("workbench.view.search", "View: Show Search"),
    command("workbench.view.scm", "View: Show Source Control"),
    command("workbench.action.findInFiles", "Search: Find in Files"),
    command("workbench.action.replaceInFiles", "Search: Replace in Files"),
    command("search.action.openNewEditor", "Search Editor: New Search Editor"),
    when("search.action.clearSearchResults", "Search: Clear Search Results", "hasSearchResult"),
    when("search.action.focusNextSearchResult", "Search: Focus Next Search Result", "hasSearchResult"),
    when("search.action.focusPreviousSearchResult", "Search: Focus Previous Search Result", "hasSearchResult"),
    command("workbench.action.togglePanel", "View: Toggle Panel Visibility"),
    command("workbench.action.alignPanelCenter", "View: Set Panel Alignment to Center"),
    command("workbench.action.alignPanelJustify", "View: Set Panel Alignment to Justify"),
    command("workbench.action.alignPanelLeft", "View: Set Panel Alignment to Left"),
    command("workbench.action.alignPanelRight", "View: Set Panel Alignment to Right"),
    command("workbench.action.closeAuxiliaryBar", "View: Hide Secondary Side Bar"),
    command("workbench.action.focusAuxiliaryBar", "View: Focus into Secondary Side Bar"),
    when("workbench.action.maximizeAuxiliaryBar", "View: Maximize Secondary Side Bar", "!auxiliaryBarMaximized"),
    when("workbench.action.restoreAuxiliaryBar", "View: Restore Secondary Side Bar", "auxiliaryBarMaximized"),
    command("workbench.action.toggleMaximizedAuxiliaryBar", "View: Toggle Maximized Secondary Side Bar"),
    command("workbench.action.moveView", "View: Move View"),
    command("workbench.action.moveFocusedView", "View: Move Focused View"),
    command("workbench.action.movePanelToSecondarySideBar", "View: Move Panel Views To Secondary Side Bar"),
    command("workbench.action.moveSecondarySideBarToPanel", "View: Move Secondary Side Bar Views To Panel"),
    command("workbench.action.nextAuxiliaryBarView", "View: Next Secondary Side Bar View"),
    command("workbench.action.previousAuxiliaryBarView", "View: Previous Secondary Side Bar View"),
    command("workbench.action.resetFocusedViewLocation", "View: Reset Focused View Location"),
    command("workbench.action.resetViewLocations", "View: Reset View Locations"),
    command("workbench.action.increaseViewSize", "Increase Current View Size"),
    command("workbench.action.decreaseViewSize", "Decrease Current View Size"),
    command("workbench.action.increaseViewWidth", "Increase Editor Width"),
    command("workbench.action.decreaseViewWidth", "Decrease Editor Width"),
    command("workbench.action.increaseViewHeight", "Increase Editor Height"),
    command("workbench.action.decreaseViewHeight", "Decrease Editor Height"),
    command("workbench.action.zenHideEditorTabs", "View: Hide Editor Tabs in Zen Mode"),
    command("workbench.action.zenShowEditorTab", "View: Show Single Editor Tab in Zen Mode"),
    command("workbench.action.zenShowMultipleEditorTabs", "View: Show Multiple Editor Tabs in Zen Mode"),
    command("workbench.action.toggleMenuBar", "View: Toggle Menu Bar"),
    command("workbench.actions.menubar.focus", "Focus Application Menu"),
    command("workbench.action.toggleAuxiliaryBar", "View: Toggle Secondary Side Bar Visibility"),
    command("workbench.action.toggleFullScreen", "View: Toggle Full Screen"),
    command("workbench.action.toggleActivityBarVisibility", "View: Toggle Activity Bar Visibility"),
    command("workbench.action.toggleCenteredLayout", "View: Toggle Centered Layout"),
    command("workbench.action.nextPanelView", "View: Next Panel View"),
    command("workbench.action.previousPanelView", "View: Previous Panel View"),
    command("workbench.action.nextSideBarView", "View: Next Primary Side Bar View"),
    command("workbench.action.previousSideBarView", "View: Previous Primary Side Bar View"),
    command("workbench.action.toggleMaximizedPanel", "View: Toggle Maximized Panel"),
    command("workbench.action.positionPanelLeft", "View: Move Panel Left"),
    command("workbench.action.positionPanelRight", "View: Move Panel Right"),
    command("workbench.action.positionPanelBottom", "View: Move Panel To Bottom"),
    command("workbench.action.positionPanelTop", "View: Move Panel To Top"),
    command("workbench.action.focusPanel", "View: Focus into Panel"),
    command("workbench.action.closePanel", "View: Hide Panel"),
    command("workbench.action.openSnippets", "Snippets: Configure Snippets"),
    when("editor.action.insertSnippet", "Snippets: Insert Snippet", TEXT),
    when("editor.action.surroundWithSnippet", "Snippets: Surround with Snippet...", TEXT),
    command("workbench.actions.view.problems", "View: Toggle Problems"),
    command("workbench.action.output.toggleOutput", "View: Toggle Output"),
    command("workbench.action.showOutputChannels", "Output: Show Output Channels..."),
    command("workbench.panel.output.focus", "Output: Focus on Output View"),
    command("workbench.action.terminal.toggleTerminal", "View: Toggle Terminal"),
    command("workbench.action.terminal.newWithProfile", "Create New Terminal (With Profile)"),
    command("workbench.action.terminal.changeColor", "Terminal: Change Color..."),
    command("workbench.action.terminal.changeIcon", "Terminal: Change Icon..."),
    command("workbench.action.terminal.clear", "Terminal: Clear"),
    command("workbench.action.terminal.clearPreviousSessionHistory", "Terminal: Clear Previous Session History"),
    command("workbench.action.terminal.clearSelection", "Terminal: Clear Selection"),
    command("workbench.action.terminal.openSettings", "Terminal: Configure Terminal Settings"),
    when("workbench.action.terminal.copyAndClearSelection", "Terminal: Copy and Clear Selection", "terminalTextSelected"),
    command("workbench.action.terminal.copyLastCommand", "Terminal: Copy Last Command"),
    command("workbench.action.terminal.copyLastCommandAndLastCommandOutput", "Terminal: Copy Last Command and Output"),
    command("workbench.action.terminal.copyLastCommandOutput", "Terminal: Copy Last Command Output"),
    when("workbench.action.terminal.copySelection", "Terminal: Copy Selection", "terminalTextSelected"),
    when("workbench.action.terminal.copySelectionAsHtml", "Terminal: Copy Selection as HTML", "terminalTextSelected"),
    command("workbench.action.terminal.new", "Terminal: Create New Terminal"),
    command("workbench.action.terminal.newInActiveWorkspace", "Terminal: Create New Terminal (In Active Workspace)"),
    command("workbench.action.createTerminalEditor", "Terminal: Create New Terminal in Editor Area"),
    command("workbench.action.createTerminalEditorSide", "Terminal: Create New Terminal in Editor Area to the Side"),
    command("workbench.action.terminal.newWithCwd", "Terminal: Create New Terminal Starting in a Custom Working Directory"),
    command("workbench.action.terminal.fontZoomOut", "Terminal: Decrease Font Size"),
    command("workbench.action.terminal.findNext", "Terminal: Find Next"),
    command("workbench.action.terminal.findPrevious", "Terminal: Find Previous"),
    command("workbench.action.terminal.focusFind", "Terminal: Focus Find"),
    command("workbench.action.terminal.focusNext", "Terminal: Focus Next Terminal Group"),
    command("workbench.action.terminal.focusNextPane", "Terminal: Focus Next Terminal in Terminal Group"),
    command("terminal.focus", "Terminal: Focus on Terminal View"),
    command("workbench.action.terminal.focusPrevious", "Terminal: Focus Previous Terminal Group"),
    command("workbench.action.terminal.focusPreviousPane", "Terminal: Focus Previous Terminal in Terminal Group"),
    command("workbench.action.terminal.focus", "Terminal: Focus Terminal"),
    command("workbench.action.terminal.focusTabs", "Terminal: Focus Terminal Tabs View"),
    command("workbench.action.terminal.goToRecentDirectory", "Terminal: Go to Recent Directory..."),
    command("workbench.action.terminal.hideFind", "Terminal: Hide Find"),
    command("workbench.action.terminal.fontZoomIn", "Terminal: Increase Font Size"),
    when("workbench.action.terminal.joinActiveTab", "Terminal: Join Terminals", "!terminalTabsSingularSelection"),
    command("workbench.action.terminal.join", "Terminal: Join Terminals..."),
    command("workbench.action.terminal.killAll", "Terminal: Kill All Terminals"),
    command("workbench.action.terminal.killEditor", "Terminal: Kill the Active Terminal in Editor Area"),
    command("workbench.action.terminal.kill", "Terminal: Kill the Active Terminal Instance"),
    when("workbench.action.terminal.moveToEditor", "Terminal: Move Terminal into Editor Area", "terminalIsOpen"),
    when("workbench.action.terminal.moveToTerminalPanel", "Terminal: Move Terminal into Panel", "terminalEditorActive"),
    when("workbench.action.terminal.openDetectedLink", "Terminal: Open Detected Link...", "terminalHasBeenCreated"),
    when("workbench.action.terminal.openFileLink", "Terminal: Open Last Local File Link", "terminalHasBeenCreated"),
    when("workbench.action.terminal.openUrlLink", "Terminal: Open Last URL Link", "terminalHasBeenCreated"),
    command("workbench.action.terminal.paste", "Terminal: Paste into Active Terminal"),
    command("workbench.action.terminal.pasteSelection", "Terminal: Paste Selection into Active Terminal"),
    command("workbench.action.terminal.relaunch", "Terminal: Relaunch Active Terminal"),
    command("workbench.action.terminal.rename", "Terminal: Rename..."),
    command("workbench.action.terminal.fontZoomReset", "Terminal: Reset Font Size"),
    command("workbench.action.terminal.resizePaneDown", "Terminal: Resize Terminal Down"),
    command("workbench.action.terminal.resizePaneLeft", "Terminal: Resize Terminal Left"),
    command("workbench.action.terminal.resizePaneRight", "Terminal: Resize Terminal Right"),
    command("workbench.action.terminal.resizePaneUp", "Terminal: Resize Terminal Up"),
    command("workbench.action.terminal.runActiveFile", "Terminal: Run Active File In Active Terminal"),
    command("workbench.action.terminal.runRecentCommand", "Terminal: Run Recent Command..."),
    command("workbench.action.terminal.runSelectedText", "Terminal: Run Selected Text In Active Terminal"),
    command("workbench.action.terminal.scrollDown", "Terminal: Scroll Down (Line)"),
    command("workbench.action.terminal.scrollDownPage", "Terminal: Scroll Down (Page)"),
    command("workbench.action.terminal.scrollToBottom", "Terminal: Scroll to Bottom"),
    command("workbench.action.terminal.scrollToNextCommand", "Terminal: Scroll to Next Command"),
    command("workbench.action.terminal.scrollToPreviousCommand", "Terminal: Scroll to Previous Command"),
    command("workbench.action.terminal.scrollToTop", "Terminal: Scroll to Top"),
    command("workbench.action.terminal.scrollUp", "Terminal: Scroll Up (Line)"),
    command("workbench.action.terminal.scrollUpPage", "Terminal: Scroll Up (Page)"),
    command("workbench.action.terminal.searchWorkspace", "Terminal: Search Workspace"),
    command("workbench.action.terminal.selectAll", "Terminal: Select All"),
    command("workbench.action.terminal.selectDefaultShell", "Terminal: Select Default Profile"),
    command("workbench.action.terminal.selectToNextCommand", "Terminal: Select to Next Command"),
    command("workbench.action.terminal.selectToNextLine", "Terminal: Select to Next Line"),
    command("workbench.action.terminal.selectToPreviousCommand", "Terminal: Select to Previous Command"),
    command("workbench.action.terminal.selectToPreviousLine", "Terminal: Select to Previous Line"),
    command("workbench.action.terminal.sendSequence", "Terminal: Send Sequence"),
    command("workbench.action.terminal.sendSignal", "Terminal: Send Signal"),
    when("workbench.action.terminal.setDimensions", "Terminal: Set Fixed Dimensions", "terminalIsOpen"),
    command("workbench.action.terminal.split", "Terminal: Split Terminal"),
    command("workbench.action.terminal.splitInActiveWorkspace", "Terminal: Split Terminal (In Active Workspace)"),
    command("workbench.action.quickOpenTerm", "Terminal: Switch Active Terminal"),
    command("workbench.action.terminal.switchTerminal", "Terminal: Switch Terminal"),
    command("workbench.action.terminal.toggleFindCaseSensitive", "Terminal: Toggle Find Using Case Sensitive"),
    command("workbench.action.terminal.toggleFindRegex", "Terminal: Toggle Find Using Regex"),
    command("workbench.action.terminal.toggleFindWholeWord", "Terminal: Toggle Find Using Whole Word"),
    when("workbench.action.terminal.sizeToContentWidth", "Terminal: Toggle Size to Content Width", "terminalIsOpen"),
    command("workbench.action.terminal.toggleStickyScroll", "Terminal: Toggle Sticky Scroll"),
    command("workbench.action.terminal.unsplit", "Terminal: Unsplit Terminal"),
    command("workbench.action.tasks.runTask", "Tasks: Run Task"),
    command("workbench.action.tasks.build", "Tasks: Run Build Task"),
    command("workbench.action.tasks.test", "Tasks: Run Test Task"),
    command("workbench.action.tasks.reRunTask", "Tasks: Rerun Last Task"),
    command("workbench.action.tasks.terminate", "Tasks: Terminate Task"),
    command("workbench.action.tasks.restartTask", "Tasks: Restart Running Task"),
    command("workbench.action.tasks.showTasks", "Tasks: Show Running Tasks"),
    command("workbench.action.tasks.configureTaskRunner", "Tasks: Configure Task"),
    command("workbench.action.tasks.configureDefaultBuildTask", "Tasks: Configure Default Build Task"),
    command("workbench.action.tasks.configureDefaultTestTask", "Tasks: Configure Default Test Task"),
    command("workbench.action.tasks.openUserTasks", "Tasks: Open User Tasks"),
    command("workbench.action.tasks.manageAutomaticRunning", "Tasks: Manage Automatic Tasks"),
    command("workbench.action.tasks.rerunAllRunningTasks", "Tasks: Rerun All Running Tasks"),
    command("workbench.action.tasks.showLog", "Tasks: Show Task Log"),
    command("workbench.action.tasks.openWorkspaceFileTasks", "Tasks: Open Workspace Tasks"),
    command("workbench.explorer.fileView.focus", "Explorer: Focus on Folders View"),
    command("workbench.files.action.focusOpenEditorsView", "File: Focus on Open Editors View"),
    command("workbench.view.search.focus", "Search: Focus on Search View"),
    command("outline.focus", "Explorer: Focus on Outline View"),
    command("timeline.focus", "Explorer: Focus on Timeline View"),
    when("editor.action.revealDefinition", "Go to Definition", "editorHasDefinitionProvider"),
    when("editor.action.revealDefinitionAside", "Open Definition to the Side", "editorHasDefinitionProvider"),
    when("editor.action.peekDefinition", "Peek Definition", "editorHasDefinitionProvider"),
    when("editor.action.revealDeclaration", "Go to Declaration", "editorHasDeclarationProvider"),
    when("editor.action.goToTypeDefinition", "Go to Type Definition", "editorHasTypeDefinitionProvider"),
    when("editor.action.peekTypeDefinition", "Peek Type Definition", "editorHasTypeDefinitionProvider"),
    when("editor.action.goToImplementation", "Go to Implementations", "editorHasImplementationProvider"),
    when("editor.action.peekImplementation", "Peek Implementations", "editorHasImplementationProvider"),
    when("editor.action.goToReferences", "Go to References", "editorHasReferenceProvider"),
    when("editor.showCallHierarchy", "Peek Call Hierarchy", "editorHasCallHierarchyProvider"),
    when("editor.showTypeHierarchy", "Peek Type Hierarchy", "editorHasTypeHierarchyProvider"),
    when("editor.action.rename", "Rename Symbol", "editorHasRenameProvider && !editorReadonly"),
    when("editor.action.quickFix", "Quick Fix...", "editorHasCodeActionsProvider && !editorReadonly"),
    when("editor.action.refactor", "Refactor...", "editorHasCodeActionsProvider && !editorReadonly"),
    when("editor.action.sourceAction", "Source Action...", "editorHasCodeActionsProvider && !editorReadonly"),
    when("editor.action.organizeImports", "Organize Imports", "editorHasCodeActionsProvider && !editorReadonly"),
    when("editor.action.fixAll", "Fix All", "editorHasCodeActionsProvider && !editorReadonly"),
    when("editor.action.formatDocument", "Format Document", "editorIsOpen && !editorReadonly"),
    when("editor.action.formatSelection", "Format Selection", "editorHasDocumentSelectionFormattingProvider && !editorReadonly"),
    when("editor.action.formatDocument.multiple", "Format Document With...", "editorHasMultipleDocumentFormattingProvider && !editorReadonly"),
    when("editor.action.formatSelection.multiple", "Format Selection With...", "editorHasMultipleDocumentSelectionFormattingProvider && !editorReadonly"),
    when("editor.action.marker.next", "Go to Next Problem (Error, Warning, Info)", OPEN),
    when("editor.action.marker.prev", "Go to Previous Problem (Error, Warning, Info)", OPEN),
    command("editor.action.marker.nextInFiles", "Go to Next Problem in Files (Error, Warning, Info)"),
    command("editor.action.marker.prevInFiles", "Go to Previous Problem in Files (Error, Warning, Info)"),
    when("editor.action.triggerSuggest", "Trigger Suggest", TEXT),
    when("editor.action.triggerParameterHints", "Trigger Parameter Hints", "editorHasSignatureHelpProvider"),
    when("editor.action.showHover", "Show or Focus Hover", OPEN),
    when("workbench.action.gotoSymbol", "Go to Symbol in Editor...", OPEN),
    command("workbench.action.showAllSymbols", "Go to Symbol in Workspace..."),
    when("markdown.showPreview", "Markdown: Open Preview", "editorLangId == markdown"),
    when("markdown.showPreviewToSide", "Markdown: Open Preview to the Side", "editorLangId == markdown"),
    command("ttycode.restartLanguageServers", "Developer: Restart Language Servers"),
    when("ttycode.languageServers", "Developer: Show Language Servers", OPEN),
    when("editor.emmet.action.expandAbbreviation", "Emmet: Expand Abbreviation", TEXT),
    when("editor.emmet.action.wrapWithAbbreviation", "Emmet: Wrap with Abbreviation", TEXT),
    when("editor.emmet.action.balanceOut", "Emmet: Balance (outward)", OPEN),
    when("editor.emmet.action.balanceIn", "Emmet: Balance (inward)", OPEN),
    when("editor.emmet.action.matchTag", "Emmet: Go to Matching Pair", OPEN),
    when("editor.emmet.action.removeTag", "Emmet: Remove Tag", TEXT),
    when("editor.emmet.action.updateTag", "Emmet: Update Tag", TEXT),
    when("editor.emmet.action.splitJoinTag", "Emmet: Split/Join Tag", TEXT),
    when("editor.emmet.action.mergeLines", "Emmet: Merge Lines", TEXT),
    when("editor.emmet.action.incrementNumberByOneTenth", "Emmet: Increment by 0.1", TEXT),
    when("editor.emmet.action.incrementNumberByOne", "Emmet: Increment by 1", TEXT),
    when("editor.emmet.action.incrementNumberByTen", "Emmet: Increment by 10", TEXT),
    when("editor.emmet.action.decrementNumberByOneTenth", "Emmet: Decrement by 0.1", TEXT),
    when("editor.emmet.action.decrementNumberByOne", "Emmet: Decrement by 1", TEXT),
    when("editor.emmet.action.decrementNumberByTen", "Emmet: Decrement by 10", TEXT),
    command("notifications.clearAll", "Notifications: Clear All Notifications"),
    command("notifications.showList", "Notifications: Show Notifications"),
    command("notifications.hideList", "Notifications: Hide Notifications"),
    command("notifications.focusToasts", "Notifications: Focus Notification Toast"),
    command("notifications.toggleDoNotDisturbMode", "Notifications: Toggle Do Not Disturb Mode"),
    command("notifications.toggleDoNotDisturbModeBySource", "Notifications: Toggle Do Not Disturb Mode By Source..."),
    command("notification.acceptPrimaryAction", "Notifications: Accept Notification Primary Action"),
    when("ttycode.enableTransparency", "ttycode: Enable Transparency", "!ttycode.transparent"),
    when("ttycode.disableTransparency", "ttycode: Disable Transparency", "ttycode.transparent"),
    command("ttycode.quit", "ttycode: Quit"),
];

impl App {
    /// The commands whose title matches, those used lately first.
    pub fn command_items(&self, query: &str) -> Vec<Item> {
        let mut found: Vec<(usize, Item)> = Vec::new();
        let kept = self.config.number("workbench.commandPalette.history").max(0.0) as usize;
        let extension: Vec<(String, String)> = self.extensions.commands();
        let own = all().filter(|c| When::parse(c.when).holds(self as &dyn Context)).map(|c| (c.id.to_string(), c.title.to_string()));
        for (id, title) in own.chain(extension) {
            let Some(marks) = fuzzy::words(query, &title).or_else(|| (id.eq_ignore_ascii_case(query)).then(Vec::new)) else { continue };
            let recent = self.recent_commands.iter().take(kept).position(|r| *r == id).unwrap_or(usize::MAX);
            let keys = self.keymap.lookup(&id, Some(self)).map(|b| crate::keys::chord_label(&b.chord)).into_iter().collect();
            let run = id.clone();
            let item = Item::new(title, move |app| {
                app.recent_commands.retain(|c| *c != run);
                app.recent_commands.insert(0, run.clone());
                app.recent_commands.truncate(200);
                app.run(&run);
            });
            let of = format!("@command:{id}");
            let item = item.button("gear", "Configure Keybinding", move |app| app.open_keybindings(&of));
            found.push((recent, Item { in_label: marks, keys, ..item }));
        }
        found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.label.cmp(&b.1.label)));
        let recent = found.iter().filter(|(r, _)| *r != usize::MAX).count();
        let mut items: Vec<Item> = found.into_iter().map(|(_, item)| item).collect();
        if recent > 0 {
            items[0].heading = Some("recently used".into());
            if let Some(next) = items.get_mut(recent) {
                next.heading = Some("other commands".into());
            }
        }
        if items.is_empty() {
            items.push(Item::note("No matching commands"));
        }
        items
    }

    /// Runs a command by its id. False when there is no such command here, so that the key that
    /// led to it can still type.
    pub fn run_with(&mut self, id: &str, args: &Value) -> bool {
        // What is open at the moment takes commands before what is behind it.
        if self.quick.is_some() && self.focus == Focus::Quick && self.quick_command(id) {
            return true;
        }
        let taken = match self.focus {
            Focus::List(area) => self.list_command(area, id),
            Focus::TerminalTabs => self.terminal_tabs_command(id),
            Focus::Naming => self.naming_command(id),
            Focus::Explorer => self.explorer_command(id) || self.list_command(super::Area::Explorer, id),
            Focus::Extensions | Focus::ExtensionsField => self.extensions_command(id),
            Focus::Settings | Focus::SettingsField | Focus::Keybindings | Focus::KeybindingsField | Focus::KeybindingsWhen => self.page_command(id),
            _ => false,
        };
        if taken {
            return true;
        }
        if id.contains("odal") && self.modal_command(id) {
            return true;
        }
        if self.wait_for_servers(id)
            || self.window_command(id, args)
            || self.multi_command(id)
            || self.diff_command(id)
            || self.conflict_command(id)
            || self.notification_command(id)
            || self.parts_command(id)
            || self.layout_command(id)
            || self.extension_command(id)
            || self.theme_command(id)
            || self.reach_command(id)
            || self.tree_find_command(id)
            || self.explorer_anywhere(id)
            || self.search_command(id)
            || self.git_command(id)
            || self.panel_command(id)
            || self.terminal_command(id, args)
            || self.tasks_command(id, args)
            || self.fix_command(id, args)
            || self.code_command(id)
            || self.arrange_command(id)
            || self.emmet_command(id)
            || self.crumbs_command(id)
            || self.menu_command(id)
            || self.extra_command(id)
            || self.document_command(id, args)
            || self.find_command(id)
        {
            return true;
        }
        self.text_command(id, args)
    }

    /// Commands of the tree that work from anywhere.
    fn explorer_anywhere(&mut self, id: &str) -> bool {
        let anywhere = id.starts_with("workbench.files.action.") || matches!(id, "explorer.newFile" | "explorer.newFolder");
        anywhere && self.explorer_command(id)
    }

    fn naming_command(&mut self, id: &str) -> bool {
        if self.explorer.naming.is_none() {
            return false;
        }
        match id {
            "list.select" | "explorer.openAndPassFocus" | "acceptSelectedCodeAction" => self.finish_naming(true),
            "list.clear" | "workbench.action.closeQuickOpen" => self.finish_naming(false),
            "renameFile" => self.turn_naming(),
            _ => return false,
        }
        true
    }

    /// Commands for the list of the box at the top.
    fn quick_command(&mut self, id: &str) -> bool {
        let Some(quick) = &mut self.quick else { return false };
        let moved = match id {
            "quickInput.next" | "workbench.action.quickOpenNavigateNext" | "workbench.action.quickOpenSelectNext" | "list.focusDown" | "cursorDown"
            | "quickInput.nextWithPreview" | "workbench.action.quickOpenNavigateNextInFilePicker" => Some(1isize),
            "quickInput.previous" | "workbench.action.quickOpenNavigatePrevious" | "workbench.action.quickOpenSelectPrevious" | "list.focusUp" | "cursorUp"
            | "quickInput.previousWithPreview" | "workbench.action.quickOpenNavigatePreviousInFilePicker" => Some(-1),
            "workbench.action.quickOpenNavigateNextInEditorPicker" | "workbench.action.quickOpenNavigateNextInRecentFilesPicker" => Some(1),
            "workbench.action.quickOpenNavigatePreviousInEditorPicker" | "workbench.action.quickOpenNavigatePreviousInRecentFilesPicker" => Some(-1),
            "quickInput.first" => Some(-(quick.items.len() as isize) - 1),
            "quickInput.last" => Some(quick.items.len() as isize + 1),
            "quickInput.nextSeparator" | "quickInput.nextSeparatorWithQuickAccessFallback" => {
                let at = quick.list.focus.unwrap_or(0);
                Some((at + 1..quick.items.len()).find(|i| quick.items[*i].heading.is_some()).map_or(quick.items.len() as isize + 1, |i| (i - at) as isize))
            }
            "quickInput.previousSeparator" | "quickInput.previousSeparatorWithQuickAccessFallback" => {
                let at = quick.list.focus.unwrap_or(0);
                Some((0..at).rev().find(|i| quick.items[*i].heading.is_some()).map_or(-(quick.items.len() as isize) - 1, |i| i as isize - at as isize))
            }
            "quickInput.pageNext" | "list.focusPageDown" | "cursorPageDown" => Some(12),
            "quickInput.pagePrevious" | "list.focusPageUp" | "cursorPageUp" => Some(-12),
            _ => None,
        };
        if let Some(step) = moved {
            let count = quick.items.len() as isize;
            if count > 0 {
                let at = quick.list.focus.map_or(-1, |f| f as isize) + step;
                // Single steps go around the ends, pages stop there.
                let at = if step.abs() == 1 { at.rem_euclid(count) } else { at.clamp(0, count - 1) };
                quick.list.focus_on(at as usize);
            }
            self.quick_focus_changed();
            return true;
        }
        match id {
            "quickInput.accept" | "workbench.action.acceptSelectedQuickOpenItem" => self.quick_accept(None),
            "quickInput.acceptInBackground" => return self.quick_accept_behind(),
            "workbench.action.closeQuickOpen" | "quickInput.hide" => self.close_quick(true),
            // The same shortcut again goes on through the list.
            "workbench.action.quickOpen" => return self.quick_command("quickInput.next"),
            "workbench.action.showCommands" | "workbench.action.gotoLine" | "workbench.action.gotoSymbol" | "workbench.action.showAllSymbols" => return false,
            _ => return false,
        }
        true
    }

    // The window.

    fn window_command(&mut self, id: &str, args: &Value) -> bool {
        match id {
            "workbench.action.quickOpen" => self.quick_open_again(args.as_str().unwrap_or(""), "workbench.quickOpen.preserveInput"),
            "workbench.action.showCommands" => self.quick_open_again(">", "workbench.commandPalette.preserveInput"),
            "workbench.action.gotoLine" => self.quick_open(":"),
            "workbench.action.quickOpenView" | "workbench.action.openView" => self.quick_open("view "),
            "workbench.view.explorer" => self.show_viewlet(Viewlet::Explorer, true),
            "workbench.explorer.fileView.focus" | "workbench.files.action.focusFilesExplorer" => self.focus_section("folders"),
            "workbench.view.extensions" => self.show_viewlet(Viewlet::Extensions, true),
            "workbench.action.focusSideBar" => self.show_part(Part::Side, true),
            "workbench.action.focusActiveEditorGroup" => self.focus_editor(),
            "workbench.action.toggleSidebarVisibility" => {
                if self.sidebar.visible { self.hide_part(Part::Side) } else { self.sidebar.visible = true }
            }
            "workbench.action.closeSidebar" => {
                self.hide_part(Part::Side);
            }
            "workbench.action.toggleSidebarPosition" => {
                let other = if self.config.str("workbench.sideBar.location") == "right" { "left" } else { "right" };
                self.write_setting("workbench.sideBar.location", json!(other));
            }
            "workbench.action.toggleStatusbarVisibility" => self.toggle_setting("workbench.statusBar.visible"),
            "breadcrumbs.toggle" => self.toggle_setting("breadcrumbs.enabled"),
            "editor.action.toggleMinimap" => self.toggle_setting("editor.minimap.enabled"),
            "editor.action.toggleStickyScroll" => self.toggle_setting("editor.stickyScroll.enabled"),
            "editor.action.toggleRenderWhitespace" => {
                let next = if self.config.str("editor.renderWhitespace") == "none" { "all" } else { "none" };
                self.write_setting("editor.renderWhitespace", json!(next));
            }
            "workbench.action.zoomIn" => self.zoom(1.0),
            "workbench.action.zoomOut" => self.zoom(-1.0),
            "workbench.action.zoomReset" => self.write_setting("window.zoomLevel", json!(0)),
            "editor.action.fontZoomIn" | "editor.action.fontZoomOut" => {
                let step = if id.ends_with("In") { 1.0 } else { -1.0 };
                let size = (self.config.number("editor.fontSize") + step).clamp(6.0, 60.0);
                self.write_setting("editor.fontSize", json!(size));
            }
            "editor.action.fontZoomReset" => self.reset_setting("editor.fontSize"),
            "workbench.action.openSettings" | "workbench.action.openSettings2" | "workbench.action.openGlobalSettings" => {
                self.open_settings(args.as_str().unwrap_or(""));
            }
            "workbench.action.openSettingsJson" => self.open_settings_file(),
            "workbench.action.openWorkspaceSettings" => self.open_workspace_settings(),
            "workbench.action.openWorkspaceSettingsFile" => {
                if let Some(folder) = self.folders.first() {
                    let file = folder.join(".vscode/settings.json");
                    self.open(&file, Show::default());
                }
            }
            "workbench.action.openGlobalKeybindings" => self.open_keybindings(""),
            "workbench.action.openGlobalKeybindingsFile" => {
                let path = crate::paths::keybindings_file();
                if !path.exists() {
                    let _ = crate::paths::write_atomic(&path, b"// Place your key bindings in this file to override the defaults\n[\n]\n");
                }
                self.open(&path, Show::default());
            }
            "workbench.action.manage" => self.manage_menu(),
            "workbench.action.focusMenubar" => self.main_menu(),
            "workbench.actions.menubar.focus" => self.focus_menu_button(),
            "workbench.action.reloadWindow" => {
                self.reload_settings();
                self.explorer.forget_all();
                self.refresh_explorer();
                self.look_for_changes();
            }
            "workbench.action.remote.showMenu" => {
                let host = Item::new("Connect to Host...", |app| app.inform("Run `ttycode --ssh user@host` in a terminal to work on another machine.")).icon("remote");
                self.pick("Select an option to open a Remote Window", vec![host]);
            }
            "ttycode.quit" | "workbench.action.quit" | "workbench.action.closeWindow" => self.quit_asking(),
            "ttycode.confirmQuit" => self.confirm_quit(),
            "ttycode.quitHint" => {
                let keys = self.keymap.label("ttycode.confirmQuit").unwrap_or_else(|| "Ctrl+Q".into());
                self.inform(&format!("Press {} to quit ttycode", keys.to_lowercase()));
            }
            "ttycode.enableTransparency" => self.write_setting(crate::config::TRANSPARENT, json!(true)),
            "ttycode.disableTransparency" => self.write_setting(crate::config::TRANSPARENT, json!(false)),
            "ttycode.editorMenu" => self.editor_menu(),
            "workbench.explorer.toggleFolders" => self.toggle_section("folders"),
            "outline.focus" if self.moved_out("outline") => self.show_container(Container::Outline, true),
            "timeline.focus" if self.moved_out("timeline") => self.show_container(Container::Timeline, true),
            "outline.focus" => self.focus_section("outline"),
            "timeline.focus" => self.focus_section("timeline"),
            "workbench.view.scm" | "workbench.scm.focus" => self.show_viewlet(Viewlet::Scm, true),
            "ttycode.scm.more" => self.scm_more(),
            "ttycode.scm.commitActions" => self.commit_actions(),
            "ttycode.terminal.more" => self.terminal_more(),
            _ => return false,
        }
        true
    }

    fn toggle_section(&mut self, name: &'static str) {
        match self.sidebar.open.iter().position(|n| *n == name) {
            Some(at) => {
                self.sidebar.open.remove(at);
            }
            None => self.sidebar.open.push(name),
        }
    }

    pub fn write_setting(&mut self, key: &str, value: Value) {
        if let Err(error) = crate::config::write_user(key, Some(&value)) {
            self.error(&format!("Unable to write the settings: {error}"));
        }
        self.reload_settings();
    }

    pub fn reset_setting(&mut self, key: &str) {
        if let Err(error) = crate::config::write_user(key, None) {
            self.error(&format!("Unable to write the settings: {error}"));
        }
        self.reload_settings();
    }

    fn toggle_setting(&mut self, key: &str) {
        let on = self.config.bool(key);
        self.write_setting(key, json!(!on));
    }

    fn zoom(&mut self, by: f64) {
        let level = (self.config.number("window.zoomLevel") + by).clamp(-5.0, 8.0);
        self.write_setting("window.zoomLevel", json!(level));
    }

    /// Ends the program, unless something would be lost.
    pub fn quit_asking(&mut self) {
        let busy = match self.config.str("terminal.integrated.confirmOnExit") {
            "always" => self.terminals.all.iter().filter(|t| t.ended.is_none()).count(),
            "hasChildProcesses" => self.busy_terminals(),
            _ => 0,
        };
        if busy > 0 {
            let message = if busy == 1 { "Do you want to terminate the active terminal session?".to_string() } else { format!("Do you want to terminate the {busy} active terminal sessions?") };
            return self.ask("warning", &message, "", vec![("Terminate", Rc::new(|app: &mut App| app.quit_saving())), ("Cancel", Rc::new(|_: &mut App| {}))]);
        }
        self.quit_saving();
    }

    /// Ends the program once what was changed is saved, or given up.
    fn quit_saving(&mut self) {
        let lost: Vec<_> = self.documents.values().filter(|d| d.is_dirty()).map(|d| d.id).collect();
        if lost.is_empty() {
            self.quit = Some(0);
        } else {
            self.confirm_save(lost, |app| app.quit = Some(0));
        }
    }

    fn confirm_quit(&mut self) {
        if self.documents.values().any(|d| d.is_dirty()) {
            return self.quit_asking();
        }
        self.ask("error", "Do you want to quit ttycode?", "", vec![("Quit", Rc::new(|app: &mut App| app.quit_asking())), ("Cancel", Rc::new(|_: &mut App| {}))]);
    }

    // Documents and tabs.

    fn document_command(&mut self, id: &str, args: &Value) -> bool {
        let at = (self.active_group, self.group().active);
        match id {
            "workbench.action.files.newUntitledFile" => {
                self.new_untitled("", None);
            }
            "workbench.action.files.save" | "workbench.action.files.saveAs" if self.search_page().is_some() => self.save_search_page(),
            "workbench.action.files.save" => self.save_active(),
            "workbench.action.files.saveAs" => {
                if let Some(id) = self.group().tab().and_then(|t| t.documents().first().copied()) {
                    self.save_as(id);
                }
            }
            "workbench.action.files.saveAll" | "saveAll" => self.save_all(true),
            "workbench.action.files.saveWithoutFormatting" => self.save_active(),
            "workbench.action.files.revert" => {
                if let Some(id) = self.active().map(|(_, d)| d.id) {
                    if let Some(document) = self.documents.get_mut(&id) {
                        document.buffer.mark_saved();
                    }
                    self.reload_document(id);
                }
            }
            "workbench.action.toggleAutoSave" => {
                let next = if self.config.str("files.autoSave") == "off" { "afterDelay" } else { "off" };
                self.write_setting("files.autoSave", json!(next));
            }
            "workbench.action.files.openFile" | "workbench.action.files.openFileFolder" => self.ask_path("Open File", |app, path| app.open(&path, Show::default())),
            "workbench.action.files.openFolder" | "workbench.action.files.openFolderViaWorkspace" => self.ask_folder("Open Folder", "OK", None, |app, path| app.open_folder(path)),
            "workbench.action.addRootFolder" => self.ask_folder("Add Folder to Workspace", "Add", None, |app, path| app.add_folder(path)),
            "workbench.action.closeFolder" => {
                let tabs = self.groups.iter().flat_map(|g| &g.tabs).map(|t| t.id).collect();
                self.close_tabs(tabs);
                self.folders.clear();
                self.folders_changed();
            }
            "vscode.open" => {
                if let Some(path) = args.as_str() {
                    self.open(&PathBuf::from(path.trim_start_matches("file://")), Show::default());
                }
            }
            "workbench.action.files.copyPathOfActiveFile" => {
                if let Some(path) = self.active_path() {
                    self.clipboard.write_text(&path.display().to_string());
                }
            }
            "copyRelativeFilePath" => {
                if let Some(path) = self.active_path() {
                    let text = self.relative(&path);
                    self.clipboard.write_text(&text);
                }
            }
            "workbench.files.action.showActiveFileInExplorer" => {
                if let Some(path) = self.active_path() {
                    self.show_viewlet(Viewlet::Explorer, true);
                    self.reveal_in_explorer(&path);
                }
            }
            "workbench.files.action.compareWithSaved" => {
                if let Some(path) = self.active_path() {
                    self.compare_with_saved(&path);
                }
            }
            "workbench.files.action.compareFileWith" => {
                if let Some(path) = self.active_path() {
                    self.ask_path("Select a file to compare with", move |app, other| app.compare(&path, &other));
                }
            }
            "workbench.files.action.compareWithClipboard" => self.compare_with_clipboard(),
            "toggle.diff.ignoreTrimWhitespace" => self.toggle_setting("diffEditor.ignoreTrimWhitespace"),
            "toggle.diff.renderSideBySide" => self.toggle_setting("diffEditor.renderSideBySide"),
            "editor.action.toggleOvertypeInsertMode" => self.config.overtype ^= true,
            "editor.action.toggleColumnSelection" => self.toggle_setting("editor.columnSelection"),
            "editor.action.showContextMenu" => {
                if let Some(caret) = self.caret_place() {
                    self.mouse = (caret.x, caret.bottom());
                }
                self.code_menu();
            }
            "selectForCompare" => self.for_compare = self.explorer.focused().filter(|_| self.focus == Focus::Explorer).map(|n| n.path.clone()).or_else(|| self.active_path()),
            "compareFiles" => {
                let right = self.explorer.focused().filter(|_| self.focus == Focus::Explorer).map(|n| n.path.clone()).or_else(|| self.active_path());
                if let (Some(left), Some(right)) = (self.for_compare.clone(), right) {
                    self.compare(&left, &right);
                }
            }
            "workbench.action.closeActiveEditor" | "workbench.action.closeActivePinnedEditor" => {
                if self.group().tabs.is_empty() {
                    // Nothing is left to close but the window.
                    if self.groups.len() == 1 {
                        return true;
                    }
                }
                self.close_tab(at.0, at.1);
            }
            "workbench.action.closeOtherEditors" | "workbench.action.closeEditorsToTheRight" | "workbench.action.closeEditorsToTheLeft" | "workbench.action.closeEditorsInGroup"
            | "workbench.action.closeUnmodifiedEditors" => {
                let group = self.group();
                let tabs = group
                    .tabs
                    .iter()
                    .enumerate()
                    .filter(|(i, t)| {
                        !t.pinned
                            && match id {
                                "workbench.action.closeOtherEditors" => *i != group.active,
                                "workbench.action.closeEditorsToTheRight" => *i > group.active,
                                "workbench.action.closeEditorsToTheLeft" => *i < group.active,
                                "workbench.action.closeUnmodifiedEditors" => !self.tab_dirty(t),
                                _ => true,
                            }
                    })
                    .map(|(_, t)| t.id)
                    .collect();
                self.close_tabs(tabs);
            }
            "workbench.action.closeAllEditors" => {
                let tabs = self.groups.iter().flat_map(|g| &g.tabs).filter(|t| !t.pinned).map(|t| t.id).collect();
                self.close_tabs(tabs);
            }
            "workbench.action.reopenClosedEditor" => {
                if let Some(path) = self.closed.pop() {
                    self.open(&path, Show::default());
                }
            }
            "workbench.action.keepEditor" => {
                let group = self.group_mut();
                let chosen = group.chosen();
                group.tabs.iter_mut().filter(|t| chosen.contains(&t.id)).for_each(|t| t.preview = false);
            }
            "workbench.action.pinEditor" | "workbench.action.unpinEditor" => {
                let group = self.group_mut();
                for id_of in group.chosen() {
                    if let Some(index) = group.find(id_of) {
                        group.pin(index, id == "workbench.action.pinEditor");
                    }
                }
            }
            "workbench.action.nextEditor" | "workbench.action.previousEditor" | "workbench.action.nextEditorInGroup" | "workbench.action.previousEditorInGroup" => {
                let group = self.group_mut();
                let count = group.tabs.len();
                if count > 0 {
                    let step = if id.contains("next") { 1 } else { count - 1 };
                    group.activate((group.active + step) % count);
                    self.focus_editor();
                    self.tab_shown();
                }
            }
            "workbench.action.firstEditorInGroup" | "workbench.action.lastEditorInGroup" => {
                let group = self.group_mut();
                group.activate(if id.contains("first") { 0 } else { group.tabs.len().saturating_sub(1) });
                self.focus_editor();
                self.tab_shown();
            }
            "workbench.action.moveEditorLeftInGroup" | "workbench.action.moveEditorRightInGroup" => {
                let to = if id.contains("Left") { at.1.saturating_sub(1) } else { at.1 + 1 };
                self.group_mut().shift(at.1, to);
            }
            "workbench.action.navigateBack" => self.go(true),
            "workbench.action.navigateForward" => self.go(false),
            "workbench.action.splitEditor" | "workbench.action.splitEditorRight" => self.split_editor(Side::Right),
            "workbench.action.splitEditorLeft" => self.split_editor(Side::Left),
            "workbench.action.splitEditorUp" => self.split_editor(Side::Up),
            "workbench.action.splitEditorDown" | "workbench.action.splitEditorOrthogonal" => self.split_editor(Side::Down),
            "workbench.action.focusLeftGroup" => self.go_to_group(Side::Left),
            "workbench.action.focusRightGroup" => self.go_to_group(Side::Right),
            "workbench.action.focusAboveGroup" => self.go_to_group(Side::Up),
            "workbench.action.focusBelowGroup" => self.go_to_group(Side::Down),
            "workbench.action.editor.changeLanguageMode" => self.pick_language(),
            "workbench.action.editor.changeEOL" => {
                let set = |eol: Eol| {
                    move |app: &mut App| {
                        if let Some((_, document)) = app.active_mut().filter(|(_, d)| d.buffer.eol != eol) {
                            document.buffer.eol = eol;
                            document.buffer.mark_dirty();
                        }
                    }
                };
                self.pick("Select End of Line Sequence", vec![Item::new("LF", set(Eol::Lf)), Item::new("CRLF", set(Eol::Crlf))]);
            }
            "workbench.action.editor.changeEncoding" => self.pick_encoding(),
            "changeEditorIndentation" => {
                let items = ["editor.action.indentUsingSpaces", "editor.action.indentUsingTabs", "editor.action.detectIndentation", "editor.action.indentationToSpaces", "editor.action.indentationToTabs", "editor.action.trimTrailingWhitespace"]
                    .into_iter()
                    .filter_map(|id| all().find(|c| c.id == id))
                    .map(|c| Item::new(c.title, |app| app.run(c.id)))
                    .collect();
                self.pick("Select Action", items);
            }
            "editor.action.indentUsingSpaces" | "editor.action.indentUsingTabs" => {
                let spaces = id.ends_with("Spaces");
                let items = (1..=8)
                    .map(|size| {
                        Item::new(size.to_string(), move |app| {
                            if let Some((_, document)) = app.active_mut() {
                                document.indent = crate::text::Indent { size, tab: size, spaces };
                            }
                        })
                    })
                    .collect();
                self.pick("Select Tab Size for Current File", items);
            }
            "editor.action.detectIndentation" => {
                let config = std::mem::take(&mut self.config);
                if let Some((_, document)) = self.active_mut() {
                    document.detect_indentation(&config);
                }
                self.config = config;
            }
            "editor.action.toggleWordWrap" => {
                let on = {
                    let config = &self.config;
                    self.active().is_some_and(|(view, document)| view.wrapping(document, config).width.is_some())
                };
                if let Some((view, _)) = self.active_mut() {
                    view.wrap = Some(!on);
                    view.scroll_x = 0.0;
                }
            }
            "editor.action.inspectTMScopes" => {
                let found = self.active_mut().map(|(view, document)| {
                    let position = document.buffer.position(view.head());
                    document.highlight(position.line + 1, std::time::Duration::from_millis(200));
                    document.highlighter.scopes_at(&document.buffer, position.line, position.column)
                });
                if let Some(scopes) = found {
                    self.inform(&scopes.join("\n"));
                }
            }
            "markdown.showPreview" | "markdown.showPreviewToSide" => self.show_preview(id.ends_with("ToSide")),
            _ => return false,
        }
        true
    }

    /// Asks for a path and goes on with it.
    /// Asks for a file, beginning beside the active one.
    pub fn ask_path(&mut self, title: &str, then: impl Fn(&mut App, PathBuf) + 'static) {
        let start = self.active_path().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| self.root());
        self.ask_file(super::filedialog::Wanted { title, ok: "OK", files: true, folders: false, save: false, start }, then);
    }

    fn pick_language(&mut self) {
        let Some((_, document)) = self.active() else { return };
        let current = document.language.clone();
        let detected = document.path().map(|p| self.languages.detect(p, &document.buffer.line(0)));
        let set = |id: String| {
            move |app: &mut App| {
                let Some(document) = app.active().map(|(_, d)| d.id) else { return };
                app.speak(document, &id);
            }
        };
        let mut items = Vec::new();
        if let Some(detected) = detected.filter(|d| *d != current) {
            items.push(Item::new("Auto Detect", set(detected)));
        }
        for language in self.languages.named() {
            let mut description = format!("({})", language.id);
            if language.id == current {
                description += " - Configured Language";
            }
            let icon = self.icons.file(&PathBuf::from(format!("x{}", language.extensions.first().map_or("", |e| e))), &language.id);
            items.push(Item { file_icon: icon, ..Item::new(language.name.clone(), set(language.id.clone())).describe(description) });
        }
        self.pick("Select Language Mode", items);
    }

    fn pick_encoding(&mut self) {
        let choose = |reopen: bool| {
            move |app: &mut App| {
                let items = encoding::ALL
                    .into_iter()
                    .map(|encoding| {
                        Item::new(encoding.label(), move |app: &mut App| {
                            let Some(id) = app.active().map(|(_, d)| d.id) else { return };
                            if let Some(document) = app.documents.get_mut(&id) {
                                document.encoding = encoding;
                                if !reopen {
                                    document.buffer.mark_dirty();
                                }
                            }
                            if reopen { app.reload_document(id) } else { app.save(id, true) }
                        })
                    })
                    .collect();
                app.pick(if reopen { "Select File Encoding to Reopen File" } else { "Select File Encoding to Save with" }, items);
            }
        };
        self.pick("Select Action", vec![Item::new("Reopen with Encoding", choose(true)), Item::new("Save with Encoding", choose(false))]);
    }

    // Finding.

    fn find_command(&mut self, id: &str) -> bool {
        match id {
            "actions.find" => self.open_find(false),
            "editor.action.startFindReplaceAction" => self.open_find(true),
            "closeFindWidget" | "closeReplaceInFilesWidget" if self.find.open => self.close_find(),
            "editor.action.nextMatchFindAction" => self.next_match(true),
            "editor.action.previousMatchFindAction" => self.next_match(false),
            "editor.action.nextSelectionMatchFindAction" | "editor.action.previousSelectionMatchFindAction" => {
                self.open_find(false);
                self.focus = Focus::Editor;
                self.next_match(id.contains("next"));
            }
            "editor.action.toggleReplace" => self.find.replacing = !self.find.replacing,
            "toggleFindCaseSensitive" => {
                self.find.options.case = !self.find.options.case;
                self.find_changed();
            }
            "toggleFindWholeWord" => {
                self.find.options.word = !self.find.options.word;
                self.find_changed();
            }
            "toggleFindRegex" => {
                self.find.options.regex = !self.find.options.regex;
                self.find_changed();
            }
            "togglePreserveCase" => self.find.preserve_case = !self.find.preserve_case,
            "toggleFindInSelection" => {
                self.find.within = if self.find.within.is_some() { None } else { self.active().map(|(v, _)| v.selections.primary().range()).filter(|r| !r.is_empty()) };
                self.find.stale = true;
            }
            "editor.action.replaceOne" => self.replace_one(),
            "editor.action.replaceAll" => self.replace_all(),
            "editor.action.selectAllMatches" => self.select_all_matches(),
            "history.showPrevious" if self.focus == Focus::Find => self.find_history(true),
            "history.showNext" if self.focus == Focus::Find => self.find_history(false),
            "history.showPrevious" | "history.showNext" => return self.field_history(id.ends_with("Previous")),
            "scm.viewPreviousCommit" | "scm.forceViewPreviousCommit" | "scm.viewNextCommit" | "scm.forceViewNextCommit" => return self.field_history(id.contains("Previous")),
            _ => return false,
        }
        true
    }

    /// Commands of the text editor itself. In a text field the keys do what they do in fields.
    fn text_command(&mut self, id: &str, args: &Value) -> bool {
        if self.focus_is_field() {
            return false;
        }
        let known = matches!(self.group().tab().map(|t| &t.content), Some(Content::Code(_) | Content::Diff(_) | Content::Multi(_)));
        if !known {
            return false;
        }
        let from = self.active().map_or(0, |(view, _)| view.selections.primary().start());
        let ran = self.edit(|editor: &mut Editor<'_>| editor.run(id, args)).unwrap_or(false);
        if ran && id == "editor.action.clipboardPasteAction" {
            self.pasted(from);
        }
        if ran && matches!(id, "jumpToNextSnippetPlaceholder" | "jumpToPrevSnippetPlaceholder") {
            self.offer_choices();
        }
        if ran && matches!(id, "cursorTop" | "cursorBottom" | "editor.action.jumpToBracket") {
            self.visited();
        }
        ran
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_listed_once() {
        let mut ids: Vec<&str> = all().map(|c| c.id).collect();
        ids.sort_unstable();
        let count = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), count);
        for command in all() {
            assert!(!matches!(When::parse(command.when), When::Never), "{}", command.id);
        }
    }
}
