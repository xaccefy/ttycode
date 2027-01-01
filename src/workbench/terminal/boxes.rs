//! Lines, corners and blocks that join from cell to cell. They are drawn by the measures the font
//! has for them instead of as letters, so that nothing shows where two of them meet.

use crate::gfx::Rect;

/// What goes up, right, down and left from the middle of the characters from U+2500 to U+257F:
/// nothing, a light line, a heavy one, or two. Dots stand for characters that are something else.
const ARMS: &[u8; 128 * 4] = b"\
    0101020210102020................................0110021001200220\
    0011001200210022110012002100220010011002200120021110121021101120\
    2120221012202220101110122011102120212012102220220111011202110212\
    0121012202210222110111021201120221012102220122021111111212111212\
    211111212121211222111122122122121222212222212222................\
    0303303003100130033000130031003313003100330010033001300313103130\
    3330101330313033031301310333130331013303131331313333............\
    ................000110000100001000022000020000200201102001022010";

/// A cell to draw one of them in, or several that show the same.
#[derive(Debug, Clone, Copy)]
pub struct Cell {
    /// From pixel to pixel, so that neighbors share an edge.
    pub rect: Rect,
    /// Where lines cross, which need not be a whole pixel.
    pub middle: (f32, f32),
    /// The width of a light line.
    pub line: f32,
}

fn arms(c: char) -> Option<[u8; 4]> {
    let at = (c as usize).checked_sub(0x2500).filter(|at| *at < 128)?;
    let own = &ARMS[at * 4..at * 4 + 4];
    (own[0] != b'.').then(|| [own[0] - b'0', own[1] - b'0', own[2] - b'0', own[3] - b'0'])
}

/// Whether a row of these is one shape.
pub fn joins(c: char) -> bool {
    matches!(c, '─' | '━' | '═' | '\u{2580}'..='\u{2588}' | '▔')
}

/// Half as wide as a line is, in light lines.
fn half(weight: u8) -> f32 {
    match weight {
        1 => 0.5,
        2 => 1.0,
        _ => 0.0,
    }
}

/// Where a line of an arm begins, from the middle on in the direction of the arm. `side` says
/// which of two lines it is, `beside` what goes off to the sides of the arm.
fn begin(weight: u8, side: f32, beside: (u8, u8), opposite: bool) -> f32 {
    if weight == 3 {
        let (near, far) = if side < 0.0 { beside } else { (beside.1, beside.0) };
        return match (near, far) {
            (3, _) => 0.5,
            (0, 3) => -1.5,
            (0, far) => -half(far),
            _ => 0.0,
        };
    }
    match beside {
        (3, 3) if opposite => 0.0,
        (3, 3) => 0.5,
        (3, _) | (_, 3) => -1.5,
        (a, b) => -half(a).max(half(b)),
    }
}

/// The lines along one direction, as offset, half the width, start and end: `None` is an edge.
fn lines(arms: (u8, u8), beside: (u8, u8), mut each: impl FnMut(f32, f32, Option<f32>, Option<f32>)) {
    let sides = |weight: u8| -> &[(f32, f32)] {
        match weight {
            0 => &[],
            1 => &[(0.0, 0.5)],
            2 => &[(0.0, 1.0)],
            _ => &[(-1.0, 0.5), (1.0, 0.5)],
        }
    };
    for (index, weight) in [arms.0, arms.1].into_iter().enumerate() {
        let other = if index == 0 { arms.1 } else { arms.0 };
        for (side, half) in sides(weight) {
            let from = begin(weight, *side, beside, other != 0);
            // One line from edge to edge has no seam in the middle.
            let whole = other == weight && from <= 0.0;
            match (index, whole) {
                (0, true) => each(*side, *half, None, None),
                (0, false) => each(*side, *half, None, Some(-from)),
                (_, true) => {}
                (_, false) => each(*side, *half, Some(from), None),
            }
        }
    }
}

