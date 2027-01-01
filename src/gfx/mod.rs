//! Drawing: a list of shapes per frame, of which only those that differ from the last frame are
//! drawn again.
//!
//! Every frame describes the whole window with a [`Painter`]. The [`Screen`] compares the
//! description with the one before, works out which parts look different, and has the renderer
//! redraw just those. Code that paints never keeps track of what changed.

pub mod families;
pub mod icons;
pub mod svg;
pub mod woff;

use std::hash::{BuildHasherDefault, Hash, Hasher};
use std::rc::Rc;

use cpui_render::{
    CellSpan, Corners, FillRule, FontFeature, FontSet, FontSpec, FontStack, FontSystem, Frame, GenericFamily, LineCap, Path, Renderer, StrokeStyle,
};
pub use cpui_render::{Color, Font, FontKind, FontWeight, Rect};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthChar;

use crate::term::kitty::{Area, Moved, Pixels, Scrolling};

/// The fonts of the window: which files, in which order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FontSetup {
    /// `editor.fontFamily`, split at the commas.
    pub editor: Vec<String>,
    pub editor_ligatures: bool,
    pub editor_weight: Option<u16>,
    /// `terminal.integrated.fontFamily`.
    pub terminal: Vec<String>,
    /// Whether anything is written in the system's typewriter font. Finding it takes a moment, so
    /// that is left until then.
    pub system_mono: bool,
    /// The font of the icons that take the place of the program's own.
    pub product: Option<std::path::PathBuf>,
    /// The fonts of the icons of files, as [`icon_font`] numbers them.
    pub icons: Vec<std::path::PathBuf>,
}

const CODICON: FontKind = FontKind::Custom(0);
pub const SETI: FontKind = FontKind::Custom(1);
const EDITOR: FontKind = FontKind::Custom(2);
const TERMINAL: FontKind = FontKind::Custom(3);
const READING: FontKind = FontKind::Custom(4);
const SYSTEM_MONO: FontKind = FontKind::Custom(5);
const PRODUCT: FontKind = FontKind::Custom(6);
const ICONS: u8 = 7;

/// One of the fonts an icon theme brought along.
pub fn icon_font(number: usize) -> FontKind {
    FontKind::Custom(ICONS.saturating_add(number.min(200) as u8))
}

/// The font the program brings along, which the original puts on everything.
pub const BUNDLED_FAMILY: &str = "JetBrains Mono";

fn specs(families: &[String]) -> Vec<FontSpec> {
    let mut out: Vec<FontSpec> = Vec::new();
    for family in families {
        let family = family.trim().trim_matches(['"', '\'']);
        match family {
            "" => {}
            _ if family.eq_ignore_ascii_case(BUNDLED_FAMILY) => out.push(FontSpec::Bytes(crate::assets::JETBRAINS_MONO)),
            // The generic names stand for the system's own choice, which every list ends in anyway.
            "monospace" | "ui-monospace" | "sans-serif" | "serif" | "system-ui" => {}
            _ if !families::installed(family) => {}
            _ => out.push(FontSpec::Name(family.to_string())),
        }
    }
    if out.is_empty() {
        out.push(FontSpec::Bytes(crate::assets::JETBRAINS_MONO));
    }
    out
}

/// Whether text is written in the bundled font. The original has it as one file for all weights, so
/// that nothing in it is ever bold.
fn only_bundled(families: &[String]) -> bool {
    matches!(specs(families).first(), Some(FontSpec::Bytes(_)))
}

/// Whether the fonts of code and of terminals come in one weight only.
fn single_weight(setup: &FontSetup) -> (bool, bool) {
    (only_bundled(&setup.editor), only_bundled(&setup.terminal))
}

fn font_set(setup: &FontSetup) -> FontSet {
    let mut fonts = FontSet::default();
    let bundled = || vec![FontSpec::Bytes(crate::assets::JETBRAINS_MONO)];
    fonts.ui = bundled();
    fonts.mono = bundled();
    // A browser joins signs such as `=>` everywhere but in code.
    fonts.features.mono = vec![FontFeature::on(*b"calt"), FontFeature::on(*b"liga")];
    fonts.add(FontStack::proportional(vec![FontSpec::Bytes(crate::assets::CODICON)]));
    fonts.add(FontStack::proportional(vec![FontSpec::Bytes(crate::assets::SETI)]));
    let mut editor = FontStack::monospaced(specs(&setup.editor));
    if let Some(weight) = setup.editor_weight {
        editor = editor.weight(FontWeight(weight));
    }
    if setup.editor_ligatures {
        editor = editor.features([FontFeature::on(*b"calt"), FontFeature::on(*b"liga")]);
    }
    fonts.add(editor);
    fonts.add(FontStack::monospaced(specs(&setup.terminal)));
    // Found and read only once something is written in it.
    fonts.add(FontStack::proportional(vec![FontSpec::Generic(GenericFamily::SansSerif), FontSpec::Bytes(crate::assets::JETBRAINS_MONO)]));
    // The order a browser on this system would look in.
    let names: &[&str] = if cfg!(target_os = "macos") { &["SF Mono", "Monaco", "Menlo", "Courier"] } else { &["Ubuntu Mono", "Liberation Mono", "DejaVu Sans Mono", "Courier New"] };
    let last = [FontSpec::Generic(GenericFamily::Monospace), FontSpec::Bytes(crate::assets::JETBRAINS_MONO)];
    let known = names.iter().filter(|n| setup.system_mono && families::installed(n)).map(|n| FontSpec::Name(n.to_string()));
    fonts.add(FontStack::proportional(known.chain(last).collect::<Vec<_>>()));
    let product = setup.product.clone().map(FontSpec::Path);
    fonts.add(FontStack::proportional(product.into_iter().chain([FontSpec::Bytes(crate::assets::CODICON)]).collect::<Vec<_>>()));
    for path in &setup.icons {
        fonts.add(FontStack::proportional(vec![FontSpec::Path(path.clone())]));
    }
    fonts
}

/// Text of the interface.
pub fn ui(size: f32) -> Font {
    Font::mono(size)
}

pub fn editor_font(size: f32) -> Font {
    Font::new(EDITOR, size)
}

pub fn terminal_font(size: f32) -> Font {
    Font::new(TERMINAL, size)
}

