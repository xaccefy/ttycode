//! Draws SVG pictures: the icons of themes, and the badges and diagrams in pages. It knows the part
//! of SVG such pictures are made of: shapes, groups, gradients, clips, masks and text, and simple
//! style sheets. Filters, patterns and animation are left out.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;

use cpui_render::{FontSpec, FontWeight, GenericFamily, OutlineFont, OutlineFonts};
use zeno::{Angle, Cap, Command, Fill, Join, Mask, PathBuilder, Point, Stroke, Style, Transform};

use super::Bitmap;

/// How deep elements may lie in each other, by nesting or by reference.
const DEEPEST: usize = 48;
/// How far from the origin anything is drawn, in pixels or in units of the picture.
const FARTHEST: f32 = 1e6;

/// An element, or a stretch of text, which has no name.
#[derive(Default)]
struct Node {
    name: String,
    attributes: Vec<(String, String)>,
    children: Vec<Node>,
    text: String,
}

impl Node {
    fn get(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    fn number(&self, name: &str) -> Option<f32> {
        self.get(name).and_then(|v| length(v, 1.0, 16.0))
    }

    /// What `href` names in the same picture.
    fn target(&self) -> Option<&str> {
        self.get("href")?.trim().strip_prefix('#')
    }

    fn each<'n>(&'n self, visit: &mut dyn FnMut(&'n Node)) {
        visit(self);
        self.children.iter().for_each(|c| c.each(visit));
    }
}

/// A rule of a style sheet: what it applies to, how closely, and what it says.
struct Rule {
    element: String,
    id: String,
    classes: Vec<String>,
    weight: usize,
    says: Vec<(String, String)>,
}

pub struct Svg {
    root: Node,
    rules: Vec<Rule>,
}

// Reading.

fn entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest.find(';').filter(|e| *e < 12) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let code = name.strip_prefix('#').and_then(|n| n.strip_prefix(['x', 'X']).map_or_else(|| n.parse().ok(), |h| u32::from_str_radix(h, 16).ok()));
        match name {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            "nbsp" => out.push('\u{a0}'),
            _ => out.extend(code.and_then(char::from_u32)),
        }
        rest = &rest[end + 1..];
    }
    out + rest
}

/// The name without the prefix of its namespace.
fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn attributes(mut rest: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    while let Some(at) = rest.find('=') {
        let name = rest[..at].trim();
        let value = rest[at + 1..].trim_start();
        let Some(quote) = value.chars().next().filter(|c| matches!(c, '"' | '\'')) else { break };
        let Some(end) = value[1..].find(quote) else { break };
        // The declaration of a namespace is no attribute of the picture.
        if !name.starts_with("xmlns") {
            out.push((local(name.split_whitespace().last().unwrap_or(name)).to_string(), entities(&value[1..end + 1])));
        }
        rest = &value[end + 2..];
    }
    out
}

/// Where a tag ends: at the first `>` that is not in quotes.
fn tag_end(text: &str) -> Option<usize> {
    let mut quote = None;
    text.char_indices().find_map(|(at, c)| {
        match (quote, c) {
            (None, '>') => return Some(at),
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if q == c => quote = None,
            _ => {}
        }
        None
    })
}

/// Reads the elements of a document into a tree.
fn read(text: &str) -> Option<Node> {
    let mut open: Vec<Node> = vec![Node::default()];
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        if at > 0 && open.len() > 1 {
            let text = entities(&rest[..at]);
            open.last_mut()?.children.push(Node { text, ..Node::default() });
        }
        rest = &rest[at..];
        if let Some(body) = rest.strip_prefix("<!--") {
            rest = &body[body.find("-->")? + 3..];
        } else if let Some(body) = rest.strip_prefix("<![CDATA[") {
            let end = body.find("]]>")?;
            open.last_mut()?.children.push(Node { text: body[..end].to_string(), ..Node::default() });
            rest = &body[end + 3..];
        } else if rest.starts_with("<!") {
            // A document type may have declarations of its own in brackets.
            let end = rest.find('>')?;
            let inner = rest.find('[').filter(|b| *b < end);
            rest = match inner {
                Some(from) => &rest[from + rest[from..].find("]>")? + 2..],
                None => &rest[end + 1..],
            };
        } else if rest.starts_with("<?") {
            rest = &rest[rest.find("?>")? + 2..];
        } else {
            let end = tag_end(rest)?;
            let tag = &rest[1..end];
            rest = &rest[end + 1..];
            if tag.starts_with('/') {
                if open.len() > 1 {
                    let node = open.pop()?;
                    open.last_mut()?.children.push(node);
                }
                continue;
            }
            let (body, empty) = tag.strip_suffix('/').map_or((tag, false), |b| (b, true));
            let name = body.split_whitespace().next()?;
            let node = Node { name: local(name).to_string(), attributes: attributes(&body[name.len()..]), ..Node::default() };
            if empty { open.last_mut()?.children.push(node) } else { open.push(node) }
        }
    }
    // What was never closed ends with the document.
    while open.len() > 1 {
        let node = open.pop()?;
        open.last_mut()?.children.push(node);
    }
    open.pop()?.children.into_iter().find(|n| n.name == "svg")
}

fn declarations(text: &str) -> Vec<(String, String)> {
    text.split(';').filter_map(|d| d.split_once(':')).map(|(n, v)| (n.trim().to_string(), v.trim().trim_end_matches("!important").trim().to_string())).collect()
}

/// Reads the rules of a style sheet, each for the last element its selector names.
fn rules(sheet: &str, out: &mut Vec<Rule>) {
    let mut plain = String::new();
    let mut rest = sheet;
    while let Some(at) = rest.find("/*") {
        plain.push_str(&rest[..at]);
        rest = rest[at..].find("*/").map_or("", |end| &rest[at + end + 2..]);
    }
    plain.push_str(rest);
    for block in plain.split('}') {
        let Some((selectors, says)) = block.rsplit_once('{') else { continue };
        let says = declarations(says);
        for selector in selectors.split(',') {
            let Some(last) = selector.split_whitespace().last().filter(|s| !s.contains(['@', ':', '['])) else { continue };
            let mut rule = Rule { element: String::new(), id: String::new(), classes: Vec::new(), weight: 0, says: says.clone() };
            let mut from = 0;
            for end in (1..=last.len()).filter(|i| *i == last.len() || matches!(last.as_bytes()[*i], b'.' | b'#')) {
                let part = &last[from..end];
                match part.as_bytes()[0] {
                    b'.' => rule.classes.push(part[1..].to_string()),
                    b'#' => rule.id = part[1..].to_string(),
                    _ => rule.element = part.trim_matches('*').to_string(),
                }
                from = end;
            }
            rule.weight = usize::from(!rule.id.is_empty()) * 100 + rule.classes.len() * 10 + usize::from(!rule.element.is_empty());
            out.push(rule);
        }
    }
}

/// A length in pixels. `whole` is what a percentage is of.
fn length(text: &str, whole: f32, font: f32) -> Option<f32> {
    let text = text.trim();
    let end = text.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'))).unwrap_or(text.len());
    // The `e` of `em` is no exponent.
    let digits = text[..end].trim_end_matches(['e', 'E']);
    let number: f32 = digits.parse().ok()?;
    Some(match text[digits.len()..].trim() {
        "%" => number / 100.0 * whole,
        "pt" => number * 4.0 / 3.0,
        "pc" => number * 16.0,
        "mm" => number * 96.0 / 25.4,
        "cm" => number * 96.0 / 2.54,
        "in" => number * 96.0,
        "em" | "rem" => number * font,
        "ex" => number * font / 2.0,
        _ => number,
    })
}

