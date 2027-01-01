//! The small box that tells what the mouse rests on.

use std::time::{Duration, Instant};

use super::popups::wrap;
use super::{App, Hit};
use crate::gfx::{Color, Ink, Painter, Rect};

/// How far the pointer of a box stands out of it.
const POINTER: f32 = 3.0;
const LINE: f32 = 19.0;
const WIDEST: f32 = 700.0;
/// How long after one tooltip the next button may still show its own at once.
const FOLLOW: Duration = Duration::from_millis(200);

/// Where the box stands to what it is about.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum Manner {
    /// Below the middle of a button, with a pointer to it.
    #[default]
    Button,
    /// Below a row or a tab, from the mouse on.
    Row,
    /// Beside an icon at the left or the right edge of the window.
    Beside(bool),
}

#[derive(Default)]
pub struct Tooltip {
    text: String,
    place: Rect,
    manner: Manner,
    /// Where the mouse was when it came here.
    mouse: f32,
    since: Option<Instant>,
    /// Asked for with the keyboard.
    asked: bool,
}

impl App {
    fn tooltip_delay(&self) -> Duration {
        Duration::from_millis(self.config.number("workbench.hover.delay").max(0.0) as u64)
    }

    fn tooltip_manner(&self, hit: &Hit) -> Manner {
        match hit {
            Hit::ExplorerRow(_) | Hit::Row(..) | Hit::RowPart(..) | Hit::Sticky(..) | Hit::Extension(..) | Hit::Tab(..) | Hit::SingleTab(_) | Hit::Crumb(..) | Hit::CrumbSymbol(..) | Hit::Page(..) => Manner::Row,
            Hit::View(_) if self.layout.activity.w > 0.0 && self.layout.activity.contains(self.mouse.0, self.mouse.1) => Manner::Beside(self.layout.activity.x > 0.0),
            _ => Manner::Button,
        }
    }

    /// Takes note of what the mouse rests on.
    pub fn hover_tooltip(&mut self) {
        let (x, y) = self.mouse;
        let region = self.regions.iter().rev().find(|r| r.rect.contains(x, y));
        let found = region.and_then(|r| r.tooltip.clone().map(|text| (text, r.rect, self.tooltip_manner(&r.hit))));
        let Some((text, place, manner)) = found.filter(|_| self.pressed.is_none()) else {
            if self.tooltip.since.is_some() {
                self.tooltip_left = self.tooltip_shown().then(Instant::now);
                self.tooltip = Tooltip::default();
            }
            return;
        };
        if self.tooltip.text == text && self.tooltip.place == place {
            return;
        }
        // Going from one button to the next shows the next tooltip at once.
        let shown = self.tooltip_shown() || self.tooltip_left.is_some_and(|left| left.elapsed() < FOLLOW);
        let since = if shown && manner != Manner::Row { long_ago(self.tooltip_delay()) } else { Instant::now() };
        self.tooltip = Tooltip { text, place, manner, mouse: x, since: Some(since), asked: false };
    }

    fn tooltip_shown(&self) -> bool {
        self.tooltip.since.is_some_and(|since| since.elapsed() > self.tooltip_delay())
    }

    /// Shows a tooltip at once, as if the mouse had rested there; that of a row begins at `from`.
    pub fn show_tooltip(&mut self, text: String, place: Rect, from: Option<f32>) {
        let manner = if from.is_some() { Manner::Row } else { Manner::Button };
        self.tooltip = Tooltip { text, place, manner, mouse: from.unwrap_or(place.x) - 10.0, since: Some(long_ago(self.tooltip_delay())), asked: true };
    }

    /// Whether a tooltip shows that was asked for with the keyboard.
    pub fn tooltip_asked(&self) -> bool {
        self.tooltip.asked
    }

    pub fn paint_tooltip(&mut self, p: &mut Painter<Hit>) {
        let Some(since) = self.tooltip.since.filter(|_| self.menu.is_none() && self.dialog.is_none()) else { return };
        let (waited, delay) = (since.elapsed(), self.tooltip_delay());
        if waited < delay {
            return self.wake_in(delay - waited + Duration::from_millis(5));
        }
        let ink = Ink::new(12.0, self.color("editorHoverWidget.foreground"));
        let lines = wrap(p, &self.tooltip.text, ink, WIDEST - 18.0);
        let width = lines.iter().map(|l| p.measure(l, ink.font)).fold(0.0, f32::max) + 18.0;
        let size = (width.round(), lines.len() as f32 * LINE + 6.0);
        let (place, tip) = stand(self.tooltip.place, size, self.tooltip.manner, self.tooltip.mouse, p.size);
        let (back, edge) = (self.color("editorHoverWidget.background"), self.color(if self.tooltip.asked { "focusBorder" } else { "editorHoverWidget.border" }));
        let radius = if tip.is_some() { 3.0 } else { 5.0 };
        p.lifted(place, radius);
        p.rounded(place, radius, back);
        p.border(place, radius, p.hairline(), edge);
        if let Some(tip) = tip {
            paint_pointer(p, place, tip, back, edge);
        }
        for (row, line) in lines.iter().enumerate() {
            p.text(Rect::new(place.x + 9.0, place.y + 3.0 + row as f32 * LINE, width, LINE), line, ink);
        }
    }
}

