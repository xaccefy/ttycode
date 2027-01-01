//! Sections one above the other that share the height of a view, such as the folders and the outline
//! of the explorer. How much each gets when one opens, closes or is dragged is as in the original.

use super::list::ROW;
use crate::gfx::Rect;

/// The least a section shows of what is in it, unless it says something else.
pub const LEAST: f32 = 120.0;

/// A section as a view describes it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Section {
    pub name: &'static str,
    pub open: bool,
    /// How high its content has to be at least, and can be at most.
    pub least: f32,
    pub most: f32,
}

impl Section {
    pub fn new(name: &'static str, open: bool) -> Section {
        Section { name, open, least: LEAST, most: f32::INFINITY }
    }

    fn low(&self) -> f32 {
        ROW + if self.open { self.least } else { 0.0 }
    }

    fn high(&self) -> f32 {
        ROW + if self.open { self.most.max(self.least) } else { 0.0 }
    }

    fn fit(&self, size: f32) -> f32 {
        size.clamp(self.low(), self.high())
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Panes {
    sections: Vec<Section>,
    /// How high each is, with its heading.
    sizes: Vec<f32>,
    /// How high those that are closed were before.
    before: Vec<(&'static str, f32)>,
    /// What part of the height each had when they were last changed by hand.
    shares: Vec<f32>,
    height: f32,
}

impl Panes {
    /// Takes over the sections there are now, and the height there is for all of them.
    pub fn arrange(&mut self, sections: &[Section], height: f32) {
        let same = self.sections.len() == sections.len() && self.sections.iter().zip(sections).all(|(a, b)| a.name == b.name);
        if !same {
            // Others than before: each keeps the height it had, and the rest is shared out.
            let old = |name: &str| self.sections.iter().zip(&self.sizes).find(|(s, _)| s.name == name).map(|(_, size)| *size).or_else(|| self.size_before(name));
            self.sizes = sections.iter().map(|s| s.fit(old(s.name).unwrap_or(0.0))).collect();
            self.sections = sections.to_vec();
            self.height = height;
            self.settle(&[]);
            return;
        }
        for (index, section) in sections.iter().enumerate() {
            let old = std::mem::replace(&mut self.sections[index], *section);
            if old == *section {
                continue;
            }
            let mut size = self.sizes[index];
            if old.open && !section.open {
                self.before.retain(|(name, _)| *name != section.name);
                self.before.push((section.name, size));
            } else if !old.open && section.open {
                size = self.size_before(section.name).unwrap_or(size);
            }
            self.sizes[index] = section.fit(size);
            self.settle(&[index]);
        }
        if height != self.height && height > 0.0 {
            self.height = height;
            let total: f32 = self.shares.iter().sum();
            for (index, share) in self.shares.iter().enumerate() {
                self.sizes[index] = self.sections[index].fit((share * height / total).round());
            }
            self.fill();
        }
    }

    fn size_before(&self, name: &str) -> Option<f32> {
        self.before.iter().find(|(own, _)| *own == name).map(|(_, size)| *size)
    }

    /// Makes all fit the height, those named last only when the others cannot give or take more.
    fn settle(&mut self, last: &[usize]) {
        let sizes = self.sizes.clone();
        let content: f32 = sizes.iter().sum();
        self.resize(self.sizes.len().wrapping_sub(1), self.height - content, &sizes, last);
        self.fill();
        self.note();
    }

    fn note(&mut self) {
        let content: f32 = self.sizes.iter().sum();
        self.shares = self.sizes.iter().map(|s| s / content.max(1.0)).collect();
    }

    /// Moves the edge below a section by `delta`, starting from `sizes`.
    fn resize(&mut self, index: usize, delta: f32, sizes: &[f32], last: &[usize]) {
        if index >= self.sections.len() {
            return;
        }
        let order = |mut indexes: Vec<usize>| {
            indexes.sort_by_key(|i| last.contains(i));
            indexes
        };
        let (up, down) = (order((0..=index).rev().collect()), order((index + 1..self.sections.len()).collect()));
        let sum = |list: &[usize], room: &dyn Fn(usize) -> f32| list.iter().map(|i| room(*i)).sum::<f32>();
        let (low, high) = (|i: usize| self.sections[i].low() - sizes[i], |i: usize| self.sections[i].high() - sizes[i]);
        let least = sum(&up, &low).max(if down.is_empty() { f32::NEG_INFINITY } else { -sum(&down, &high) });
        let most = sum(&up, &high).min(if down.is_empty() { f32::INFINITY } else { -sum(&down, &low) });
        let delta = delta.min(most).max(least);
        for (list, sign) in [(up, 1.0), (down, -1.0)] {
            let mut left = delta * sign;
            for at in list {
                let size = self.sections[at].fit(sizes[at] + left);
                left -= size - sizes[at];
                self.sizes[at] = size;
            }
        }
    }

    /// Gives what is left of the height to the last that can take it.
    fn fill(&mut self) {
        let mut left = self.height - self.sizes.iter().sum::<f32>();
        for at in (0..self.sections.len()).rev() {
            let size = self.sections[at].fit(self.sizes[at] + left);
            left -= size - self.sizes[at];
            self.sizes[at] = size;
        }
    }

    /// The heading and the content of each section.
    pub fn places(&self, rect: Rect) -> Vec<(&'static str, bool, Rect, Rect)> {
        let mut y = rect.y;
        let place = |(section, size): (&Section, &f32)| {
            let head = Rect::new(rect.x, y.round(), rect.w, ROW);
            let body = Rect::new(rect.x, head.bottom(), rect.w, if section.open { ((y + size).round() - head.bottom()).max(0.0) } else { 0.0 });
            y += size;
            (section.name, section.open, head, body)
        };
        self.sections.iter().zip(&self.sizes).map(place).collect()
    }

    pub fn sizes(&self) -> Vec<f32> {
        self.sizes.clone()
    }

    /// Whether the edge above a section can be moved.
    pub fn moves(&self, index: usize) -> bool {
        let can = |range: std::ops::Range<usize>| self.sections.get(range).is_some_and(|list| list.iter().any(|s| s.high() > s.low()));
        index > 0 && can(0..index) && can(index..self.sections.len())
    }

    /// Moves the edge above a section by `delta` from where it was when the sizes were `from`.
    pub fn drag(&mut self, index: usize, from: &[f32], delta: f32) {
        if index == 0 || from.len() != self.sizes.len() {
            return;
        }
        self.resize(index - 1, delta, from, &[]);
        self.fill();
        self.note();
    }

    /// The heights as they are remembered, by the names of the sections.
    pub fn kept(&self) -> Vec<(&'static str, f32)> {
        let open = self.sections.iter().zip(&self.sizes).filter(|(s, _)| s.open).map(|(s, size)| (s.name, *size));
        let closed = self.before.iter().filter(|(name, _)| !self.sections.iter().any(|s| s.name == *name && s.open)).copied();
        open.chain(closed).collect()
    }

    /// Brings back heights from before; `name` finds out what a section is called here.
    pub fn restore(&mut self, sizes: impl Iterator<Item = (&'static str, f32)>) {
        self.before = sizes.collect();
        self.sections.clear();
        self.sizes.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heights(panes: &mut Panes, open: [bool; 3], height: f32) -> Vec<f32> {
        let names = ["folders", "outline", "timeline"];
        let sections: Vec<Section> = names.into_iter().zip(open).map(|(name, open)| Section::new(name, open)).collect();
        panes.arrange(&sections, height);
        panes.sizes()
    }

    #[test]
    fn sections_share_the_height_as_in_the_original() {
        // Measured there, one after the other.
        let mut panes = Panes::default();
        assert_eq!(heights(&mut panes, [true, false, false], 790.0), [746.0, 22.0, 22.0]);
        assert_eq!(heights(&mut panes, [true, true, false], 790.0), [626.0, 142.0, 22.0]);
        assert_eq!(heights(&mut panes, [true, true, true], 790.0), [506.0, 142.0, 142.0]);
        assert_eq!(heights(&mut panes, [true, false, true], 790.0), [506.0, 22.0, 262.0]);
        assert_eq!(heights(&mut panes, [true, true, true], 790.0), [506.0, 142.0, 142.0]);
        assert_eq!(heights(&mut panes, [false, true, true], 790.0).iter().sum::<f32>(), 790.0);
    }

    #[test]
    fn edges_can_be_dragged() {
        let mut panes = Panes::default();
        // Opened one after the other, as a hand does it.
        heights(&mut panes, [true, false, false], 790.0);
        heights(&mut panes, [true, true, false], 790.0);
        heights(&mut panes, [true, true, true], 790.0);
        let from = panes.sizes();
        assert!(!panes.moves(0) && panes.moves(1) && panes.moves(2));
        panes.drag(1, &from, -100.0);
        assert_eq!(panes.sizes(), [406.0, 242.0, 142.0]);
        // Further than a section can shrink the next one gives.
        panes.drag(1, &from, 1000.0);
        assert_eq!(panes.sizes(), from);
        panes.drag(2, &from, -1000.0);
        assert_eq!(panes.sizes(), [142.0, 142.0, 506.0]);
        // A smaller window takes from all of them.
        let sizes = heights(&mut panes, [true, true, true], 600.0);
        assert_eq!((sizes.iter().sum::<f32>(), sizes[1]), (600.0, 142.0));
        let kept = panes.kept();
        let mut other = Panes::default();
        other.restore(kept.into_iter());
        assert_eq!(heights(&mut other, [true, true, true], 600.0), sizes);
    }
}
