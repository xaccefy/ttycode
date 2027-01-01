//! What the text alone tells: colors that are written in it, and addresses.

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

/// Red, green, blue and alpha.
pub type Rgba = [u8; 4];

/// The most colors that are shown in one text, as `editor.colorDecoratorsLimit` has it.
const MOST: usize = 500;

fn hsl(h: f32, s: f32, l: f32) -> [u8; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    [r, g, b].map(|v| ((v + m) * 255.0).round() as u8)
}

fn hex(digits: &str) -> Option<Rgba> {
    let one = |at: usize| u8::from_str_radix(&digits[at..=at], 16).ok().map(|v| v * 17);
    let two = |at: usize| u8::from_str_radix(&digits[at..at + 2], 16).ok();
    Some(match digits.len() {
        3 => [one(0)?, one(1)?, one(2)?, 255],
        4 => [one(0)?, one(1)?, one(2)?, one(3)?],
        6 => [two(0)?, two(2)?, two(4)?, 255],
        8 => [two(0)?, two(2)?, two(4)?, two(6)?],
        _ => return None,
    })
}

/// `rgb(1, 2, 3)` or `hsl(120 50% 50% / 0.5)`, without the name.
fn function(name: &str, inside: &str) -> Option<Rgba> {
    let parts: Vec<&str> = inside.split([',', ' ', '\t', '/']).filter(|p| !p.is_empty()).collect();
    let alpha = match parts.len() {
        3 => 1.0,
        4 => parts[3].parse::<f32>().ok().filter(|a| (0.0..=1.0).contains(a))?,
        _ => return None,
    };
    let [r, g, b] = if name.starts_with("rgb") {
        [parts[0].parse().ok()?, parts[1].parse().ok()?, parts[2].parse().ok()?]
    } else {
        let percent = |text: &str| text.strip_suffix('%')?.parse::<f32>().ok().filter(|p| (0.0..=100.0).contains(p)).map(|p| p / 100.0);
        hsl(parts[0].parse::<f32>().ok().filter(|h| (0.0..=360.0).contains(h))? % 360.0, percent(parts[1])?, percent(parts[2])?)
    };
    Some([r, g, b, (alpha * 255.0).round() as u8])
}

/// Reads one color as style sheets write it: in digits, as a function or by its name.
pub fn css_color(text: &str) -> Option<Rgba> {
    let text = text.trim().to_ascii_lowercase();
    if let Some(digits) = text.strip_prefix('#') {
        return hex(digits).filter(|_| digits.bytes().all(|b| b.is_ascii_hexdigit()));
    }
    if let Some((name, inside)) = text.split_once('(') {
        return function(name.trim(), inside.trim_end_matches(')'));
    }
    let [_, r, g, b] = NAMED[NAMED.binary_search_by_key(&text.as_str(), |(name, _)| name).ok()?].1.to_be_bytes();
    Some([r, g, b, 255])
}