fn numbers(text: &str) -> Vec<f32> {
    let mut out = Vec::new();
    let mut now = String::new();
    let mut finish = |now: &mut String| {
        if let Ok(number) = now.parse() {
            out.push(number);
        }
        now.clear();
    };
    for c in text.chars() {
        match c {
            // A sign or a second point begins another number.
            '-' | '+' if !now.is_empty() && !now.ends_with(['e', 'E']) => {
                finish(&mut now);
                now.push(c);
            }
            '.' if now.contains('.') => {
                finish(&mut now);
                now.push(c);
            }
            '0'..='9' | '.' | '-' | '+' => now.push(c),
            'e' | 'E' if !now.is_empty() => now.push(c),
            _ => finish(&mut now),
        }
    }
    finish(&mut now);
    out
}

// Zeno has functions for these, but they mix up rows and columns as soon as anything turns.

/// One transform and then another as a single one.
fn after(first: &Transform, next: &Transform) -> Transform {
    let to = |x: f32, y: f32| (x * next.xx + y * next.yx, x * next.xy + y * next.yy);
    let ((xx, xy), (yx, yy), (x, y)) = (to(first.xx, first.xy), to(first.yx, first.yy), to(first.x, first.y));
    Transform::new(xx, xy, yx, yy, x + next.x, y + next.y)
}

/// The transform that takes another one back.
fn back(t: &Transform) -> Option<Transform> {
    let whole = t.determinant();
    if !whole.is_finite() || whole == 0.0 {
        return None;
    }
    let (xx, xy, yx, yy) = (t.yy / whole, -t.xy / whole, -t.yx / whole, t.xx / whole);
    Some(Transform::new(xx, xy, yx, yy, -(t.x * xx + t.y * yx), -(t.x * xy + t.y * yy)))
}

fn around(x: f32, y: f32, degrees: f32) -> Transform {
    let turned = after(&Transform::translation(-x, -y), &Transform::rotation(Angle::from_degrees(degrees)));
    after(&turned, &Transform::translation(x, y))
}

/// Reads `translate(1 2) rotate(45)`: what stands last is applied first.
fn transform(text: &str) -> Transform {
    let mut out = Transform::IDENTITY;
    for part in text.split(')') {
        let Some((name, inside)) = part.split_once('(') else { continue };
        let n = numbers(inside);
        let at = |i: usize| n.get(i).copied();
        let next = match name.trim().trim_start_matches(',').trim() {
            "translate" => Transform::translation(at(0).unwrap_or(0.0), at(1).unwrap_or(0.0)),
            "scale" => Transform::scale(at(0).unwrap_or(1.0), at(1).or(at(0)).unwrap_or(1.0)),
            "rotate" => around(at(1).unwrap_or(0.0), at(2).unwrap_or(0.0), at(0).unwrap_or(0.0)),
            "skewX" => Transform::new(1.0, 0.0, at(0).unwrap_or(0.0).to_radians().tan(), 1.0, 0.0, 0.0),
            "skewY" => Transform::new(1.0, at(0).unwrap_or(0.0).to_radians().tan(), 0.0, 1.0, 0.0, 0.0),
            "matrix" if n.len() >= 6 => Transform::new(n[0], n[1], n[2], n[3], n[4], n[5]),
            _ => continue,
        };
        out = after(&next, &out);
    }
    out
}

/// The transform that fits a view box into a place, in the middle and in its proportions.
fn fit(view: [f32; 4], place: [f32; 4], how: &str) -> Transform {
    let (sx, sy) = (place[2] / view[2], place[3] / view[3]);
    if how.trim() == "none" {
        return Transform::new(sx, 0.0, 0.0, sy, place[0] - view[0] * sx, place[1] - view[1] * sy);
    }
    let scale = if how.contains("slice") { sx.max(sy) } else { sx.min(sy) };
    let share = |axis: char| if how.contains(&format!("{axis}Min")) { 0.0 } else if how.contains(&format!("{axis}Max")) { 1.0 } else { 0.5 };
    let (x, y) = ((place[2] - view[2] * scale) * share('x'), (place[3] - view[3] * scale) * share('Y'));
    Transform::new(scale, 0.0, 0.0, scale, place[0] + x - view[0] * scale, place[1] + y - view[1] * scale)
}

// What things look like.

type Rgba = [f32; 4];

fn color(text: &str, current: Rgba) -> Option<Rgba> {
    if text.eq_ignore_ascii_case("currentcolor") {
        return Some(current);
    }
    crate::editor::inline::css_color(text).map(|c| c.map(|v| f32::from(v) / 255.0))
}

#[derive(Clone, PartialEq)]
enum Paint {
    None,
    Plain(Rgba),
    /// A gradient by its id, and what is taken where there is none.
    Server(Rc<str>, Option<Rgba>),
}

impl Paint {
    fn read(text: &str, current: Rgba) -> Option<Paint> {
        let text = text.trim();
        if let Some(rest) = text.strip_prefix("url(") {
            let (id, after) = rest.split_once(')')?;
            let id = id.trim_matches(['"', '\'', ' ']).trim_start_matches('#');
            return Some(Paint::Server(id.into(), color(after.trim(), current)));
        }
        match text {
            "none" | "transparent" => Some(Paint::None),
            _ => color(text, current).map(Paint::Plain),
        }
    }
}

/// What an element passes on to those in it.
#[derive(Clone)]
struct Look {
    fill: Paint,
    fill_opacity: f32,
    even_odd: bool,
    clip_even_odd: bool,
    stroke: Paint,
    stroke_opacity: f32,
    stroke_width: f32,
    cap: Cap,
    join: Join,
    miter: f32,
    dashes: Vec<f32>,
    dash_offset: f32,
    current: Rgba,
    visible: bool,
    size: f32,
    families: Rc<str>,
    weight: u16,
    italic: bool,
    anchor: f32,
    spacing: f32,
}

impl Default for Look {
    fn default() -> Look {
        Look {
            fill: Paint::Plain([0.0, 0.0, 0.0, 1.0]),
            fill_opacity: 1.0,
            even_odd: false,
            clip_even_odd: false,
            stroke: Paint::None,
            stroke_opacity: 1.0,
            stroke_width: 1.0,
            cap: Cap::Butt,
            join: Join::Miter,
            miter: 4.0,
            dashes: Vec::new(),
            dash_offset: 0.0,
            current: [0.0, 0.0, 0.0, 1.0],
            visible: true,
            size: 16.0,
            families: "sans-serif".into(),
            weight: 400,
            italic: false,
            anchor: 0.0,
            spacing: 0.0,
        }
    }
}

fn share(text: &str) -> Option<f32> {
    length(text, 1.0, 1.0).map(|n| n.clamp(0.0, 1.0))
}