/// Text of pages that are read rather than worked in.
pub fn reading_font(size: f32) -> Font {
    Font::new(READING, size)
}

/// Code in the interface, which the original leaves to the system.
pub fn system_mono(size: f32) -> Font {
    Font::new(SYSTEM_MONO, size)
}

pub fn codicon_font(size: f32) -> Font {
    Font::new(CODICON, size)
}

/// Decoded pixels, straight alpha.
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone)]
enum Shape {
    Fill { rect: Rect, radius: [f32; 4], color: Color },
    Border { rect: Rect, radius: f32, width: f32, color: Color, dashed: bool },
    Text { font: Font, at: (f32, f32), text: (usize, usize), color: Color },
    /// Text on a grid of cells `cell` wide.
    Cells { font: Font, at: (f32, f32), cell: f32, text: (usize, usize), color: Color, ligatures: bool },
    /// What a person sees as one character, or a word that has to be drawn as a whole, in `cells`
    /// cells. It may reach into `spare` more, which are empty.
    Unit { font: Font, at: (f32, f32), cell: f32, cells: usize, spare: usize, text: (usize, usize), color: Color },
    Shadow { rect: Rect, radius: f32, blur: f32, offset: f32, color: Color },
    /// The wave under an error.
    Wave { from: f32, to: f32, y: f32, color: Color },
    Path { path: Rc<Path>, stroke: Option<f32>, color: Color },
    /// Diagonal stripes, as of a changed line that is partly staged.
    Stripes { rect: Rect, color: Color, back: Color },
    Image { rect: Rect, image: Rc<Bitmap>, opacity: f32 },
}

#[derive(Clone)]
struct Command {
    shape: Shape,
    clip: Rect,
    bounds: Rect,
    hash: u64,
}

/// A fast hash: shapes are hashed thousands of times per frame.
#[derive(Default)]
struct Mixer(u64);

impl Hasher for Mixer {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        let mut chunks = bytes.chunks_exact(8);
        for chunk in &mut chunks {
            self.write_u64(u64::from_le_bytes(chunk.try_into().unwrap_or_default()));
        }
        let mut last = [0u8; 8];
        let rest = chunks.remainder();
        last[..rest.len()].copy_from_slice(rest);
        self.write_u64(u64::from_le_bytes(last) ^ (rest.len() as u64) << 56);
    }

    fn write_u32(&mut self, value: u32) {
        self.write_u64(u64::from(value));
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0.rotate_left(5) ^ value).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

fn mix_f(hasher: &mut Mixer, values: &[f32]) {
    values.iter().for_each(|v| hasher.write_u32(v.to_bits()));
}

fn mix_c(hasher: &mut Mixer, c: Color) {
    mix_f(hasher, &[c.r, c.g, c.b, c.a]);
}

fn mix_font(hasher: &mut Mixer, font: Font) {
    font.kind.hash(hasher);
    mix_f(hasher, &[font.size]);
    hasher.write_u32(u32::from(font.weight.0) << 1 | u32::from(font.italic));
}

type Counts = std::collections::HashMap<u64, u32, BuildHasherDefault<Same>>;

/// Hashes that are used as they are.
#[derive(Default)]
struct Same(u64);

impl Hasher for Same {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, _: &[u8]) {}
    fn write_u64(&mut self, value: u64) {
        self.0 = value;
    }
}

/// How a piece of text looks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ink {
    pub font: Font,
    pub color: Color,
}

impl Ink {
    pub fn new(size: f32, color: Color) -> Ink {
        Ink { font: ui(size), color }
    }

    pub fn bold(self) -> Ink {
        Ink { font: self.font.bold(), ..self }
    }

    pub fn weight(self, weight: u16) -> Ink {
        Ink { font: self.font.weight(FontWeight(weight)), ..self }
    }

    pub fn italic(self) -> Ink {
        Ink { font: self.font.italic(), ..self }
    }

    pub fn color(self, color: Color) -> Ink {
        Ink { color, ..self }
    }

    pub fn fade(self, opacity: f32) -> Ink {
        Ink { color: self.color.alpha(self.color.a * opacity), ..self }
    }
}

/// The shape of the mouse pointer, by its CSS name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Pointer {
    #[default]
    Default,
    Hand,
    Text,
    ColumnResize,
    RowResize,
    /// Of a corner, along the line from the lower left to the upper right, and the other way.
    RisingResize,
    FallingResize,
}

impl Pointer {
    pub fn name(self) -> &'static str {
        match self {
            Pointer::Default => "default",
            Pointer::Hand => "pointer",
            Pointer::Text => "text",
            Pointer::ColumnResize => "ew-resize",
            Pointer::RowResize => "ns-resize",
            Pointer::RisingResize => "nesw-resize",
            Pointer::FallingResize => "nwse-resize",
        }
    }
}

/// A part of the window that reacts to the mouse.
#[derive(Debug, Clone)]
pub struct Region<H> {
    pub rect: Rect,
    pub hit: H,
    pub pointer: Pointer,
    pub tooltip: Option<String>,
}

/// Something that shows a part of what is taller than it: where, and how far it is scrolled, in
/// whole pixels of the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Scrolled {
    area: Area,
    at: i32,
}

/// Describes a frame. `H` is what mouse regions stand for.
pub struct Painter<H> {
    fonts: FontSystem,
    commands: Vec<Command>,
    text: String,
    clips: Vec<Rect>,
    regions: Vec<Region<H>>,
    scrolled: Vec<Scrolled>,
    pub scale: f32,
    pub size: (f32, f32),
    /// Whether the fonts of code and of terminals come in one weight only.
    regular: (bool, bool),
    /// The advance of a character of the interface font, per pixel of its size.
    advance: f32,
    /// Where the text cursor is, for input methods to follow.
    pub caret: Option<Rect>,
}

impl<H> Painter<H> {
    pub fn bounds(&self) -> Rect {
        Rect::new(0.0, 0.0, self.size.0, self.size.1)
    }

    pub fn clip(&self) -> Rect {
        self.clips.last().copied().unwrap_or_else(|| self.bounds())
    }

    /// Runs `paint` with drawing and mouse regions limited to `rect`.
    pub fn clipped<R>(&mut self, rect: Rect, paint: impl FnOnce(&mut Self) -> R) -> R {
        let clip = self.clip().intersect(rect);
        self.clips.push(clip);
        let out = paint(self);
        self.clips.pop();
        out
    }

