//! An open document: its text, what is known about it, and where it lives.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use super::folding::Fold;
use super::highlight::Highlighter;
use crate::config::Config;
use crate::lang::Languages;
use crate::lang::config::LanguageConfig;
use crate::text::buffer::Eol;
use crate::text::conflicts::Conflict;
use crate::text::diff::Hunk;
use crate::text::encoding::Encoding;
use crate::text::{Buffer, Change, Edit, EditKind, Indent, Selections};
use crate::theme::{Style, Theme};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DocumentId(pub u32);

/// Where a document comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    File(PathBuf),
    /// Never saved; the number is part of its name.
    Untitled(u32),
    /// A new file that has a path to be saved to but does not exist yet.
    New(PathBuf),
    /// Text that only the program made, such as an older version of a file, with its title.
    Virtual { title: String, path: PathBuf },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Diagnostic {
    pub range: std::ops::Range<usize>,
    pub severity: Severity,
    pub message: String,
    pub source: String,
    pub code: String,
    pub code_link: Option<String>,
    /// Shown faded, as unused code is.
    pub unnecessary: bool,
    pub deprecated: bool,
    /// Whoever reported it, so that a new report replaces the old one.
    pub owner: String,
    /// The report as it came, for asking about fixes.
    pub raw: serde_json::Value,
}

/// A part of the text a language server gives a style.
#[derive(Debug, Clone, PartialEq)]
pub struct SemanticToken {
    pub range: std::ops::Range<usize>,
    pub style: Style,
}

/// Text shown between characters that is not in the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlayHint {
    pub at: usize,
    pub text: String,
    pub parameter: bool,
    pub pad_left: bool,
    pub pad_right: bool,
    /// A box in the color that is written after it, instead of text.
    pub color: Option<super::inline::Rgba>,
}

pub struct Document {
    pub id: DocumentId,
    pub origin: Origin,
    pub buffer: Buffer,
    pub language: String,
    pub config: Rc<LanguageConfig>,
    pub indent: Indent,
    pub encoding: Encoding,
    pub highlighter: Highlighter,
    pub read_only: bool,
    /// The file is gone from the disk.
    pub deleted: bool,
    /// When the file was last changed, as of the last time it was read or written.
    pub modified: Option<SystemTime>,
    pub diagnostics: Vec<Diagnostic>,
    pub semantic: Vec<SemanticToken>,
    pub inlay_hints: Vec<InlayHint>,
    /// The version of the text colors were last looked for in.
    colored: Option<u64>,
    folds: Option<(u64, Rc<[Fold]>)>,
    /// Folds made by hand.
    own_folds: Vec<Fold>,
    /// Folds a language server gave, which count more than those by indentation.
    pub server_folds: Option<Rc<[Fold]>>,
    /// The text git has staged or committed, to compare with.
    pub base: Option<Rc<str>>,
    changes: Vec<Change>,
    diff: Option<(u64, Rc<[Hunk]>)>,
    conflicts: std::cell::RefCell<Option<(u64, Rc<[Conflict]>)>>,
    /// Views that show this document.
    pub viewers: usize,
}

pub struct Opened {
    pub origin: Origin,
    pub text: String,
    pub encoding: Encoding,
    pub modified: Option<SystemTime>,
    /// `None` finds out from the name and the first line.
    pub language: Option<String>,
}

impl Document {
    pub fn new(id: DocumentId, opened: Opened, languages: &Languages, config: &Config, theme: &Rc<Theme>) -> Document {
        let mut buffer = Buffer::new(&opened.text);
        if !opened.text.contains('\n') {
            buffer.eol = if config.str("files.eol") == "\r\n" { Eol::Crlf } else { Eol::Lf };
        }
        let language = opened.language.unwrap_or_else(|| match &opened.origin {
            Origin::File(path) | Origin::New(path) | Origin::Virtual { path, .. } => languages.detect(path, &buffer.line(0)),
            Origin::Untitled(_) => match config.str("files.defaultLanguage") {
                "" => "plaintext".into(),
                language => language.to_string(),
            },
        });
        let lines = buffer.line_count();
        let mut document = Document {
            id,
            read_only: matches!(opened.origin, Origin::Virtual { .. }),
            origin: opened.origin,
            config: languages.config(&language),
            highlighter: Highlighter::new(None, theme.clone(), Vec::new(), &[], lines),
            language,
            buffer,
            indent: Indent::default(),
            encoding: opened.encoding,
            deleted: false,
            modified: opened.modified,
            diagnostics: Vec::new(),
            semantic: Vec::new(),
            inlay_hints: Vec::new(),
            colored: None,
            folds: None,
            own_folds: Vec::new(),
            server_folds: None,
            base: None,
            changes: Vec::new(),
            diff: None,
            conflicts: Default::default(),
            viewers: 0,
        };
        document.detect_indentation(config);
        document.restyle(languages, theme);
        document
    }