impl Look {
    fn take(&mut self, name: &str, value: &str) {
        let value = value.trim();
        if value == "inherit" {
            return;
        }
        let size = self.size;
        let number = |into: &mut f32| *into = length(value, 1.0, size).unwrap_or(*into);
        match name {
            "color" => self.current = color(value, self.current).unwrap_or(self.current),
            "fill" => self.fill = Paint::read(value, self.current).unwrap_or(self.fill.clone()),
            "stroke" => self.stroke = Paint::read(value, self.current).unwrap_or(self.stroke.clone()),
            "fill-opacity" => self.fill_opacity = share(value).unwrap_or(self.fill_opacity),
            "stroke-opacity" => self.stroke_opacity = share(value).unwrap_or(self.stroke_opacity),
            "fill-rule" => self.even_odd = value == "evenodd",
            "clip-rule" => self.clip_even_odd = value == "evenodd",
            "stroke-width" => number(&mut self.stroke_width),
            "stroke-miterlimit" => number(&mut self.miter),
            "stroke-dashoffset" => number(&mut self.dash_offset),
            "stroke-dasharray" => self.dashes = if value == "none" { Vec::new() } else { numbers(value) },
            "stroke-linecap" => self.cap = match value { "round" => Cap::Round, "square" => Cap::Square, _ => Cap::Butt },
            "stroke-linejoin" => self.join = match value { "round" => Join::Round, "bevel" => Join::Bevel, _ => Join::Miter },
            "visibility" => self.visible = value == "visible",
            "font-size" => number(&mut self.size),
            "font-family" => self.families = value.into(),
            "font-style" => self.italic = matches!(value, "italic" | "oblique"),
            "font-weight" => self.weight = match value { "bold" | "bolder" => 700, "normal" => 400, "lighter" => 300, n => n.parse().unwrap_or(self.weight) },
            "text-anchor" => self.anchor = match value { "middle" => 0.5, "end" => 1.0, _ => 0.0 },
            "letter-spacing" => self.spacing = length(value, 1.0, size).unwrap_or(0.0),
            _ => {}
        }
    }
}

/// How a style sheet, the element's own style and its attributes say it looks, the last word last.
struct Said<'a>(Vec<(&'a str, &'a str)>);

impl<'a> Said<'a> {
    fn get(&self, name: &str) -> Option<&'a str> {
        self.0.iter().rev().find(|(n, _)| *n == name).map(|(_, v)| *v)
    }
}

// Drawing.

/// A picture in the making: premultiplied colors.
struct Layer {
    width: usize,
    height: usize,
    data: Vec<[u8; 4]>,
}

impl Layer {
    fn new(width: usize, height: usize) -> Layer {
        Layer { width, height, data: vec![[0; 4]; width * height] }
    }

    fn blend(&mut self, at: usize, [r, g, b, a]: Rgba) {
        let under = &mut self.data[at];
        let over = [r * a, g * a, b * a, a];
        for (into, over) in under.iter_mut().zip(over) {
            *into = (over * 255.0 + f32::from(*into) * (1.0 - a) + 0.5).min(255.0) as u8;
        }
    }

    /// Lays another picture of the same size over this one.
    fn put(&mut self, other: &Layer, opacity: f32, clip: Option<&[u8]>) {
        for (at, over) in other.data.iter().enumerate().filter(|(_, o)| o[3] > 0) {
            let part = opacity * clip.map_or(1.0, |c| f32::from(c[at]) / 255.0);
            let left = 1.0 - f32::from(over[3]) / 255.0 * part;
            for (into, over) in self.data[at].iter_mut().zip(over) {
                *into = (f32::from(*over) * part + f32::from(*into) * left + 0.5).min(255.0) as u8;
            }
        }
    }
}

/// How pixels are filled: with one color, or by where they are.
enum Source {
    Plain(Rgba),
    Gradient { ramp: Vec<Rgba>, back: Transform, circle: Option<[f32; 3]>, spread: u8, opacity: f32 },
}

impl Source {
    fn at(&self, x: f32, y: f32) -> Rgba {
        match self {
            Source::Plain(color) => *color,
            Source::Gradient { ramp, back, circle, spread, opacity } => {
                let p = back.transform_point(Point::new(x, y));
                let t = match circle {
                    // Along the line from (0, 0) to (1, 0).
                    None => p.x,
                    // How far out, as seen from the focus `(fx, fy)` of a circle around the origin.
                    Some([fx, fy, r]) => {
                        let (dx, dy) = (p.x - fx, p.y - fy);
                        let (a, b, c) = (dx * dx + dy * dy, fx * dx + fy * dy, fx * fx + fy * fy - r * r);
                        if a <= f32::EPSILON { 0.0 } else { a / ((b * b - a * c).max(0.0).sqrt() - b).max(f32::EPSILON) }
                    }
                };
                let t = match spread {
                    1 => 1.0 - ((t.rem_euclid(2.0)) - 1.0).abs(),
                    2 => t.rem_euclid(1.0),
                    _ => t.clamp(0.0, 1.0),
                };
                let [r, g, b, a] = ramp[(t * (ramp.len() - 1) as f32 + 0.5) as usize];
                [r, g, b, a * opacity]
            }
        }
    }
}

struct Pen<'a> {
    svg: &'a Svg,
    ids: HashMap<&'a str, &'a Node>,
    width: usize,
    height: usize,
}

impl Svg {
    pub fn parse(bytes: &[u8]) -> Option<Svg> {
        let text = std::str::from_utf8(bytes).ok()?;
        let root = read(text)?;
        let mut sheet = Vec::new();
        root.each(&mut |node| {
            if node.name == "style" {
                node.children.iter().for_each(|c| rules(&c.text, &mut sheet));
            }
        });
        sheet.sort_by_key(|r| r.weight);
        Some(Svg { root, rules: sheet })
    }

    fn view(&self) -> Option<[f32; 4]> {
        <[f32; 4]>::try_from(numbers(self.root.get("viewBox")?)).ok().filter(|v| v[2] > 0.0 && v[3] > 0.0)
    }

    /// How large it wants to be.
    pub fn size(&self) -> (f32, f32) {
        let own = |name: &str| self.root.get(name).filter(|v| !v.contains('%')).and_then(|v| length(v, 1.0, 16.0)).filter(|n| *n > 0.0);
        let view = self.view().map_or((300.0, 150.0), |v| (v[2], v[3]));
        match (own("width"), own("height")) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, w * view.1 / view.0),
            (None, Some(h)) => (h * view.0 / view.1, h),
            _ => view,
        }
    }

    /// Draws it so many pixels wide and high.
    pub fn draw(&self, width: u32, height: u32) -> Bitmap {
        let (width, height) = (width.clamp(1, 4096) as usize, height.clamp(1, 4096) as usize);
        let mut ids = HashMap::new();
        self.root.each(&mut |node| {
            if let Some(id) = node.get("id") {
                ids.entry(id).or_insert(node);
            }
        });
        let mut pen = Pen { svg: self, ids, width, height };
        let size = self.size();
        let view = self.view().unwrap_or([0.0, 0.0, size.0, size.1]);
        let how = self.root.get("preserveAspectRatio").unwrap_or("");
        let to = fit(view, [0.0, 0.0, width as f32, height as f32], how);
        let mut layer = Layer::new(width, height);
        let look = pen.look(&self.root, &Look::default());
        pen.children(&self.root, &look, to, None, &mut layer, 0);
        let mut rgba = Vec::with_capacity(width * height * 4);
        for [r, g, b, a] in layer.data {
            // Back to colors that do not have their opacity in them.
            let plain = |c: u8| if a == 0 { 0 } else { ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8 };
            rgba.extend([plain(r), plain(g), plain(b), a]);
        }
        Bitmap { width: width as u32, height: height as u32, rgba }
    }
}