    /// Tells that `rect` shows something taller from `at` on, in pixels from its top. When that
    /// changes the terminal can move what it has. It is a hint: whatever else is different there is
    /// found by comparing.
    pub fn scrolls(&mut self, rect: Rect, at: f32) {
        let (s, rect) = (self.scale, self.clip().intersect(rect));
        let (x, y) = ((rect.x * s).ceil().max(0.0) as u32, (rect.y * s).ceil().max(0.0) as u32);
        let (right, bottom) = ((rect.right() * s).floor().max(0.0) as u32, (rect.bottom() * s).floor().max(0.0) as u32);
        if right > x && bottom > y {
            let new = Scrolled { area: Area { x, y, w: right - x, h: bottom - y }, at: (at * s).round() as i32 };
            // Who told of a part of it before knew better what moves.
            if !self.scrolled.iter().any(|s| s.at == new.at && s.area.with(&new.area) == new.area) {
                self.scrolled.push(new);
            }
        }
    }

    /// The nearest place that lies on whole physical pixels.
    pub fn snap(&self, value: f32) -> f32 {
        (value * self.scale).round() / self.scale
    }

    /// The width of one physical pixel, or of a line one pixel wide at this scale.
    pub fn hairline(&self) -> f32 {
        self.scale.round().max(1.0) / self.scale
    }

    fn push(&mut self, shape: Shape, bounds: Rect, hasher: Mixer) {
        let clip = self.clip();
        let bounds = bounds.intersect(clip);
        if bounds.w <= 0.0 || bounds.h <= 0.0 {
            return;
        }
        let mut hasher = hasher;
        mix_f(&mut hasher, &[clip.x, clip.y, clip.w, clip.h]);
        self.commands.push(Command { shape, clip, bounds, hash: hasher.finish() });
    }

    pub fn fill(&mut self, rect: Rect, color: Color) {
        self.rounded(rect, 0.0, color);
    }

    pub fn rounded(&mut self, rect: Rect, radius: f32, color: Color) {
        self.rounded_corners(rect, [radius; 4], color);
    }

    /// Fills a box with the radii of its corners: top left, top right, bottom right, bottom left.
    pub fn rounded_corners(&mut self, rect: Rect, radius: [f32; 4], color: Color) {
        if color.a <= 0.0 {
            return;
        }
        let mut hasher = Mixer(1);
        mix_f(&mut hasher, &[rect.x, rect.y, rect.w, rect.h]);
        mix_f(&mut hasher, &radius);
        mix_c(&mut hasher, color);
        self.push(Shape::Fill { rect, radius, color }, rect, hasher);
    }

    pub fn border(&mut self, rect: Rect, radius: f32, width: f32, color: Color) {
        self.outline(rect, radius, width, color, false);
    }

    pub fn dashed_border(&mut self, rect: Rect, color: Color) {
        self.outline(rect, 0.0, self.hairline(), color, true);
    }

    fn outline(&mut self, rect: Rect, radius: f32, width: f32, color: Color, dashed: bool) {
        if color.a <= 0.0 {
            return;
        }
        let mut hasher = Mixer(2);
        mix_f(&mut hasher, &[rect.x, rect.y, rect.w, rect.h, radius, width]);
        mix_c(&mut hasher, color);
        hasher.write_u32(u32::from(dashed));
        self.push(Shape::Border { rect, radius, width, color, dashed }, rect, hasher);
    }

    /// A line one pixel high along the top of `(x, y)`.
    pub fn hline(&mut self, x: f32, y: f32, width: f32, color: Color) {
        self.fill(Rect::new(x, y, width, self.hairline()), color);
    }

    pub fn vline(&mut self, x: f32, y: f32, height: f32, color: Color) {
        self.fill(Rect::new(x, y, self.hairline(), height), color);
    }

    pub fn shadow(&mut self, rect: Rect, radius: f32, blur: f32, offset: f32, color: Color) {
        if color.a <= 0.0 {
            return;
        }
        let mut hasher = Mixer(3);
        mix_f(&mut hasher, &[rect.x, rect.y, rect.w, rect.h, radius, blur, offset]);
        mix_c(&mut hasher, color);
        let reach = blur * 1.5 + offset.abs() + 1.0;
        let bounds = Rect::new(rect.x - reach, rect.y - reach, rect.w + reach * 2.0, rect.h + reach * 2.0);
        self.push(Shape::Shadow { rect, radius, blur, offset, color }, bounds, hasher);
    }

