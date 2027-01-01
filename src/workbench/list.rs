//! Scrolling, focus and selection of lists, which most of the workbench is made of.

use std::collections::BTreeSet;

use crate::gfx::{Painter, Pointer, Rect};
use crate::theme::Theme;

/// The height of a row, everywhere.
pub const ROW: f32 = 22.0;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct List {
    pub scroll: f32,
    /// The row the keyboard is on.
    pub focus: Option<usize>,
    /// The rows that were chosen, which are what commands are about.
    pub chosen: BTreeSet<usize>,
    /// Where a range of chosen rows begins.
    pub anchor: Option<usize>,
    pub count: usize,
    /// The height of the part that shows.
    pub height: f32,
    pub row: Option<f32>,
    /// Where each row begins, and where the last ends, when rows differ in height.
    pub tops: Vec<f32>,
    /// Bring the focused row into view with the next frame.
    pub reveal: bool,
    /// Into the middle, if it is out of sight.
    pub center: bool,
    /// How many rows stick to the top above the focused one, which it must not be behind.
    pub above: usize,
    /// Room above the first row, and below the last.
    pub pad: f32,
    pub end: f32,
    /// The one of the rows that stick to the top that has the keyboard, counted from above.
    pub stuck: Option<usize>,
    /// The one of them that had it before.
    pub stood: usize,
}

impl List {
    pub fn row_height(&self) -> f32 {
        self.row.unwrap_or(ROW)
    }

    pub fn content(&self) -> f32 {
        self.pad + self.tops.last().copied().unwrap_or(self.count as f32 * self.row_height()) + self.end
    }

    /// Top and height of a row within all of them.
    pub fn span(&self, index: usize) -> (f32, f32) {
        match (self.tops.get(index), self.tops.get(index + 1)) {
            (Some(top), Some(next)) => (self.pad + *top, next - top),
            _ => (self.pad + index as f32 * self.row_height(), self.row_height()),
        }
    }

    /// Like `layout`, for rows of different heights.
    pub fn layout_rows(&mut self, heights: impl Iterator<Item = f32>, height: f32) {
        self.tops.clear();
        self.tops.push(0.0);
        let mut at = 0.0;
        for row in heights {
            at += row;
            self.tops.push(at);
        }
        self.layout(self.tops.len() - 1, height);
    }

    /// Takes note of how much there is and how much shows, and scrolls where it has to.
    pub fn layout(&mut self, count: usize, height: f32) {
        self.count = count;
        self.height = height;
        if self.focus.is_some_and(|f| f >= count) {
            self.focus = count.checked_sub(1);
        }
        self.chosen.retain(|c| *c < count);
        let (center, above) = (std::mem::take(&mut self.center), std::mem::take(&mut self.above) as f32 * self.row_height());
        if std::mem::take(&mut self.reveal)
            && let Some(focus) = self.focus
        {
            let (top, row) = self.span(focus);
            // The first row brings the room above it along.
            let top = if focus == 0 { top - self.pad } else { top };
            let (hidden, below) = (top - above < self.scroll, top + row > self.scroll + height);
            if (hidden || below) && center {
                self.scroll = top - above + (row + above - height) / 2.0;
            } else if hidden {
                self.scroll = top - above;
            } else if below {
                self.scroll = top + row - height;
            }
        }
        self.scroll = self.scroll.clamp(0.0, (self.content() - height).max(0.0));
    }

    /// The rows that show, some of them in part.
    pub fn visible(&self) -> std::ops::Range<usize> {
        let from = self.scroll - self.pad;
        if !self.tops.is_empty() {
            let first = self.tops.partition_point(|t| *t <= from).saturating_sub(1);
            let last = self.tops.partition_point(|t| *t < from + self.height);
            return first.min(self.count)..last.min(self.count);
        }
        let row = self.row_height();
        let first = (from / row).floor().max(0.0) as usize;
        let last = ((from + self.height) / row).ceil().max(0.0) as usize;
        first.min(self.count)..last.min(self.count)
    }

    /// Where a row is within `rect`.
    pub fn rect(&self, rect: Rect, index: usize) -> Rect {
        let (top, height) = self.span(index);
        Rect::new(rect.x, rect.y + top - self.scroll, rect.w, height)
    }

    pub fn scroll_by(&mut self, by: f32) {
        self.scroll = (self.scroll + by).clamp(0.0, (self.content() - self.height).max(0.0));
    }

    pub fn focus_on(&mut self, index: usize) {
        self.focus = (self.count > 0).then(|| index.min(self.count.saturating_sub(1)));
        self.reveal = true;
    }

    /// Puts the focus on a row and brings it into view, clear of what sticks to the top.
    pub fn bring(&mut self, index: usize, above: usize, center: bool) {
        self.focus_on(index);
        (self.above, self.center) = (above, center);
    }