/// The boxes a character consists of; `None` for one that is left to the font.
pub fn boxes(c: char, cell: &Cell) -> Option<Vec<Rect>> {
    let Cell { rect, middle, line } = *cell;
    let mut out = Vec::new();
    let mut between = |x0: f32, y0: f32, x1: f32, y1: f32| {
        if x1 > x0 && y1 > y0 {
            out.push(Rect::new(x0, y0, x1 - x0, y1 - y0));
        }
    };
    if let Some([up, right, down, left]) = arms(c) {
        lines((left, right), (up, down), |side, half, from, to| {
            let y = middle.1 + side * line;
            between(from.map_or(rect.x, |f| middle.0 + f * line), y - half * line, to.map_or(rect.right(), |t| middle.0 + t * line), y + half * line);
        });
        lines((up, down), (left, right), |side, half, from, to| {
            let x = middle.0 + side * line;
            between(x - half * line, from.map_or(rect.y, |f| middle.1 + f * line), x + half * line, to.map_or(rect.bottom(), |t| middle.1 + t * line));
        });
        return Some(out);
    }
    // Lines with gaps: how many pieces, and how much of the cell is free beside each.
    if let Some((pieces, upright, weight)) = match c as u32 {
        code @ 0x2504..=0x250b => Some((if code < 0x2508 { 3 } else { 4 }, code & 2 != 0, 1 + (code & 1) as u8)),
        code @ 0x254c..=0x254f => Some((2, code >= 0x254e, 1 + (code & 1) as u8)),
        _ => None,
    } {
        let free = [0.117, 0.062, 0.042][pieces - 2];
        let half = half(weight) * line;
        for piece in 0..pieces {
            let (from, to) = (piece as f32 / pieces as f32 + free, (piece + 1) as f32 / pieces as f32 - free);
            if upright {
                between(middle.0 - half, rect.y + rect.h * from, middle.0 + half, rect.y + rect.h * to);
            } else {
                between(rect.x + rect.w * from, middle.1 - half, rect.x + rect.w * to, middle.1 + half);
            }
        }
        return Some(out);
    }
    let across = |part: f32| (rect.x + rect.w * part).round();
    let along = |part: f32| (rect.y + rect.h * part).round();
    let (x0, y0, x1, y1) = (rect.x, rect.y, rect.right(), rect.bottom());
    match c as u32 {
        0x2580 => between(x0, y0, x1, along(0.5)),
        code @ 0x2581..=0x2588 => between(x0, along(1.0 - (code - 0x2580) as f32 / 8.0), x1, y1),
        code @ 0x2589..=0x258f => between(x0, y0, across((0x2590 - code) as f32 / 8.0), y1),
        0x2590 => between(across(0.5), y0, x1, y1),
        0x2594 => between(x0, y0, x1, along(0.125)),
        0x2595 => between(across(0.875), y0, x1, y1),
        code @ 0x2596..=0x259f => {
            // Upper left, upper right, lower left, lower right.
            const QUARTERS: [u8; 10] = [0b0010, 0b0001, 0b1000, 0b1011, 0b1001, 0b1110, 0b1101, 0b0100, 0b0110, 0b0111];
            let quarters = QUARTERS[code as usize - 0x2596];
            let (x, y) = (across(0.5), along(0.5));
            for (bit, (a, b, c, d)) in [(8, (x0, y0, x, y)), (4, (x, y0, x1, y)), (2, (x0, y, x, y1)), (1, (x, y, x1, y1))] {
                if quarters & bit != 0 {
                    between(a, b, c, d);
                }
            }
        }
        _ => return None,
    }
    Some(out)
}