/// The colors written in a text, and the character each begins at. Style sheets name them, too.
pub fn colors(text: &str, language: &str) -> Vec<(usize, Rgba)> {
    // As VS Code finds them where no extension does: after a quote or a space, or first in a line.
    static ANYWHERE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?m)\b(rgba?|hsla?)\(([0-9\s,.%/]*)\)|(?:^|['"\s])(#(?:[A-Fa-f0-9]{8}|[A-Fa-f0-9]{6}|[A-Fa-f0-9]{4}|[A-Fa-f0-9]{3}))\b"#).expect("a sound expression"));
    static STYLES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)\b(rgba?|hsla?)\(([0-9\s,.%/]*)\)|(#(?:[A-Fa-f0-9]{8}|[A-Fa-f0-9]{6}|[A-Fa-f0-9]{4}|[A-Fa-f0-9]{3}))\b|([a-z]{3,20})\b").expect("a sound expression"));
    let styles = matches!(language, "css" | "scss" | "less" | "sass" | "stylus");
    let mut out = Vec::new();
    let (mut bytes, mut chars) = (0, 0);
    let mut add = |at: usize, color: Option<Rgba>| {
        if let Some(color) = color {
            chars += text[bytes..at].chars().count();
            bytes = at;
            out.push((chars, color));
        }
        out.len() < MOST
    };
    let source = if styles { &*STYLES } else { &*ANYWHERE };
    for found in source.captures_iter(text) {
        let on = if let Some(name) = found.get(1) {
            add(name.start(), function(name.as_str(), &found[2]))
        } else if let Some(color) = found.get(3) {
            if styles && !in_value(text, color.start()) {
                continue;
            }
            add(color.start(), hex(&color.as_str()[1..]))
        } else if let Some(word) = found.get(4) {
            let before = text[..word.start()].chars().next_back();
            let after = text[word.end()..].chars().next();
            if before.is_some_and(|c| c.is_alphanumeric() || "-_$@.#".contains(c)) || after.is_some_and(|c| "-_(:".contains(c)) {
                continue;
            }
            let Ok(at) = NAMED.binary_search_by_key(&word.as_str(), |(name, _)| name) else { continue };
            if !in_value(text, word.start()) {
                continue;
            }
            let [_, r, g, b] = NAMED[at].1.to_be_bytes();
            add(word.start(), Some([r, g, b, 255]))
        } else {
            true
        };
        if !on {
            break;
        }
    }
    out
}

/// Whether a place in a style sheet is in the value of a property, going by what stands before it.
fn in_value(text: &str, at: usize) -> bool {
    let start = text[..at].rfind(['{', '}', ';']).map_or(0, |i| i + 1);
    let statement = &text[start..at];
    // A selector such as `a:hover` has a brace after it, before any semicolon.
    let colon = statement.contains(':');
    let ends = text[at..].find([';', '{', '}']).map(|i| text.as_bytes()[at + i]);
    colon && ends != Some(b'{')
}

/// The addresses in a line, in characters. This is how VS Code tells where one ends.
pub fn links(line: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    if !line.contains("://") {
        return out;
    }
    let chars: Vec<char> = line.chars().collect();
    let mut at = 0;
    while at < chars.len() {
        let begins = ["https://", "http://", "file:///"].iter().find(|s| starts_with(&chars[at..], s));
        let before = at.checked_sub(1).map(|b| chars[b]);
        let Some(scheme) = begins.filter(|_| !before.is_some_and(char::is_alphanumeric)) else {
            at += 1;
            continue;
        };
        let start = at;
        let mut end = start + scheme.len();
        let mut open: Vec<char> = Vec::new();
        while end < chars.len() {
            let c = chars[end];
            let stops = match c {
                ' ' | '\t' | '<' | '>' | '"' | '、' | '。' | '｡' | '､' | '，' | '．' | '：' | '；' | '‘' | '〈' | '「' | '『' | '〔' | '（' | '［' | '｛' | '｢' | '｣' | '｝' | '］' | '）' | '〕' | '』' | '」' | '〉' | '’' | '｀' | '～' | '…' => true,
                '(' | '[' | '{' => {
                    open.push(c);
                    false
                }
                ')' => open.pop() != Some('('),
                ']' => open.pop() != Some('['),
                '}' => open.pop() != Some('{'),
                // These end it if they stand around it.
                '\'' | '`' | '*' | '|' => before == Some(c) || c == '|' && before.is_none_or(|b| b == ' '),
                _ => c.is_control(),
            };
            if stops {
                break;
            }
            end += 1;
        }
        while end > start && matches!(chars[end - 1], '.' | ',' | ';' | ':') {
            end -= 1;
        }
        if end > start + scheme.len() {
            out.push(start..end);
        }
        at = end.max(start + 1);
    }
    out
}

fn starts_with(chars: &[char], text: &str) -> bool {
    text.chars().enumerate().all(|(at, c)| chars.get(at) == Some(&c))
}

/// The names of CSS, sorted.
static NAMED: &[(&str, u32)] = &[
    ("aliceblue", 0xf0f8ff), ("antiquewhite", 0xfaebd7), ("aqua", 0x00ffff), ("aquamarine", 0x7fffd4), ("azure", 0xf0ffff), ("beige", 0xf5f5dc),
    ("bisque", 0xffe4c4), ("black", 0x000000), ("blanchedalmond", 0xffebcd), ("blue", 0x0000ff), ("blueviolet", 0x8a2be2), ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887), ("cadetblue", 0x5f9ea0), ("chartreuse", 0x7fff00), ("chocolate", 0xd2691e), ("coral", 0xff7f50), ("cornflowerblue", 0x6495ed),
    ("cornsilk", 0xfff8dc), ("crimson", 0xdc143c), ("cyan", 0x00ffff), ("darkblue", 0x00008b), ("darkcyan", 0x008b8b), ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9), ("darkgreen", 0x006400), ("darkgrey", 0xa9a9a9), ("darkkhaki", 0xbdb76b), ("darkmagenta", 0x8b008b), ("darkolivegreen", 0x556b2f),
    ("darkorange", 0xff8c00), ("darkorchid", 0x9932cc), ("darkred", 0x8b0000), ("darksalmon", 0xe9967a), ("darkseagreen", 0x8fbc8f), ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f), ("darkslategrey", 0x2f4f4f), ("darkturquoise", 0x00ced1), ("darkviolet", 0x9400d3), ("deeppink", 0xff1493), ("deepskyblue", 0x00bfff),
    ("dimgray", 0x696969), ("dimgrey", 0x696969), ("dodgerblue", 0x1e90ff), ("firebrick", 0xb22222), ("floralwhite", 0xfffaf0), ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff), ("gainsboro", 0xdcdcdc), ("ghostwhite", 0xf8f8ff), ("gold", 0xffd700), ("goldenrod", 0xdaa520), ("gray", 0x808080),
    ("green", 0x008000), ("greenyellow", 0xadff2f), ("grey", 0x808080), ("honeydew", 0xf0fff0), ("hotpink", 0xff69b4), ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082), ("ivory", 0xfffff0), ("khaki", 0xf0e68c), ("lavender", 0xe6e6fa), ("lavenderblush", 0xfff0f5), ("lawngreen", 0x7cfc00),
    ("lemonchiffon", 0xfffacd), ("lightblue", 0xadd8e6), ("lightcoral", 0xf08080), ("lightcyan", 0xe0ffff), ("lightgoldenrodyellow", 0xfafad2), ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90), ("lightgrey", 0xd3d3d3), ("lightpink", 0xffb6c1), ("lightsalmon", 0xffa07a), ("lightseagreen", 0x20b2aa), ("lightskyblue", 0x87cefa),
    ("lightslategray", 0x778899), ("lightslategrey", 0x778899), ("lightsteelblue", 0xb0c4de), ("lightyellow", 0xffffe0), ("lime", 0x00ff00), ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6), ("magenta", 0xff00ff), ("maroon", 0x800000), ("mediumaquamarine", 0x66cdaa), ("mediumblue", 0x0000cd), ("mediumorchid", 0xba55d3),
    ("mediumpurple", 0x9370db), ("mediumseagreen", 0x3cb371), ("mediumslateblue", 0x7b68ee), ("mediumspringgreen", 0x00fa9a), ("mediumturquoise", 0x48d1cc), ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970), ("mintcream", 0xf5fffa), ("mistyrose", 0xffe4e1), ("moccasin", 0xffe4b5), ("navajowhite", 0xffdead), ("navy", 0x000080),
    ("oldlace", 0xfdf5e6), ("olive", 0x808000), ("olivedrab", 0x6b8e23), ("orange", 0xffa500), ("orangered", 0xff4500), ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa), ("palegreen", 0x98fb98), ("paleturquoise", 0xafeeee), ("palevioletred", 0xdb7093), ("papayawhip", 0xffefd5), ("peachpuff", 0xffdab9),
    ("peru", 0xcd853f), ("pink", 0xffc0cb), ("plum", 0xdda0dd), ("powderblue", 0xb0e0e6), ("purple", 0x800080), ("rebeccapurple", 0x663399),
    ("red", 0xff0000), ("rosybrown", 0xbc8f8f), ("royalblue", 0x4169e1), ("saddlebrown", 0x8b4513), ("salmon", 0xfa8072), ("sandybrown", 0xf4a460),
    ("seagreen", 0x2e8b57), ("seashell", 0xfff5ee), ("sienna", 0xa0522d), ("silver", 0xc0c0c0), ("skyblue", 0x87ceeb), ("slateblue", 0x6a5acd),
    ("slategray", 0x708090), ("slategrey", 0x708090), ("snow", 0xfffafa), ("springgreen", 0x00ff7f), ("steelblue", 0x4682b4), ("tan", 0xd2b48c),
    ("teal", 0x008080), ("thistle", 0xd8bfd8), ("tomato", 0xff6347), ("turquoise", 0x40e0d0), ("violet", 0xee82ee), ("wheat", 0xf5deb3),
    ("white", 0xffffff), ("whitesmoke", 0xf5f5f5), ("yellow", 0xffff00), ("yellowgreen", 0x9acd32),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_are_found_as_vscode_finds_them() {
        assert_eq!(colors("a = \"#ff0000\", é \"#0f08\"", "rust"), [(5, [255, 0, 0, 255]), (18, [0, 255, 0, 136])]);
        assert_eq!(colors("#abc\nx#abc #abcd1 rgb(1, 2, 3)", "plaintext"), [(0, [170, 187, 204, 255]), (18, [1, 2, 3, 255])]);
        assert_eq!(colors("hsl(120 100% 50% / 0.5) rgb(300,0,0)", "plaintext"), [(0, [0, 255, 0, 128])]);
        let css = "#add { color: red; background:linear-gradient(#fff,#000) }\na:hover { border: 1px solid tan }\n.red { --x: 1 }";
        assert_eq!(colors(css, "css").iter().map(|(at, _)| *at).collect::<Vec<_>>(), [14, 46, 51, 87]);
    }

    #[test]
    fn the_names_of_colors_are_sorted() {
        assert!(NAMED.windows(2).all(|w| w[0].0 < w[1].0));
    }

    #[test]
    fn addresses_end_where_they_should() {
        let find = |line: &str| -> Vec<String> { links(line).into_iter().map(|r| line.chars().skip(r.start).take(r.len()).collect()) .collect() };
        assert_eq!(find("see https://a.b/c?d=e#f, and (http://x.y/z)."), ["https://a.b/c?d=e#f", "http://x.y/z"]);
        assert_eq!(find("[é](https://en.wikipedia.org/wiki/A_(b)) 'http://q'"), ["https://en.wikipedia.org/wiki/A_(b)", "http://q"]);
        assert_eq!(find("https:// nothing xhttp://no"), Vec::<String>::new());
        assert_eq!(find("\"file:///etc/hosts\";"), ["file:///etc/hosts"]);
    }
}