    /// Starts coloring over, as after another theme or language was chosen.
    pub fn restyle(&mut self, languages: &Languages, theme: &Rc<Theme>) {
        // Very large files are shown plain, as in VS Code.
        let large = self.buffer.rope().len_bytes() > 20 << 20 || self.buffer.line_count() > 300_000;
        let grammar = if large { None } else { languages.grammar(&self.language) };
        self.highlighter = Highlighter::new(grammar, theme.clone(), self.config.colorized.clone(), languages.unbalanced_scopes(&self.language), self.buffer.line_count());
        self.semantic.clear();
    }

    pub fn set_language(&mut self, language: &str, languages: &Languages, config: &Config, theme: &Rc<Theme>) {
        self.language = language.to_string();
        self.config = languages.config(language);
        self.folds = None;
        self.server_folds = None;
        self.diagnostics.clear();
        self.inlay_hints.clear();
        self.colored = None;
        self.detect_indentation(config);
        self.restyle(languages, theme);
    }

    /// Finds out how the file is indented, falling back on the settings.
    pub fn detect_indentation(&mut self, config: &Config) {
        let tab = (config.number_for("editor.tabSize", &self.language) as usize).clamp(1, 32);
        let size = match config.get_for("editor.indentSize", &self.language).as_u64() {
            Some(size) if size > 0 => size as usize,
            _ => tab,
        };
        let default = Indent { size, tab, spaces: config.bool_for("editor.insertSpaces", &self.language) };
        self.indent = if config.bool_for("editor.detectIndentation", &self.language) {
            let lines: Vec<_> = (0..self.buffer.line_count().min(10_000)).map(|l| self.buffer.line(l)).collect();
            Indent::guess(lines.iter().map(AsRef::as_ref), default)
        } else {
            default
        };
    }

    /// The path of the file, if it has or is to have one.
    pub fn path(&self) -> Option<&Path> {
        match &self.origin {
            Origin::File(path) | Origin::New(path) => Some(path),
            Origin::Untitled(_) | Origin::Virtual { .. } => None,
        }
    }

    /// The file it is, or an older version of.
    pub fn place(&self) -> Option<&Path> {
        match &self.origin {
            Origin::Virtual { path, .. } => Some(path),
            _ => self.path(),
        }
    }

    pub fn name(&self) -> String {
        match &self.origin {
            Origin::File(path) | Origin::New(path) => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            Origin::Untitled(number) => format!("Untitled-{number}"),
            Origin::Virtual { title, .. } => title.clone(),
        }
    }

    /// Whether there is something to save.
    pub fn is_dirty(&self) -> bool {
        match self.origin {
            Origin::Virtual { .. } => false,
            Origin::Untitled(_) => !self.buffer.is_empty(),
            _ => self.buffer.is_dirty(),
        }
    }

    pub fn edit(&mut self, edits: Vec<Edit>, kind: EditKind, before: &Selections, after: impl FnOnce(&Buffer) -> Selections) -> bool {
        if self.read_only {
            return false;
        }
        let changes = self.buffer.edit(edits, kind, before, after);
        self.follow(&changes);
        let changed = !changes.is_empty();
        self.changes.extend(changes);
        changed
    }

    pub fn undo(&mut self) -> Option<Selections> {
        let (changes, selections) = if self.read_only { None } else { self.buffer.undo() }?;
        self.follow(&changes);
        self.changes.extend(changes);
        Some(selections)
    }

    pub fn redo(&mut self) -> Option<Selections> {
        let (changes, selections) = if self.read_only { None } else { self.buffer.redo() }?;
        self.follow(&changes);
        self.changes.extend(changes);
        Some(selections)
    }

    /// Replaces the text by what a file now holds, changing only the lines that differ.
    pub fn reload(&mut self, text: &str) {
        let edits = self.buffer.edits_to(text);
        let read_only = std::mem::replace(&mut self.read_only, false);
        let here = Selections::default();
        self.edit(edits, EditKind::Other, &here, |_| here.clone());
        self.read_only = read_only;
        self.buffer.mark_saved();
        self.deleted = false;
    }

    /// The changes since the last call, for whoever keeps positions in this text.
    pub fn take_changes(&mut self) -> Vec<Change> {
        std::mem::take(&mut self.changes)
    }

    /// Returns changes that were only looked at.
    pub fn put_back(&mut self, changes: Vec<Change>) {
        self.changes.splice(0..0, changes);
    }