/// The points of a corner that is round.
pub fn curve(c: char, cell: &Cell) -> Option<Vec<(f32, f32)>> {
    let (right, down) = match c {
        '╭' => (true, true),
        '╮' => (false, true),
        '╯' => (false, false),
        '╰' => (true, false),
        _ => return None,
    };
    let Cell { rect, middle: (x, y), .. } = *cell;
    let (edge_x, edge_y) = (if right { rect.right() } else { rect.x }, if down { rect.bottom() } else { rect.y });
    let radius = (rect.w / 2.0).min(rect.h / 2.0);
    let (sx, sy) = (if right { 1.0 } else { -1.0 }, if down { 1.0 } else { -1.0 });
    let mut points = vec![(edge_x, y)];
    points.extend((0..=8).map(|step| {
        let angle = std::f32::consts::FRAC_PI_2 * step as f32 / 8.0;
        (x + sx * radius * (1.0 - angle.sin()), y + sy * radius * (1.0 - angle.cos()))
    }));
    points.push((x, edge_y));
    Some(points)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ten wide and twenty high, with lines two thick: which of its places are covered.
    fn picture(c: char) -> Vec<String> {
        let cell = Cell { rect: Rect::new(0.0, 0.0, 10.0, 20.0), middle: (5.0, 10.0), line: 2.0 };
        let boxes = boxes(c, &cell).unwrap();
        (0..10).map(|row| (0..10).map(|column| if boxes.iter().any(|b| b.contains(column as f32 + 0.5, row as f32 * 2.0 + 1.0)) { '#' } else { ' ' }).collect()).collect()
    }

    fn row(c: char, at: usize) -> String {
        picture(c)[at].clone()
    }

    #[test]
    fn lines_reach_the_edges_they_should() {
        assert_eq!((row('│', 0).as_str(), row('│', 9).as_str()), ("    ##    ", "    ##    "));
        assert_eq!((row('┌', 0).as_str(), row('┌', 9).as_str()), ("          ", "    ##    "));
        assert_eq!((row('┘', 0).as_str(), row('┘', 9).as_str()), ("    ##    ", "          "));
        assert_eq!(row('┃', 0), "   ####   ");
        assert_eq!(row('╴', 4), "#####     ");
        assert_eq!(row('╽', 0), "    ##    ");
        assert_eq!(row('╽', 9), "   ####   ");
    }

    #[test]
    fn double_lines_stay_open_between() {
        let cross = picture('╬');
        assert_eq!((cross[0].as_str(), cross[9].as_str()), ("  ##  ##  ", "  ##  ##  "));
        let corner = picture('╔');
        assert_eq!((corner[0].as_str(), corner[9].as_str()), ("          ", "  ##  ##  "));
        let cell = Cell { rect: Rect::new(0.0, 0.0, 10.0, 20.0), middle: (5.0, 10.0), line: 2.0 };
        // The outer lines meet at the outside of the corner, the inner ones inside of it.
        let found = boxes('╔', &cell).unwrap();
        assert!(found.contains(&Rect::new(2.0, 7.0, 8.0, 2.0)) && found.contains(&Rect::new(6.0, 11.0, 4.0, 2.0)), "{found:?}");
        assert_eq!(boxes('╟', &cell).unwrap().len(), 3);
        assert_eq!(boxes('╪', &cell).unwrap().len(), 3);
    }

    #[test]
    fn blocks_fill_their_part() {
        assert_eq!(row('█', 0), "##########");
        assert_eq!((row('▀', 4).as_str(), row('▀', 5).as_str()), ("##########", "          "));
        assert_eq!(row('▌', 3), "#####     ");
        assert_eq!((row('▚', 0).as_str(), row('▚', 9).as_str()), ("#####     ", "     #####"));
        assert_eq!((row('▟', 0).as_str(), row('▟', 9).as_str()), ("     #####", "##########"));
        for code in 0x2500..=0x259f {
            let c = char::from_u32(code).unwrap();
            let left_to_font = matches!(c, '╭'..='╳' | '░'..='▓');
            let cell = Cell { rect: Rect::new(0.0, 0.0, 10.0, 20.0), middle: (5.0, 10.0), line: 2.0 };
            assert_eq!(boxes(c, &cell).is_none(), left_to_font, "{c} {code:x}");
        }
        assert!(('╭'..='╰').all(|c| curve(c, &Cell { rect: Rect::new(0.0, 0.0, 10.0, 20.0), middle: (5.0, 10.0), line: 2.0 }).is_some()));
    }
}