fn long_ago(delay: Duration) -> Instant {
    Instant::now().checked_sub(delay + Duration::from_millis(1)).unwrap_or_else(Instant::now)
}

/// The place of a box of this size, and the point of its edge the pointer stands on.
fn stand(target: Rect, (w, h): (f32, f32), manner: Manner, mouse: f32, window: (f32, f32)) -> (Rect, Option<(f32, f32)>) {
    let middle = (target.x + target.w / 2.0, target.y + target.h / 2.0);
    if let Manner::Beside(at_right) = manner {
        let x = if at_right { target.x - POINTER - w } else { target.right() + POINTER };
        let place = Rect::new(x, (middle.1 - h / 2.0).round(), w, h);
        return (place, Some((if at_right { place.right() } else { place.x }, middle.1.round())));
    }
    let away = if manner == Manner::Row { 0.0 } else { POINTER };
    let below = target.bottom() + away + h <= window.1;
    let y = if below { target.bottom() + away } else { target.y - away - h };
    let mut x = if manner == Manner::Row { mouse + 10.0 } else { middle.0 - (w - 2.0) / 2.0 };
    if x + w >= window.0 {
        x = window.0 - w - 1.0;
    }
    if x < 0.0 {
        x = if manner == Manner::Row { 0.0 } else { target.x + 2.0 };
    }
    let place = Rect::new(x.round(), y.round(), w, h);
    if manner == Manner::Row {
        return (place, None);
    }
    // In the middle of the box, unless that is not where the button is.
    let tip = place.x + ((w - 2.0) / 2.0).round();
    let tip = if tip < target.x || tip > target.right() { middle.0.round() } else { tip };
    (place, Some((tip, if below { place.y } else { place.bottom() })))
}

/// The small triangle that stands out of the edge of a box at `tip`.
fn paint_pointer(p: &mut Painter<Hit>, place: Rect, tip: (f32, f32), back: Color, edge: Color) {
    // Which way it points, and which way its foot runs.
    let (out, along) = if tip.1 == place.y {
        ((0.0, -1.0), (1.0, 0.0))
    } else if tip.1 == place.bottom() {
        ((0.0, 1.0), (1.0, 0.0))
    } else if tip.0 == place.x {
        ((-1.0, 0.0), (0.0, 1.0))
    } else {
        ((1.0, 0.0), (0.0, 1.0))
    };
    // Its foot lies on the inner side of the line around the box, which it opens.
    let foot = (tip.0 - out.0, tip.1 - out.1);
    let mut triangle = |height: f32, color: Color| {
        let corner = |side: f32| (foot.0 + along.0 * side * height, foot.1 + along.1 * side * height);
        p.polygon(&[(foot.0 + out.0 * height, foot.1 + out.1 * height), corner(1.0), corner(-1.0)], None, color);
    };
    triangle(5.0, edge);
    triangle(3.6, back);
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: (f32, f32) = (1000.0, 600.0);

    #[test]
    fn a_box_stands_below_the_middle_of_a_button() {
        let (place, tip) = stand(Rect::new(500.0, 30.0, 22.0, 22.0), (102.0, 25.0), Manner::Button, 505.0, WINDOW);
        assert_eq!(place, Rect::new(461.0, 55.0, 102.0, 25.0));
        assert_eq!(tip, Some((511.0, 55.0)));
    }

    #[test]
    fn it_stays_in_the_window_and_still_points_at_the_button() {
        let (place, tip) = stand(Rect::new(970.0, 30.0, 22.0, 22.0), (102.0, 25.0), Manner::Button, 975.0, WINDOW);
        assert_eq!((place.x, tip), (897.0, Some((981.0, 55.0))));
        let (place, tip) = stand(Rect::new(2.0, 578.0, 30.0, 22.0), (102.0, 25.0), Manner::Button, 5.0, WINDOW);
        assert_eq!((place.x, place.y), (4.0, 550.0), "above when there is no room below");
        assert_eq!(tip, Some((17.0, 575.0)));
    }

    #[test]
    fn a_row_has_it_from_the_mouse_on() {
        let (place, tip) = stand(Rect::new(0.0, 100.0, 300.0, 22.0), (202.0, 25.0), Manner::Row, 60.0, WINDOW);
        assert_eq!((place.x, place.y, tip), (70.0, 122.0, None));
    }

    #[test]
    fn an_icon_at_the_side_has_it_beside_itself() {
        let (place, tip) = stand(Rect::new(0.0, 65.0, 48.0, 48.0), (102.0, 25.0), Manner::Beside(false), 10.0, WINDOW);
        assert_eq!((place.x, place.y, tip), (51.0, 77.0, Some((51.0, 89.0))));
        let (place, _) = stand(Rect::new(952.0, 65.0, 48.0, 48.0), (102.0, 25.0), Manner::Beside(true), 960.0, WINDOW);
        assert_eq!(place.right(), 949.0);
    }
}