    /// Takes the hints of a language server in the place of those it gave before.
    pub fn set_hints(&mut self, hints: Vec<InlayHint>) {
        self.inlay_hints.retain(|h| h.color.is_some());
        self.inlay_hints.extend(hints);
        self.inlay_hints.sort_by_key(|h| h.at);
    }

    /// Finds the colors written in the text, if it changed since that was done.
    pub fn find_colors(&mut self, wanted: bool) {
        if self.colored == Some(self.buffer.version) && wanted {
            return;
        }
        if !wanted && self.colored.is_none() {
            return;
        }
        self.colored = wanted.then_some(self.buffer.version);
        self.inlay_hints.retain(|h| h.color.is_none());
        if wanted {
            let found = super::inline::colors(&self.buffer.plain(), &self.language);
            self.inlay_hints.extend(found.into_iter().map(|(at, color)| InlayHint { at, text: String::new(), parameter: false, pad_left: false, pad_right: false, color: Some(color) }));
            self.inlay_hints.sort_by_key(|h| h.at);
        }
    }

    /// Moves everything attached to the text along with changes to it.
    fn follow(&mut self, changes: &[Change]) {
        use crate::text::selection::shift;
        for change in changes {
            self.highlighter.changed(change);
            let inside = |range: &std::ops::Range<usize>| change.range.start < range.end && range.start < change.range.end;
            self.semantic.retain_mut(|token| {
                let keep = !inside(&token.range);
                token.range = shift(token.range.start, change)..shift(token.range.end, change);
                keep && token.range.start < token.range.end
            });
            self.inlay_hints.retain_mut(|hint| {
                let keep = !(change.range.start < hint.at && hint.at < change.range.end);
                hint.at = shift(hint.at, change);
                keep
            });
            let delta = change.new_lines as isize - (change.end.line - change.start.line) as isize;
            self.own_folds.retain_mut(|fold| {
                if change.end.line < fold.start {
                    fold.start = fold.start.saturating_add_signed(delta);
                    fold.end = fold.end.saturating_add_signed(delta);
                } else if change.start.line <= fold.end {
                    // What is written inside belongs to it.
                    fold.end = fold.end.saturating_add_signed(delta);
                }
                fold.end > fold.start
            });
            for diagnostic in &mut self.diagnostics {
                let range = &diagnostic.range;
                diagnostic.range = shift(range.start, change)..shift(range.end, change).max(shift(range.start, change));
            }
        }
        if !changes.is_empty() {
            self.server_folds = None;
        }
    }

    /// Brings the colors of the lines before `limit` up to date, within `budget`.
    pub fn highlight(&mut self, limit: usize, budget: Duration) -> bool {
        self.highlighter.update(&self.buffer, limit, budget)
    }

    /// What can be folded.
    pub fn folds(&mut self) -> Rc<[Fold]> {
        let found = self.found_folds();
        if self.own_folds.is_empty() {
            return found;
        }
        let mut all = self.own_folds.clone();
        all.extend(found.iter().filter(|f| !self.own_folds.iter().any(|own| own.start == f.start)));
        all.sort_by_key(|f| (f.start, std::cmp::Reverse(f.end)));
        all.into()
    }

    pub fn add_fold(&mut self, fold: Fold) {
        self.own_folds.retain(|f| f.start != fold.start);
        self.own_folds.push(fold);
    }

    /// Takes back folds that were made by hand.
    pub fn remove_folds(&mut self, gone: impl Fn(&Fold) -> bool) {
        self.own_folds.retain(|f| !gone(f));
    }

    fn found_folds(&mut self) -> Rc<[Fold]> {
        if let Some(folds) = &self.server_folds {
            return folds.clone();
        }
        if let Some((version, folds)) = &self.folds
            && *version == self.buffer.version
        {
            return folds.clone();
        }
        let folds: Rc<[Fold]> = super::folding::by_indentation(&self.buffer, &self.config, self.indent.tab).into();
        self.folds = Some((self.buffer.version, folds.clone()));
        folds
    }

    /// The lines that differ from what git has.
    pub fn changed_lines(&mut self) -> Rc<[Hunk]> {
        let Some(base) = &self.base else { return Rc::from([]) };
        if let Some((version, hunks)) = &self.diff
            && *version == self.buffer.version
        {
            return hunks.clone();
        }
        let hunks: Rc<[Hunk]> = crate::text::diff::lines(base, &self.buffer.plain(), false).into();
        self.diff = Some((self.buffer.version, hunks.clone()));
        hunks
    }

    /// The places a merge could not decide.
    pub fn conflicts(&self) -> Rc<[Conflict]> {
        let mut known = self.conflicts.borrow_mut();
        if known.as_ref().is_none_or(|(version, _)| *version != self.buffer.version) {
            *known = Some((self.buffer.version, crate::text::conflicts::find(&self.buffer).into()));
        }
        known.as_ref().map_or_else(|| Rc::from([]), |(_, found)| found.clone())
    }