    /// The shadow of a box that lies over the code or a list.
    pub fn lifted(&mut self, rect: Rect, radius: f32) {
        self.shadow(rect, radius, 12.0, 0.0, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.14 });
    }

    /// The shadow of a box that stands before the whole window.
    pub fn floating(&mut self, rect: Rect, radius: f32) {
        self.shadow(rect, radius, 20.0, 0.0, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.15 });
    }

    /// The wave under a problem, from `from` to `to`, its middle at `y`.
    pub fn wave(&mut self, from: f32, to: f32, y: f32, color: Color) {
        if color.a <= 0.0 || to <= from {
            return;
        }
        let mut hasher = Mixer(4);
        mix_f(&mut hasher, &[from, to, y]);
        mix_c(&mut hasher, color);
        self.push(Shape::Wave { from, to, y, color }, Rect::new(from - 1.0, y - 2.5, to - from + 2.0, 5.0), hasher);
    }

    pub fn stripes(&mut self, rect: Rect, color: Color, back: Color) {
        let mut hasher = Mixer(5);
        mix_f(&mut hasher, &[rect.x, rect.y, rect.w, rect.h]);
        mix_c(&mut hasher, color);
        mix_c(&mut hasher, back);
        self.push(Shape::Stripes { rect, color, back }, rect, hasher);
    }

    /// Fills the shape `points` enclose, or strokes the line through them.
    pub fn polygon(&mut self, points: &[(f32, f32)], stroke: Option<f32>, color: Color) {
        if color.a <= 0.0 || points.len() < 2 {
            return;
        }
        let mut hasher = Mixer(6);
        let mut path = Path::default();
        let mut bounds = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for (at, &(x, y)) in points.iter().enumerate() {
            mix_f(&mut hasher, &[x, y]);
            if at == 0 {
                path.move_to(x, y);
            } else {
                path.line_to(x, y);
            }
            bounds = (bounds.0.min(x), bounds.1.min(y), bounds.2.max(x), bounds.3.max(y));
        }
        if stroke.is_none() {
            path.close();
        }
        mix_f(&mut hasher, &[stroke.unwrap_or(-1.0)]);
        mix_c(&mut hasher, color);
        let reach = stroke.unwrap_or(0.0) + 1.0;
        let bounds = Rect::new(bounds.0 - reach, bounds.1 - reach, bounds.2 - bounds.0 + reach * 2.0, bounds.3 - bounds.1 + reach * 2.0);
        self.push(Shape::Path { path: Rc::new(path), stroke, color }, bounds, hasher);
    }

    /// A line that turns around `corner`, one pixel wide.
    pub fn bend(&mut self, from: (f32, f32), corner: (f32, f32), to: (f32, f32), color: Color) {
        // Lines lie on whole pixels, whose middle is half a pixel further.
        let half = self.hairline() / 2.0;
        let points: Vec<(f32, f32)> = (0..=8)
            .map(|step| {
                let t = step as f32 / 8.0;
                let mix = |a: f32, b: f32, c: f32| (1.0 - t) * (1.0 - t) * a + 2.0 * t * (1.0 - t) * b + t * t * c + half;
                (mix(from.0, corner.0, to.0), mix(from.1, corner.1, to.1))
            })
            .collect();
        self.polygon(&points, Some(self.hairline()), color);
    }

    pub fn image(&mut self, rect: Rect, image: &Rc<Bitmap>) {
        self.image_faded(rect, image, 1.0);
    }

    /// Draws a picture with what is behind it showing through.
    pub fn image_faded(&mut self, rect: Rect, image: &Rc<Bitmap>, opacity: f32) {
        let mut hasher = Mixer(7);
        mix_f(&mut hasher, &[rect.x, rect.y, rect.w, rect.h, opacity]);
        hasher.write_u64(Rc::as_ptr(image) as *const () as u64);
        self.push(Shape::Image { rect, image: image.clone(), opacity }, rect, hasher);
    }

    /// Writing that lies on other writing, with what both say and where: nothing of the kind is meant
    /// to be there. What a popup or a badge covers does not count.
    #[cfg(test)]
    pub fn collisions(&self) -> Vec<(String, String, Rect)> {
        let place = |command: &Command| {
            let (at, width, font, text, color) = match &command.shape {
                Shape::Text { font, at, text, color } => (*at, self.fonts.measure(*font, &self.text[text.0..text.1]), font, text, color),
                Shape::Cells { font, at, cell, text, color, .. } => (*at, self.text[text.0..text.1].trim_end().chars().map(|c| c.width().unwrap_or(0)).sum::<usize>() as f32 * cell, font, text, color),
                Shape::Unit { font, at, cell, cells, text, color, .. } => (*at, *cells as f32 * cell, font, text, color),
                _ => return None,
            };
            let text = &self.text[text.0..text.1];
            let icon = font.kind == CODICON || matches!(font.kind, FontKind::Custom(n) if n == 1 || n >= 6);
            let (up, down) = if icon { (0.85, 0.05) } else { (0.6, 0.02) };
            let rect = Rect::new(at.0, at.1 - font.size * up, width, font.size * (up + down)).intersect(command.clip);
            (color.a > 0.05 && !text.trim().is_empty() && rect.w > 0.0 && rect.h > 0.0).then(|| (rect, if icon { icons::names().find(|n| text.starts_with(icons::codicon(n))).map_or("an icon".into(), |n| format!("icon {n}")) } else { text.to_string() }))
        };
        let written: Vec<(usize, Rect, String)> = self.commands.iter().enumerate().filter_map(|(n, c)| place(c).map(|(rect, text)| (n, rect, text))).collect();
        let mut found = Vec::new();
        for (at, (first, a, below)) in written.iter().enumerate() {
            for (second, b, above) in &written[at + 1..] {
                let both = a.intersect(*b);
                if both.w < 2.5 || both.h < 2.5 {
                    continue;
                }
                let covered = self.commands[*first..*second].iter().any(|c| {
                    let rect = match &c.shape {
                        Shape::Fill { rect, color, .. } if color.a > 0.97 => *rect,
                        Shape::Image { rect, opacity, .. } if *opacity > 0.97 => *rect,
                        _ => return false,
                    };
                    let rect = rect.intersect(c.clip);
                    rect.x <= both.x + 1.0 && rect.y <= both.y + 1.0 && rect.right() >= both.right() - 1.0 && rect.bottom() >= both.bottom() - 1.0
                });
                if !covered {
                    found.push((below.clone(), above.clone(), both));
                }
            }
            // An ellipsis right after another one: what belongs together was shortened in two.
            let twice = |(_, b, text): &&(usize, Rect, String)| text == "…" && (b.bottom() - a.bottom()).abs() < 2.0 && (-2.0..14.0).contains(&(b.x - a.right()));
            if let Some((_, b, above)) = written.iter().find(twice).filter(|_| below.ends_with('…')) {
                found.push((below.clone(), above.clone(), *b));
            }
        }
        found
    }

    /// The width of `text` in the interface.
    pub fn measure(&self, text: &str, font: Font) -> f32 {
        if text.is_ascii() && font.kind == FontKind::Mono && font.letter_spacing == 0.0 {
            return text.len() as f32 * self.advance * font.size;
        }
        self.fonts.measure(font, text)
    }

    /// The cell and the vertical metrics of a font.
    pub fn metrics(&self, font: Font) -> cpui_render::Metrics {
        self.fonts.metrics(font)
    }

    /// The baseline that centers a line of `font` in a box `height` tall from `top`, as a browser
    /// places it: ascent and descent are rounded to whole pixels first.
    pub fn baseline(&self, top: f32, height: f32, font: Font) -> f32 {
        let metrics = self.fonts.metrics(font);
        let (ascent, descent) = (metrics.ascent.round(), metrics.descent.round());
        self.snap(top + ((height - (ascent + descent)) / 2.0).floor() + ascent)
    }

    /// Draws `text` centered on the height of `rect` from its left edge, and returns its width.
    pub fn text(&mut self, rect: Rect, text: &str, ink: Ink) -> f32 {
        let baseline = self.baseline(rect.y, rect.h, ink.font);
        self.text_at(rect.x, baseline, text, ink)
    }

    pub fn text_at(&mut self, x: f32, baseline: f32, text: &str, ink: Ink) -> f32 {
        let ink = self.plainly(ink);
        let width = self.measure(text, ink.font);
        if text.is_empty() || ink.color.a <= 0.0 {
            return width;
        }
        let mut hasher = Mixer(8);
        mix_font(&mut hasher, ink.font);
        mix_f(&mut hasher, &[x, baseline]);
        mix_c(&mut hasher, ink.color);
        hasher.write(text.as_bytes());
        let from = self.text.len();
        self.text.push_str(text);
        let size = ink.font.size;
        let bounds = Rect::new(x - 2.0, baseline - size * 1.25, width + 4.0 + size * 0.3, size * 1.7);
        self.push(Shape::Text { font: ink.font, at: (x, baseline), text: (from, self.text.len()), color: ink.color }, bounds, hasher);
        width
    }

    /// Like [`Painter::text`], shortened with an ellipsis where it does not fit. Without room for
    /// even that, nothing is drawn.
    pub fn text_fit(&mut self, rect: Rect, text: &str, ink: Ink) -> f32 {
        let shortened = self.shorten(text, ink.font, rect.w);
        if shortened == "…" && self.measure("…", ink.font) > rect.w + 0.5 {
            return 0.0;
        }
        self.text(rect, &shortened, ink)
    }

    /// What is said after a name in the same line, which are shortened as one: where nothing but an
    /// ellipsis would fit, the one after the name is enough.
    pub fn text_more(&mut self, rect: Rect, text: &str, ink: Ink) -> f32 {
        let shortened = self.shorten(text, ink.font, rect.w);
        if shortened == "…" { 0.0 } else { self.text(rect, &shortened, ink) }
    }

    /// Draws pieces of text one after the other, all of them shortened as one. Returns how wide it
    /// got; `place` is told where each piece is, before it is drawn.
    pub fn text_pieces(&mut self, rect: Rect, pieces: &[&str], ink: Ink, mut place: impl FnMut(&mut Self, usize, Rect)) -> f32 {
        let line = pieces.concat();
        let shown = self.shorten(&line, ink.font, rect.w);
        let cut = shown != line;
        let mut left = if cut { shown.len() - "…".len() } else { line.len() };
        let mut x = rect.x;
        for (at, piece) in pieces.iter().enumerate() {
            let piece = &piece[..left.min(piece.len())];
            left -= piece.len();
            let part = Rect { x, w: self.measure(piece, ink.font), ..rect };
            if !piece.is_empty() {
                place(self, at, part);
                self.text(part, piece, ink);
            }
            x += part.w;
        }
        if cut && self.measure("…", ink.font) <= rect.w + 0.5 {
            x += self.text(Rect { x, ..rect }, "…", ink);
        }
        x - rect.x
    }

    /// `text`, cut and ended in an ellipsis if it is wider than `width`.
    pub fn shorten<'t>(&self, text: &'t str, font: Font, width: f32) -> std::borrow::Cow<'t, str> {
        if self.measure(text, font) <= width + 0.5 {
            return text.into();
        }
        let room = width - self.measure("…", font);
        let mut used = 0.0;
        let mut end = 0;
        for (at, part) in text.grapheme_indices(true) {
            used += self.measure(part, font);
            if used > room {
                break;
            }
            end = at + part.len();
        }
        format!("{}…", &text[..end]).into()
    }

    /// Draws `text` ending at the right edge of `rect`.
    pub fn text_right(&mut self, rect: Rect, text: &str, ink: Ink) {
        let width = self.measure(text, ink.font);
        self.text(Rect::new(rect.right() - width, rect.y, width, rect.h), text, ink);
    }

    pub fn text_center(&mut self, rect: Rect, text: &str, ink: Ink) {
        let text = self.shorten(text, ink.font, rect.w);
        let width = self.measure(&text, ink.font);
        self.text(Rect::new(rect.x + (rect.w - width) / 2.0, rect.y, width, rect.h), &text, ink);
    }

    /// Without the weight a font does not have.
    fn plainly(&self, ink: Ink) -> Ink {
        let single = match ink.font.kind {
            FontKind::Mono => true,
            EDITOR => self.regular.0,
            TERMINAL => self.regular.1,
            _ => false,
        };
        if single { ink.weight(400) } else { ink }
    }

    /// Draws `text` one character per cell; wide characters take two.
    pub fn cells(&mut self, at: (f32, f32), cell: f32, text: &str, ink: Ink, ligatures: bool) {
        if text.trim().is_empty() || ink.color.a <= 0.0 {
            return;
        }
        let ink = self.plainly(ink);
        let mut hasher = Mixer(9);
        mix_font(&mut hasher, ink.font);
        mix_f(&mut hasher, &[at.0, at.1, cell]);
        mix_c(&mut hasher, ink.color);
        hasher.write(text.as_bytes());
        let from = self.text.len();
        self.text.push_str(text);
        let count = if text.is_ascii() { text.len() } else { text.chars().map(|c| c.width().unwrap_or(0)).sum() };
        let size = ink.font.size;
        let bounds = Rect::new(at.0 - 2.0, at.1 - size * 1.35, count as f32 * cell + 4.0 + size * 0.3, size * 1.9);
        let text = (from, self.text.len());
        self.push(Shape::Cells { font: ink.font, at, cell, text, color: ink.color, ligatures }, bounds, hasher);
    }

    /// Draws `text` as one in a number of cells, reaching into `spare` empty ones beside them where
    /// it is wider.
    pub fn unit(&mut self, at: (f32, f32), cell: f32, (cells, spare): (usize, usize), text: &str, ink: Ink) {
        if text.trim().is_empty() || ink.color.a <= 0.0 {
            return;
        }
        let ink = self.plainly(ink);
        let mut hasher = Mixer(10);
        mix_font(&mut hasher, ink.font);
        mix_f(&mut hasher, &[at.0, at.1, cell, cells as f32, spare as f32]);
        mix_c(&mut hasher, ink.color);
        hasher.write(text.as_bytes());
        let from = self.text.len();
        self.text.push_str(text);
        let size = ink.font.size;
        let bounds = Rect::new(at.0 - 2.0, at.1 - size * 1.35, (cells + spare) as f32 * cell + 4.0 + size * 0.3, size * 1.9);
        let text = (from, self.text.len());
        self.push(Shape::Unit { font: ink.font, at, cell, cells, spare, text, color: ink.color }, bounds, hasher);
    }

    /// Draws an icon of the workbench in the middle of `rect`.
    pub fn icon(&mut self, rect: Rect, icon: char, size: f32, color: Color) {
        let x = self.snap(rect.x + (rect.w - size) / 2.0);
        let y = self.snap(rect.y + (rect.h - size) / 2.0);
        // Codicons fill a square of their size, a hair of it below the baseline.
        let (font, icon) = match icons::replaced(icon) {
            Some(other) => (Font::new(PRODUCT, size), other),
            None => (codicon_font(size), icon),
        };
        let metrics = self.fonts.metrics(font);
        let baseline = self.snap(y + (size - metrics.ascent - metrics.descent) / 2.0 + metrics.ascent);
        let mut buf = [0u8; 4];
        self.text_at(x, baseline, icon.encode_utf8(&mut buf), Ink { font, color });
    }

    /// Makes `rect` react to the mouse as `hit`; later regions lie on top.
    pub fn region(&mut self, rect: Rect, hit: H, pointer: Pointer) {
        self.region_with(rect, hit, pointer, None);
    }

    pub fn region_with(&mut self, rect: Rect, hit: H, pointer: Pointer, tooltip: Option<String>) {
        let rect = rect.intersect(self.clip());
        if rect.w > 0.0 && rect.h > 0.0 {
            self.regions.push(Region { rect, hit, pointer, tooltip });
        }
    }
}

