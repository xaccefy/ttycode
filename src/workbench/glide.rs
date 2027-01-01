//! Scrolling that moves instead of jumping.
//!
//! A terminal tells of the wheel, and of two fingers on a touchpad, in steps of a row of text or
//! more. Each step is spread over the time until the next one is likely to come, so what moves
//! under the fingers moves as they do.

use std::time::{Duration, Instant};

use super::{App, Area};

/// The time between steps when it is not known yet.
const FIRST: Duration = Duration::from_millis(60);
/// Steps further apart than this do not belong together.
const PAUSE: Duration = Duration::from_millis(600);
/// A step takes half as long again as the next one is away, and that within these limits: fingers
/// may go slowly, and what coasts comes to rest slowly, but a notch of a wheel is over soon.
const SHORTEST: Duration = Duration::from_millis(20);
const LONGEST: Duration = Duration::from_millis(480);
const NOTCH: Duration = Duration::from_millis(150);
/// The last part of that time, in which what is left runs out. It is as long as the next step may be
/// late without a halt.
const OUT: f32 = 0.3;

/// How a terminal tells of the wheel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wheel {
    /// How many pixels a step goes, sideways and down.
    pub step: (f32, f32),
    /// Whether a step is a row of text, as far as two fingers went, and not a notch.
    pub rows: bool,
    /// Whether the terminal tells of scrolling sideways. Where it does not, Alt does it.
    pub sideways: bool,
    /// Whether steps are spread out. Without it everything scrolls at once.
    pub glides: bool,
}

impl Default for Wheel {
    /// A notch goes as far as in the original, which is fifty pixels.
    fn default() -> Wheel {
        Wheel { step: (50.0, 50.0), rows: false, sideways: true, glides: false }
    }
}

/// What is left to scroll.
#[derive(Debug)]
pub struct Glide {
    area: Area,
    left: (f32, f32),
    /// Up to when it has been done, when the rest is to be, and how long that was from the last step on.
    done: Instant,
    due: Instant,
    takes: Duration,
    /// When the last step came, and the time between steps.
    heard: Instant,
    pace: Duration,
}

impl Glide {
    fn new(area: Area, now: Instant) -> Glide {
        Glide { area, left: (0.0, 0.0), done: now, due: now, takes: FIRST, heard: now, pace: FIRST }
    }

    fn step(&mut self, by: (f32, f32), rows: bool, now: Instant) {
        let gap = now - self.heard;
        // Several at once after a pause are a notch as well.
        let notch = !rows || gap <= Duration::from_millis(2) && self.pace > Duration::from_millis(50);
        if gap > PAUSE {
            self.pace = FIRST;
        } else if gap > Duration::from_millis(2) {
            // Steps that come together are one.
            self.pace = (self.pace * 2 + gap) / 3;
        }
        if self.left == (0.0, 0.0) {
            self.done = now;
        }
        self.heard = now;
        let add = |left: f32, by: f32| if left * by < 0.0 { by } else { left + by };
        self.left = (add(self.left.0, by.0), add(self.left.1, by.1));
        self.takes = (self.pace * 3 / 2).clamp(SHORTEST, if notch { NOTCH } else { LONGEST });
        self.due = now + self.takes;
    }

    /// How far to go by now, in whole pixels of a terminal with `scale` of them to one of ours.
    fn take(&mut self, now: Instant, scale: f32) -> (f32, f32) {
        let rest = self.due.saturating_duration_since(self.done).as_secs_f32().max(self.takes.as_secs_f32() * OUT);
        let small = self.left.0.abs().max(self.left.1.abs()) * scale < 1.5;
        let part = if small && now >= self.due { 1.0 } else { ((now - self.done).as_secs_f32() / rest).min(1.0) };
        let take = |left: &mut f32| {
            let by = if part >= 1.0 { *left } else { (*left * part * scale).trunc() / scale };
            *left -= by;
            by
        };
        let by = (take(&mut self.left.0), take(&mut self.left.1));
        // What was too little to move by counts the next time.
        if by != (0.0, 0.0) || part >= 1.0 {
            self.done = now;
        }
        by
    }
}