const SHOWN: &[&str] = &[
    "color", "font-size", "fill", "stroke", "fill-opacity", "stroke-opacity", "fill-rule", "clip-rule", "stroke-width", "stroke-miterlimit", "stroke-dashoffset", "stroke-dasharray", "stroke-linecap",
    "stroke-linejoin", "visibility", "font-family", "font-style", "font-weight", "text-anchor", "letter-spacing", "opacity", "display", "clip-path", "mask", "stop-color", "stop-opacity", "transform",
];

impl<'a> Pen<'a> {
    fn said(&self, node: &'a Node) -> Said<'a> {
        let mut out: Vec<(&str, &str)> = node.attributes.iter().filter(|(n, _)| SHOWN.contains(&n.as_str())).map(|(n, v)| (n.as_str(), v.as_str())).collect();
        if !self.svg.rules.is_empty() {
            let classes: Vec<&str> = node.get("class").unwrap_or("").split_whitespace().collect();
            let id = node.get("id").unwrap_or("");
            for rule in &self.svg.rules {
                let fits = (rule.element.is_empty() || rule.element == node.name) && (rule.id.is_empty() || rule.id == id) && rule.classes.iter().all(|c| classes.contains(&c.as_str()));
                if fits {
                    out.extend(rule.says.iter().map(|(n, v)| (n.as_str(), v.as_str())));
                }
            }
        }
        if let Some(own) = node.get("style") {
            out.extend(own.split(';').filter_map(|d| d.split_once(':')).map(|(n, v)| (n.trim(), v.trim())));
        }
        Said(out)
    }

    fn look(&self, node: &'a Node, from: &Look) -> Look {
        let said = self.said(node);
        let mut look = from.clone();
        // The color and the size of the font first, as others are given in terms of them.
        for name in SHOWN {
            if let Some(value) = said.get(name) {
                look.take(name, value);
            }
        }
        look
    }

    fn children(&mut self, node: &'a Node, look: &Look, to: Transform, clip: Option<&[u8]>, onto: &mut Layer, depth: usize) {
        for child in node.children.iter().filter(|c| !c.name.is_empty()) {
            self.node(child, look, to, clip, onto, depth + 1);
        }
    }

    fn node(&mut self, node: &'a Node, from: &Look, to: Transform, clip: Option<&[u8]>, onto: &mut Layer, depth: usize) {
        if depth > DEEPEST || matches!(node.name.as_str(), "defs" | "symbol" | "clipPath" | "mask" | "linearGradient" | "radialGradient" | "pattern" | "marker" | "filter" | "style" | "title" | "desc" | "metadata" | "script") {
            return;
        }
        let said = self.said(node);
        if said.get("display") == Some("none") {
            return;
        }
        let look = self.look(node, from);
        let to = said.get("transform").map_or(to, |t| after(&transform(t), &to));
        // What lies over or behind the element cuts it.
        let named = |value: Option<&'a str>| value.and_then(|v| v.trim().strip_prefix("url(")).and_then(|v| v.split(')').next()).map(|v| v.trim_matches(['"', '\'', ' ']).trim_start_matches('#'));
        let mut cut: Option<Vec<u8>> = None;
        if let Some(shape) = named(said.get("clip-path")).and_then(|id| self.ids.get(id).copied()).filter(|n| n.name == "clipPath") {
            cut = Some(self.clip(shape, node, to, clip, depth));
        }
        if let Some(mask) = named(said.get("mask")).and_then(|id| self.ids.get(id).copied()).filter(|n| n.name == "mask") {
            cut = Some(self.mask(mask, node, to, cut.as_deref().or(clip), depth));
        }
        let clip = cut.as_deref().or(clip);
        let opacity = said.get("opacity").and_then(share).unwrap_or(1.0);
        if opacity <= 0.0 {
            return;
        }
        if opacity < 1.0 {
            // As a whole, so that what overlaps in it does not show through.
            let mut own = Layer::new(self.width, self.height);
            self.element(node, &look, to, None, &mut own, depth);
            return onto.put(&own, opacity, clip);
        }
        self.element(node, &look, to, clip, onto, depth);
    }

    fn element(&mut self, node: &'a Node, look: &Look, to: Transform, clip: Option<&[u8]>, onto: &mut Layer, depth: usize) {
        match node.name.as_str() {
            "g" | "a" | "switch" => self.children(node, look, to, clip, onto, depth),
            "svg" => {
                let to = self.placed(node, node, to);
                self.children(node, look, to, clip, onto, depth);
            }
            "use" => {
                let Some(target) = node.target().and_then(|id| self.ids.get(id).copied()) else { return };
                let moved = after(&Transform::translation(node.number("x").unwrap_or(0.0), node.number("y").unwrap_or(0.0)), &to);
                if target.name == "symbol" {
                    let look = self.look(target, look);
                    let inside = self.placed(node, target, to);
                    self.children(target, &look, inside, clip, onto, depth);
                } else {
                    self.node(target, look, moved, clip, onto, depth + 1);
                }
            }
            "text" => self.text(node, look, to, clip, onto),
            _ => {
                let Some(shape) = outline(node) else { return };
                self.shape(&shape, look, to, clip, onto);
            }
        }
    }

    /// Where the inside of a picture in the picture goes: `view` has the view box, `node` the place.
    fn placed(&self, node: &Node, view: &Node, to: Transform) -> Transform {
        let (x, y) = (node.number("x").unwrap_or(0.0), node.number("y").unwrap_or(0.0));
        match view.get("viewBox").and_then(|v| <[f32; 4]>::try_from(numbers(v)).ok()).filter(|v| v[2] > 0.0 && v[3] > 0.0) {
            Some(view_box) => {
                // Without a size it takes all the room there is.
                let (width, height) = self.svg.view().map_or(self.svg.size(), |v| (v[2], v[3]));
                let own = |name: &str, whole: f32| node.get(name).and_then(|v| length(v, whole, 16.0)).unwrap_or(whole);
                let place = [x, y, own("width", width), own("height", height)];
                after(&fit(view_box, place, view.get("preserveAspectRatio").unwrap_or("")), &to)
            }
            None => after(&Transform::translation(x, y), &to),
        }
    }

    /// What of the picture the shapes of a clip leave.
    fn clip(&mut self, clip: &'a Node, of: &'a Node, to: Transform, above: Option<&[u8]>, depth: usize) -> Vec<u8> {
        let to = self.units(clip.get("clipPathUnits") == Some("objectBoundingBox"), of, clip.get("transform"), to);
        let mut own = Layer::new(self.width, self.height);
        for child in clip.children.iter().filter(|c| !c.name.is_empty()) {
            let mut look = self.look(child, &Look::default());
            // Only the shape counts, whatever color it has.
            (look.fill, look.stroke, look.fill_opacity) = (Paint::Plain([1.0; 4]), Paint::None, 1.0);
            look.even_odd = look.clip_even_odd;
            let to = child.get("transform").map_or(to, |t| after(&transform(t), &to));
            if depth < DEEPEST {
                self.element(child, &look, to, None, &mut own, depth + 1);
            }
        }
        own.data.iter().enumerate().map(|(at, p)| above.map_or(p[3], |a| (u16::from(a[at]) * u16::from(p[3]) / 255) as u8)).collect()
    }