    pub fn at_top(&self) -> bool {
        self.scroll <= 0.0
    }

    pub fn at_bottom(&self) -> bool {
        self.scroll >= (self.content() - self.height - 0.5).max(0.0)
    }

    /// The row at a height within what shows.
    fn row_at(&self, y: f32) -> usize {
        let at = self.scroll + y - self.pad;
        if self.tops.is_empty() { (at / self.row_height()).floor().max(0.0) as usize } else { self.tops.partition_point(|t| *t <= at).saturating_sub(1) }
    }

    /// Where the focus goes with a page up or down: first to the last row that shows as a whole,
    /// and from there on by as much as shows. `stuck` is how much the rows at the top cover.
    pub fn page(&mut self, down: bool, stuck: &dyn Fn(&List) -> f32) -> Option<usize> {
        let last = self.count.checked_sub(1)?;
        let edge = |list: &List| {
            let covered = if down { 0.0 } else { stuck(list) };
            match () {
                _ if down => list.row_at(list.height).saturating_sub(1).min(last),
                _ if list.scroll + covered > 0.0 => (list.row_at(covered - 1.0) + 1).min(last),
                _ => 0,
            }
        };
        let first = edge(self);
        if self.focus.is_none_or(|f| if down { first > f } else { first < f }) {
            return Some(first);
        }
        let before = self.scroll;
        self.scroll_by(if down { self.height } else { -self.height });
        if self.scroll == before { self.focus } else { Some(edge(self)) }
    }

    /// Chooses one row and nothing else.
    pub fn choose(&mut self, index: usize) {
        self.focus = Some(index);
        self.anchor = Some(index);
        self.chosen = BTreeSet::from([index]);
    }

    /// Chooses the rows from the anchor to this one, in place of those chosen around the anchor.
    pub fn choose_to(&mut self, index: usize) {
        let from = self.anchor.or(self.focus).unwrap_or(index);
        let (mut low, mut high) = (from, from);
        while low > 0 && self.chosen.contains(&(low - 1)) {
            low -= 1;
        }
        while self.chosen.contains(&(high + 1)) {
            high += 1;
        }
        self.chosen.retain(|c| *c < low || *c > high);
        self.chosen.extend(from.min(index)..=from.max(index));
        self.focus = Some(index);
        self.anchor = Some(from);
    }

    /// Takes a row in among those that are chosen, or out again.
    pub fn turn(&mut self, index: usize) {
        if !self.chosen.remove(&index) {
            self.chosen.insert(index);
        }
        (self.focus, self.anchor) = (Some(index), Some(index));
    }

    /// The focus moved while rows are being chosen: takes the row in, or the one before out again.
    pub fn extend(&mut self, before: Option<usize>) {
        let Some(focus) = self.focus.filter(|f| Some(*f) != before) else { return };
        if self.chosen.contains(&focus) {
            before.map(|b| self.chosen.remove(&b));
        } else {
            self.chosen.insert(focus);
        }
    }

    /// The rows a command on this one is about: all that are chosen if it is among them.
    pub fn meant(&self, index: usize) -> Vec<usize> {
        if self.chosen.contains(&index) { self.chosen.iter().copied().collect() } else { vec![index] }
    }

    /// Rows were put in below `at`, or taken out: the others stay the same ones.
    pub fn shift(&mut self, at: usize, before: usize, after: usize) {
        let moved = |row: usize| {
            if row <= at {
                Some(row)
            } else if after >= before {
                Some(row + (after - before))
            } else {
                let gone = before - after;
                if row <= at + gone { None } else { Some(row - gone) }
            }
        };
        self.chosen = std::mem::take(&mut self.chosen).into_iter().filter_map(moved).collect();
        self.focus = self.focus.map(|f| moved(f).unwrap_or(at));
        self.anchor = self.anchor.and_then(moved);
        self.count = after;
    }

