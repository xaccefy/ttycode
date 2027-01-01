//! The page of the very first start, which stands in the place of the window: bringing things over
//! from another editor. Looks, words and keys are those of the original's page.

use std::path::PathBuf;
use std::rc::Rc;

use super::{App, Hit};
use crate::gfx::{Bitmap, Color, Ink, Painter, Pointer, Rect, system_mono};
use crate::import::{self, Editor, Report};
use crate::term::input::{Button, Event, Key, KeyEvent, MouseKind};
use crate::theme::color::Rgb;

/// What can be pressed on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Editor(usize),
    Skip,
    /// Import, and later continue.
    Go,
}

pub struct Onboard {
    editors: Vec<(Editor, Option<Rc<Bitmap>>)>,
    at: usize,
    /// What Enter presses. Whenever something changes that is the filled button again.
    focus: Option<Part>,
    pressed: Option<Part>,
    busy: bool,
    report: Option<Report>,
}

fn marker() -> PathBuf {
    crate::paths::data_dir().join("import-intro")
}

impl Onboard {
    /// The page, if this is the first start and there is something to bring over.
    pub fn first() -> Option<Onboard> {
        if marker().exists() {
            return None;
        }
        let _ = crate::paths::write_atomic(&marker(), b"shown\n");
        let found = import::editors().into_iter().filter(|e| !import::contents(e).is_empty());
        let picture = |e: &Editor| std::fs::read(import::icon(&e.name)?).ok().and_then(|png| super::image::icon(&png, 36)).map(Rc::new);
        let mut editors: Vec<_> = found.map(|e| (picture(&e), e)).map(|(p, e)| (e, p)).collect();
        // Those with a picture come first.
        editors.sort_by_key(|(_, picture)| picture.is_none());
        (!editors.is_empty()).then(|| Onboard { editors, at: 0, focus: Some(Part::Go), pressed: None, busy: false, report: None })
    }

    fn choose(&mut self, index: usize) {
        if index != self.at {
            (self.at, self.focus) = (index, Some(Part::Go));
        }
    }

    fn parts(&self) -> Vec<Part> {
        if self.report.is_some() {
            return vec![Part::Go];
        }
        (0..self.editors.len()).map(Part::Editor).chain([Part::Skip, Part::Go]).collect()
    }

    /// What a key does; a part that it presses.
    fn key(&mut self, key: &KeyEvent) -> Option<Part> {
        if self.busy {
            return None;
        }
        let last = self.editors.len() - 1;
        match key.key {
            Key::Escape => return Some(if self.report.is_some() { Part::Go } else { Part::Skip }),
            Key::Enter | Key::Char(' ') => return self.focus,
            Key::Tab => {
                let parts = self.parts();
                let step = if key.mods.shift { parts.len() - 1 } else { 1 };
                let at = self.focus.and_then(|f| parts.iter().position(|p| *p == f));
                self.focus = Some(at.map_or(parts[0], |at| parts[(at + step) % parts.len()]));
            }
            _ if self.report.is_some() => {}
            Key::Up => self.choose(self.at.saturating_sub(1)),
            Key::Down => self.choose((self.at + 1).min(last)),
            Key::Char('p') if key.mods.ctrl => self.choose(self.at.saturating_sub(1)),
            Key::Char('n') if key.mods.ctrl => self.choose((self.at + 1).min(last)),
            Key::Char(digit @ '1'..='9') if digit as usize - '1' as usize <= last => self.choose(digit as usize - '1' as usize),
            _ => {}
        }
        None
    }
}

