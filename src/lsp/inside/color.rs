//! Colors as style sheets write them, and all the ways to write one.

use crate::gfx::Color;

/// The colors with names.
pub const NAMES: &[(&str, u32)] = &[
    ("aliceblue", 0xf0f8ff), ("antiquewhite", 0xfaebd7), ("aqua", 0x00ffff), ("aquamarine", 0x7fffd4), ("azure", 0xf0ffff), ("beige", 0xf5f5dc), ("bisque", 0xffe4c4), ("black", 0x000000),
    ("blanchedalmond", 0xffebcd), ("blue", 0x0000ff), ("blueviolet", 0x8a2be2), ("brown", 0xa52a2a), ("burlywood", 0xdeb887), ("cadetblue", 0x5f9ea0), ("chartreuse", 0x7fff00),
    ("chocolate", 0xd2691e), ("coral", 0xff7f50), ("cornflowerblue", 0x6495ed), ("cornsilk", 0xfff8dc), ("crimson", 0xdc143c), ("cyan", 0x00ffff), ("darkblue", 0x00008b),
    ("darkcyan", 0x008b8b), ("darkgoldenrod", 0xb8860b), ("darkgray", 0xa9a9a9), ("darkgrey", 0xa9a9a9), ("darkgreen", 0x006400), ("darkkhaki", 0xbdb76b), ("darkmagenta", 0x8b008b),
    ("darkolivegreen", 0x556b2f), ("darkorange", 0xff8c00), ("darkorchid", 0x9932cc), ("darkred", 0x8b0000), ("darksalmon", 0xe9967a), ("darkseagreen", 0x8fbc8f),
    ("darkslateblue", 0x483d8b), ("darkslategray", 0x2f4f4f), ("darkslategrey", 0x2f4f4f), ("darkturquoise", 0x00ced1), ("darkviolet", 0x9400d3), ("deeppink", 0xff1493),
    ("deepskyblue", 0x00bfff), ("dimgray", 0x696969), ("dimgrey", 0x696969), ("dodgerblue", 0x1e90ff), ("firebrick", 0xb22222), ("floralwhite", 0xfffaf0), ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff), ("gainsboro", 0xdcdcdc), ("ghostwhite", 0xf8f8ff), ("gold", 0xffd700), ("goldenrod", 0xdaa520), ("gray", 0x808080), ("grey", 0x808080), ("green", 0x008000),
    ("greenyellow", 0xadff2f), ("honeydew", 0xf0fff0), ("hotpink", 0xff69b4), ("indianred", 0xcd5c5c), ("indigo", 0x4b0082), ("ivory", 0xfffff0), ("khaki", 0xf0e68c),
    ("lavender", 0xe6e6fa), ("lavenderblush", 0xfff0f5), ("lawngreen", 0x7cfc00), ("lemonchiffon", 0xfffacd), ("lightblue", 0xadd8e6), ("lightcoral", 0xf08080), ("lightcyan", 0xe0ffff),
    ("lightgoldenrodyellow", 0xfafad2), ("lightgray", 0xd3d3d3), ("lightgrey", 0xd3d3d3), ("lightgreen", 0x90ee90), ("lightpink", 0xffb6c1), ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa), ("lightskyblue", 0x87cefa), ("lightslategray", 0x778899), ("lightslategrey", 0x778899), ("lightsteelblue", 0xb0c4de), ("lightyellow", 0xffffe0),
    ("lime", 0x00ff00), ("limegreen", 0x32cd32), ("linen", 0xfaf0e6), ("magenta", 0xff00ff), ("maroon", 0x800000), ("mediumaquamarine", 0x66cdaa), ("mediumblue", 0x0000cd),
    ("mediumorchid", 0xba55d3), ("mediumpurple", 0x9370d8), ("mediumseagreen", 0x3cb371), ("mediumslateblue", 0x7b68ee), ("mediumspringgreen", 0x00fa9a), ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585), ("midnightblue", 0x191970), ("mintcream", 0xf5fffa), ("mistyrose", 0xffe4e1), ("moccasin", 0xffe4b5), ("navajowhite", 0xffdead), ("navy", 0x000080),
    ("oldlace", 0xfdf5e6), ("olive", 0x808000), ("olivedrab", 0x6b8e23), ("orange", 0xffa500), ("orangered", 0xff4500), ("orchid", 0xda70d6), ("palegoldenrod", 0xeee8aa),
    ("palegreen", 0x98fb98), ("paleturquoise", 0xafeeee), ("palevioletred", 0xd87093), ("papayawhip", 0xffefd5), ("peachpuff", 0xffdab9), ("peru", 0xcd853f), ("pink", 0xffc0cb),
    ("plum", 0xdda0dd), ("powderblue", 0xb0e0e6), ("purple", 0x800080), ("red", 0xff0000), ("rebeccapurple", 0x663399), ("rosybrown", 0xbc8f8f), ("royalblue", 0x4169e1),
    ("saddlebrown", 0x8b4513), ("salmon", 0xfa8072), ("sandybrown", 0xf4a460), ("seagreen", 0x2e8b57), ("seashell", 0xfff5ee), ("sienna", 0xa0522d), ("silver", 0xc0c0c0),
    ("skyblue", 0x87ceeb), ("slateblue", 0x6a5acd), ("slategray", 0x708090), ("slategrey", 0x708090), ("snow", 0xfffafa), ("springgreen", 0x00ff7f), ("steelblue", 0x4682b4),
    ("tan", 0xd2b48c), ("teal", 0x008080), ("thistle", 0xd8bfd8), ("tomato", 0xff6347), ("turquoise", 0x40e0d0), ("violet", 0xee82ee), ("wheat", 0xf5deb3), ("white", 0xffffff),
    ("whitesmoke", 0xf5f5f5), ("yellow", 0xffff00), ("yellowgreen", 0x9acd32),
];