/// What a frame came to.
pub struct Drawn<H> {
    /// The parts of the window that look different now.
    pub changed: Vec<Area>,
    pub scrolling: Scrolling,
    pub regions: Vec<Region<H>>,
    pub caret: Option<Rect>,
}

/// A window holds a few thousand glyphs at most: more threads would only cost memory.
const THREADS: usize = 2;

pub struct Screen {
    renderer: Renderer,
    background: Color,
    setup: FontSetup,
    /// Whether the fonts of code and of terminals come in one weight only.
    regular: (bool, bool),
    /// Hash and place of every shape of the last frame.
    before: Vec<(u64, Rect)>,
    /// What the next frame draws again.
    damaged: Vec<Area>,
    /// What could scroll in the last frame.
    scrolled: Vec<Scrolled>,
    scale: f32,
    size: (u32, u32),
}

impl Screen {
    pub fn new(size: (u32, u32), scale: f32, setup: &FontSetup, background: Color) -> Result<Screen, String> {
        let (w, h) = (size.0 as f32 / scale, size.1 as f32 / scale);
        let renderer = Renderer::offscreen_with(w, h, scale, background, &font_set(setup)).map_err(|e| e.to_string())?;
        let renderer = renderer.with_threads(THREADS);
        Ok(Screen { renderer, background, setup: setup.clone(), regular: single_weight(setup), before: Vec::new(), damaged: Vec::new(), scrolled: Vec::new(), scale, size })
    }

