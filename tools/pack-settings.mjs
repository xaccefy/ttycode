#!/usr/bin/env node
// Picks the settings ttycode honors out of VS Code's own "Open Default Settings (JSON)" document, so
// that names, defaults and descriptions are VS Code's.
//
//   node tools/pack-settings.mjs default-settings.jsonc schema.json
//
// The second file is what VS Code shows for `vscode://schemas/settings/user` (a link to it in a
// Markdown file opens it): the kinds and limits of values, and where a setting may be given.
//
// A test in `src/config.rs` checks that the program reads every setting listed here.
import fs from "node:fs";
import path from "node:path";

const WANTED = `
editor.acceptSuggestionOnCommitCharacter editor.acceptSuggestionOnEnter editor.autoClosingBrackets editor.autoClosingDelete
editor.autoClosingOvertype editor.autoClosingQuotes editor.autoIndent editor.autoSurround editor.bracketPairColorization.enabled
editor.colorDecorators editor.comments.ignoreEmptyLines editor.comments.insertSpace editor.cursorBlinking editor.cursorStyle
editor.cursorSurroundingLines editor.cursorWidth editor.detectIndentation editor.emptySelectionClipboard
editor.find.addExtraSpaceOnTop editor.find.autoFindInSelection editor.find.loop editor.find.seedSearchStringFromSelection editor.folding editor.fontFamily
editor.fontLigatures editor.fontSize editor.fontWeight editor.formatOnPaste editor.formatOnSave editor.glyphMargin
editor.guides.bracketPairs editor.guides.highlightActiveIndentation editor.guides.indentation editor.hover.delay
editor.hover.enabled editor.indentSize editor.inlayHints.enabled editor.insertSpaces editor.letterSpacing
editor.lightbulb.enabled editor.lineHeight editor.lineNumbers editor.links editor.matchBrackets editor.minimap.enabled
editor.minimap.side editor.mouseWheelScrollSensitivity editor.mouseWheelZoom editor.multiCursorModifier
editor.occurrencesHighlight editor.overviewRulerBorder editor.padding.bottom editor.padding.top editor.parameterHints.enabled
editor.quickSuggestions editor.quickSuggestionsDelay editor.suggest.insertMode editor.suggest.filterGraceful editor.suggest.matchOnWordStartOnly editor.suggest.selectionMode editor.suggest.showDeprecated editor.suggest.showIcons editor.suggest.showInlineDetails editor.suggest.showStatusBar editor.suggest.snippetsPreventQuickSuggestions editor.suggest.showMethods editor.suggest.showFunctions editor.suggest.showConstructors editor.suggest.showFields editor.suggest.showVariables editor.suggest.showClasses editor.suggest.showStructs editor.suggest.showInterfaces editor.suggest.showModules editor.suggest.showProperties editor.suggest.showEvents editor.suggest.showOperators editor.suggest.showUnits editor.suggest.showValues editor.suggest.showConstants editor.suggest.showEnums editor.suggest.showEnumMembers editor.suggest.showKeywords editor.suggest.showWords editor.suggest.showColors editor.suggest.showFiles editor.suggest.showReferences editor.suggest.showFolders editor.suggest.showTypeParameters editor.suggest.showSnippets
editor.suggestFontSize editor.suggestLineHeight editor.suggestSelection editor.parameterHints.cycle editor.renderControlCharacters editor.renderLineHighlight
editor.renderWhitespace editor.rulers editor.scrollBeyondLastLine editor.selectionHighlight
editor.semanticHighlighting.enabled editor.showFoldingControls editor.snippetSuggestions editor.stickyScroll.enabled
editor.stickyScroll.maxLineCount editor.suggestOnTriggerCharacters editor.tabCompletion editor.tabSize
editor.trimAutoWhitespace editor.wordBasedSuggestions editor.wordSeparators editor.wordWrap editor.wordWrapColumn
editor.wrappingIndent editor.foldingHighlight editor.useTabStops editor.codeLens editor.columnSelection
editor.overtypeCursorStyle editor.overtypeOnPaste editor.dropIntoEditor.enabled
editor.hover.above editor.hover.hidingDelay editor.hover.sticky editor.occurrencesHighlightDelay
editor.selectionHighlightMaxLength editor.selectionHighlightMultiline editor.codeActionWidget.includeNearbyQuickFixes
editor.codeActionWidget.showHeaders editor.defaultFormatter
merge-conflict.autoNavigateNextConflict.enabled merge-conflict.codeLens.enabled merge-conflict.decorators.enabled
merge-conflict.diffViewPosition git.showActionButton git.useIntegratedAskPass
scm.graph.pageOnScroll scm.graph.pageSize scm.graph.showIncomingChanges scm.graph.showOutgoingChanges
json.schemaDownload.enable json.schemas json.validate.enable json.format.enable
files.associations files.autoSave files.autoSaveDelay files.defaultLanguage files.encoding files.eol files.exclude
files.insertFinalNewline files.trimFinalNewlines files.trimTrailingWhitespace files.watcherExclude
explorer.autoReveal explorer.autoRevealExclude explorer.compactFolders explorer.confirmDelete explorer.confirmDragAndDrop
explorer.confirmUndo explorer.copyPathSeparator explorer.copyRelativePathSeparator explorer.decorations.badges
explorer.decorations.colors explorer.enableDragAndDrop explorer.enableUndo explorer.excludeGitIgnore
explorer.fileNesting.enabled explorer.fileNesting.expand explorer.fileNesting.patterns explorer.incrementalNaming
explorer.openEditors.visible explorer.openEditors.minVisible explorer.openEditors.sortOrder
explorer.sortOrder explorer.sortOrderLexicographicOptions explorer.sortOrderReverse
workbench.list.multiSelectModifier workbench.list.openMode workbench.list.typeNavigationMode workbench.tree.expandMode
search.collapseResults search.decorations.badges search.decorations.colors search.defaultViewMode search.maxResults
search.searchOnTypeDebouncePeriod search.seedOnFocus search.seedWithNearestWord search.sortOrder
search.useGlobalIgnoreFiles search.useParentIgnoreFiles search.useReplacePreview
search.exclude search.showLineNumbers search.smartCase search.useIgnoreFiles search.searchOnType search.followSymlinks
scm.defaultViewMode scm.diffDecorations scm.countBadge scm.inputFontFamily
git.enabled git.autofetch git.autofetchPeriod git.confirmSync git.enableSmartCommit git.path git.untrackedChanges
git.decorations.enabled
terminal.integrated.fontFamily terminal.integrated.fontSize terminal.integrated.lineHeight terminal.integrated.cursorStyle
terminal.integrated.cursorBlinking terminal.integrated.scrollback terminal.integrated.copyOnSelection terminal.integrated.cwd
terminal.integrated.defaultProfile.linux terminal.integrated.profiles.linux terminal.integrated.env.linux
terminal.integrated.rightClickBehavior terminal.integrated.confirmOnKill terminal.integrated.commandsToSkipShell
terminal.integrated.drawBoldTextInBrightColors terminal.integrated.shellIntegration.enabled
terminal.integrated.shellIntegration.decorationsEnabled terminal.integrated.stickyScroll.enabled
terminal.integrated.confirmOnExit
terminal.integrated.allowChords terminal.integrated.allowedLinkSchemes terminal.integrated.altClickMovesCursor terminal.integrated.automationProfile.linux
terminal.integrated.bellDuration terminal.integrated.cursorStyleInactive terminal.integrated.cursorWidth terminal.integrated.defaultLocation
terminal.integrated.detectLocale terminal.integrated.enableFileLinks terminal.integrated.enableKittyKeyboardProtocol
terminal.integrated.enableMultiLinePasteWarning terminal.integrated.enableNotifications terminal.integrated.enablePersistentSessions
terminal.integrated.enableVisualBell terminal.integrated.fastScrollSensitivity terminal.integrated.focusAfterRun
terminal.integrated.fontWeight terminal.integrated.fontWeightBold terminal.integrated.hideOnLastClosed terminal.integrated.hideOnStartup
terminal.integrated.ignoreBracketedPasteMode terminal.integrated.letterSpacing terminal.integrated.middleClickBehavior
terminal.integrated.minimumContrastRatio terminal.integrated.mouseWheelScrollSensitivity terminal.integrated.mouseWheelZoom
terminal.integrated.persistentSessionScrollback terminal.integrated.resizeDimensionsOverlay.enabled terminal.integrated.sendKeybindingsToShell
terminal.integrated.shellIntegration.history terminal.integrated.shellIntegration.quickFixEnabled terminal.integrated.shellIntegration.showCommandGuide
terminal.integrated.showExitAlert terminal.integrated.splitCwd terminal.integrated.stickyScroll.ignoredCommands
terminal.integrated.stickyScroll.maxLineCount terminal.integrated.tabs.defaultColor terminal.integrated.tabs.defaultIcon
terminal.integrated.tabs.description terminal.integrated.tabs.enabled terminal.integrated.tabs.focusMode terminal.integrated.tabs.hideCondition
terminal.integrated.tabs.location terminal.integrated.tabs.separator terminal.integrated.tabs.showActions
terminal.integrated.tabs.showActiveTerminal terminal.integrated.tabs.title terminal.integrated.wordSeparators
workbench.colorTheme workbench.colorCustomizations editor.tokenColorCustomizations editor.semanticTokenColorCustomizations
workbench.iconTheme workbench.productIconTheme workbench.activityBar.location workbench.sideBar.location workbench.statusBar.visible
workbench.startupEditor workbench.tree.indent workbench.tree.renderIndentGuides workbench.editor.enablePreview
workbench.editor.showTabs workbench.editor.tabSizing workbench.editor.highlightModifiedTabs workbench.editor.closeEmptyGroups
workbench.editor.openPositioning workbench.editor.decorations.badges workbench.editor.decorations.colors
workbench.editor.showIcons workbench.editor.alwaysShowEditorActions workbench.editor.centeredLayoutAutoResize
workbench.editor.centeredLayoutFixedWidth workbench.editor.closeOnFileDelete workbench.editor.customLabels.enabled
workbench.editor.customLabels.patterns workbench.editor.doubleClickTabToToggleEditorGroupSizes workbench.editor.empty.hint
workbench.editor.enablePreviewFromCodeNavigation workbench.editor.focusRecentEditorAfterClose workbench.editor.labelFormat
workbench.editor.limit.enabled workbench.editor.limit.excludeDirty workbench.editor.limit.perEditorGroup workbench.editor.limit.value
workbench.editor.mouseBackForwardToNavigate workbench.editor.navigationScope workbench.editor.pinnedTabSizing
workbench.editor.pinnedTabsOnSeparateRow workbench.editor.preventPinnedEditorClose workbench.editor.restoreViewState
workbench.editor.revealIfOpen workbench.editor.scrollToSwitchTabs workbench.editor.sharedViewState workbench.editor.showTabIndex
workbench.editor.splitInGroupLayout workbench.editor.splitOnDragAndDrop workbench.editor.splitSizing
workbench.editor.tabActionCloseVisibility workbench.editor.tabActionLocation workbench.editor.tabActionUnpinVisibility
workbench.editor.tabSizingFixedMaxWidth workbench.editor.tabSizingFixedMinWidth workbench.editor.titleScrollbarSizing
workbench.editor.titleScrollbarVisibility workbench.editor.untitled.labelFormat workbench.editor.wrapTabs
window.density.editorTabHeight workbench.shadows workbench.hover.delay workbench.sash.hoverDelay workbench.sash.size
workbench.activityBar.autoHide workbench.activityBar.compact workbench.activityBar.iconClickBehavior
workbench.layoutControl.enabled workbench.layoutControl.type workbench.panel.opensMaximized workbench.panel.showLabels
workbench.secondarySideBar.defaultVisibility workbench.secondarySideBar.showLabels workbench.view.alwaysShowHeaderActions
workbench.quickOpen.closeOnFocusLost
workbench.quickOpen.preserveInput workbench.commandPalette.history
workbench.commandPalette.preserveInput workbench.panel.defaultLocation workbench.editor.useModal
window.title window.titleSeparator window.menuBarVisibility window.customMenuBarAltFocus window.enableMenuBarMnemonics
window.confirmBeforeClose window.autoDetectColorScheme
zenMode.centerLayout zenMode.fullScreen zenMode.hideActivityBar zenMode.hideLineNumbers zenMode.hideStatusBar zenMode.restore
zenMode.showTabs zenMode.silentNotifications
workbench.preferredDarkColorTheme workbench.preferredLightColorTheme
breadcrumbs.enabled breadcrumbs.icons breadcrumbs.filePath breadcrumbs.symbolPath
diffEditor.renderSideBySide diffEditor.ignoreTrimWhitespace diffEditor.renderIndicators
diffEditor.renderMarginRevertIcon diffEditor.useInlineViewWhenSpaceIsLimited diffEditor.renderSideBySideInlineBreakpoint
problems.decorations.enabled problems.showCurrentInStatus problems.defaultViewMode
outline.icons
workbench.editor.enablePreviewFromQuickOpen workbench.editor.openSideBySideDirection workbench.editor.editorActionsLocation
search.quickOpen.includeHistory search.quickOpen.history.filterSortOrder scm.defaultViewSortKey breadcrumbs.symbolPathSeparator git.blame.statusBarItem.enabled
workbench.tree.enableStickyScroll workbench.tree.stickyScrollMaxItemCount workbench.list.defaultFindMode workbench.list.defaultFindMatchType
search.searchEditor.defaultNumberOfContextLines search.searchEditor.doubleClickBehaviour
workbench.notifications.position workbench.notifications.showInTitleBar
git.allowForcePush git.allowNoVerifyCommit git.alwaysSignOff git.autoStash git.branchPrefix git.branchProtection git.branchProtectionPrompt
git.branchSortOrder git.branchValidationRegex git.branchWhitespaceChar git.commitShortHashLength git.confirmEmptyCommits git.confirmForcePush
git.confirmNoVerifyCommit git.defaultBranchName git.defaultCloneDirectory git.discardUntrackedChangesToTrash git.enableCommitSigning
git.fetchOnPull git.followTagsWhenSync git.openAfterClone git.postCommitCommand git.promptToSaveFilesBeforeCommit
git.promptToSaveFilesBeforeStash git.pruneOnFetch git.pullTags git.rebaseWhenSync git.requireGitUserConfig git.showPushSuccessNotification
git.showReferenceDetails git.smartCommitChanges git.suggestSmartCommit git.useCommitInputAsStashMessage git.useEditorAsCommitInput
git.useForcePushIfIncludes git.useForcePushWithLease git.verboseCommit
git.blame.statusBarItem.template
diffEditor.hideUnchangedRegions.enabled diffEditor.hideUnchangedRegions.contextLineCount
diffEditor.hideUnchangedRegions.minimumLineCount diffEditor.hideUnchangedRegions.revealLineCount
diffEditor.maxComputationTime diffEditor.renderGutterMenu diffEditor.wordWrap
task.allowAutomaticTasks task.autoDetect task.problemMatchers.neverPrompt task.quickOpen.detail task.quickOpen.history
task.quickOpen.showAll task.quickOpen.skip task.saveBeforeRun npm.autoDetect npm.packageManager
typescript.tsc.autoDetect output.smartScroll.enabled
extensions.autoUpdate extensions.autoUpdateDelay extensions.autoCheckUpdates extensions.ignoreRecommendations extensions.closeExtensionDetailsOnViewChange extensions.showRecommendationsOnlyOnDemand
html.autoClosingTags javascript.autoClosingTags typescript.autoClosingTags
emmet.triggerExpansionOnTab emmet.showExpandedAbbreviation emmet.showAbbreviationSuggestions emmet.includeLanguages
emmet.excludeLanguages emmet.variables
`.trim().split(/\s+/);