    /// What of the picture a mask leaves: the brighter it is, the more.
    fn mask(&mut self, mask: &'a Node, of: &'a Node, to: Transform, above: Option<&[u8]>, depth: usize) -> Vec<u8> {
        let to = self.units(mask.get("maskContentUnits") == Some("objectBoundingBox"), of, None, to);
        let mut own = Layer::new(self.width, self.height);
        let look = self.look(mask, &Look::default());
        if depth < DEEPEST {
            self.children(mask, &look, to, None, &mut own, depth + 1);
        }
        let alpha = self.said(mask).get("mask-type") == Some("alpha");
        own.data
            .iter()
            .enumerate()
            .map(|(at, [r, g, b, a])| {
                let light = if alpha { f32::from(*a) } else { 0.2126 * f32::from(*r) + 0.7152 * f32::from(*g) + 0.0722 * f32::from(*b) };
                (light * above.map_or(1.0, |m| f32::from(m[at]) / 255.0)) as u8
            })
            .collect()
    }

    fn units(&self, of_box: bool, node: &Node, own: Option<&str>, to: Transform) -> Transform {
        let to = own.map_or(to, |t| after(&transform(t), &to));
        match outline(node).filter(|_| of_box) {
            Some(shape) => {
                let b = zeno::bounds(&shape[..], Fill::NonZero, None);
                after(&Transform::new(b.width(), 0.0, 0.0, b.height(), b.min.x, b.min.y), &to)
            }
            None => to,
        }
    }

    fn shape(&self, shape: &[Command], look: &Look, to: Transform, clip: Option<&[u8]>, onto: &mut Layer) {
        if !look.visible {
            return;
        }
        if let Some(source) = self.source(&look.fill, look.fill_opacity, shape, to) {
            self.cover(shape, (if look.even_odd { Fill::EvenOdd } else { Fill::NonZero }).into(), Some(to), &source, clip, onto);
        }
        let Some(source) = self.source(&look.stroke, look.stroke_opacity, shape, to).filter(|_| look.stroke_width > 0.0) else { return };
        // Curves are made of as many lines as the result needs, so the path is brought to its size
        // before it gets a stroke, unless that would bend the pen.
        let even = (to.xx * to.yx + to.xy * to.yy).abs() < 1e-3 && ((to.xx * to.xx + to.xy * to.xy) - (to.yx * to.yx + to.yy * to.yy)).abs() < 1e-3 * (1.0 + to.xx * to.xx);
        let scale = if even { to.xx.hypot(to.xy) } else { 1.0 };
        let ready: Vec<Command>;
        let (path, after) = if even {
            ready = shape.iter().map(|c| c.transform(&to)).collect();
            (&ready[..], None)
        } else {
            (shape, Some(to))
        };
        let dashes: Vec<f32> = look.dashes.iter().map(|d| d * scale).collect();
        let mut stroke = Stroke::new(look.stroke_width * scale);
        stroke.cap(look.cap).join(look.join).miter_limit(look.miter);
        if dashes.iter().sum::<f32>() > 0.01 {
            stroke.dash(&dashes, look.dash_offset * scale);
        }
        self.cover(path, stroke.into(), after, &source, clip, onto);
    }

    fn cover(&self, path: &[Command], style: Style<'_>, to: Option<Transform>, source: &Source, clip: Option<&[u8]>, onto: &mut Layer) {
        let b = zeno::bounds(path, style, to);
        let (x, y) = (b.min.x.floor().max(0.0), b.min.y.floor().max(0.0));
        let (right, bottom) = (b.max.x.ceil().min(onto.width as f32), b.max.y.ceil().min(onto.height as f32));
        let far = [b.min.x, b.min.y, b.max.x, b.max.y].iter().any(|v| v.abs() > FARTHEST);
        if far || !(right > x && bottom > y) {
            return;
        }
        let (w, h) = ((right - x) as usize, (bottom - y) as usize);
        let mut covered = vec![0u8; w * h];
        Mask::new(path).style(style).transform(to).offset((-x, -y)).size(w as u32, h as u32).render_into(&mut covered, None);
        for (at, part) in covered.into_iter().enumerate().filter(|(_, part)| *part > 0) {
            let (px, py) = (x as usize + at % w, y as usize + at / w);
            let place = py * onto.width + px;
            let part = f32::from(part) / 255.0 * clip.map_or(1.0, |c| f32::from(c[place]) / 255.0);
            let [r, g, b, a] = source.at(px as f32 + 0.5, py as f32 + 0.5);
            onto.blend(place, [r, g, b, a * part]);
        }
    }

    fn source(&self, paint: &Paint, opacity: f32, shape: &[Command], to: Transform) -> Option<Source> {
        match paint {
            Paint::None => None,
            Paint::Plain([r, g, b, a]) => Some(Source::Plain([*r, *g, *b, a * opacity])).filter(|_| opacity > 0.0),
            Paint::Server(id, instead) => {
                let made = self.ids.get(&**id).copied().and_then(|n| self.gradient(n, opacity, shape, to));
                made.or_else(|| instead.map(|[r, g, b, a]| Source::Plain([r, g, b, a * opacity])))
            }
        }
    }

    fn gradient(&self, node: &'a Node, opacity: f32, shape: &[Command], to: Transform) -> Option<Source> {
        if !matches!(node.name.as_str(), "linearGradient" | "radialGradient") {
            return None;
        }
        // What one does not say another may, that it refers to.
        let mut chain = vec![node];
        while let Some(next) = chain.last().and_then(|n| n.target()).and_then(|id| self.ids.get(id).copied()).filter(|_| chain.len() < 8) {
            chain.push(next);
        }
        let get = |name: &str| chain.iter().find_map(|n| n.get(name));
        let user = get("gradientUnits") == Some("userSpaceOnUse");
        let (width, height) = self.svg.view().map_or(self.svg.size(), |v| (v[2], v[3]));
        let at = |name: &str, whole: f32, missing: &str| length(get(name).unwrap_or(missing), if user { whole } else { 1.0 }, 16.0).unwrap_or(0.0);
        let stops: Vec<(f32, Rgba)> = chain
            .iter()
            .find(|n| n.children.iter().any(|c| c.name == "stop"))?
            .children
            .iter()
            .filter(|c| c.name == "stop")
            .map(|stop| {
                let said = self.said(stop);
                let [r, g, b, a] = said.get("stop-color").and_then(|c| color(c, [0.0, 0.0, 0.0, 1.0])).unwrap_or([0.0, 0.0, 0.0, 1.0]);
                (stop.get("offset").and_then(share).unwrap_or(0.0), [r, g, b, a * said.get("stop-opacity").and_then(share).unwrap_or(1.0)])
            })
            .collect();
        let mut space = get("gradientTransform").map_or(Transform::IDENTITY, transform);
        if !user {
            let b = zeno::bounds(shape, Fill::NonZero, None);
            space = after(&space, &Transform::new(b.width().max(1e-6), 0.0, 0.0, b.height().max(1e-6), b.min.x, b.min.y));
        }
        let space = after(&space, &to);
        let circle = node.name == "radialGradient";
        let (inner, focus) = if circle {
            let (cx, cy, r) = (at("cx", width, "50%"), at("cy", height, "50%"), at("r", width.hypot(height) / std::f32::consts::SQRT_2, "50%"));
            if r <= 0.0 {
                return stops.last().map(|(_, [r, g, b, a])| Source::Plain([*r, *g, *b, a * opacity]));
            }
            let (fx, fy) = (get("fx").map_or(cx, |_| at("fx", width, "50%")), get("fy").map_or(cy, |_| at("fy", height, "50%")));
            // The focus stays inside, or the colors would have no place.
            let (fx, fy) = ((fx - cx) / r, (fy - cy) / r);
            let far = fx.hypot(fy).max(1e-6);
            let near = if far > 0.99 { 0.99 / far } else { 1.0 };
            (Transform::new(r, 0.0, 0.0, r, cx, cy), Some([fx * near, fy * near, 1.0]))
        } else {
            let (x1, y1, x2, y2) = (at("x1", width, "0%"), at("y1", height, "0%"), at("x2", width, "100%"), at("y2", height, "0%"));
            let (dx, dy) = (x2 - x1, y2 - y1);
            if dx == 0.0 && dy == 0.0 {
                return stops.last().map(|(_, [r, g, b, a])| Source::Plain([*r, *g, *b, a * opacity]));
            }
            (Transform::new(dx, dy, -dy, dx, x1, y1), None)
        };
        let spread = match get("spreadMethod") {
            Some("reflect") => 1,
            Some("repeat") => 2,
            _ => 0,
        };
        Some(Source::Gradient { ramp: ramp(&stops), back: back(&after(&inner, &space))?, circle: focus, spread, opacity })
    }

