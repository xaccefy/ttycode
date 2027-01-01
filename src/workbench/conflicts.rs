//! Merge conflicts in an editor: the colors of both sides, the links above each, and the commands
//! that decide them. How they are found is in `text/conflicts.rs`.

use std::path::PathBuf;

use super::documents::Show;
use super::groups::Content;
use super::App;
use crate::editor::view::Reveal;
use crate::editor::{Document, DocumentId};
use crate::gfx::Color;
use crate::text::conflicts::{Conflict, Part, Take};
use crate::text::{EditKind, Selection, Selections};
use crate::theme::Theme;

/// What the links above a conflict do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decide {
    Take(Take),
    Compare,
}

pub const LINKS: [(&str, Decide); 4] = [
    ("Accept Current Change", Decide::Take(Take::Current)),
    ("Accept Incoming Change", Decide::Take(Take::Incoming)),
    ("Accept Both Changes", Decide::Take(Take::Both)),
    ("Compare Changes", Decide::Compare),
];

/// The background of a line of a conflict.
pub fn line_color(conflicts: &[Conflict], theme: &Theme, line: usize) -> Option<Color> {
    let part = conflicts.iter().find_map(|c| c.part(line))?;
    theme.get(match part {
        Part::CurrentHeader => "merge.currentHeaderBackground",
        Part::Current => "merge.currentContentBackground",
        Part::CommonHeader => "merge.commonHeaderBackground",
        Part::Common => "merge.commonContentBackground",
        Part::Incoming => "merge.incomingContentBackground",
        Part::IncomingHeader => "merge.incomingHeaderBackground",
        Part::Middle => return None,
    })
}

impl App {
    /// The conflicts of a document that are shown in colors.
    pub fn conflicts_in(&self, document: &Document) -> std::rc::Rc<[Conflict]> {
        if self.config.bool("merge-conflict.decorators.enabled") { document.conflicts() } else { std::rc::Rc::from([]) }
    }

    /// Whether there are links above conflicts.
    pub fn conflict_links(&self, document: &Document) -> bool {
        self.config.bool("editor.codeLens") && self.config.bool("merge-conflict.codeLens.enabled") && !document.read_only
    }

    /// How many conflicts the active file has, for the buttons that go through them.
    pub fn conflict_count(&self) -> usize {
        self.active().filter(|(_, d)| self.conflict_links(d)).map_or(0, |(_, d)| d.conflicts().len())
    }

    fn conflict_warning(&mut self, message: &str) {
        self.notify_from("Merge Conflict", "warning", message, Vec::new());
    }

    /// Replaces conflicts in one step that can be undone.
    fn decide(&mut self, id: DocumentId, conflicts: &[Conflict], take: Take) {
        let before = self.active().filter(|(_, d)| d.id == id).map(|(v, _)| v.selections.clone()).unwrap_or_default();
        let Some(document) = self.documents.get_mut(&id).filter(|d| !d.read_only) else { return };
        let edits = conflicts.iter().map(|c| c.taking(&document.buffer, take)).collect();
        document.buffer.break_undo();
        document.edit(edits, EditKind::Other, &before, |_| Selections::default());
        document.buffer.break_undo();
        self.document_changed(id, None);
    }

    /// The conflict the cursor is in.
    fn conflict_here(&self) -> Option<Conflict> {
        let (view, document) = self.active()?;
        let head = view.head();
        document.conflicts().iter().find(|c| { let r = c.range(&document.buffer); r.start <= head && head <= r.end }).cloned()
    }

    /// Decides one conflict, by its number or else the one with the cursor.
    pub fn decide_one(&mut self, number: Option<usize>, how: Decide) {
        let Some((id, all)) = self.active().map(|(_, d)| (d.id, d.conflicts())) else { return };
        let one = match number {
            Some(number) => all.get(number).cloned(),
            None => self.conflict_here(),
        };
        let Some(one) = one else { return self.conflict_warning("Editor cursor is not within a merge conflict") };
        match how {
            Decide::Compare => self.compare_conflict(id, &all, &one),
            Decide::Take(take) => {
                self.decide(id, &[one], take);
                if self.config.bool("merge-conflict.autoNavigateNextConflict.enabled") {
                    self.next_conflict(true);
                }
            }
        }
    }

    fn decide_all(&mut self, take: Take) {
        let Some((id, all)) = self.active().map(|(_, d)| (d.id, d.conflicts())) else { return };
        if all.is_empty() {
            return self.conflict_warning("No merge conflicts found in this file");
        }
        self.decide(id, &all, take);
    }

    /// Decides all conflicts of some files, which are open afterwards for that to be saved.
    pub fn decide_files(&mut self, paths: Vec<PathBuf>, take: Take) {
        for path in paths {
            let Some(id) = self.document_for(&path) else { continue };
            let all = self.documents.get(&id).map(|d| d.conflicts()).unwrap_or_else(|| std::rc::Rc::from([]));
            if all.is_empty() {
                self.release_document(id);
                continue;
            }
            self.decide(id, &all, take);
            let shown = self.groups.iter().flat_map(|g| &g.tabs).any(|t| matches!(&t.content, Content::Code(v) if v.document == id));
            if !shown {
                self.open_document(id, &Show { background: true, keep_focus: true, ..Show::default() });
            }
        }
    }