    /// The rows that what shows is inside of, which stay in sight at the top: which ones, and how
    /// far down. `look` tells how deep a row is, and whether what is below it shows.
    pub fn sticky(&self, most: usize, look: &dyn Fn(usize) -> (usize, bool)) -> Vec<(usize, f32)> {
        let row_at = |y: f32| Some(self.row_at(y)).filter(|index| *index < self.count);
        let mut out: Vec<(usize, f32)> = Vec::new();
        if self.scroll < self.pad {
            return out;
        }
        let (Some(mut under), end) = (row_at(0.0), self.visible().end) else { return out };
        let mut height = 0.0f32;
        loop {
            // The row and what it is in, from the inside out.
            let mut around = vec![under];
            let mut depth = look(under).0;
            for row in (0..under).rev() {
                if depth == 0 {
                    break;
                }
                let above = look(row).0;
                if above < depth {
                    around.push(row);
                    depth = above;
                }
            }
            // The one right below the last that was found.
            let next = match out.last() {
                None => around.last().copied(),
                Some((last, _)) => around.iter().position(|r| r == last).and_then(|at| at.checked_sub(1)).map(|at| around[at]),
            };
            let Some(next) = next else { break };
            let (top, row) = self.span(next);
            if next == under && (!look(under).1 || (top - self.scroll - height).abs() < 0.5) {
                break;
            }
            // It is pushed away by the last row that is inside of it.
            let depth = look(next).0;
            let last = (under.max(next + 1)..end + 1).find(|i| *i >= self.count || look(*i).0 <= depth).map(|i| i - 1);
            let mut place = height;
            if let Some((top, tall)) = last.map(|last| self.span(last)) {
                let bottom = top + tall - self.scroll;
                if height + row > bottom && height <= bottom {
                    place = bottom - row;
                }
            }
            out.push((next, place));
            height += row;
            match row_at(place + row).filter(|_| out.len() <= most) {
                Some(index) => under = index,
                None => break,
            }
        }
        let room = self.height * 0.4;
        let fits = out.iter().enumerate().take_while(|(at, (index, place))| *at < most && place + self.span(*index).1 <= room).count();
        out.truncate(fits);
        out
    }

    /// Moves the focus by the list commands of VS Code; true when `command` is one of them.
    pub fn command(&mut self, command: &str) -> bool {
        let last = self.count.saturating_sub(1);
        let page = ((self.height / self.row_height()).floor() as usize).saturating_sub(1).max(1);
        let at = self.focus;
        let target = match command {
            "list.focusDown" | "list.expandSelectionDown" => at.map_or(0, |a| (a + 1).min(last)),
            "list.focusUp" | "list.expandSelectionUp" => at.map_or(0, |a| a.saturating_sub(1)),
            "list.focusPageDown" => at.map_or(0, |a| (a + page).min(last)),
            "list.focusPageUp" => at.map_or(0, |a| a.saturating_sub(page)),
            "list.focusFirst" => 0,
            "list.focusLast" => last,
            "list.scrollDown" => {
                self.scroll_by(10.0);
                return true;
            }
            "list.scrollUp" => {
                self.scroll_by(-10.0);
                return true;
            }
            _ => return false,
        };
        self.focus_on(target);
        true
    }

    /// Draws the scrollbar at the right of `rect` where there is more than shows.
    pub fn paint_scrollbar<H>(&self, p: &mut Painter<H>, rect: Rect, theme: &Theme, state: BarState, hit: H) {
        scrollbar(p, rect, theme, Bar { content: self.content(), scroll: self.scroll, width: 10.0 }, state, hit);
    }
}

/// What the mouse does with a scrollbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BarState {
    #[default]
    Hidden,
    Shown,
    Hovered,
    Dragged,
}

#[derive(Debug, Clone, Copy)]
pub struct Bar {
    pub content: f32,
    pub scroll: f32,
    pub width: f32,
}

impl Bar {
    /// Top and height of the slider in a track `height` tall.
    pub fn slider(&self, height: f32) -> Option<(f32, f32)> {
        if self.content <= height + 0.5 {
            return None;
        }
        let size = (height * height / self.content).max(20.0).min(height);
        let top = self.scroll / (self.content - height) * (height - size);
        Some((top, size))
    }

    /// The place to scroll to when the slider's top is dragged to `top`.
    pub fn scroll_at(&self, height: f32, top: f32) -> f32 {
        let Some((_, size)) = self.slider(height) else { return 0.0 };
        (top / (height - size).max(1.0) * (self.content - height)).clamp(0.0, self.content - height)
    }
}