    // Text.

    fn text(&self, node: &'a Node, look: &Look, to: Transform, clip: Option<&[u8]>, onto: &mut Layer) {
        let mut line = Line { x: 0.0, y: 0.0, glyphs: Vec::new(), begun: 0, blank: true };
        self.run(node, look, &mut line);
        line.finish(look.anchor);
        for (shape, x, y, size, look) in line.glyphs {
            let place = Transform::new(size, 0.0, 0.0, size, x, y);
            let outline: Vec<Command> = shape.iter().map(|c| c.transform(&place)).collect();
            self.shape(&outline, &look, to, clip, onto);
        }
    }

    fn run(&self, node: &'a Node, look: &Look, line: &mut Line) {
        let place = |name: &str| node.get(name).and_then(|v| v.split([' ', ',']).next()).and_then(|v| length(v, 1.0, look.size));
        if place("x").is_some() || place("y").is_some() {
            line.finish(look.anchor);
            line.x = place("x").unwrap_or(line.x);
            line.y = place("y").unwrap_or(line.y);
        }
        line.x += place("dx").unwrap_or(0.0);
        line.y += place("dy").unwrap_or(0.0);
        let (from, start) = (line.glyphs.len(), line.x);
        for child in &node.children {
            if child.name.is_empty() {
                self.letters(&child.text, look, line);
            } else if matches!(child.name.as_str(), "tspan" | "a" | "textPath") {
                self.run(child, &self.look(child, look), line);
            }
        }
        // Text that is told how long to be is spread out, or drawn together.
        let count = line.glyphs.len() - from;
        if let Some(wanted) = node.number("textLength").filter(|_| count > 1) {
            let more = (wanted - (line.x - start)) / (count - 1) as f32;
            for (at, glyph) in line.glyphs[from..].iter_mut().enumerate() {
                glyph.1 += more * at as f32;
            }
            line.x = start + wanted;
        }
    }

    fn letters(&self, text: &str, look: &Look, line: &mut Line) {
        static FONTS: OnceLock<OutlineFonts> = OnceLock::new();
        let fonts = FONTS.get_or_init(OutlineFonts::new);
        let mut families: Vec<FontSpec> = Vec::new();
        for name in look.families.split(',').map(|f| f.trim().trim_matches(['"', '\''])) {
            families.push(match name {
                "monospace" | "ui-monospace" => FontSpec::Generic(GenericFamily::Monospace),
                "serif" => FontSpec::Generic(GenericFamily::Serif),
                "sans-serif" | "system-ui" | "ui-sans-serif" | "" => FontSpec::Generic(GenericFamily::SansSerif),
                _ if !super::families::installed(name) => continue,
                _ => FontSpec::Name(name.to_string()),
            });
        }
        families.push(FontSpec::Generic(GenericFamily::SansSerif));
        families.push(FontSpec::Bytes(crate::assets::JETBRAINS_MONO));
        let mut font = OutlineFont::new(&families).weight(FontWeight(look.weight));
        if look.italic {
            font = font.italic();
        }
        for c in text.chars() {
            // Space at the beginning and between words counts once.
            if c.is_whitespace() {
                if line.blank {
                    continue;
                }
                line.blank = true;
            } else {
                line.blank = false;
            }
            let Some(glyph) = fonts.glyph(font, if c.is_whitespace() { ' ' } else { c }) else { continue };
            line.glyphs.push((glyph.outline, line.x, line.y, look.size, look.clone()));
            line.x += glyph.advance * look.size + look.spacing;
        }
    }
}

/// Text being set, letter by letter.
struct Line {
    x: f32,
    y: f32,
    /// Outline, place, size and look of each letter.
    glyphs: Vec<(std::sync::Arc<[Command]>, f32, f32, f32, Look)>,
    /// The first letter of the stretch that is aligned as one.
    begun: usize,
    blank: bool,
}

impl Line {
    /// Moves the stretch to the left by the share of its width that alignment asks for.
    fn finish(&mut self, anchor: f32) {
        if let Some(first) = self.glyphs.get(self.begun) {
            let shift = (self.x - first.1) * anchor;
            self.glyphs[self.begun..].iter_mut().for_each(|g| g.1 -= shift);
        }
        self.begun = self.glyphs.len();
    }
}

/// The colors along a gradient, at even steps.
fn ramp(stops: &[(f32, Rgba)]) -> Vec<Rgba> {
    (0..=255)
        .map(|step| {
            let t = step as f32 / 255.0;
            let after = stops.iter().position(|(at, _)| *at > t);
            match after {
                Some(0) => stops[0].1,
                None => stops.last().map_or([0.0; 4], |s| s.1),
                Some(next) => {
                    let ((from, a), (to, b)) = (stops[next - 1], stops[next]);
                    let part = (t - from) / (to - from).max(1e-6);
                    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * part)
                }
            }
        })
        .collect()
}

/// Reads the numbers of a path one after the other; they need nothing between them.
struct Digits<'a> {
    rest: &'a [u8],
}

impl Digits<'_> {
    fn skip(&mut self) {
        while let [b' ' | b',' | b'\t' | b'\n' | b'\r', rest @ ..] = self.rest {
            self.rest = rest;
        }
    }

    fn number(&mut self) -> Option<f32> {
        self.skip();
        let digits = |from: usize| self.rest[from..].iter().take_while(|b| b.is_ascii_digit()).count();
        let mut end = usize::from(matches!(self.rest.first(), Some(b'-' | b'+')));
        end += digits(end);
        if self.rest.get(end) == Some(&b'.') {
            end += 1;
            end += digits(end);
        }
        if matches!(self.rest.get(end), Some(b'e' | b'E')) {
            let sign = usize::from(matches!(self.rest.get(end + 1), Some(b'-' | b'+')));
            let count = digits((end + 1 + sign).min(self.rest.len()));
            if count > 0 {
                end += 1 + sign + count;
            }
        }
        let number: f32 = std::str::from_utf8(&self.rest[..end]).ok()?.parse().ok()?;
        self.rest = &self.rest[end..];
        // Beyond this the rasterizer has no room to count.
        (number.abs() < FARTHEST).then_some(number)
    }

    fn point(&mut self, from: Point) -> Option<Point> {
        Some(Point::new(from.x + self.number()?, from.y + self.number()?))
    }

    /// One digit that says yes or no, with nothing needed after it.
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let on = match self.rest.first()? {
            b'0' => false,
            b'1' => true,
            _ => return None,
        };
        self.rest = &self.rest[1..];
        Some(on)
    }
}