/// The names of colors that depend on where they are used.
pub const KEYWORDS: &[(&str, &str)] = &[
    ("currentColor", "The value of the 'color' property. The computed value of the 'currentColor' keyword is the computed value of the 'color' property. If the 'currentColor' keyword is set on the 'color' property itself, it is treated as 'color:inherit' at parse time."),
    ("transparent", "Fully transparent. This keyword can be considered a shorthand for rgba(0,0,0,0) which is its computed value."),
];

/// Red, green and blue of a hue in degrees.
fn from_hue(hue: f32) -> [f32; 3] {
    let hue = hue.rem_euclid(360.0) / 60.0;
    let at = |shift: f32| (2.0 - ((hue + shift).rem_euclid(6.0) - 3.0).abs()).clamp(0.0, 1.0);
    [1.0 - at(0.0), at(1.0), at(5.0)]
}

/// The numbers between the brackets of `rgb(...)` and its like. Parts of a hundred are told apart.
fn numbers(text: &str) -> Option<Vec<(f32, bool)>> {
    let parts: Vec<&str> = text.split(|c: char| c == ',' || c == '/' || c.is_whitespace()).filter(|p| !p.is_empty()).collect();
    let read = |part: &&str| -> Option<(f32, bool)> {
        if *part == "none" {
            return Some((0.0, false));
        }
        if let Some(part) = part.strip_suffix('%') {
            return Some((part.parse().ok()?, true));
        }
        for (unit, degrees) in [("deg", 1.0), ("grad", 0.9), ("rad", 180.0 / std::f32::consts::PI), ("turn", 360.0)] {
            if let Some(part) = part.strip_suffix(unit) {
                return Some((part.parse::<f32>().ok()? * degrees, false));
            }
        }
        Some((part.parse().ok()?, false))
    };
    parts.iter().map(read).collect::<Option<Vec<_>>>().filter(|n| matches!(n.len(), 3 | 4))
}