impl App {
    /// Scrolls an area by steps of the wheel, now or in the time until the next one.
    pub fn wheel(&mut self, area: Area, dx: f32, dy: f32) {
        if !self.wheel.glides {
            return self.scroll(area, dx, dy);
        }
        let now = Instant::now();
        if self.glide.as_ref().is_some_and(|g| g.area != area) {
            self.settle();
        }
        self.glide.get_or_insert_with(|| Glide::new(area, now)).step((dx, dy), self.wheel.rows, now);
    }

    /// Whether something is still moving.
    pub fn gliding(&self) -> bool {
        self.glide.as_ref().is_some_and(|g| g.left != (0.0, 0.0))
    }

    /// Goes on with what is moving.
    pub fn glide_on(&mut self, now: Instant, scale: f32) {
        let Some(glide) = self.glide.as_mut().filter(|g| g.left != (0.0, 0.0)) else { return };
        let (area, by) = (glide.area, glide.take(now, scale));
        if by != (0.0, 0.0) {
            self.scroll(area, by.0, by.1);
        }
    }

    /// Does what is left at once.
    pub fn settle(&mut self) {
        if let Some(glide) = self.glide.take().filter(|g| g.left != (0.0, 0.0)) {
            self.scroll(glide.area, glide.left.0, glide.left.1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    /// Steps of `size` pixels, `gap` milliseconds apart, seen 120 times a second: how far each
    /// picture is from the one before, from the third step on.
    fn seen(size: f32, gap: u64, steps: u64) -> Vec<f32> {
        let start = Instant::now();
        let mut glide = Glide::new(Area::Explorer, start);
        let (mut told, mut moves) = (0, Vec::new());
        for frame in 0..steps * gap * 120 / 1000 {
            let now = start + Duration::from_secs_f64(frame as f64 / 120.0);
            while told < steps && start + ms(told * gap) <= now {
                glide.step((0.0, size), true, start + ms(told * gap));
                told += 1;
            }
            let by = glide.take(now, 1.0).1;
            if told > 3 {
                moves.push(by);
            }
        }
        moves
    }

    #[test]
    fn steps_become_an_even_movement() {
        // Slow, as fingers are when one reads along, then faster.
        for gap in [200, 140, 95, 50, 25, 16] {
            let moves = seen(19.0, gap, 24);
            // What it goes in the time of one picture, a fifth more for the beginning, in whole pixels.
            let most = (19.0 * 1000.0 / 120.0 / gap as f32 * 1.2).ceil();
            let largest = moves.iter().copied().fold(0.0, f32::max);
            assert!(largest <= most, "{gap} ms apart: {largest} px at once of 19, {moves:?}");
            let still = moves.split(|m| *m != 0.0).map(<[f32]>::len).max().unwrap();
            assert!(still <= 6, "{gap} ms apart: it stands still for {still} pictures, {moves:?}");
        }
    }

    #[test]
    fn nothing_is_lost_and_it_ends() {
        let start = Instant::now();
        let mut glide = Glide::new(Area::Explorer, start);
        let mut went = 0.0;
        for n in 0..10 {
            glide.step((0.0, 19.0), true, start + ms(n * 30));
            went += glide.take(start + ms(n * 30 + 15), 1.25).1;
        }
        for n in 0..30 {
            went += glide.take(start + ms(270 + n * 8), 1.25).1;
        }
        assert!((went - 190.0).abs() < 0.01, "{went}");
        assert_eq!(glide.left, (0.0, 0.0));
    }

    #[test]
    fn a_notch_is_over_soon() {
        // One step for a notch, or three of them at once.
        for (count, rows) in [(1, false), (3, true)] {
            let start = Instant::now();
            let mut glide = Glide::new(Area::Explorer, start);
            for notch in 0..5 {
                (0..count).for_each(|_| glide.step((0.0, 20.0), rows, start + ms(notch * 300)));
                let mut went = 0.0;
                (1..25).for_each(|n| went += glide.take(start + ms(notch * 300 + n * 8), 1.0).1);
                assert!(went >= 20.0 * count as f32 * 0.9, "{count} at once: {went} after 200 ms");
            }
        }
    }

    #[test]
    fn turning_around_does_not_wait_for_the_rest() {
        let start = Instant::now();
        let mut glide = Glide::new(Area::Explorer, start);
        glide.step((0.0, 50.0), false, start);
        glide.step((0.0, -50.0), false, start + ms(5));
        assert!(glide.take(start + ms(20), 1.0).1 < 0.0);
    }
}