/// Reads the data of a path, up to the first thing in it that makes no sense, as browsers do.
fn path(text: &str) -> Vec<Command> {
    let mut out = Vec::new();
    let mut from = Digits { rest: text.as_bytes() };
    let (mut at, mut begun) = (Point::ZERO, Point::ZERO);
    // The control point the next smooth curve mirrors, and whether it is one of a cubic curve.
    let mut control: Option<(Point, bool)> = None;
    let mut verb = 0u8;
    loop {
        from.skip();
        let Some(&next) = from.rest.first() else { return out };
        if next.is_ascii_alphabetic() {
            from.rest = &from.rest[1..];
            verb = next;
        } else if matches!(verb, 0 | b'Z' | b'z') {
            return out;
        }
        let base = if verb.is_ascii_lowercase() { at } else { Point::ZERO };
        let mirrored = |cubic: bool| control.filter(|(_, c)| *c == cubic).map_or(at, |(c, _)| Point::new(2.0 * at.x - c.x, 2.0 * at.y - c.y));
        let mut step = || -> Option<(Point, Option<(Point, bool)>)> {
            Some(match verb.to_ascii_uppercase() {
                b'M' => {
                    let to = from.point(base)?;
                    out.push(Command::MoveTo(to));
                    begun = to;
                    // More points after the first are lines.
                    verb = if verb == b'm' { b'l' } else { b'L' };
                    (to, None)
                }
                b'L' => {
                    let to = from.point(base)?;
                    out.push(Command::LineTo(to));
                    (to, None)
                }
                b'H' => {
                    let to = Point::new(base.x + from.number()?, at.y);
                    out.push(Command::LineTo(to));
                    (to, None)
                }
                b'V' => {
                    let to = Point::new(at.x, base.y + from.number()?);
                    out.push(Command::LineTo(to));
                    (to, None)
                }
                kind @ (b'C' | b'S') => {
                    let first = if kind == b'C' { from.point(base)? } else { mirrored(true) };
                    let (second, to) = (from.point(base)?, from.point(base)?);
                    out.push(Command::CurveTo(first, second, to));
                    (to, Some((second, true)))
                }
                kind @ (b'Q' | b'T') => {
                    let middle = if kind == b'Q' { from.point(base)? } else { mirrored(false) };
                    let to = from.point(base)?;
                    out.push(Command::QuadTo(middle, to));
                    (to, Some((middle, false)))
                }
                b'A' => {
                    let (rx, ry, turn) = (from.number()?, from.number()?, from.number()?);
                    let (large, sweep) = (from.flag()?, from.flag()?);
                    let to = from.point(base)?;
                    arc(at, (rx, ry), turn, large, sweep, to, &mut out);
                    (to, None)
                }
                b'Z' => {
                    out.push(Command::Close);
                    (begun, None)
                }
                _ => return None,
            })
        };
        let Some((to, next)) = step() else { return out };
        // What follows a closed shape without a move begins where that began.
        if !matches!(out.first(), None | Some(Command::MoveTo(_))) {
            return Vec::new();
        }
        (at, control) = (to, next);
    }
}

/// An arc of an ellipse as curves, none longer than a quarter of it.
fn arc(from: Point, radii: (f32, f32), turn: f32, large: bool, sweep: bool, to: Point, out: &mut Vec<Command>) {
    use std::f64::consts::{FRAC_PI_2, TAU};
    let (mut rx, mut ry) = (f64::from(radii.0.abs()), f64::from(radii.1.abs()));
    if from == to {
        return;
    }
    if rx == 0.0 || ry == 0.0 {
        return out.push(Command::LineTo(to));
    }
    let (sin, cos) = f64::from(turn).to_radians().sin_cos();
    let (hx, hy) = (f64::from(from.x - to.x) / 2.0, f64::from(from.y - to.y) / 2.0);
    let (x, y) = (cos * hx + sin * hy, cos * hy - sin * hx);
    // Radii that do not reach are made to.
    let reach = (x / rx).powi(2) + (y / ry).powi(2);
    if reach > 1.0 {
        rx *= reach.sqrt();
        ry *= reach.sqrt();
    }
    let across = (rx * y).powi(2) + (ry * x).powi(2);
    let off = (((rx * ry).powi(2) - across) / across).max(0.0).sqrt() * if large == sweep { -1.0 } else { 1.0 };
    let (mx, my) = (off * rx * y / ry, -off * ry * x / rx);
    let (cx, cy) = (cos * mx - sin * my + f64::from(from.x + to.x) / 2.0, sin * mx + cos * my + f64::from(from.y + to.y) / 2.0);
    let begin = ((y - my) / ry).atan2((x - mx) / rx);
    let mut angle = ((-y - my) / ry).atan2((-x - mx) / rx) - begin;
    if sweep && angle < 0.0 {
        angle += TAU;
    } else if !sweep && angle > 0.0 {
        angle -= TAU;
    }
    let count = (angle.abs() / FRAC_PI_2 - 1e-6).ceil().max(1.0);
    let step = angle / count;
    let bend = 4.0 / 3.0 * (step / 4.0).tan();
    let place = |u: f64, v: f64| Point::new((cx + cos * rx * u - sin * ry * v) as f32, (cy + sin * rx * u + cos * ry * v) as f32);
    for part in 0..count as usize {
        let (s1, c1) = (begin + step * part as f64).sin_cos();
        let (s2, c2) = (begin + step * (part + 1) as f64).sin_cos();
        let end = if part + 1 == count as usize { to } else { place(c2, s2) };
        out.push(Command::CurveTo(place(c1 - bend * s1, s1 + bend * c1), place(c2 + bend * s2, s2 - bend * c2), end));
    }
}