/// Reads a color: `#rgb` and its like, a name, `rgb()`, `hsl()` or `hwb()`.
pub fn parse(text: &str) -> Option<Color> {
    let text = text.trim();
    if text.starts_with('#') {
        return crate::theme::color::parse_hex(text);
    }
    let low = text.to_ascii_lowercase();
    if low == "transparent" {
        return Some(Color::hex(0).alpha(0.0));
    }
    let Some((name, rest)) = low.split_once('(') else {
        return NAMES.iter().find(|(name, _)| *name == low).map(|(_, value)| Color::hex(*value));
    };
    let numbers = numbers(rest.strip_suffix(')')?)?;
    let alpha = numbers.get(3).map_or(1.0, |(n, part)| if *part { n / 100.0 } else { *n }).clamp(0.0, 1.0);
    let part = |at: usize| (numbers[at].0 / 100.0).clamp(0.0, 1.0);
    let [r, g, b] = match name.trim() {
        "rgb" | "rgba" => [0, 1, 2].map(|at| if numbers[at].1 { part(at) } else { (numbers[at].0 / 255.0).clamp(0.0, 1.0) }),
        "hsl" | "hsla" => {
            let (s, l) = (part(1), part(2));
            from_hue(numbers[0].0).map(|v| l + s * (1.0 - (2.0 * l - 1.0).abs()) * (v - 0.5))
        }
        "hwb" => {
            let (mut white, mut black) = (part(1), part(2));
            if white + black > 1.0 {
                (white, black) = (white / (white + black), black / (white + black));
            }
            from_hue(numbers[0].0).map(|v| v * (1.0 - white - black) + white)
        }
        _ => return None,
    };
    Some(Color { r, g, b, a: alpha })
}

/// Hue in degrees, saturation, lightness of a color.
pub fn hsl(color: Color) -> [f32; 3] {
    let (max, min) = (color.r.max(color.g).max(color.b), color.r.min(color.g).min(color.b));
    let (l, d) = ((max + min) / 2.0, max - min);
    [hue(color), if d == 0.0 { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs()) }, l]
}

fn hue(Color { r, g, b, .. }: Color) -> f32 {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    }
}

/// The ways to write a color a picker goes through, as VS Code's service offers them.
pub fn written(color: Color) -> Vec<String> {
    let whole = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    let (r, g, b) = (whole(color.r), whole(color.g), whole(color.b));
    let clear = color.a < 1.0;
    let short = |v: f32| {
        let text = format!("{:.3}", v);
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    let alpha = short(color.a);
    let mut out = vec![if clear { format!("rgba({r}, {g}, {b}, {alpha})") } else { format!("rgb({r}, {g}, {b})") }];
    out.push(format!("#{r:02x}{g:02x}{b:02x}{}", if clear { format!("{:02x}", whole(color.a)) } else { String::new() }));
    let [h, s, l] = hsl(color);
    let (h, s, l) = (h.round(), (s * 100.0).round(), (l * 100.0).round());
    out.push(if clear { format!("hsla({h}, {s}%, {l}%, {alpha})") } else { format!("hsl({h}, {s}%, {l}%)") });
    let (white, black) = ((color.r.min(color.g).min(color.b) * 100.0).round(), ((1.0 - color.r.max(color.g).max(color.b)) * 100.0).round());
    out.push(if clear { format!("hwb({h} {white}% {black}% / {alpha})") } else { format!("hwb({h} {white}% {black}%)") });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_are_read_in_all_their_forms() {
        let hex = |text: &str| parse(text).map(|c| written(c)[1].clone());
        for (text, wanted) in [("#f00", "#ff0000"), ("Red", "#ff0000"), ("rgb(1, 2, 3)", "#010203"), ("rgb(100% 0% 0% / 50%)", "#ff000080"), ("hsl(120, 100%, 25%)", "#008000"), ("hsl(210deg 50% 40%)", "#336699"), ("hwb(0 100% 0%)", "#ffffff"), ("hwb(240 0% 0%)", "#0000ff")] {
            assert_eq!(hex(text).as_deref(), Some(wanted), "{text}");
        }
        assert_eq!((hex("rgb(1)"), hex("nocolor"), hex("url(a)")), (None, None, None));
    }

    #[test]
    fn colors_are_written_in_all_their_forms() {
        assert_eq!(written(Color::hex(0x336699)), ["rgb(51, 102, 153)", "#336699", "hsl(210, 50%, 40%)", "hwb(210 20% 40%)"]);
        assert_eq!(written(Color::hex(0xff0000).alpha(0.5)), ["rgba(255, 0, 0, 0.5)", "#ff000080", "hsla(0, 100%, 50%, 0.5)", "hwb(0 0% 0% / 0.5)"]);
    }
}