    /// Takes the side of a conflict the cursor is in.
    fn decide_by_cursor(&mut self) {
        let Some(one) = self.conflict_here() else { return self.conflict_warning("Editor cursor is not within a merge conflict") };
        let Some(line) = self.active().map(|(view, d)| d.buffer.line_of(view.head())) else { return };
        match one.part(line) {
            Some(Part::CurrentHeader | Part::Current) => self.decide_one(None, Decide::Take(Take::Current)),
            Some(Part::Common | Part::CommonHeader) => self.conflict_warning("Editor cursor is within the common ancestors block, please move it to either the \"current\" or \"incoming\" block"),
            Some(Part::Middle) => self.conflict_warning("Editor cursor is within the merge conflict splitter, please move it to either the \"current\" or \"incoming\" block"),
            _ => self.decide_one(None, Decide::Take(Take::Incoming)),
        }
    }

    fn next_conflict(&mut self, forward: bool) {
        let Some((view, document)) = self.active() else { return };
        let ranges: Vec<_> = document.conflicts().iter().map(|c| c.range(&document.buffer)).collect();
        let head = view.head();
        let quiet = self.config.bool("merge-conflict.autoNavigateNextConflict.enabled");
        let inside = |r: &std::ops::Range<usize>| r.start <= head && head <= r.end;
        let to = match ranges.as_slice() {
            [] if quiet => return,
            [] => return self.conflict_warning("No merge conflicts found in this file"),
            [one] if inside(one) => return self.conflict_warning("No other merge conflicts within this file"),
            [one] => one,
            many if forward => many.iter().find(|r| head < r.start).unwrap_or(&many[0]),
            many => many.iter().rfind(|r| head > r.start && !inside(r)).unwrap_or(&many[many.len() - 1]),
        }
        .start;
        if let Some((view, _)) = self.active_mut() {
            view.select(Selections::single(Selection::caret(to)));
            view.reveal = Some(Reveal::Minimal);
        }
        self.focus_editor();
    }

    /// Shows both sides of all conflicts of a file beside each other, at one of them.
    fn compare_conflict(&mut self, id: DocumentId, all: &[Conflict], one: &Conflict) {
        let Some(document) = self.documents.get(&id) else { return };
        let side = |take: Take| {
            let mut copy = crate::text::Buffer::new(&document.buffer.plain());
            let edits = all.iter().map(|c| { let of = if take == Take::Current { c.current() } else { c.incoming() }; c.leaving(&copy, of) }).collect();
            copy.edit(edits, EditKind::Other, &Selections::default(), |_| Selections::default());
            copy.plain()
        };
        let (current, incoming) = (side(Take::Current), side(Take::Incoming));
        let path = document.path().map_or_else(|| document.name().into(), PathBuf::from);
        let name = super::editors::file_name(&path);
        // The lines the conflicts before it are longer by than what takes their place.
        let more: usize = all.iter().take_while(|c| *c != one).map(|c| c.end + 1 - c.start - c.incoming().len()).sum();
        let line = one.start - more;
        let position = self.config.str("merge-conflict.diffViewPosition").to_string();
        let (left, right) = (self.virtual_document(&name, &path, &current), self.virtual_document(&name, &path, &incoming));
        let mut diff = super::diff::DiffView::new(format!("{name}: Current Changes ↔ Incoming Changes"), left, right);
        diff.stay();
        if let Some(document) = self.documents.get(&right) {
            let line = line.min(document.buffer.line_count() - 1);
            diff.view.select(Selections::single(Selection::caret(document.buffer.line_start(line))));
            diff.center = Some(line..line + 1);
        }
        if position == "Below" {
            self.run("workbench.action.newGroupBelow");
        }
        self.open_content(Content::Diff(Box::new(diff)), &Show { preview: true, beside: position == "Beside", ..Show::default() });
    }

    /// Runs a command about conflicts. False when `id` is not one.
    pub fn conflict_command(&mut self, id: &str) -> bool {
        let Some(name) = id.strip_prefix("merge-conflict.") else { return false };
        match name {
            "accept.current" => self.decide_one(None, Decide::Take(Take::Current)),
            "accept.incoming" => self.decide_one(None, Decide::Take(Take::Incoming)),
            "accept.both" => self.decide_one(None, Decide::Take(Take::Both)),
            "accept.selection" => self.decide_by_cursor(),
            "accept.all-current" => self.decide_all(Take::Current),
            "accept.all-incoming" => self.decide_all(Take::Incoming),
            "accept.all-both" => self.decide_all(Take::Both),
            "next" => self.next_conflict(true),
            "previous" => self.next_conflict(false),
            "compare" => self.decide_one(None, Decide::Compare),
            _ => return false,
        }
        true
    }
}

/// The words behind the markers of a conflict, and where the colors of both sides show in the
/// strip beside the scrollbar.
pub fn note(part: Part) -> Option<&'static str> {
    match part {
        Part::CurrentHeader => Some("(Current Change)"),
        Part::IncomingHeader => Some("(Incoming Change)"),
        _ => None,
    }
}

pub fn strips(conflict: &Conflict) -> Vec<(std::ops::Range<usize>, &'static str)> {
    let mut out = vec![(conflict.current(), "editorOverviewRuler.currentContentForeground"), (conflict.incoming(), "editorOverviewRuler.incomingContentForeground")];
    for (at, line) in conflict.common.iter().enumerate() {
        let end = conflict.common.get(at + 1).copied().unwrap_or(conflict.middle);
        out.push((line + 1..end, "editorOverviewRuler.commonContentForeground"));
    }
    out.retain(|(lines, _)| !lines.is_empty());
    out
}