/// The outline of a shape. `None` for what is none.
fn outline(node: &Node) -> Option<Vec<Command>> {
    let n = |name: &str| node.number(name).unwrap_or(0.0);
    let mut out: Vec<Command> = Vec::new();
    match node.name.as_str() {
        "path" => out = path(node.get("d")?),
        "rect" => {
            let (w, h) = (n("width"), n("height"));
            if w <= 0.0 || h <= 0.0 {
                return None;
            }
            let (rx, ry) = (node.number("rx").or(node.number("ry")).unwrap_or(0.0), node.number("ry").or(node.number("rx")).unwrap_or(0.0));
            if rx > 0.0 && ry > 0.0 { out.add_round_rect((n("x"), n("y")), w, h, rx.min(w / 2.0), ry.min(h / 2.0)) } else { out.add_rect((n("x"), n("y")), w, h) };
        }
        "circle" => {
            out.add_circle((n("cx"), n("cy")), node.number("r").filter(|r| *r > 0.0)?);
        }
        "ellipse" => {
            out.add_ellipse((n("cx"), n("cy")), node.number("rx").filter(|r| *r > 0.0)?, node.number("ry").filter(|r| *r > 0.0)?);
        }
        "line" => {
            out.move_to((n("x1"), n("y1"))).line_to((n("x2"), n("y2")));
        }
        "polyline" | "polygon" => {
            let points = numbers(node.get("points")?);
            for (at, point) in points.chunks_exact(2).enumerate() {
                if at == 0 { out.move_to((point[0], point[1])) } else { out.line_to((point[0], point[1])) };
            }
            if node.name == "polygon" {
                out.close();
            }
        }
        _ => return None,
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(inside: &str, size: u32) -> Bitmap {
        Svg::parse(format!("<?xml version=\"1.0\"?><!-- x --><svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 10 10\">{inside}</svg>").as_bytes()).unwrap().draw(size, size)
    }

    fn pixel(picture: &Bitmap, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * picture.width + x) * 4) as usize;
        picture.rgba[at..at + 4].try_into().unwrap()
    }

    #[test]
    fn shapes_are_filled_and_stroked() {
        let p = draw(r##"<path d="M0 0h5v10H0z" fill="#f00"/><rect x="5" width="5" height="10" fill="none" stroke="blue" stroke-width="2"/>"##, 20);
        assert_eq!(pixel(&p, 4, 10), [255, 0, 0, 255]);
        assert_eq!(pixel(&p, 15, 10), [0, 0, 0, 0]);
        assert_eq!(pixel(&p, 19, 10), [0, 0, 255, 255]);
    }

    #[test]
    fn paths_are_read_as_browsers_read_them() {
        let end = |text: &str| path(text).last().map(|c| match c {
            Command::MoveTo(p) | Command::LineTo(p) | Command::QuadTo(_, p) | Command::CurveTo(_, _, p) => (p.x, p.y),
            Command::Close => (-1.0, -1.0),
        });
        // Nothing between numbers, flags without a space, commands that go on by themselves.
        assert_eq!(end("M1 1-2.5.5"), Some((-2.5, 0.5)));
        assert_eq!(end("m1 1a4 4 0 01.5.5 4 4 0 1 1-1 1h2"), Some((2.5, 2.5)));
        assert_eq!(end("M1 1l1 1zm2 0"), Some((3.0, 1.0)));
        // An arc without a radius is a line, one that goes nowhere is nothing, and the rest is read on.
        assert_eq!(path("M0 0A0 0 0 0 0 5 5a1 1 0 0 0 0 0V9").len(), 3);
        // What makes no sense ends it.
        assert_eq!(path("M0 0L5 5 6 x L7 7").len(), 2);
        assert!(path("L5 5").is_empty() && path("").is_empty());
        // Three quarters of a circle around (5, 5).
        let round = path("M5 1a4 4 0 1 1-4 4");
        let b = zeno::bounds(&round[..], Fill::NonZero, None);
        assert_eq!(round.len(), 4);
        assert!([(b.min.x, 1.0), (b.min.y, 1.0), (b.max.x, 9.0), (b.max.y, 9.0)].iter().all(|(a, b)| (a - b).abs() < 0.01));
    }

    #[test]
    fn transforms_are_put_together_and_taken_back() {
        let near = |t: &Transform, from: (f32, f32), to: (f32, f32)| {
            let p = t.transform_point(from.into());
            assert!((p.x - to.0).abs() < 1e-3 && (p.y - to.1).abs() < 1e-3, "{from:?} became {p:?} and not {to:?}");
        };
        near(&transform("rotate(90 5 5)"), (5.0, 0.0), (10.0, 5.0));
        near(&transform("translate(10) rotate(90)"), (1.0, 0.0), (10.0, 1.0));
        near(&transform("matrix(1 2 3 4 5 6), scale(2)"), (1.0, 1.0), (13.0, 18.0));
        let t = transform("translate(3 4) rotate(30) scale(2 3) skewX(10)");
        near(&after(&t, &back(&t).unwrap()), (7.0, -2.0), (7.0, -2.0));
        assert!(back(&transform("scale(0)")).is_none());
    }

    #[test]
    fn a_picture_in_the_picture_fills_it() {
        let p = draw(r##"<svg viewBox="0 0 2 2"><rect width="1" height="2" fill="red"/></svg>"##, 20);
        assert_eq!((pixel(&p, 9, 19), pixel(&p, 11, 19)[3]), ([255, 0, 0, 255], 0));
    }

    #[test]
    fn looks_are_passed_on_and_come_from_style_sheets() {
        let p = draw(r##"<style>.a{fill:#0f0} #b{fill:rgb(0, 0, 255)}</style><g fill="red" transform="translate(5 0)"><rect width="5" height="5"/><rect class="a" y="5" width="5" height="5"/></g><rect id="b" class="a" width="5" height="5" style="opacity:.5"/>"##, 10);
        assert_eq!(pixel(&p, 7, 2), [255, 0, 0, 255]);
        assert_eq!(pixel(&p, 7, 7), [0, 255, 0, 255]);
        assert_eq!(pixel(&p, 2, 2), [0, 0, 255, 128]);
        assert_eq!(pixel(&p, 2, 7)[3], 0);
    }

    #[test]
    fn gradients_clips_and_copies_are_drawn() {
        let p = draw(
            r##"<defs><linearGradient id="g"><stop offset="0" stop-color="#000"/><stop offset="1" stop-color="#fff"/></linearGradient><clipPath id="c"><rect width="10" height="5"/></clipPath><rect id="r" width="10" height="10"/></defs><use xlink:href="#r" fill="url(#g)" clip-path="url(#c)"/>"##,
            100,
        );
        assert!(pixel(&p, 2, 10)[0] < 10 && pixel(&p, 97, 10)[0] > 245);
        assert!((i32::from(pixel(&p, 50, 10)[0]) - 128).abs() < 4);
        assert_eq!(pixel(&p, 50, 60)[3], 0);
        let p = draw(r##"<radialGradient id="g"><stop stop-color="#fff"/><stop offset="100%" stop-color="#000"/></radialGradient><circle cx="5" cy="5" r="5" fill="url(#g)"/>"##, 100);
        assert!(pixel(&p, 50, 50)[0] > 245 && pixel(&p, 97, 50)[0] < 20 && pixel(&p, 2, 2)[3] == 0);
    }

    #[test]
    fn a_mask_leaves_what_is_bright() {
        let p = draw(r##"<mask id="m"><rect width="5" height="10" fill="#fff"/></mask><rect width="10" height="10" fill="red" mask="url(#m)"/>"##, 10);
        assert_eq!((pixel(&p, 2, 5)[3], pixel(&p, 7, 5)[3]), (255, 0));
    }

    #[test]
    fn text_is_aligned() {
        let p = draw(r##"<text x="5" y="8" font-size="8" text-anchor="middle">I</text>"##, 100);
        let ink = |from: u32, to: u32| (from..to).flat_map(|x| (0..100).map(move |y| (x, y))).filter(|(x, y)| pixel(&p, *x, *y)[3] > 0).count();
        assert!(ink(30, 70) > 100 && ink(0, 20) == 0 && ink(80, 100) == 0);
    }

    #[test]
    fn sizes_and_numbers_are_read() {
        assert_eq!(numbers("1-2.5.5,3e1"), [1.0, -2.5, 0.5, 30.0]);
        assert_eq!(length("1.5em", 1.0, 10.0), Some(15.0));
        assert_eq!(length("50%", 8.0, 10.0), Some(4.0));
        let size = |text: &str| Svg::parse(text.as_bytes()).unwrap().size();
        assert_eq!(size(r#"<svg width="98" height="20"></svg>"#), (98.0, 20.0));
        assert_eq!(size(r#"<svg width="100%" viewBox="0 0 24 12"/>"#), (24.0, 12.0));
        assert_eq!(size(r#"<svg width="48" viewBox="0 0 24 12"/>"#), (48.0, 24.0));
        assert!(Svg::parse(b"<html></html>").is_none());
        // Broken pictures are no reason to stop.
        assert!(Svg::parse(b"<svg><g><path d='M0'").is_none());
        Svg::parse(b"<svg><g><path d='M0 0 L'/>").unwrap().draw(4, 4);
    }
}
