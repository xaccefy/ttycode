//! Color arithmetic, as the original does it: the same palette has to give the same theme.

use cpui_render::Color;

pub type Rgb = [u8; 3];

/// JavaScript's `Math.round`: halves go up.
fn round(value: f64) -> f64 {
    (value + 0.5).floor()
}

fn to_linear(channel: u8) -> f64 {
    let c = f64::from(channel) / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn from_linear(channel: f64) -> u8 {
    let c = if channel <= 0.003_130_8 { channel * 12.92 } else { 1.055 * channel.powf(1.0 / 2.4) - 0.055 };
    round(c.clamp(0.0, 1.0) * 255.0) as u8
}

#[derive(Debug, Clone, Copy)]
pub struct Oklch {
    pub l: f64,
    pub c: f64,
    pub h: f64,
}

/// Oklch keeps lightness perceptually even, so the same step looks like the same step whatever hue
/// a terminal theme happens to use.
pub fn to_oklch([r, g, b]: Rgb) -> Oklch {
    let (lr, lg, lb) = (to_linear(r), to_linear(g), to_linear(b));
    let l = (0.4122214708 * lr + 0.5363325363 * lg + 0.0514459929 * lb).cbrt();
    let m = (0.2119034982 * lr + 0.6806995451 * lg + 0.1073969566 * lb).cbrt();
    let s = (0.0883024619 * lr + 0.2817188376 * lg + 0.6299787005 * lb).cbrt();
    let lightness = 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s;
    let a = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s;
    let b = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s;
    Oklch { l: lightness, c: a.hypot(b), h: b.atan2(a) }
}

pub fn from_oklch(Oklch { l, c, h }: Oklch) -> Rgb {
    let (a, b) = (h.cos() * c, h.sin() * c);
    let lc = (l + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let mc = (l - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let sc = (l - 0.0894841775 * a - 1.291485548 * b).powi(3);
    [
        from_linear(4.0767416621 * lc - 3.3077115913 * mc + 0.2309699292 * sc),
        from_linear(-1.2684380046 * lc + 2.6097574011 * mc - 0.3413193965 * sc),
        from_linear(-0.0041960863 * lc - 0.7034186147 * mc + 1.707614701 * sc),
    ]
}

pub fn hex([r, g, b]: Rgb) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

pub fn with_alpha(color: Rgb, alpha: f64) -> String {
    format!("{}{:02x}", hex(color), round(alpha.clamp(0.0, 1.0) * 255.0) as u8)
}

pub fn luminance([r, g, b]: Rgb) -> f64 {
    0.2126 * to_linear(r) + 0.7152 * to_linear(g) + 0.0722 * to_linear(b)
}

pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

pub fn is_dark(color: Rgb) -> bool {
    luminance(color) < 0.25
}

pub fn mix(from: Rgb, to: Rgb, amount: f64) -> Rgb {
    let t = amount.clamp(0.0, 1.0);
    std::array::from_fn(|i| round(f64::from(from[i]) + (f64::from(to[i]) - f64::from(from[i])) * t) as u8)
}

/// Steps a surface away from its neighbours, so one flat terminal background can become the ladder
/// of panels an editor needs. A background with no room in the direction asked for steps the other
/// way instead.
pub fn shade(base: Rgb, amount: i32) -> Rgb {
    let size = amount.abs();
    let up = amount >= 0;
    let room = if up { 255 - i32::from(base.into_iter().max().unwrap_or(0)) } else { i32::from(base.into_iter().min().unwrap_or(0)) };
    let direction = if (room >= size) == up { 1 } else { -1 };
    base.map(|channel| (i32::from(channel) + direction * size).clamp(0, 255) as u8)
}

/// Pushes a color until it is legible on its background: terminal themes are sometimes very low
/// contrast, and an editor cannot afford that.
pub fn legible(color: Rgb, on: Rgb, target: f64) -> Rgb {
    if contrast(color, on) >= target {
        return color;
    }
    let lighten = luminance(on) < 0.5;
    let Oklch { l, c, h } = to_oklch(color);
    let mut best = color;
    for step in 1..=40 {
        let step = f64::from(if lighten { step } else { -step });
        best = from_oklch(Oklch { l: (l + step * 0.02).clamp(0.0, 1.0), c, h });
        if contrast(best, on) >= target {
            return best;
        }
    }
    best
}

/// Reads `#rgb`, `#rgba`, `#rrggbb` and `#rrggbbaa`.
pub fn parse_hex(text: &str) -> Option<Color> {
    let digits = text.trim().strip_prefix('#')?;
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let wide = match digits.len() {
        3 | 4 => digits.chars().flat_map(|c| [c, c]).collect(),
        6 | 8 => digits.to_string(),
        _ => return None,
    };
    let value = u32::from_str_radix(&wide, 16).ok()?;
    Some(match wide.len() {
        6 => Color::hex(value),
        _ => Color::hex(value >> 8).alpha((value & 0xff) as f32 / 255.0),
    })
}

pub fn from_rgb([r, g, b]: Rgb) -> Color {
    Color::hex(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b))
}

pub fn to_rgb(color: Color) -> Rgb {
    [color.r, color.g, color.b].map(|c| (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
}

/// `over` drawn on the opaque `under`, as one opaque color.
pub fn flatten(over: Color, under: Color) -> Color {
    let a = over.a;
    Color { r: over.r * a + under.r * (1.0 - a), g: over.g * a + under.g * (1.0 - a), b: over.b * a + under.b * (1.0 - a), a: 1.0 }
}
