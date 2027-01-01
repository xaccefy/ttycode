//! Every color VS Code defines, with what it defaults to when a theme says nothing.
//!
//! `assets/theme/colors.tsv` has a line per color: its id and its default for dark, light and the
//! two high contrast kinds. A default is `-` for none, `#rrggbbaa`, `@id` for another color, or
//! something made from those: `t` transparent, `l` lighter, `d` darker, `o` opaque on a
//! background, `one` the first there is, `less` less prominent, `if` one color is defined.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

use cpui_render::Color;

use super::Kind;
use super::color::parse_hex;

/// The defaults of a color for each kind of theme.
type Defaults = [&'static str; 4];

fn defaults() -> &'static HashMap<&'static str, Defaults> {
    static TABLE: OnceLock<HashMap<&'static str, Defaults>> = OnceLock::new();
    TABLE.get_or_init(|| {
        crate::assets::COLORS
            .lines()
            .filter_map(|line| {
                let mut fields = line.split('\t');
                let id = fields.next()?;
                Some((id, [fields.next()?, fields.next()?, fields.next()?, fields.next()?]))
            })
            .collect()
    })
}

pub struct Registry {
    kind: Kind,
    /// What the theme and the settings say. `None` is `default`: back to VS Code's own.
    set: HashMap<String, Color>,
    resolved: RefCell<HashMap<String, Option<Color>>>,
}

/// The colors there are, by name.
pub fn names() -> impl Iterator<Item = &'static str> {
    crate::assets::COLORS.lines().filter_map(|line| line.split('\t').next())
}

impl Registry {
    pub fn new(kind: Kind) -> Registry {
        Registry { kind, set: HashMap::new(), resolved: RefCell::default() }
    }

    pub fn set(&mut self, id: &str, value: &str) {
        self.resolved.get_mut().clear();
        if value == "default" {
            self.set.remove(id);
        } else if let Some(color) = parse_hex(value) {
            self.set.insert(id.to_string(), color);
        }
    }

    /// Whether the theme itself gives this color.
    pub fn defines(&self, id: &str) -> bool {
        self.set.contains_key(id)
    }

    pub fn get(&self, id: &str) -> Option<Color> {
        if let Some(&color) = self.set.get(id) {
            return Some(color);
        }
        if let Some(found) = self.resolved.borrow().get(id) {
            return *found;
        }
        let expression = defaults().get(id).map_or("-", |d| {
            d[match self.kind {
                Kind::Dark => 0,
                Kind::Light => 1,
                Kind::HighContrastDark => 2,
                Kind::HighContrastLight => 3,
            }]
        });
        let color = self.eval(expression);
        self.resolved.borrow_mut().insert(id.to_string(), color);
        color
    }

    fn eval(&self, expression: &str) -> Option<Color> {
        let expression = expression.trim();
        if let Some(id) = expression.strip_prefix('@') {
            return self.get(id);
        }
        if expression.starts_with('#') {
            return parse_hex(expression);
        }
        let (name, rest) = expression.split_once('(')?;
        let args = split_args(rest.strip_suffix(')')?);
        let number = |i: usize| args.get(i).and_then(|a| a.parse::<f32>().ok()).unwrap_or(1.0);
        let color = |i: usize| args.get(i).and_then(|a| self.eval(a));
        match name {
            "t" => color(0).map(|c| c.alpha(c.a * number(1))),
            "l" => color(0).map(|c| lighten(c, number(1))),
            "d" => color(0).map(|c| lighten(c, -number(1))),
            "o" => {
                let c = color(0)?;
                Some(color(1).map_or(c, |under| if under.a < 1.0 { c } else { super::color::flatten(c, under) }))
            }
            "one" => (0..args.len()).find_map(color),
            "opposite" => color(0).map(|c| Color { r: 1.0 - c.r, g: 1.0 - c.g, b: 1.0 - c.b, a: c.a }),
            "mix" => Some(color(0)?.mix(color(1)?, number(2))),
            "if" => {
                let id = args.first()?.strip_prefix('@')?;
                if self.defines(id) { color(1) } else { color(2) }
            }
            "less" => {
                let from = color(0)?;
                let (factor, transparency) = (number(2), number(3));
                let Some(under) = color(1) else { return Some(from.alpha(from.a * factor * transparency)) };
                let (own, other) = (luminance(from), luminance(under));
                // Towards the background, whichever way that is.
                let nearer = if darker(from, under) {
                    if own > other { from } else { lighten(from, factor * (other - own) / other.max(1e-6)) }
                } else if own < other {
                    from
                } else {
                    lighten(from, -factor * (own - other) / own.max(1e-6))
                };
                Some(nearer.alpha(nearer.a * transparency))
            }
            _ => None,
        }
    }
}