const source = fs.readFileSync(process.argv[2], "utf8").split("\n");
const found = new Map();
let comment = [];
for (let at = 0; at < source.length; at++) {
  const line = source[at];
  const said = /^\t\/\/ ?(.*)$/.exec(line);
  if (said) {
    comment.push(said[1]);
    continue;
  }
  const member = /^\t"((?:[^"\\]|\\.)+)": (.*)$/.exec(line);
  if (!member) {
    if (line.trim() === "") comment = [];
    continue;
  }
  let value = member[2];
  // A value over several lines ends at the bracket indented like its key.
  while (/[{[]$/.test(member[2]) && !/^\t[}\]],?$/.test(source[at])) value += "\n" + source[++at];
  found.set(member[1], { value: JSON.parse(value.replace(/,$/, "")), comment });
  comment = [];
}

/** Choices that the exported defaults do not describe. */
const NAMED = {
  "editor.cursorStyle": "line block underline line-thin block-outline underline-thin",
  "editor.cursorBlinking": "blink smooth phase expand solid",
  "editor.renderWhitespace": "none boundary selection trailing all",
  "editor.lineNumbers": "off on relative interval",
  "editor.wordWrap": "off on wordWrapColumn bounded",
  "editor.minimap.side": "left right",
  "editor.overtypeCursorStyle": "line block underline line-thin block-outline underline-thin",
  "terminal.integrated.cursorStyle": "block line underline",
  "terminal.integrated.shellIntegration.decorationsEnabled": "both gutter overviewRuler never",
  "npm.packageManager": "auto npm yarn pnpm bun",
  "emmet.showExpandedAbbreviation": "never always inMarkupAndStylesheetFilesOnly",
  "workbench.sideBar.location": "left right",
};