/// Draws a vertical scrollbar along the right edge of `rect`.
pub fn scrollbar<H>(p: &mut Painter<H>, rect: Rect, theme: &Theme, bar: Bar, state: BarState, hit: H) {
    let Some((top, size)) = bar.slider(rect.h) else { return };
    p.scrolls(Rect::new(rect.x, rect.y, rect.w - bar.width, rect.h), bar.scroll);
    let track = Rect::new(rect.right() - bar.width, rect.y, bar.width, rect.h);
    p.region(track, hit, Pointer::Default);
    let color = match state {
        BarState::Hidden => return,
        BarState::Shown => "scrollbarSlider.background",
        BarState::Hovered => "scrollbarSlider.hoverBackground",
        BarState::Dragged => "scrollbarSlider.activeBackground",
    };
    p.fill(Rect::new(track.x, p.snap(track.y + top), track.w, p.snap(size)), theme.color(color));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_focused_row_stays_in_view() {
        let mut list = List::default();
        list.layout(100, 220.0);
        assert_eq!(list.visible(), 0..10);
        list.command("list.focusLast");
        list.layout(100, 220.0);
        assert_eq!(list.scroll, 90.0 * ROW);
        list.command("list.focusPageUp");
        list.layout(100, 220.0);
        assert_eq!((list.focus, list.scroll), (Some(90), 90.0 * ROW));
        list.command("list.focusUp");
        list.layout(100, 220.0);
        assert_eq!(list.scroll, 89.0 * ROW);
        // Clear of two rows at the top, and in the middle of what is left of the height.
        list.bring(50, 2, false);
        list.layout(100, 220.0);
        assert_eq!(list.scroll, 48.0 * ROW);
        list.bring(20, 2, true);
        list.layout(100, 220.0);
        assert_eq!(list.scroll, 14.5 * ROW);
        list.layout(3, 220.0);
        assert_eq!((list.focus, list.scroll), (Some(2), 0.0));
    }

    #[test]
    fn a_page_ends_at_the_last_row_that_shows() {
        let mut list = List::default();
        list.layout(100, 225.0);
        let none = |_: &List| 0.0;
        list.focus = Some(3);
        for wanted in [9, 19, 29] {
            list.focus = list.page(true, &none);
            assert_eq!(list.focus, Some(wanted));
        }
        list.scroll = 40.0 * ROW;
        // The first press goes to the edge, here below a row that sticks to the top.
        list.focus = Some(45);
        list.focus = list.page(false, &|_| ROW);
        assert_eq!((list.focus, list.scroll), (Some(41), 40.0 * ROW));
        list.focus = list.page(false, &none);
        assert_eq!((list.focus, list.scroll), (Some(40), 40.0 * ROW));
        list.focus = list.page(false, &none);
        assert!(list.scroll < 30.0 * ROW && list.focus < Some(31));
        list.scroll = 0.0;
        list.focus = Some(0);
        assert_eq!(list.page(false, &none), Some(0));
        assert_eq!(List::default().page(true, &none), None);
    }

    #[test]
    fn rows_around_what_shows_stay_at_the_top() {
        // a, a/b, a/b/0..9, a/c, d
        let depths = [0, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1, 0];
        let open = |i: usize| i < 2;
        let look = |i: usize| (depths[i], open(i));
        let mut list = List::default();
        let at = |list: &mut List, scroll: f32| {
            list.scroll = scroll;
            list.layout(depths.len(), 6.0 * ROW);
            list.sticky(7, &look)
        };
        assert_eq!(at(&mut list, 0.0), []);
        assert_eq!(at(&mut list, 1.0), [(0, 0.0), (1, 22.0)], "both have left their places");
        assert_eq!(at(&mut list, 30.0), [(0, 0.0), (1, 22.0)]);
        // The last row in the inner folder pushes it out from below the other.
        assert_eq!(at(&mut list, 8.0 * ROW), [(0, 0.0), (1, 22.0)]);
        assert_eq!(list.sticky(1, &look), [(0, 0.0)]);
        list.scroll = 10.5 * ROW;
        assert_eq!(list.sticky(7, &look), [(0, 0.0), (1, 0.5 * ROW)]);
    }

    #[test]
    fn rows_are_chosen_one_by_one_and_in_ranges() {
        let mut list = List::default();
        list.layout(10, 220.0);
        list.choose(3);
        list.choose_to(6);
        assert_eq!(list.meant(4), [3, 4, 5, 6]);
        assert_eq!(list.meant(8), [8]);
        list.focus = Some(5);
        list.extend(Some(6));
        assert_eq!(list.meant(3), [3, 4, 5]);
        // A range from the same row takes the place of the last one, but not of what else is chosen.
        list.turn(9);
        list.turn(4);
        list.turn(4);
        list.choose_to(2);
        assert_eq!(list.meant(9), [2, 3, 4, 9]);
        list.choose_to(5);
        assert_eq!(list.meant(9), [4, 5, 9]);
        list.choose(3);
        list.choose_to(5);
        list.focus = Some(5);
        // Two rows come in below the fourth, and go again.
        list.shift(3, 10, 12);
        assert_eq!((list.meant(3), list.focus), (vec![3, 6, 7], Some(7)));
        list.shift(3, 12, 8);
        assert_eq!((list.meant(3), list.focus), (vec![3], Some(3)));
    }

    #[test]
    fn dragging_a_slider_reaches_both_ends() {
        let bar = Bar { content: 1000.0, scroll: 0.0, width: 10.0 };
        let (top, size) = bar.slider(100.0).unwrap();
        assert_eq!((top, size), (0.0, 20.0));
        assert_eq!(bar.scroll_at(100.0, 80.0), 900.0);
        assert!(Bar { content: 50.0, ..bar }.slider(100.0).is_none());
    }
}