    pub fn resize(&mut self, size: (u32, u32), scale: f32) {
        if (size, scale) == (self.size, self.scale) {
            return;
        }
        // The released renderer has no way to change the size of its image: make another one, and
        // keep the fonts with the glyphs they hold.
        let (w, h) = (size.0 as f32 / scale, size.1 as f32 / scale);
        let Ok(renderer) = Renderer::offscreen_with(w, h, scale, self.background, &font_set(&self.setup)) else { return };
        let transparent = self.renderer.is_transparent();
        let fonts = self.renderer.font_system().clone();
        self.renderer = renderer.with_threads(THREADS);
        self.renderer.set_font_system(fonts);
        self.renderer.set_transparent(transparent);
        self.size = size;
        self.scale = scale;
        self.before.clear();
    }

    pub fn set_fonts(&mut self, setup: &FontSetup) {
        if *setup != self.setup && self.renderer.set_fonts(&font_set(setup)).is_ok() {
            self.setup = setup.clone();
            self.regular = single_weight(setup);
            self.redraw();
        }
    }

    /// Sets what lies under everything, and whether the terminal shows through it.
    pub fn set_background(&mut self, color: Color, transparent: bool) {
        self.background = color;
        self.renderer.set_transparent(transparent);
        self.renderer.set_background(color);
    }

    pub fn is_transparent(&self) -> bool {
        self.renderer.is_transparent()
    }

