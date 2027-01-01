//! A list of places in files, such as everywhere a name is used, grouped by file; or the tree of
//! `hierarchy.rs`, which the peek view shows in the same place.

use std::collections::{BTreeMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;

use super::language::Location;
use super::tree::{Opened, Row, RowIcon};
use super::{App, Area};
use crate::text::Buffer;

#[derive(Debug, Clone)]
pub struct Reference {
    pub location: Location,
    /// The line it is on, and where it is in that, in bytes.
    text: String,
    within: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferenceRow {
    File(usize),
    Place(usize, usize),
    /// A node of the tree.
    Node(usize),
}

#[derive(Default)]
pub struct References {
    pub title: String,
    pub files: Vec<(PathBuf, Vec<Reference>)>,
    pub rows: Vec<ReferenceRow>,
    closed: HashSet<usize>,
    pub hierarchy: Option<Box<super::hierarchy::Hierarchy>>,
}

impl References {
    pub fn count(&self) -> usize {
        self.files.iter().map(|(_, list)| list.len()).sum()
    }

    /// Every place in a file.
    pub fn places_in(&self, path: &std::path::Path) -> impl Iterator<Item = &Location> {
        self.files.iter().filter(move |(p, _)| p == path).flat_map(|(_, list)| list.iter().map(|r| &r.location))
    }

    pub fn list_rows(&mut self) {
        self.rows.clear();
        if let Some(hierarchy) = &self.hierarchy {
            self.rows.extend(hierarchy.visible().into_iter().map(ReferenceRow::Node));
            return;
        }
        // A single file does not need to be told apart.
        if let [(_, list)] = &self.files[..] {
            self.rows.extend((0..list.len()).map(|n| ReferenceRow::Place(0, n)));
            return;
        }
        for (index, (_, list)) in self.files.iter().enumerate() {
            self.rows.push(ReferenceRow::File(index));
            if !self.closed.contains(&index) {
                self.rows.extend((0..list.len()).map(|n| ReferenceRow::Place(index, n)));
            }
        }
    }

    pub fn node(&self, row: usize) -> Option<usize> {
        match self.rows.get(row)? {
            ReferenceRow::Node(at) => Some(*at),
            _ => None,
        }
    }

    /// What the preview shows for a row.
    pub fn shows(&self, row: usize) -> Option<&Location> {
        match self.node(row) {
            Some(at) => self.hierarchy.as_ref()?.nodes.get(at).map(|n| &n.shows),
            None => self.place(row).map(|r| &r.location),
        }
    }

    /// What stands out in the preview of a file, with that row in focus.
    pub fn marked<'a>(&'a self, path: &'a std::path::Path, row: Option<usize>) -> Vec<&'a Location> {
        match (&self.hierarchy, row.and_then(|r| self.node(r))) {
            (Some(hierarchy), Some(at)) => hierarchy.nodes[at].marks.iter().filter(|l| l.path == path).collect(),
            _ => self.places_in(path).collect(),
        }
    }

    pub fn place(&self, row: usize) -> Option<&Reference> {
        match self.rows.get(row)? {
            ReferenceRow::Node(_) => None,
            ReferenceRow::Place(file, n) => self.files.get(*file)?.1.get(*n),
            ReferenceRow::File(file) => self.files.get(*file)?.1.first(),
        }
    }
}

/// The line a place is on, from the word a little before it, with where the place is in it.
fn excerpt(buffer: &Buffer, location: &Location) -> (String, Range<usize>) {
    let line = location.start.0.min(buffer.line_count().saturating_sub(1));
    let start = buffer.offset_utf16(line, location.start.1);
    let end = if location.end.0 == location.start.0 { buffer.offset_utf16(line, location.end.1) } else { buffer.line_end(line) };
    let from = buffer.line_start(line);
    let near = start.saturating_sub(8).max(from);
    let word = crate::text::words::word_at(buffer, near, crate::text::words::SEPARATORS).map_or(near, |w| w.start.min(near)).max(from);
    let before = buffer.slice(word..start);
    let found = buffer.slice(start..end.max(start));
    let after: String = buffer.slice(end.max(start)..buffer.line_end(line)).chars().take(200).collect();
    let before = before.trim_start().replace('\t', " ");
    let within = before.len()..before.len() + found.len();
    (format!("{before}{found}{}", after.trim_end()), within)
}

impl App {
    /// Takes places over into the list, with the lines they are on.
    pub fn list_references(&mut self, title: &str, locations: Vec<Location>) {
        let mut files: BTreeMap<PathBuf, Vec<Location>> = BTreeMap::new();
        for location in locations {
            let list = files.entry(location.path.clone()).or_default();
            if !list.contains(&location) {
                list.push(location);
            }
        }
        let mut out = Vec::new();
        for (path, mut list) in files {
            list.sort_by_key(|l| l.start);
            let read;
            let buffer = match self.document_at(&path).and_then(|id| self.documents.get(&id)) {
                Some(document) => &document.buffer,
                None => {
                    let bytes = self.files.read(&path).unwrap_or_default();
                    read = Buffer::new(&String::from_utf8_lossy(&bytes));
                    &read
                }
            };
            let list = list
                .into_iter()
                .map(|location| {
                    let (text, within) = excerpt(buffer, &location);
                    Reference { location, text, within }
                })
                .collect();
            out.push((path, list));
        }
        // The file one is in comes first.
        let active = self.active_path();
        out.sort_by_key(|(path, _)| Some(path) != active.as_ref());
        self.references = References { title: title.to_string(), files: out, rows: Vec::new(), closed: HashSet::new(), hierarchy: None };
        self.references.list_rows();
        let (count, several) = (self.references.rows.len(), self.references.files.len() > 1);
        let list = self.list_mut(Area::References);
        list.count = count;
        list.scroll = 0.0;
        list.focus = Some(usize::from(several).min(count.saturating_sub(1)));
        list.reveal = true;
    }

    pub fn reference_row(&self, index: usize) -> Option<Row> {
        Some(match *self.references.rows.get(index)? {
            ReferenceRow::Node(at) => return self.references.hierarchy.as_ref()?.row(at, &self.theme),
            ReferenceRow::File(at) => {
                let (path, list) = self.references.files.get(at)?;
                Row {
                    open: Some(!self.references.closed.contains(&at)),
                    icon: RowIcon::File(path.clone()),
                    description: path.parent().map(|p| self.relative(p)).filter(|f| f != ".").unwrap_or_default(),
                    count: Some(list.len()),
                    color: self.theme.get("peekViewResult.fileForeground"),
                    tooltip: path.display().to_string(),
                    ..Row::new(0, super::editors::file_name(path))
                }
            }
            ReferenceRow::Place(at, number) => {
                let one = self.references.files.get(at)?.1.get(number)?;
                Row { found: Some((one.within.clone(), None)), color: self.theme.get("peekViewResult.lineForeground"), tooltip: one.text.clone(), ..Row::new(usize::from(self.references.files.len() > 1), &one.text) }
            }
        })
    }

    pub fn open_reference(&mut self, index: usize, how: Opened) {
        let location = match (self.references.rows.get(index), &self.references.hierarchy) {
            (Some(ReferenceRow::Place(..)), _) => self.references.place(index).map(|r| r.location.clone()),
            (Some(ReferenceRow::Node(at)), Some(hierarchy)) => hierarchy.nodes.get(*at).map(|n| n.own.clone()),
            _ => None,
        };
        let Some(location) = location else { return };
        if how == Opened::Preview {
            // Moving through the list changes what the peek view shows.
            return;
        }
        self.close_zone();
        self.visited();
        let show = super::documents::Show { beside: how.is_beside(), ..location.show() };
        self.open(&location.path, show);
    }

    pub fn close_references(&mut self) {
        self.references.closed = (0..self.references.files.len()).collect();
        self.references.list_rows();
    }

    pub fn toggle_reference(&mut self, index: usize) {
        if let Some(at) = self.references.node(index) {
            return self.toggle_hierarchy(at);
        }
        if let Some(ReferenceRow::File(at)) = self.references.rows.get(index).copied() {
            if !self.references.closed.remove(&at) {
                self.references.closed.insert(at);
            }
            self.references.list_rows();
        }
    }

    pub fn reference_action(&mut self, _index: usize, _action: &str) {}
}