    /// Those lines as they were last found, without looking again.
    pub fn known_changes(&self) -> Rc<[Hunk]> {
        self.diff.as_ref().map_or_else(|| Rc::from([]), |(_, hunks)| hunks.clone())
    }

    pub fn set_base(&mut self, base: Option<Rc<str>>) {
        if self.base != base {
            self.base = base;
            self.diff = None;
        }
    }

    /// The text as it is to be written, after the clean-ups the settings ask for.
    pub fn clean_up(&mut self, config: &Config, keep: &Selections) -> Selections {
        let language = self.language.clone();
        let on = |key: &str| config.bool_for(key, &language);
        let mut edits = Vec::new();
        let count = self.buffer.line_count();
        if on("files.trimTrailingWhitespace") {
            for line in 0..count {
                let text = self.buffer.line(line);
                let kept = text.trim_end_matches([' ', '\t']).chars().count();
                let length = text.chars().count();
                if kept < length {
                    let start = self.buffer.line_start(line);
                    edits.push(Edit::delete(start + kept..start + length));
                }
            }
        }
        if on("files.trimFinalNewlines") {
            let mut last = count;
            while last > 2 && self.buffer.line_len(last - 1) == 0 && self.buffer.line_len(last - 2) == 0 {
                last -= 1;
            }
            if last < count {
                edits.push(Edit::delete(self.buffer.line_start(last - 1)..self.buffer.len()));
            }
        }
        if on("files.insertFinalNewline") && !self.buffer.is_empty() && self.buffer.line_len(count - 1) > 0 {
            edits.push(Edit::insert(self.buffer.len(), "\n"));
        }
        if edits.is_empty() {
            return keep.clone();
        }
        let from = self.changes.len();
        self.edit(edits, EditKind::Other, keep, |_| keep.clone());
        keep.shift(&self.changes[from..])
    }
}

#[cfg(test)]
pub fn sample(text: &str, language: &str) -> Document {
    use crate::theme::{Customizations, builtin_themes};
    thread_local! {
        static LANGUAGES: Languages = Languages::builtin();
        static THEME: Rc<Theme> = Rc::new(builtin_themes()[0].load(&Customizations::default()).unwrap());
    }
    let opened = Opened { origin: Origin::Untitled(1), text: text.into(), encoding: Encoding::Utf8, modified: None, language: Some(language.into()) };
    LANGUAGES.with(|languages| THEME.with(|theme| Document::new(DocumentId(1), opened, languages, &Config::default(), theme)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::Selection;

    #[test]
    fn what_is_attached_to_the_text_moves_with_it() {
        let mut document = sample("let a = 1;\nlet b = 2;\n", "rust");
        document.diagnostics.push(Diagnostic {
            range: 15..16,
            severity: Severity::Error,
            message: "b".into(),
            source: String::new(),
            code: String::new(),
            code_link: None,
            unnecessary: false,
            deprecated: false,
            owner: "test".into(),
            raw: serde_json::Value::Null,
        });
        let here = Selections::single(Selection::caret(0));
        document.edit(vec![Edit::insert(0, "// x\n")], EditKind::Other, &here, |_| here.clone());
        assert_eq!(document.diagnostics[0].range, 20..21);
        assert_eq!(document.take_changes().len(), 1);
        assert!(document.take_changes().is_empty());
    }

    #[test]
    fn saving_cleans_up_as_the_settings_say() {
        let mut config = Config::default();
        config.set_user(serde_json::json!({
            "files.trimTrailingWhitespace": true, "files.insertFinalNewline": true, "files.trimFinalNewlines": true,
        }));
        let mut document = sample("a  \nb\t\n\n\n\n", "rust");
        let cursor = Selections::single(Selection::caret(5));
        let after = document.clean_up(&config, &cursor);
        assert_eq!(document.buffer.plain(), "a\nb\n");
        assert_eq!(after.primary().head, 3);
        let mut document = sample("a", "rust");
        document.clean_up(&config, &cursor);
        assert_eq!(document.buffer.plain(), "a\n");
    }

    #[test]
    fn lines_that_differ_from_git_are_known() {
        let mut document = sample("a\nB\nc\nd\n", "plaintext");
        document.set_base(Some("a\nb\nc\n".into()));
        let hunks = document.changed_lines();
        assert_eq!(hunks.iter().map(|h| (h.old.clone(), h.new.clone())).collect::<Vec<_>>(), [(1..2, 1..2), (3..3, 3..4)]);
    }
}