    /// Draws everything again with the next frame.
    pub fn redraw(&mut self) {
        self.before.clear();
        self.renderer.invalidate();
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The size of the window in the pixels layouts are written in.
    pub fn logical_size(&self) -> (f32, f32) {
        (self.size.0 as f32 / self.scale, self.size.1 as f32 / self.scale)
    }

    pub fn painter<H>(&self) -> Painter<H> {
        let fonts = self.renderer.font_system().clone();
        let advance = fonts.metrics(ui(100.0)).cell / 100.0;
        Painter {
            fonts,
            commands: Vec::with_capacity(self.before.len() + 64),
            text: String::new(),
            clips: Vec::new(),
            regions: Vec::new(),
            scrolled: Vec::new(),
            scale: self.scale,
            size: self.logical_size(),
            regular: self.regular,
            advance,
            caret: None,
        }
    }

    pub fn finish<H>(&mut self, painter: Painter<H>) -> Drawn<H> {
        let Painter { commands, text, regions, caret, scrolled, .. } = painter;
        let could = scrolled.iter().map(|s| s.area).max_by_key(Area::pixels);
        let scrolling = Scrolling { moved: moved(&self.scrolled, &scrolled), could };
        self.scrolled = scrolled;
        self.damaged.clear();
        if self.renderer.is_invalidated() {
            self.damaged.push(Area { x: 0, y: 0, w: self.size.0, h: self.size.1 });
        } else {
            let mut counts = Counts::default();
            for command in &commands {
                *counts.entry(command.hash).or_default() += 1;
            }
            let mut gone = Vec::new();
            for (hash, bounds) in &self.before {
                match counts.get_mut(hash) {
                    Some(count) if *count > 0 => *count -= 1,
                    _ => gone.push(*bounds),
                }
            }
            for bounds in gone {
                self.damage(bounds);
            }
            // What is left over in the counts is new.
            for command in commands.iter().rev() {
                if let Some(count) = counts.get_mut(&command.hash).filter(|c| **c > 0) {
                    *count -= 1;
                    self.damage(command.bounds);
                }
            }
            if !self.damaged_any(&commands) {
                self.before = commands.iter().map(|c| (c.hash, c.bounds)).collect();
                return Drawn { changed: Vec::new(), scrolling, regions, caret };
            }
        }
        self.renderer.draw(|frame| {
            for command in &commands {
                if frame.damaged(command.bounds) {
                    draw(frame, command, &text);
                }
            }
        });
        self.before = commands.iter().map(|c| (c.hash, c.bounds)).collect();
        Drawn { changed: std::mem::take(&mut self.damaged), scrolling, regions, caret }
    }

    fn damage(&mut self, bounds: Rect) {
        self.renderer.damage_next_frame(bounds);
        let s = self.scale;
        let (x, y) = ((bounds.x * s).floor().max(0.0) as u32, (bounds.y * s).floor().max(0.0) as u32);
        let right = ((bounds.right() * s).ceil().max(0.0) as u32).min(self.size.0);
        let bottom = ((bounds.bottom() * s).ceil().max(0.0) as u32).min(self.size.1);
        if right > x && bottom > y {
            self.damaged.push(Area { x, y, w: right - x, h: bottom - y });
        }
    }

    /// Whether the list differs from the last frame at all.
    fn damaged_any(&self, commands: &[Command]) -> bool {
        commands.len() != self.before.len() || commands.iter().zip(&self.before).any(|(c, (hash, _))| c.hash != *hash)
    }

    pub fn pixels(&self) -> Pixels<'_> {
        let snapshot = self.renderer.snapshot().expect("an offscreen renderer keeps its image");
        Pixels { data: &snapshot.pixels, width: snapshot.width, height: snapshot.height }
    }
}

/// The largest part that scrolled between two frames. Parts beside each other that scroll together,
/// as the sides of a comparison do, are one.
fn moved(before: &[Scrolled], now: &[Scrolled]) -> Option<Moved> {
    let mut found: Vec<Moved> = Vec::new();
    for one in now {
        let Some(last) = before.iter().find(|b| b.area == one.area && b.at != one.at) else { continue };
        let new = Moved { area: one.area, up: one.at - last.at };
        match found.iter_mut().find(|m| (m.up, m.area.y, m.area.h) == (new.up, new.area.y, new.area.h)) {
            Some(beside) => beside.area = beside.area.with(&new.area),
            None => found.push(new),
        }
    }
    found.into_iter().max_by_key(|m| m.area.pixels())
}