impl App {
    pub fn onboard_event(&mut self, event: Event) {
        match event {
            Event::Key(key) if key.key == Key::Char('q') && key.mods.ctrl => self.quit = Some(0),
            Event::Key(key) => {
                if let Some(part) = self.onboard.as_mut().and_then(|page| page.key(&key)) {
                    self.press_part(part);
                }
            }
            Event::Mouse(mouse) => {
                self.mouse = (mouse.x as f32, mouse.y as f32);
                let over = self.regions.iter().rev().find(|r| r.rect.contains(self.mouse.0, self.mouse.1)).and_then(|r| if let Hit::Onboard(part) = r.hit { Some(part) } else { None });
                let Some(page) = &mut self.onboard else { return };
                match mouse.kind {
                    MouseKind::Press(Button::Left) => (page.pressed, page.focus) = (over, over),
                    MouseKind::Release(Button::Left) => {
                        if let Some(part) = page.pressed.take().filter(|p| Some(*p) == over && !page.busy) {
                            self.press_part(part);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn press_part(&mut self, part: Part) {
        let Some(page) = &mut self.onboard else { return };
        match part {
            Part::Editor(index) => page.choose(index),
            Part::Go if page.report.is_none() => {
                page.busy = true;
                let editor = page.editors[page.at].0.clone();
                self.spawn(
                    move || import::run(&editor, &|_, _, _| {}),
                    |app, report| {
                        app.load_extensions();
                        app.reload_settings();
                        if let Some(page) = &mut app.onboard {
                            (page.busy, page.focus, page.report) = (false, Some(Part::Go), Some(report));
                        }
                    },
                );
            }
            Part::Skip | Part::Go => {
                self.onboard = None;
                self.system_mono = false;
                self.offer_shortcuts();
            }
        }
    }

    pub fn paint_onboard(&mut self, p: &mut Painter<Hit>) {
        self.system_mono = true;
        let Some(page) = &self.onboard else { return };
        let (back, fore) = (self.palette.background, self.palette.foreground);
        let mix = |part: f32| shade(fore, back, part);
        let (bg, fg, dim, line, soft, lift) = (mix(0.0), mix(1.0), mix(0.52), mix(0.22), mix(0.45), mix(0.07));
        let ink = |color| Ink { font: system_mono(14.0), color };
        let whole = p.bounds();
        p.fill(whole, bg);
        p.region(whole, Hit::Nothing, Pointer::Default);
        let width = 544f32.min(whole.w - 48.0).max(80.0);
        let x = (whole.w - width) / 2.0;
        let mut y = 32.0 + (whole.h * 0.18).clamp(32.0, 144.0);
        let hovered = |rect: Rect| rect.contains(self.mouse.0, self.mouse.1);
        let title = match &page.report {
            Some(_) => format!("imported from {}", page.editors[page.at].0.name),
            None => "Import config from another editor".into(),
        };
        p.text_fit(Rect::new(x, y, width, 21.0), &title, ink(fg));
        y += 46.6;
        if let Some(report) = &page.report {
            for (good, label, value) in report {
                let row = Rect::new(x, y, width, 21.0);
                let mark = if *good { ("✓", self.palette.ansi[2]) } else { ("!", self.palette.ansi[3]) };
                let mut at = x + p.text(row, mark.0, ink(shade(mark.1, back, 1.0))) + 12.8;
                let label_width = p.text(Rect::new(at, y, width, 21.0), label, ink(dim));
                at += label_width.max(75.6) + 12.8;
                p.text_fit(Rect::new(at, y, (x + width - at).max(0.0), 21.0), value, ink(fg));
                y += 26.6;
            }
            y -= 5.6;
        } else {
            for (index, (editor, picture)) in page.editors.iter().enumerate() {
                let rect = Rect::new(x, y.round(), width, (y + 40.6).round() - y.round());
                let active = index == page.at;
                if active {
                    p.fill(rect, lift);
                }
                p.border(rect, 0.0, p.hairline(), if active { soft } else { line });
                let mut at = x + 15.4;
                if let Some(picture) = picture {
                    p.image(Rect::new(at.round(), (y + 11.3).round(), 18.0, 18.0), picture);
                    at += 29.2;
                }
                p.text_fit(Rect::new(at, y + 9.8, x + width - 15.4 - at, 21.0), &editor.name, ink(if active { fg } else { dim }));
                p.region(rect, Hit::Onboard(Part::Editor(index)), Pointer::Hand);
                y += 47.8;
            }
            y -= 7.2;
        }
        y += 32.0;
        let go = match () {
            () if page.report.is_some() => "continue to ttycode".to_string(),
            () if page.busy => "importing…".into(),
            () => format!("import {}", page.editors[page.at].0.name),
        };
        let mut at = x;
        for (part, label) in [(Part::Skip, "skip"), (Part::Go, go.as_str())] {
            if part == Part::Skip && page.report.is_some() {
                continue;
            }
            let filled = part == Part::Go;
            let plain = if filled { ink(bg).weight(600) } else { ink(dim) };
            let wide = p.measure(label, plain.font) + 56.4;
            let rect = Rect::new(at.round(), y.round(), wide.round(), 44.0);
            if page.focus == Some(part) {
                p.fill(rect.inset(-3.0, -3.0), mix(0.18));
                p.fill(rect, bg);
            }
            let over = hovered(rect) && !page.busy;
            if filled {
                p.fill(rect, if over { mix(0.88) } else { fg });
            }
            p.border(rect, 0.0, p.hairline(), if filled { if over { mix(0.88) } else { fg } } else if over { dim } else { line });
            p.text(Rect::new(at + 28.2, y + 11.4, wide, 21.0), label, if over && !filled { ink(fg) } else { plain });
            p.region(rect, Hit::Onboard(part), Pointer::Hand);
            at += wide + 16.0;
        }
    }
}

fn shade(color: Rgb, back: Rgb, part: f32) -> Color {
    let mix = |i: usize| (f32::from(color[i]) * part + f32::from(back[i]) * (1.0 - part)) / 255.0;
    Color { r: mix(0), g: mix(1), b: mix(2), a: 1.0 }
}