/** Other settings are named as `#name#`, which the exported text has lost the marks of. */
const document = JSON.parse(fs.readFileSync(process.argv[3], "utf8"));
/** What the schema says of a setting, without references. */
function schemaOf(node) {
  if (Array.isArray(node)) return node.map(schemaOf);
  if (!node || typeof node !== "object") return node;
  const { $ref, ...rest } = node;
  const own = Object.fromEntries(Object.entries(rest).map(([key, value]) => [key, schemaOf(value)]));
  return $ref?.startsWith("#/$defs/") ? { ...schemaOf(document.$defs[$ref.slice(8)]), ...own } : own;
}
/** What is needed for telling whether a value is fine. Texts are left out but for messages. */
const RULES = ["type", "minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum", "multipleOf", "minLength", "maxLength", "pattern", "patternErrorMessage", "errorMessage", "enum", "items", "minItems", "maxItems", "uniqueItems", "additionalProperties", "properties", "patternProperties", "required", "anyOf", "oneOf"];
function rules(node) {
  if (Array.isArray(node)) return node.map(rules);
  if (!node || typeof node !== "object") return node;
  const out = {};
  for (const key of RULES) {
    if (node[key] === undefined) continue;
    const named = key === "properties" || key === "patternProperties";
    out[key] = named ? Object.fromEntries(Object.entries(node[key]).map(([name, value]) => [name, rules(value)])) : rules(node[key]);
  }
  return out;
}