fn draw(frame: &mut Frame<'_>, command: &Command, texts: &str) {
    let clip = command.clip;
    match &command.shape {
        Shape::Fill { rect, radius, color } => {
            if radius.iter().all(|r| *r <= 0.0) {
                frame.rect_clipped(*rect, 0.0, *color, clip);
            } else {
                frame.rect_clipped(*rect, Corners::from(*radius), *color, clip);
            }
        }
        Shape::Border { rect, radius, width, color, dashed } => {
            if *radius <= 0.0 && !dashed {
                let (w, r) = (*width, *rect);
                for side in [
                    Rect::new(r.x, r.y, r.w, w),
                    Rect::new(r.x, r.bottom() - w, r.w, w),
                    Rect::new(r.x, r.y + w, w, r.h - 2.0 * w),
                    Rect::new(r.right() - w, r.y + w, w, r.h - 2.0 * w),
                ] {
                    frame.rect_clipped(side, 0.0, *color, clip);
                }
            } else {
                let inner = rect.inset(width / 2.0, width / 2.0);
                let dashes = [2.0, 2.0];
                let mut style = StrokeStyle::new(*width);
                if *dashed {
                    style = style.dash(&dashes, 0.0);
                }
                frame.stroke_rounded(inner, (radius - width / 2.0).max(0.0), style, *color, clip);
            }
        }
        Shape::Text { font, at, text, color } => {
            frame.text(*font, *at, &texts[text.0..text.1], *color, clip);
        }
        Shape::Cells { font, at, cell, text, color, ligatures } => {
            draw_cells(frame, *font, *at, *cell, &texts[text.0..text.1], *color, clip, *ligatures);
        }
        Shape::Unit { font, at, cell, cells, spare, text, color } => {
            let text = &texts[text.0..text.1];
            let mut chars = text.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => frame.cell_char_in(*font, *at, *cell, CellSpan::new(*cells).with_spare(*spare), c, *color, clip),
                _ if frame.cell_sequence(font.size, *at, *cell, *cells, text, *color, clip) => {}
                _ => frame.cell_text(*font, *at, *cell, *cells, text, *color, clip),
            }
        }
        Shape::Shadow { rect, radius, blur, offset, color } => {
            frame.within(clip, |frame| frame.shadow(*rect, *radius, *blur, *offset, *color, None));
        }
        Shape::Wave { from, to, y, color } => {
            let mut path = Path::default();
            let (period, height) = (6.0f32, 1.25f32);
            // The wave starts on a multiple of its period, so that neighbors join up.
            let mut x = (from / period).floor() * period;
            path.move_to(x, y + height);
            while x < *to {
                path.quad_to(x + period / 4.0, y + height, x + period / 2.0, *y);
                path.quad_to(x + period * 0.625, y - height, x + period * 0.75, y - height);
                path.quad_to(x + period * 0.9, y - height, x + period, y + height);
                x += period;
            }
            let clip = clip.intersect(Rect::new(*from, y - 3.0, to - from, 6.0));
            frame.stroke_path(&path, StrokeStyle::new(1.1).cap(LineCap::Butt), *color, clip);
        }
        Shape::Path { path, stroke, color } => match stroke {
            Some(width) => frame.stroke_path(path, StrokeStyle::new(*width), *color, clip),
            None => frame.fill_path(path, FillRule::NonZero, *color, clip),
        },
        Shape::Stripes { rect, color, back } => {
            frame.rect_clipped(*rect, 0.0, *back, clip);
            let clip = clip.intersect(*rect);
            let step = 4.25f32;
            let mut y = (rect.y / step).floor() * step - rect.w;
            while y < rect.bottom() {
                let mut path = Path::default();
                path.move_to(rect.x, y + rect.w);
                path.line_to(rect.right(), y);
                path.line_to(rect.right(), y + step / 2.0);
                path.line_to(rect.x, y + rect.w + step / 2.0);
                path.close();
                frame.fill_path(&path, FillRule::NonZero, *color, clip);
                y += step;
            }
        }
        Shape::Image { rect, image, opacity } => {
            frame.with_opacity(*opacity, |frame| frame.pixels_scaled(*rect, image.width, image.height, &image.rgba, clip));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_cells(frame: &mut Frame<'_>, font: Font, (x, baseline): (f32, f32), cell: f32, text: &str, color: Color, clip: Rect, ligatures: bool) {
    if text.is_ascii() {
        if ligatures {
            return draw_with_ligatures(frame, font, (x, baseline), cell, text, color, clip);
        }
        return frame.cell_ascii_run(font, (x, baseline), cell, text, color, clip);
    }
    let mut column = 0usize;
    for unit in text.graphemes(true) {
        let at = (x + column as f32 * cell, baseline);
        let mut chars = unit.chars();
        let first = chars.next().unwrap_or(' ');
        if chars.next().is_none() {
            let width = first.width().unwrap_or(0);
            if width > 0 {
                frame.cell_char(font, at, cell, width, first, color, clip);
            }
            column += width;
            continue;
        }
        let width = unit_width(unit);
        if !frame.cell_sequence(font.size, at, cell, width.max(1), unit, color, clip) {
            frame.cell_text(font, at, cell, width.max(1), unit, color, clip);
        }
        column += width;
    }
}

/// How many cells what a person sees as one character takes.
pub fn unit_width(unit: &str) -> usize {
    // Two letters make a flag.
    if unit.starts_with(|c| matches!(c, '\u{1f1e6}'..='\u{1f1ff}')) {
        return unit.chars().count().min(2);
    }
    let widest = unit.chars().map(|c| c.width().unwrap_or(0)).max().unwrap_or(0);
    // A character asked to look like an emoji is as wide as one.
    if unit.contains('\u{fe0f}') { widest.max(2) } else { widest }
}

/// Draws runs of symbols with the font's ligatures and the rest as they are.
fn draw_with_ligatures(frame: &mut Frame<'_>, font: Font, (x, baseline): (f32, f32), cell: f32, text: &str, color: Color, clip: Rect) {
    let symbol = |b: u8| b.is_ascii_punctuation() && !b"(){}[]\"'`,;".contains(&b);
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let kind = symbol(bytes[at]);
        let end = bytes[at..].iter().position(|b| symbol(*b) != kind).map_or(bytes.len(), |n| at + n);
        let place = (x + at as f32 * cell, baseline);
        let run = &text[at..end];
        if !(kind && run.len() > 1 && frame.cell_ligatures(font, place, cell, run, color, clip)) {
            frame.cell_ascii_run(font, place, cell, run, color, clip);
        }
        at = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> Screen {
        Screen::new((400, 200), 1.0, &FontSetup::default(), Color::hex(0x101010)).unwrap()
    }

    fn frame(screen: &mut Screen, paint: impl FnOnce(&mut Painter<u32>)) -> Drawn<u32> {
        let mut painter = screen.painter();
        paint(&mut painter);
        screen.finish(painter)
    }

    fn scene(painter: &mut Painter<u32>, label: &str, bar: f32) {
        painter.fill(Rect::new(0.0, 0.0, 400.0, 30.0), Color::hex(0x202020));
        painter.text(Rect::new(10.0, 0.0, 200.0, 30.0), label, Ink::new(13.0, Color::hex(0xffffff)));
        painter.fill(Rect::new(20.0, 100.0, bar, 10.0), Color::hex(0xff0000));
    }

    #[test]
    fn an_unchanged_frame_changes_nothing() {
        let mut screen = screen();
        assert!(!frame(&mut screen, |p| scene(p, "one", 50.0)).changed.is_empty());
        assert!(frame(&mut screen, |p| scene(p, "one", 50.0)).changed.is_empty());
    }

    #[test]
    fn a_partial_redraw_looks_like_a_whole_one() {
        let mut screen = screen();
        frame(&mut screen, |p| scene(p, "one", 50.0));
        let steps = [("two", 50.0), ("two", 90.0), ("three words", 10.0), ("x", 380.0), ("one", 50.0)];
        for (label, bar) in steps {
            let drawn = frame(&mut screen, |p| scene(p, label, bar));
            assert!(!drawn.changed.is_empty());
            let area: u32 = drawn.changed.iter().map(|a| a.w * a.h).sum();
            assert!(area < 400 * 200 / 2, "{label} redrew {area} pixels");
            let mut fresh = self::screen();
            frame(&mut fresh, |p| scene(p, label, bar));
            assert!(screen.pixels().data == fresh.pixels().data, "{label} differs from a whole redraw");
        }
    }

    #[test]
    fn regions_are_cut_by_what_clips_them() {
        let mut screen = screen();
        let drawn = frame(&mut screen, |p| {
            p.clipped(Rect::new(0.0, 0.0, 50.0, 50.0), |p| {
                p.region(Rect::new(40.0, 40.0, 100.0, 100.0), 1, Pointer::Hand);
                p.region(Rect::new(60.0, 0.0, 10.0, 10.0), 2, Pointer::Hand);
            });
        });
        assert_eq!(drawn.regions.len(), 1);
        assert_eq!(drawn.regions[0].rect, Rect::new(40.0, 40.0, 10.0, 10.0));
    }

    #[test]
    fn long_text_ends_in_an_ellipsis() {
        let screen = screen();
        let painter: Painter<u32> = screen.painter();
        let font = ui(13.0);
        assert_eq!(painter.measure("abcd", font), 31.2);
        assert_eq!(painter.shorten("abcd", font, 40.0), "abcd");
        assert_eq!(painter.shorten("abcdefgh", font, 40.0), "abcd…");
    }
}