fn split_args(text: &str) -> Vec<&str> {
    let (mut depth, mut from) = (0, 0);
    let mut out = Vec::new();
    for (at, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(text[from..at].trim());
                from = at + 1;
            }
            _ => {}
        }
    }
    out.push(text[from..].trim());
    out
}

fn luminance(c: Color) -> f32 {
    let linear = |v: f32| if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
}

fn darker(a: Color, b: Color) -> bool {
    luminance(a) < luminance(b)
}

/// Scales the lightness of a color in HSL by `1 + factor`.
pub fn lighten(c: Color, factor: f32) -> Color {
    let (max, min) = (c.r.max(c.g).max(c.b), c.r.min(c.g).min(c.b));
    let l = (max + min) / 2.0;
    let chroma = max - min;
    let (h, s) = if chroma == 0.0 {
        (0.0, 0.0)
    } else {
        let s = (if l <= 0.5 { chroma / (2.0 * l) } else { chroma / (2.0 - 2.0 * l) }).min(1.0);
        let h = if max == c.r {
            (c.g - c.b) / chroma + if c.g < c.b { 6.0 } else { 0.0 }
        } else if max == c.g {
            (c.b - c.r) / chroma + 2.0
        } else {
            (c.r - c.g) / chroma + 4.0
        };
        (h / 6.0, s)
    };
    let l = (l + l * factor).clamp(0.0, 1.0);
    if s == 0.0 {
        return Color { r: l, g: l, b: l, a: c.a };
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let channel = |t: f32| {
        let t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    Color { r: channel(h + 1.0 / 3.0), g: channel(h), b: channel(h - 1.0 / 3.0), a: c.a }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::color::{hex, to_rgb};

    #[test]
    fn colors_follow_the_ones_they_derive_from() {
        let mut registry = Registry::new(Kind::Dark);
        assert_eq!(hex(to_rgb(registry.get("tab.activeBackground").unwrap())), "#1e1e1e");
        registry.set("editor.background", "#102030");
        assert_eq!(hex(to_rgb(registry.get("tab.activeBackground").unwrap())), "#102030");
        registry.set("editor.background", "default");
        assert_eq!(hex(to_rgb(registry.get("tab.activeBackground").unwrap())), "#1e1e1e");
        assert!(registry.get("contrastBorder").is_none());
        assert!(Registry::new(Kind::HighContrastDark).get("contrastBorder").is_some());
    }

    #[test]
    fn every_default_can_be_read() {
        for kind in [Kind::Dark, Kind::Light, Kind::HighContrastDark, Kind::HighContrastLight] {
            let registry = Registry::new(kind);
            for (id, defaults) in defaults() {
                let expression = defaults[0];
                if kind == Kind::Dark && expression.starts_with('#') {
                    assert!(registry.get(id).is_some(), "{id}: {expression}");
                }
                registry.get(id);
            }
        }
    }

    #[test]
    fn lightness_scales_and_keeps_the_hue() {
        let blue = Color::hex(0x0066cc);
        assert_eq!(hex(to_rgb(lighten(blue, 0.0))), "#0066cc");
        assert_eq!(hex(to_rgb(lighten(blue, -0.5))), "#003366");
    }
}