const plain = (text) => text.replace(/`([^`]+)`/g, (all, key) => (found.has(key) ? "`#" + key + "#`" : all)).trim();
const settings = [];
for (const key of WANTED) {
  const entry = found.get(key);
  if (!entry) {
    console.error(`missing: ${key}`);
    continue;
  }
  const words = [];
  const choices = [];
  // The first setting of a section has the title of that above its own text.
  const titled = entry.comment.length > 1 && entry.comment[0].length < 40 && !/[.:]$/.test(entry.comment[0]);
  for (const line of titled ? entry.comment.slice(1) : entry.comment) {
    const choice = /^ +- ([^:]+)(?:: (.*))?$/.exec(line);
    if (choice) choices.push([choice[1], plain(choice[2] ?? "")]);
    else words.push(line);
  }
  if (!choices.length && NAMED[key]) choices.push(...NAMED[key].split(" ").map((name) => [name, ""]));
  const known = schemaOf(document.properties[key] ?? {});
  const said = known.markdownDescription ?? known.description;
  const setting = { key, default: entry.value, description: said ? said.replace(/&nbsp;/g, "").replace(/\n{2,}/g, "\n").trim() : plain(words.join("\n").replace(/&nbsp;/g, "")).replace(/\n{2,}/g, "\n") };
  // Themes and shells are those of the machine the program runs on.
  if (known.enum && !/^workbench\..*(Theme|theme)$|defaultProfile/.test(key)) {
    const about = known.markdownEnumDescriptions ?? known.enumDescriptions ?? [];
    setting.choices = known.enum.map((value, at) => [value === null ? "null" : String(value), (about[at] ?? "").trim()]);
    if (known.enumItemLabels) setting.labels = known.enum.map((_, at) => known.enumItemLabels[at] ?? "");
  } else if (NAMED[key]) setting.choices = choices;
  const rule = /rofiles?\.linux$/.test(key) ? { type: known.type } : rules(known);
  delete rule.enum;
  if (Object.keys(rule).length) setting.rules = rule;
  if (known.scope) setting.scope = known.scope;
  if (known.tags?.length) setting.tags = known.tags;
  settings.push(setting);
}
// The original runs in a browser, where zooming is up to the browser.
settings.push({
  key: "window.zoomLevel",
  default: 0,
  description: "Adjust the default zoom level for all windows. Each increment above `0` (e.g. `1`) or below (e.g. `-1`) represents zooming `20%` larger or smaller.",
});
const out = path.join(import.meta.dirname, "..", "assets", "settings.json");
fs.writeFileSync(out, "[\n" + settings.map((s) => JSON.stringify(s)).join(",\n") + "\n]\n");
console.log(`${settings.length} of ${found.size} settings`);
